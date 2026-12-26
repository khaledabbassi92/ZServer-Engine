use crate::migrations::{self, Dialect, POSTGRES_MIGRATIONS};
use crate::models::{
    AccountRecord, BootstrapState, CommandAuditRecord, PlayerProfileRecord, PunishmentRecord,
    PunishmentType, RankIntegrityIssue, RankIntegrityIssueKind, RankIntegrityReport,
    RankScopeFilter, ServerInstanceRecord, INITIAL_OVERSEER_MARKER_KEY,
};
use crate::store::PlatformStore;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{postgres::PgPoolOptions, PgConnection, PgPool, Row};
use uuid::Uuid;
use zs_core::security::validate_new_username;
use zs_core::{AccountId, CoreError, CoreResult, SessionId};
use zs_progression::{
    CurrencySource, EconomyOverview, ExtractOutcome, ItemLocation, MarketListing,
    PlayerInventoryFoundation, PlayerItem, PlayerStats, PlayerWallet, TradeOffer, XpSource,
};
use zs_ranks::{PlayerRankAssignment, RankAuditEntry};

#[derive(Clone)]
pub struct PostgresStore {
    pool: PgPool,
}

impl PostgresStore {
    pub async fn connect(url: &str, max_connections: u32) -> CoreResult<Self> {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .connect(url)
            .await
            .map_err(|e| CoreError::Persistence(format!("postgres connect failed: {e}")))?;

        let store = Self { pool };
        store.migrate().await?;
        store.ensure_economy_schema().await?;
        store.expire_stale_ranks().await?;
        Ok(store)
    }

    /// Auto-repairs older PostgreSQL databases created before `player_wallets.bank_cash` was
    /// renamed to `banked_cash`, and guarantees all economy tables and indexes exist.
    async fn ensure_economy_schema(&self) -> CoreResult<()> {
        let rows = sqlx::query(
            "SELECT column_name
             FROM information_schema.columns
             WHERE table_schema = current_schema()
               AND table_name = 'player_wallets'",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;
        let cols: std::collections::HashSet<String> = rows
            .into_iter()
            .map(|r| r.get::<String, _>("column_name"))
            .collect();

        if !cols.is_empty() {
            if cols.contains("bank_cash") && !cols.contains("banked_cash") {
                sqlx::query("ALTER TABLE player_wallets RENAME COLUMN bank_cash TO banked_cash")
                    .execute(&self.pool)
                    .await
                    .map_err(map_err)?;
                tracing::warn!(
                    "auto-migrated legacy postgres player_wallets.bank_cash column to banked_cash"
                );
            }
            if !cols.contains("stash_slots") {
                sqlx::query(
                    "ALTER TABLE player_wallets ADD COLUMN IF NOT EXISTS stash_slots INTEGER NOT NULL DEFAULT 32 CHECK (stash_slots >= 1)",
                )
                .execute(&self.pool)
                .await
                .map_err(map_err)?;
                tracing::warn!("auto-added missing postgres player_wallets.stash_slots column");
            }
        }

        for stmt in migrations::statements(include_str!(
            "../migrations_postgres/0003_economy_sectors.sql"
        )) {
            sqlx::query(&stmt)
                .execute(&self.pool)
                .await
                .map_err(map_err)?;
        }
        Ok(())
    }
}

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::Persistence(e.to_string())
}

/// Arbitrary but fixed key for the migration advisory lock.
const MIGRATION_LOCK_KEY: i64 = 0x5A53_0001;

fn sqlstate(e: &sqlx::Error) -> Option<String> {
    e.as_database_error()
        .and_then(|d| d.code())
        .map(|c| c.to_string())
}

fn is_unique_violation(e: &sqlx::Error) -> bool {
    sqlstate(e).as_deref() == Some("23505")
}

fn is_fk_violation(e: &sqlx::Error) -> bool {
    sqlstate(e).as_deref() == Some("23503")
}

struct AuditRow<'a> {
    target: Uuid,
    actor: Option<Uuid>,
    action: &'a str,
    rank_id: &'a str,
    scope: Option<&'a str>,
    reason: &'a str,
    at: DateTime<Utc>,
}

async fn insert_rank_audit(conn: &mut PgConnection, row: AuditRow<'_>) -> CoreResult<()> {
    sqlx::query(
        "INSERT INTO rank_audit_log (id, target_account_id, actor_account_id, action, rank_id, scope_server_id, reason, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(Uuid::now_v7())
    .bind(row.target)
    .bind(row.actor)
    .bind(row.action)
    .bind(row.rank_id)
    .bind(row.scope)
    .bind(row.reason)
    .bind(row.at)
    .execute(conn)
    .await
    .map_err(map_err)?;
    Ok(())
}

/// Closes assignments past their expiry (optionally only for one account). Run inside a
/// transaction. Returns how many assignments were closed.
async fn close_expired(
    conn: &mut PgConnection,
    account: Option<Uuid>,
    now: DateTime<Utc>,
) -> CoreResult<u64> {
    let rows = sqlx::query(
        "UPDATE player_ranks SET revoked_at = expires_at
         WHERE revoked_at IS NULL AND expires_at IS NOT NULL AND expires_at <= $1
           AND ($2::uuid IS NULL OR account_id = $2)
         RETURNING assignment_id, account_id, rank_id, scope_server_id",
    )
    .bind(now)
    .bind(account)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_err)?;

    let closed = rows.len() as u64;
    for r in rows {
        let assignment_id: Uuid = r.get("assignment_id");
        let scope: Option<String> = r.get("scope_server_id");
        let rank_id: String = r.get("rank_id");
        insert_rank_audit(
            &mut *conn,
            AuditRow {
                target: r.get("account_id"),
                actor: None,
                action: "expire",
                rank_id: &rank_id,
                scope: scope.as_deref(),
                reason: &format!("assignment {assignment_id} reached its expiry"),
                at: now,
            },
        )
        .await?;
    }
    Ok(closed)
}

/// Inserts an active assignment plus its `grant` audit row. Returns the new assignment id.
#[allow(clippy::too_many_arguments)]
async fn insert_assignment(
    conn: &mut PgConnection,
    account_id: Uuid,
    rank_id: &str,
    granted_by: Option<Uuid>,
    reason: &str,
    now: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
    scope: Option<&str>,
) -> CoreResult<Uuid> {
    let assignment_id = Uuid::now_v7();
    let res = sqlx::query(
        "INSERT INTO player_ranks (assignment_id, account_id, rank_id, granted_by, reason, granted_at, expires_at, revoked_at, scope_server_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, NULL, $8)",
    )
    .bind(assignment_id)
    .bind(account_id)
    .bind(rank_id)
    .bind(granted_by)
    .bind(reason)
    .bind(now)
    .bind(expires_at)
    .bind(scope)
    .execute(&mut *conn)
    .await;
    if let Err(e) = res {
        if is_unique_violation(&e) {
            return Err(CoreError::Conflict(format!(
                "account already holds active rank `{rank_id}` ({})",
                scope.unwrap_or("global")
            )));
        }
        if is_fk_violation(&e) {
            return Err(CoreError::NotFound("account not found".into()));
        }
        return Err(map_err(e));
    }
    insert_rank_audit(
        &mut *conn,
        AuditRow {
            target: account_id,
            actor: granted_by,
            action: "grant",
            rank_id,
            scope,
            reason,
            at: now,
        },
    )
    .await?;
    Ok(assignment_id)
}

/// Inserts an account with its profile, progression, inventory and default rank. Run inside a
/// transaction; the caller commits.
async fn insert_account(
    conn: &mut PgConnection,
    username: &str,
    password_hash: &str,
    default_rank_id: &str,
) -> CoreResult<AccountRecord> {
    let username = validate_new_username(username)?;
    let normalized = username.to_ascii_lowercase();
    let id = Uuid::now_v7();
    let now = Utc::now();

    let res = sqlx::query(
        "INSERT INTO accounts (id, username, normalized_username, password_hash, is_disabled, created_at, last_seen_at)
         VALUES ($1, $2, $3, $4, FALSE, $5, $6)",
    )
    .bind(id)
    .bind(&username)
    .bind(&normalized)
    .bind(password_hash)
    .bind(now)
    .bind(now)
    .execute(&mut *conn)
    .await;
    if let Err(e) = res {
        if is_unique_violation(&e) {
            return Err(CoreError::Conflict("username is already registered".into()));
        }
        return Err(map_err(e));
    }

    sqlx::query(
        "INSERT INTO player_profiles (account_id, display_name, bio, preferred_title_rank_id, updated_at)
         VALUES ($1, $2, '', $3, $4)",
    )
    .bind(id)
    .bind(&username)
    .bind(default_rank_id)
    .bind(now)
    .execute(&mut *conn)
    .await
    .map_err(map_err)?;

    sqlx::query(
        "INSERT INTO player_progression (account_id, total_xp, level, kills, headshots, deaths, waves_survived, objectives_completed, damage_dealt, playtime_secs, updated_at)
         VALUES ($1, 0, 1, 0, 0, 0, 0, 0, 0, 0, $2)",
    )
    .bind(id)
    .bind(now)
    .execute(&mut *conn)
    .await
    .map_err(map_err)?;

    let inv = PlayerInventoryFoundation::default_for(id, now);
    let weapons_val = serde_json::to_value(&inv.unlocked_weapons)
        .map_err(|e| CoreError::Internal(e.to_string()))?;
    sqlx::query(
        "INSERT INTO player_inventory (account_id, unlocked_weapons_json, equipped_primary, equipped_secondary, loadout_slots, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(weapons_val)
    .bind(&inv.equipped_primary)
    .bind(&inv.equipped_secondary)
    .bind(inv.loadout_slots as i16)
    .bind(now)
    .execute(&mut *conn)
    .await
    .map_err(map_err)?;

    insert_assignment(
        &mut *conn,
        id,
        default_rank_id,
        None,
        "initial deployment clearance",
        now,
        None,
        None,
    )
    .await?;

    Ok(AccountRecord {
        id,
        username,
        normalized_username: normalized,
        password_hash: password_hash.to_string(),
        is_disabled: false,
        created_at: now,
        last_seen_at: now,
    })
}

#[async_trait]
impl PlatformStore for PostgresStore {
    async fn migrate(&self) -> CoreResult<()> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version BIGINT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                applied_at TIMESTAMPTZ NOT NULL
            )",
        )
        .execute(&self.pool)
        .await
        .map_err(map_err)?;

        for m in POSTGRES_MIGRATIONS {
            let now = Utc::now();
            let mut tx = self.pool.begin().await.map_err(map_err)?;
            // Serialize concurrent migrators; the lock is released when the transaction ends.
            sqlx::query("SELECT pg_advisory_xact_lock($1)")
                .bind(MIGRATION_LOCK_KEY)
                .execute(&mut *tx)
                .await
                .map_err(map_err)?;
            let claimed = sqlx::query(
                "INSERT INTO schema_migrations (version, name, applied_at) VALUES ($1, $2, $3)
                 ON CONFLICT (version) DO NOTHING",
            )
            .bind(m.version)
            .bind(m.name)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?
            .rows_affected();
            if claimed == 0 {
                continue;
            }
            for stmt in migrations::statements(&migrations::render(m.sql, now, Dialect::Postgres)) {
                sqlx::query(&stmt).execute(&mut *tx).await.map_err(|e| {
                    CoreError::Persistence(format!(
                        "migration {} `{}` failed: {e} (statement: {})",
                        m.version,
                        m.name,
                        stmt.lines().next().unwrap_or_default()
                    ))
                })?;
            }
            tx.commit().await.map_err(map_err)?;
            tracing::info!(
                version = m.version,
                name = m.name,
                "applied postgres migration"
            );
        }
        Ok(())
    }

    async fn create_account(
        &self,
        username: &str,
        password_hash: &str,
        default_rank_id: &str,
    ) -> CoreResult<AccountRecord> {
        let mut tx = self.pool.begin().await.map_err(map_err)?;
        let acct = insert_account(&mut tx, username, password_hash, default_rank_id).await?;
        tx.commit().await.map_err(map_err)?;
        Ok(acct)
    }

    async fn get_account_by_username(&self, username: &str) -> CoreResult<Option<AccountRecord>> {
        let norm = username.trim().to_ascii_lowercase();
        let row = sqlx::query(
            "SELECT id, username, normalized_username, password_hash, is_disabled, created_at, last_seen_at
             FROM accounts WHERE normalized_username = $1",
        )
        .bind(&norm)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(row.map(|r| AccountRecord {
            id: r.get("id"),
            username: r.get("username"),
            normalized_username: r.get("normalized_username"),
            password_hash: r.get("password_hash"),
            is_disabled: r.get("is_disabled"),
            created_at: r.get("created_at"),
            last_seen_at: r.get("last_seen_at"),
        }))
    }

    async fn get_account_by_id(&self, id: AccountId) -> CoreResult<Option<AccountRecord>> {
        let row = sqlx::query(
            "SELECT id, username, normalized_username, password_hash, is_disabled, created_at, last_seen_at
             FROM accounts WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(row.map(|r| AccountRecord {
            id: r.get("id"),
            username: r.get("username"),
            normalized_username: r.get("normalized_username"),
            password_hash: r.get("password_hash"),
            is_disabled: r.get("is_disabled"),
            created_at: r.get("created_at"),
            last_seen_at: r.get("last_seen_at"),
        }))
    }

    async fn touch_last_seen(&self, id: AccountId, now: DateTime<Utc>) -> CoreResult<()> {
        sqlx::query("UPDATE accounts SET last_seen_at = $1 WHERE id = $2")
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(map_err)?;
        Ok(())
    }

    async fn get_profile(&self, id: AccountId) -> CoreResult<Option<PlayerProfileRecord>> {
        let row = sqlx::query(
            "SELECT account_id, display_name, bio, preferred_title_rank_id, updated_at
             FROM player_profiles WHERE account_id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(row.map(|r| PlayerProfileRecord {
            account_id: r.get("account_id"),
            display_name: r.get("display_name"),
            bio: r.get("bio"),
            preferred_title_rank_id: r.get("preferred_title_rank_id"),
            updated_at: r.get("updated_at"),
        }))
    }

    async fn update_profile(
        &self,
        id: AccountId,
        display_name: &str,
        bio: &str,
        preferred_title_rank_id: Option<&str>,
    ) -> CoreResult<()> {
        sqlx::query(
            "UPDATE player_profiles SET display_name = $1, bio = $2, preferred_title_rank_id = $3, updated_at = $4 WHERE account_id = $5",
        )
        .bind(display_name.trim())
        .bind(bio.trim())
        .bind(preferred_title_rank_id)
        .bind(Utc::now())
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(map_err)?;
        Ok(())
    }

    async fn create_session(
        &self,
        session_id: SessionId,
        account_id: AccountId,
        token_hash: &str,
        server_id: Option<&str>,
        expires_at: DateTime<Utc>,
    ) -> CoreResult<()> {
        sqlx::query(
            "INSERT INTO sessions (id, account_id, token_hash, current_server_id, created_at, expires_at, revoked_at)
             VALUES ($1, $2, $3, $4, $5, $6, NULL)",
        )
        .bind(session_id)
        .bind(account_id)
        .bind(token_hash)
        .bind(server_id)
        .bind(Utc::now())
        .bind(expires_at)
        .execute(&self.pool)
        .await
        .map_err(map_err)?;
        Ok(())
    }

    async fn is_session_valid(
        &self,
        token_hash: &str,
        now: DateTime<Utc>,
    ) -> CoreResult<Option<AccountId>> {
        let row = sqlx::query(
            "SELECT account_id, expires_at, revoked_at FROM sessions WHERE token_hash = $1",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_err)?;

        if let Some(r) = row {
            let revoked: Option<DateTime<Utc>> = r.get("revoked_at");
            let exp: DateTime<Utc> = r.get("expires_at");
            if revoked.is_none() && exp > now {
                return Ok(Some(r.get("account_id")));
            }
        }
        Ok(None)
    }

    async fn revoke_session(&self, session_id: SessionId) -> CoreResult<()> {
        sqlx::query("UPDATE sessions SET revoked_at = $1 WHERE id = $2")
            .bind(Utc::now())
            .bind(session_id)
            .execute(&self.pool)
            .await
            .map_err(map_err)?;
        Ok(())
    }

    async fn list_player_ranks(
        &self,
        account_id: AccountId,
    ) -> CoreResult<Vec<PlayerRankAssignment>> {
        let rows = sqlx::query(
            "SELECT assignment_id, account_id, rank_id, granted_by, reason, granted_at, expires_at, revoked_at, scope_server_id
             FROM player_ranks WHERE account_id = $1 ORDER BY granted_at DESC",
        )
        .bind(account_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(rows
            .into_iter()
            .map(|r| PlayerRankAssignment {
                assignment_id: r.get("assignment_id"),
                account_id: r.get("account_id"),
                rank_id: r.get("rank_id"),
                granted_by: r.get("granted_by"),
                reason: r.get("reason"),
                granted_at: r.get("granted_at"),
                expires_at: r.get("expires_at"),
                revoked_at: r.get("revoked_at"),
                scope_server_id: r.get("scope_server_id"),
            })
            .collect())
    }

    async fn grant_rank(
        &self,
        target_account_id: AccountId,
        rank_id: &str,
        granted_by: Option<AccountId>,
        reason: &str,
        expires_at: Option<DateTime<Utc>>,
        scope_server_id: Option<&str>,
    ) -> CoreResult<PlayerRankAssignment> {
        let now = Utc::now();
        if let Some(exp) = expires_at {
            if exp <= now {
                return Err(CoreError::Validation(
                    "rank expiry must be in the future".into(),
                ));
            }
        }
        let mut tx = self.pool.begin().await.map_err(map_err)?;
        close_expired(&mut tx, Some(target_account_id), now).await?;

        let existing = sqlx::query(
            "SELECT assignment_id FROM player_ranks
             WHERE account_id = $1 AND rank_id = $2 AND revoked_at IS NULL
               AND COALESCE(scope_server_id, '') = COALESCE($3, '')",
        )
        .bind(target_account_id)
        .bind(rank_id)
        .bind(scope_server_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;
        if existing.is_some() {
            return Err(CoreError::Conflict(format!(
                "account already holds active rank `{rank_id}` ({}); revoke it first to change its lifetime",
                scope_server_id.unwrap_or("global")
            )));
        }

        let assignment_id = insert_assignment(
            &mut tx,
            target_account_id,
            rank_id,
            granted_by,
            reason,
            now,
            expires_at,
            scope_server_id,
        )
        .await?;
        tx.commit().await.map_err(map_err)?;

        Ok(PlayerRankAssignment {
            assignment_id,
            account_id: target_account_id,
            rank_id: rank_id.to_string(),
            granted_by,
            reason: reason.to_string(),
            granted_at: now,
            expires_at,
            revoked_at: None,
            scope_server_id: scope_server_id.map(str::to_string),
        })
    }

    async fn revoke_rank_scoped(
        &self,
        target_account_id: AccountId,
        rank_id: &str,
        scope: &RankScopeFilter,
        revoked_by: Option<AccountId>,
        reason: &str,
    ) -> CoreResult<u64> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;
        close_expired(&mut tx, Some(target_account_id), now).await?;

        // Lock the candidate rows so a concurrent revoke/grant of the same rank serializes here.
        let rows = sqlx::query(
            "SELECT assignment_id, scope_server_id FROM player_ranks
             WHERE account_id = $1 AND rank_id = $2 AND revoked_at IS NULL FOR UPDATE",
        )
        .bind(target_account_id)
        .bind(rank_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_err)?;

        let mut count = 0;
        for r in rows {
            let row_scope: Option<String> = r.get("scope_server_id");
            if !scope.matches(row_scope.as_deref()) {
                continue;
            }
            let assignment_id: Uuid = r.get("assignment_id");
            let res = sqlx::query(
                "UPDATE player_ranks SET revoked_at = $1 WHERE assignment_id = $2 AND revoked_at IS NULL",
            )
            .bind(now)
            .bind(assignment_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            if res.rows_affected() > 0 {
                insert_rank_audit(
                    &mut tx,
                    AuditRow {
                        target: target_account_id,
                        actor: revoked_by,
                        action: "revoke",
                        rank_id,
                        scope: row_scope.as_deref(),
                        reason,
                        at: now,
                    },
                )
                .await?;
                count += 1;
            }
        }
        tx.commit().await.map_err(map_err)?;
        Ok(count)
    }

    async fn expire_stale_ranks(&self) -> CoreResult<u64> {
        let mut tx = self.pool.begin().await.map_err(map_err)?;
        let closed = close_expired(&mut tx, None, Utc::now()).await?;
        tx.commit().await.map_err(map_err)?;
        Ok(closed)
    }

    async fn claim_initial_overseer(
        &self,
        username: &str,
        password_hash: &str,
        default_rank_id: &str,
        overseer_rank_id: &str,
    ) -> CoreResult<AccountRecord> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        // The marker's primary key admits exactly one claimant. A concurrent claimant blocks on
        // this insert until the first transaction commits (then gets zero rows) or rolls back.
        let claimed = sqlx::query(
            "INSERT INTO platform_state (key, value, updated_at) VALUES ($1, '', $2)
             ON CONFLICT (key) DO NOTHING",
        )
        .bind(INITIAL_OVERSEER_MARKER_KEY)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?
        .rows_affected();
        if claimed == 0 {
            return Err(CoreError::Conflict(
                "initial OVERSEER account has already been claimed".into(),
            ));
        }

        close_expired(&mut tx, None, now).await?;
        let holders: i64 = sqlx::query(
            "SELECT COUNT(1) AS cnt FROM player_ranks WHERE rank_id = $1 AND revoked_at IS NULL",
        )
        .bind(overseer_rank_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_err)?
        .get("cnt");
        if holders > 0 {
            return Err(CoreError::Conflict(
                "initial OVERSEER account has already been claimed".into(),
            ));
        }

        let acct = insert_account(&mut tx, username, password_hash, default_rank_id).await?;
        insert_assignment(
            &mut tx,
            acct.id,
            overseer_rank_id,
            None,
            "Initial command console bootstrap claim",
            now,
            None,
            None,
        )
        .await?;
        sqlx::query("UPDATE platform_state SET value = $1 WHERE key = $2")
            .bind(acct.id.to_string())
            .bind(INITIAL_OVERSEER_MARKER_KEY)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        tx.commit().await.map_err(map_err)?;
        Ok(acct)
    }

    async fn bootstrap_state(&self, overseer_rank_id: &str) -> CoreResult<BootstrapState> {
        let marker = sqlx::query("SELECT value FROM platform_state WHERE key = $1")
            .bind(INITIAL_OVERSEER_MARKER_KEY)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_err)?;
        let claimed_by = match &marker {
            Some(r) => {
                let v: String = r.get("value");
                if v.is_empty() {
                    None
                } else {
                    Some(Uuid::parse_str(&v).map_err(|e| {
                        CoreError::Persistence(format!("invalid bootstrap marker `{v}`: {e}"))
                    })?)
                }
            }
            None => None,
        };
        let holders: i64 = sqlx::query(
            "SELECT COUNT(1) AS cnt FROM player_ranks
             WHERE rank_id = $1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > $2)",
        )
        .bind(overseer_rank_id)
        .bind(Utc::now())
        .fetch_one(&self.pool)
        .await
        .map_err(map_err)?
        .get("cnt");
        Ok(BootstrapState {
            claim_recorded: marker.is_some(),
            claimed_by,
            active_holders: holders as u64,
        })
    }

    async fn check_rank_integrity(&self) -> CoreResult<RankIntegrityReport> {
        let now = Utc::now();
        let mut report = RankIntegrityReport::default();

        let counts = sqlx::query(
            "SELECT COUNT(1) AS total,
                    COALESCE(SUM(CASE WHEN revoked_at IS NULL AND (expires_at IS NULL OR expires_at > $1) THEN 1 ELSE 0 END), 0)::BIGINT AS active
             FROM player_ranks",
        )
        .bind(now)
        .fetch_one(&self.pool)
        .await
        .map_err(map_err)?;
        report.total_assignments = counts.get::<i64, _>("total") as u64;
        report.active_assignments = counts.get::<i64, _>("active") as u64;

        let holders = sqlx::query(
            "SELECT rank_id, COUNT(1) AS cnt FROM player_ranks
             WHERE revoked_at IS NULL AND (expires_at IS NULL OR expires_at > $1)
             GROUP BY rank_id ORDER BY rank_id",
        )
        .bind(now)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;
        report.active_rank_holders = holders
            .iter()
            .map(|r| (r.get::<String, _>("rank_id"), r.get::<i64, _>("cnt") as u64))
            .collect();

        let dups = sqlx::query(
            "SELECT account_id, rank_id, MIN(scope_server_id) AS scope_server_id, COUNT(1) AS cnt FROM player_ranks
             WHERE revoked_at IS NULL
             GROUP BY account_id, rank_id, COALESCE(scope_server_id, '') HAVING COUNT(1) > 1",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;
        for r in dups {
            let scope: Option<String> = r.get("scope_server_id");
            report.issues.push(RankIntegrityIssue {
                kind: RankIntegrityIssueKind::DuplicateActiveAssignment,
                account_id: Some(r.get("account_id")),
                rank_id: Some(r.get("rank_id")),
                scope_server_id: scope.clone(),
                detail: format!(
                    "{} active assignments for the same account, rank and scope ({})",
                    r.get::<i64, _>("cnt"),
                    scope.as_deref().unwrap_or("global")
                ),
            });
        }

        let stale = sqlx::query(
            "SELECT account_id, rank_id, scope_server_id, expires_at FROM player_ranks
             WHERE revoked_at IS NULL AND expires_at IS NOT NULL AND expires_at <= $1",
        )
        .bind(now)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;
        for r in stale {
            report.issues.push(RankIntegrityIssue {
                kind: RankIntegrityIssueKind::ExpiredNotClosed,
                account_id: Some(r.get("account_id")),
                rank_id: Some(r.get("rank_id")),
                scope_server_id: r.get("scope_server_id"),
                detail: format!(
                    "expired at {} but still open (harmless to authority, closed on next maintenance)",
                    r.get::<DateTime<Utc>, _>("expires_at").to_rfc3339()
                ),
            });
        }

        let orphans = sqlx::query(
            "SELECT pr.account_id, pr.rank_id, pr.scope_server_id FROM player_ranks pr
             LEFT JOIN accounts a ON a.id = pr.account_id WHERE a.id IS NULL",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;
        for r in orphans {
            report.issues.push(RankIntegrityIssue {
                kind: RankIntegrityIssueKind::OrphanedAssignment,
                account_id: Some(r.get("account_id")),
                rank_id: Some(r.get("rank_id")),
                scope_server_id: r.get("scope_server_id"),
                detail: "assignment references a missing account".into(),
            });
        }

        let inverted = sqlx::query(
            "SELECT account_id, rank_id, scope_server_id FROM player_ranks
             WHERE expires_at IS NOT NULL AND expires_at <= granted_at",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;
        for r in inverted {
            report.issues.push(RankIntegrityIssue {
                kind: RankIntegrityIssueKind::InvertedLifetime,
                account_id: Some(r.get("account_id")),
                rank_id: Some(r.get("rank_id")),
                scope_server_id: r.get("scope_server_id"),
                detail: "expires_at is not after granted_at".into(),
            });
        }

        let ever_overseer: i64 =
            sqlx::query("SELECT COUNT(1) AS cnt FROM player_ranks WHERE rank_id = 'OVERSEER'")
                .fetch_one(&self.pool)
                .await
                .map_err(map_err)?
                .get("cnt");
        let marker = sqlx::query("SELECT 1 AS x FROM platform_state WHERE key = $1")
            .bind(INITIAL_OVERSEER_MARKER_KEY)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_err)?;
        if ever_overseer > 0 && marker.is_none() {
            report.issues.push(RankIntegrityIssue {
                kind: RankIntegrityIssueKind::BootstrapMarkerMissing,
                account_id: None,
                rank_id: Some("OVERSEER".into()),
                scope_server_id: None,
                detail: "OVERSEER assignments exist but the bootstrap claim is not recorded; \
                         the web bootstrap could reopen if they are revoked"
                    .into(),
            });
        }
        Ok(report)
    }

    async fn list_rank_audit(
        &self,
        target_account_id: AccountId,
        limit: i64,
    ) -> CoreResult<Vec<RankAuditEntry>> {
        let rows = sqlx::query(
            "SELECT id, target_account_id, actor_account_id, action, rank_id, scope_server_id, reason, created_at
             FROM rank_audit_log WHERE target_account_id = $1 ORDER BY created_at DESC LIMIT $2",
        )
        .bind(target_account_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(rows
            .into_iter()
            .map(|r| RankAuditEntry {
                id: r.get("id"),
                target_account_id: r.get("target_account_id"),
                actor_account_id: r.get("actor_account_id"),
                action: r.get("action"),
                rank_id: r.get("rank_id"),
                scope_server_id: r.get("scope_server_id"),
                reason: r.get("reason"),
                created_at: r.get("created_at"),
            })
            .collect())
    }

    async fn get_progression(&self, account_id: AccountId) -> CoreResult<PlayerStats> {
        let row = sqlx::query(
            "SELECT total_xp, level, kills, headshots, deaths, waves_survived, objectives_completed, damage_dealt, playtime_secs
             FROM player_progression WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_err)?
        .ok_or_else(|| CoreError::NotFound("player progression missing".into()))?;

        Ok(PlayerStats {
            total_xp: row.get::<i64, _>("total_xp").max(0) as u64,
            level: row.get::<i32, _>("level").max(1) as u32,
            kills: row.get::<i64, _>("kills").max(0) as u64,
            headshots: row.get::<i64, _>("headshots").max(0) as u64,
            deaths: row.get::<i64, _>("deaths").max(0) as u64,
            waves_survived: row.get::<i64, _>("waves_survived").max(0) as u64,
            objectives_completed: row.get::<i64, _>("objectives_completed").max(0) as u64,
            damage_dealt: row.get::<i64, _>("damage_dealt").max(0) as u64,
            playtime_secs: row.get::<i64, _>("playtime_secs").max(0) as u64,
        })
    }

    async fn get_inventory(&self, account_id: AccountId) -> CoreResult<PlayerInventoryFoundation> {
        let row = sqlx::query(
            "SELECT unlocked_weapons_json, equipped_primary, equipped_secondary, loadout_slots, updated_at
             FROM player_inventory WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_err)?
        .ok_or_else(|| CoreError::NotFound("player inventory missing".into()))?;

        let val: serde_json::Value = row.get("unlocked_weapons_json");
        let unlocked_weapons: Vec<String> = serde_json::from_value(val)
            .map_err(|e| CoreError::Persistence(format!("invalid inventory json: {e}")))?;

        Ok(PlayerInventoryFoundation {
            account_id,
            unlocked_weapons,
            equipped_primary: row.get("equipped_primary"),
            equipped_secondary: row.get("equipped_secondary"),
            loadout_slots: row.get::<i16, _>("loadout_slots").clamp(1, 16) as u8,
            updated_at: row.get("updated_at"),
        })
    }

    async fn record_xp_and_stats(
        &self,
        event_id: Uuid,
        account_id: AccountId,
        server_id: &str,
        source: XpSource,
        delta_xp: i64,
        new_level: u32,
        multiplier_applied: f32,
        anti_farm_factor: f32,
        stats_delta: &PlayerStats,
    ) -> CoreResult<bool> {
        let now = Utc::now();
        let source_str = serde_json::to_string(&source)
            .unwrap_or_else(|_| "\"zombie_kill\"".into())
            .trim_matches('"')
            .to_string();

        let mut tx = self.pool.begin().await.map_err(map_err)?;

        let res = sqlx::query(
            "INSERT INTO xp_ledger (event_id, account_id, server_id, source, delta_xp, multiplier_applied, anti_farm_factor, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (event_id) DO NOTHING",
        )
        .bind(event_id)
        .bind(account_id)
        .bind(server_id)
        .bind(&source_str)
        .bind(delta_xp)
        .bind(multiplier_applied)
        .bind(anti_farm_factor)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        if res.rows_affected() == 0 {
            tx.rollback().await.map_err(map_err)?;
            return Ok(false);
        }

        sqlx::query(
            "UPDATE player_progression
             SET total_xp = GREATEST(0, total_xp + $1),
                 level = $2,
                 kills = kills + $3,
                 headshots = headshots + $4,
                 deaths = deaths + $5,
                 waves_survived = waves_survived + $6,
                 objectives_completed = objectives_completed + $7,
                 damage_dealt = damage_dealt + $8,
                 playtime_secs = playtime_secs + $9,
                 updated_at = $10
             WHERE account_id = $11",
        )
        .bind(delta_xp)
        .bind(new_level as i32)
        .bind(stats_delta.kills as i64)
        .bind(stats_delta.headshots as i64)
        .bind(stats_delta.deaths as i64)
        .bind(stats_delta.waves_survived as i64)
        .bind(stats_delta.objectives_completed as i64)
        .bind(stats_delta.damage_dealt as i64)
        .bind(stats_delta.playtime_secs as i64)
        .bind(now)
        .bind(account_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        Ok(true)
    }

    async fn set_progression_level_xp(
        &self,
        account_id: AccountId,
        total_xp: u64,
        level: u32,
    ) -> CoreResult<()> {
        sqlx::query(
            "UPDATE player_progression SET total_xp = $1, level = $2, updated_at = $3 WHERE account_id = $4",
        )
        .bind(total_xp as i64)
        .bind(level as i32)
        .bind(Utc::now())
        .bind(account_id)
        .execute(&self.pool)
        .await
        .map_err(map_err)?;
        Ok(())
    }

    async fn issue_punishment(
        &self,
        target_account_id: AccountId,
        issuer_account_id: Option<AccountId>,
        punishment_type: PunishmentType,
        scope_server_id: Option<&str>,
        reason: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> CoreResult<PunishmentRecord> {
        let id = Uuid::now_v7();
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO punishments (id, target_account_id, issuer_account_id, punishment_type, scope_server_id, reason, created_at, expires_at, lifted_at, lifted_by, lift_reason)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, NULL, NULL, NULL)",
        )
        .bind(id)
        .bind(target_account_id)
        .bind(issuer_account_id)
        .bind(punishment_type.as_str())
        .bind(scope_server_id)
        .bind(reason)
        .bind(now)
        .bind(expires_at)
        .execute(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(PunishmentRecord {
            id,
            target_account_id,
            issuer_account_id,
            punishment_type,
            scope_server_id: scope_server_id.map(str::to_string),
            reason: reason.to_string(),
            created_at: now,
            expires_at,
            lifted_at: None,
            lifted_by: None,
            lift_reason: None,
        })
    }

    async fn lift_punishments(
        &self,
        target_account_id: AccountId,
        punishment_type: PunishmentType,
        lifted_by: Option<AccountId>,
        lift_reason: &str,
    ) -> CoreResult<u64> {
        let res = sqlx::query(
            "UPDATE punishments SET lifted_at = $1, lifted_by = $2, lift_reason = $3
             WHERE target_account_id = $4 AND punishment_type = $5 AND lifted_at IS NULL",
        )
        .bind(Utc::now())
        .bind(lifted_by)
        .bind(lift_reason)
        .bind(target_account_id)
        .bind(punishment_type.as_str())
        .execute(&self.pool)
        .await
        .map_err(map_err)?;
        Ok(res.rows_affected())
    }

    async fn list_punishments(
        &self,
        target_account_id: AccountId,
        limit: i64,
    ) -> CoreResult<Vec<PunishmentRecord>> {
        let rows = sqlx::query(
            "SELECT id, target_account_id, issuer_account_id, punishment_type, scope_server_id, reason, created_at, expires_at, lifted_at, lifted_by, lift_reason
             FROM punishments WHERE target_account_id = $1 ORDER BY created_at DESC LIMIT $2",
        )
        .bind(target_account_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(rows
            .into_iter()
            .map(|r| {
                let pt: String = r.get("punishment_type");
                PunishmentRecord {
                    id: r.get("id"),
                    target_account_id: r.get("target_account_id"),
                    issuer_account_id: r.get("issuer_account_id"),
                    punishment_type: PunishmentType::parse(&pt).unwrap_or(PunishmentType::Warn),
                    scope_server_id: r.get("scope_server_id"),
                    reason: r.get("reason"),
                    created_at: r.get("created_at"),
                    expires_at: r.get("expires_at"),
                    lifted_at: r.get("lifted_at"),
                    lifted_by: r.get("lifted_by"),
                    lift_reason: r.get("lift_reason"),
                }
            })
            .collect())
    }

    async fn list_accounts(&self, limit: i64) -> CoreResult<Vec<AccountRecord>> {
        let rows = sqlx::query(
            "SELECT id, username, normalized_username, password_hash, is_disabled, created_at, last_seen_at
             FROM accounts ORDER BY created_at DESC LIMIT $1",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;
        Ok(rows
            .into_iter()
            .map(|r| AccountRecord {
                id: r.get("id"),
                username: r.get("username"),
                normalized_username: r.get("normalized_username"),
                password_hash: r.get("password_hash"),
                is_disabled: r.get("is_disabled"),
                created_at: r.get("created_at"),
                last_seen_at: r.get("last_seen_at"),
            })
            .collect())
    }

    async fn list_recent_command_audits(&self, limit: i64) -> CoreResult<Vec<CommandAuditRecord>> {
        let rows = sqlx::query(
            "SELECT id, actor_account_id, actor_label, source, server_id, raw_command, succeeded, outcome_summary, created_at
             FROM command_audit_log ORDER BY created_at DESC LIMIT $1",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;
        Ok(rows
            .into_iter()
            .map(|r| CommandAuditRecord {
                id: r.get("id"),
                actor_account_id: r.get("actor_account_id"),
                actor_label: r.get("actor_label"),
                source: r.get("source"),
                server_id: r.get("server_id"),
                raw_command: r.get("raw_command"),
                succeeded: r.get("succeeded"),
                outcome_summary: r.get("outcome_summary"),
                created_at: r.get("created_at"),
            })
            .collect())
    }

    async fn has_active_staff_role(&self, rank_id: &str) -> CoreResult<bool> {
        let now = Utc::now();
        let row = sqlx::query(
            "SELECT COUNT(1) AS cnt FROM player_ranks
             WHERE rank_id = $1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > $2)",
        )
        .bind(rank_id)
        .bind(now)
        .fetch_one(&self.pool)
        .await
        .map_err(map_err)?;
        Ok(row.get::<i64, _>("cnt") > 0)
    }

    async fn log_command(&self, entry: &CommandAuditRecord) -> CoreResult<()> {
        sqlx::query(
            "INSERT INTO command_audit_log (id, actor_account_id, actor_label, source, server_id, raw_command, succeeded, outcome_summary, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(entry.id)
        .bind(entry.actor_account_id)
        .bind(&entry.actor_label)
        .bind(&entry.source)
        .bind(&entry.server_id)
        .bind(&entry.raw_command)
        .bind(entry.succeeded)
        .bind(&entry.outcome_summary)
        .bind(entry.created_at)
        .execute(&self.pool)
        .await
        .map_err(map_err)?;
        Ok(())
    }

    async fn upsert_server_instance(&self, record: &ServerInstanceRecord) -> CoreResult<()> {
        sqlx::query(
            "INSERT INTO server_instances (server_id, display_name, region, mode, map_name, endpoint, current_players, max_players, status, last_heartbeat_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
             ON CONFLICT (server_id) DO UPDATE SET
               display_name = EXCLUDED.display_name,
               region = EXCLUDED.region,
               mode = EXCLUDED.mode,
               map_name = EXCLUDED.map_name,
               endpoint = EXCLUDED.endpoint,
               current_players = EXCLUDED.current_players,
               max_players = EXCLUDED.max_players,
               status = EXCLUDED.status,
               last_heartbeat_at = EXCLUDED.last_heartbeat_at",
        )
        .bind(&record.server_id)
        .bind(&record.display_name)
        .bind(&record.region)
        .bind(&record.mode)
        .bind(&record.map_name)
        .bind(&record.endpoint)
        .bind(record.current_players)
        .bind(record.max_players)
        .bind(&record.status)
        .bind(record.last_heartbeat_at)
        .execute(&self.pool)
        .await
        .map_err(map_err)?;
        Ok(())
    }

    async fn list_server_instances(&self) -> CoreResult<Vec<ServerInstanceRecord>> {
        let rows = sqlx::query(
            "SELECT server_id, display_name, region, mode, map_name, endpoint, current_players, max_players, status, last_heartbeat_at
             FROM server_instances ORDER BY server_id ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(rows
            .into_iter()
            .map(|r| ServerInstanceRecord {
                server_id: r.get("server_id"),
                display_name: r.get("display_name"),
                region: r.get("region"),
                mode: r.get("mode"),
                map_name: r.get("map_name"),
                endpoint: r.get("endpoint"),
                current_players: r.get("current_players"),
                max_players: r.get("max_players"),
                status: r.get("status"),
                last_heartbeat_at: r.get("last_heartbeat_at"),
            })
            .collect())
    }

    async fn get_wallet(
        &self,
        account_id: AccountId,
        base_stash_slots: u32,
        starting_cash: i64,
    ) -> CoreResult<PlayerWallet> {
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
             VALUES ($1, $2, 0, $3, $4) ON CONFLICT (account_id) DO NOTHING",
        )
        .bind(account_id)
        .bind(starting_cash.max(0))
        .bind(base_stash_slots.max(1) as i32)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(map_err)?;

        let r = sqlx::query(
            "SELECT account_id, banked_cash, carried_cash, stash_slots, updated_at
             FROM player_wallets WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(PlayerWallet {
            account_id: r.get("account_id"),
            banked_cash: r.get("banked_cash"),
            carried_cash: r.get("carried_cash"),
            stash_slots: r.get::<i32, _>("stash_slots").max(1) as u32,
            updated_at: r.get("updated_at"),
        })
    }

    async fn adjust_currency(
        &self,
        event_id: Uuid,
        account_id: AccountId,
        server_id: &str,
        source: CurrencySource,
        delta_banked: i64,
        delta_carried: i64,
    ) -> CoreResult<bool> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        sqlx::query(
            "INSERT INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
             VALUES ($1, 250, 0, 32, $2) ON CONFLICT (account_id) DO NOTHING",
        )
        .bind(account_id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let inserted = sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (event_id) DO NOTHING",
        )
        .bind(event_id)
        .bind(account_id)
        .bind(server_id)
        .bind(source.as_str())
        .bind(delta_banked)
        .bind(delta_carried)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        if inserted.rows_affected() == 0 {
            tx.commit().await.map_err(map_err)?;
            return Ok(false);
        }

        let res = sqlx::query(
            "UPDATE player_wallets
             SET banked_cash = banked_cash + $1, carried_cash = carried_cash + $2, updated_at = $3
             WHERE account_id = $4 AND banked_cash + $1 >= 0 AND carried_cash + $2 >= 0",
        )
        .bind(delta_banked)
        .bind(delta_carried)
        .bind(now)
        .bind(account_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        if res.rows_affected() == 0 {
            return Err(CoreError::Validation("insufficient funds".into()));
        }

        tx.commit().await.map_err(map_err)?;
        Ok(true)
    }

    async fn bank_transfer(
        &self,
        account_id: AccountId,
        server_id: &str,
        to_bank: bool,
        amount: i64,
    ) -> CoreResult<PlayerWallet> {
        if amount <= 0 {
            return Err(CoreError::Validation("amount must be > 0".into()));
        }
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        sqlx::query(
            "INSERT INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
             VALUES ($1, 250, 0, 32, $2) ON CONFLICT (account_id) DO NOTHING",
        )
        .bind(account_id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let (db, dc, source) = if to_bank {
            (amount, -amount, CurrencySource::BankDeposit)
        } else {
            (-amount, amount, CurrencySource::BankWithdraw)
        };

        let res = sqlx::query(
            "UPDATE player_wallets
             SET banked_cash = banked_cash + $1, carried_cash = carried_cash + $2, updated_at = $3
             WHERE account_id = $4 AND banked_cash + $1 >= 0 AND carried_cash + $2 >= 0",
        )
        .bind(db)
        .bind(dc)
        .bind(now)
        .bind(account_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;
        if res.rows_affected() == 0 {
            return Err(CoreError::Validation("insufficient funds for transfer".into()));
        }

        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(Uuid::now_v7())
        .bind(account_id)
        .bind(server_id)
        .bind(source.as_str())
        .bind(db)
        .bind(dc)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let r = sqlx::query(
            "SELECT account_id, banked_cash, carried_cash, stash_slots, updated_at
             FROM player_wallets WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        Ok(PlayerWallet {
            account_id: r.get("account_id"),
            banked_cash: r.get("banked_cash"),
            carried_cash: r.get("carried_cash"),
            stash_slots: r.get::<i32, _>("stash_slots").max(1) as u32,
            updated_at: r.get("updated_at"),
        })
    }

    async fn transfer_currency(
        &self,
        from_id: AccountId,
        to_id: AccountId,
        server_id: &str,
        use_banked: bool,
        amount: i64,
    ) -> CoreResult<(PlayerWallet, PlayerWallet)> {
        if from_id == to_id {
            return Err(CoreError::Validation("cannot pay yourself".into()));
        }
        if amount <= 0 {
            return Err(CoreError::Validation("amount must be > 0".into()));
        }
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        for acct in [from_id, to_id] {
            sqlx::query(
                "INSERT INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
                 VALUES ($1, 250, 0, 32, $2) ON CONFLICT (account_id) DO NOTHING",
            )
            .bind(acct)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        // Lock both wallets in deterministic UUID order to prevent concurrent transfer deadlocks.
        sqlx::query(
            "SELECT account_id FROM player_wallets WHERE account_id IN ($1, $2) ORDER BY account_id FOR UPDATE",
        )
        .bind(from_id)
        .bind(to_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_err)?;

        let debit_res = if use_banked {
            sqlx::query(
                "UPDATE player_wallets
                 SET banked_cash = banked_cash - $1, updated_at = $2
                 WHERE account_id = $3 AND banked_cash >= $1",
            )
            .bind(amount)
            .bind(now)
            .bind(from_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?
        } else {
            sqlx::query(
                "UPDATE player_wallets
                 SET carried_cash = carried_cash - $1, updated_at = $2
                 WHERE account_id = $3 AND carried_cash >= $1",
            )
            .bind(amount)
            .bind(now)
            .bind(from_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?
        };

        if debit_res.rows_affected() == 0 {
            return Err(CoreError::Validation("insufficient funds".into()));
        }

        if use_banked {
            sqlx::query(
                "UPDATE player_wallets SET banked_cash = banked_cash + $1, updated_at = $2 WHERE account_id = $3",
            )
            .bind(amount)
            .bind(now)
            .bind(to_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        } else {
            sqlx::query(
                "UPDATE player_wallets SET carried_cash = carried_cash + $1, updated_at = $2 WHERE account_id = $3",
            )
            .bind(amount)
            .bind(now)
            .bind(to_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        let (neg_b, neg_c, pos_b, pos_c) = if use_banked {
            (-amount, 0, amount, 0)
        } else {
            (0, -amount, 0, amount)
        };
        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(Uuid::now_v7())
        .bind(from_id)
        .bind(server_id)
        .bind(CurrencySource::Trade.as_str())
        .bind(neg_b)
        .bind(neg_c)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(Uuid::now_v7())
        .bind(to_id)
        .bind(server_id)
        .bind(CurrencySource::Trade.as_str())
        .bind(pos_b)
        .bind(pos_c)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let sr = sqlx::query(
            "SELECT account_id, banked_cash, carried_cash, stash_slots, updated_at
             FROM player_wallets WHERE account_id = $1",
        )
        .bind(from_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_err)?;
        let rr = sqlx::query(
            "SELECT account_id, banked_cash, carried_cash, stash_slots, updated_at
             FROM player_wallets WHERE account_id = $1",
        )
        .bind(to_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        Ok((
            PlayerWallet {
                account_id: sr.get("account_id"),
                banked_cash: sr.get("banked_cash"),
                carried_cash: sr.get("carried_cash"),
                stash_slots: sr.get::<i32, _>("stash_slots").max(1) as u32,
                updated_at: sr.get("updated_at"),
            },
            PlayerWallet {
                account_id: rr.get("account_id"),
                banked_cash: rr.get("banked_cash"),
                carried_cash: rr.get("carried_cash"),
                stash_slots: rr.get::<i32, _>("stash_slots").max(1) as u32,
                updated_at: rr.get("updated_at"),
            },
        ))
    }

    async fn extract_to_safe_zone(
        &self,
        account_id: AccountId,
        server_id: &str,
    ) -> CoreResult<ExtractOutcome> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        sqlx::query(
            "INSERT INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
             VALUES ($1, 250, 0, 32, $2) ON CONFLICT (account_id) DO NOTHING",
        )
        .bind(account_id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let row = sqlx::query(
            "SELECT banked_cash, carried_cash FROM player_wallets WHERE account_id = $1 FOR UPDATE",
        )
        .bind(account_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_err)?;
        let banked: i64 = row.get("banked_cash");
        let carried: i64 = row.get("carried_cash");

        if carried > 0 {
            sqlx::query(
                "UPDATE player_wallets SET banked_cash = banked_cash + $1, carried_cash = 0, updated_at = $2 WHERE account_id = $3",
            )
            .bind(carried)
            .bind(now)
            .bind(account_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            sqlx::query(
                "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(Uuid::now_v7())
            .bind(account_id)
            .bind(server_id)
            .bind(CurrencySource::Extract.as_str())
            .bind(carried)
            .bind(-carried)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        let moved = sqlx::query(
            "UPDATE player_items SET location = 'stash', updated_at = $1 WHERE account_id = $2 AND location = 'bag'",
        )
        .bind(now)
        .bind(account_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        Ok(ExtractOutcome {
            cash_banked: carried,
            items_stashed: moved.rows_affected() as u32,
            new_banked_cash: banked + carried,
        })
    }

    async fn list_items(
        &self,
        account_id: AccountId,
        location: Option<ItemLocation>,
    ) -> CoreResult<Vec<PlayerItem>> {
        let rows = match location {
            Some(loc) => {
                sqlx::query(
                    "SELECT instance_id, account_id, item_id, quantity, location, durability, max_durability, mods_json, equipped_slot, updated_at
                     FROM player_items WHERE account_id = $1 AND location = $2 ORDER BY updated_at DESC",
                )
                .bind(account_id)
                .bind(loc.as_str())
                .fetch_all(&self.pool)
                .await
                .map_err(map_err)?
            }
            None => {
                sqlx::query(
                    "SELECT instance_id, account_id, item_id, quantity, location, durability, max_durability, mods_json, equipped_slot, updated_at
                     FROM player_items WHERE account_id = $1 ORDER BY location ASC, updated_at DESC",
                )
                .bind(account_id)
                .fetch_all(&self.pool)
                .await
                .map_err(map_err)?
            }
        };

        Ok(rows.into_iter().map(|r| row_to_item_pg(&r)).collect())
    }

    async fn add_item(
        &self,
        account_id: AccountId,
        item_id: &str,
        quantity: u32,
        location: ItemLocation,
        max_durability: i32,
        max_stack: u32,
    ) -> CoreResult<PlayerItem> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;
        let item = pg_add_item_tx(
            &mut tx,
            account_id,
            item_id,
            quantity.max(1),
            location,
            max_durability,
            max_stack.max(1),
            now,
        )
        .await?;
        tx.commit().await.map_err(map_err)?;
        Ok(item)
    }

    async fn consume_item(
        &self,
        account_id: AccountId,
        item_id: &str,
        quantity: u32,
    ) -> CoreResult<bool> {
        let qty = quantity.max(1) as i32;
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        let row = sqlx::query(
            "SELECT instance_id, quantity FROM player_items
             WHERE account_id = $1 AND item_id = $2 AND location IN ('bag', 'stash') AND quantity >= $3
             ORDER BY CASE location WHEN 'bag' THEN 0 ELSE 1 END, updated_at ASC LIMIT 1 FOR UPDATE",
        )
        .bind(account_id)
        .bind(item_id)
        .bind(qty)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;

        let Some(r) = row else {
            tx.commit().await.map_err(map_err)?;
            return Ok(false);
        };
        let inst_id: Uuid = r.get("instance_id");
        let cur_qty: i32 = r.get("quantity");
        if cur_qty == qty {
            sqlx::query("DELETE FROM player_items WHERE instance_id = $1")
                .bind(inst_id)
                .execute(&mut *tx)
                .await
                .map_err(map_err)?;
        } else {
            sqlx::query(
                "UPDATE player_items SET quantity = quantity - $1, updated_at = $2 WHERE instance_id = $3",
            )
            .bind(qty)
            .bind(now)
            .bind(inst_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }
        tx.commit().await.map_err(map_err)?;
        Ok(true)
    }

    async fn equip_item(
        &self,
        account_id: AccountId,
        instance_id: Uuid,
        slot: &str,
    ) -> CoreResult<()> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        let exists = sqlx::query(
            "SELECT instance_id FROM player_items WHERE instance_id = $1 AND account_id = $2",
        )
        .bind(instance_id)
        .bind(account_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;
        if exists.is_none() {
            return Err(CoreError::NotFound("item instance not found".into()));
        }

        sqlx::query(
            "UPDATE player_items SET location = 'stash', equipped_slot = NULL, updated_at = $1
             WHERE account_id = $2 AND location = 'equipped' AND equipped_slot = $3",
        )
        .bind(now)
        .bind(account_id)
        .bind(slot)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        sqlx::query(
            "UPDATE player_items SET location = 'equipped', equipped_slot = $1, updated_at = $2
             WHERE instance_id = $3 AND account_id = $4",
        )
        .bind(slot)
        .bind(now)
        .bind(instance_id)
        .bind(account_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        Ok(())
    }

    async fn shop_buy_item(
        &self,
        account_id: AccountId,
        server_id: &str,
        item_id: &str,
        qty: u32,
        unit_price: i64,
        dest: ItemLocation,
        max_durability: i32,
        max_stack: u32,
    ) -> CoreResult<(PlayerItem, i64)> {
        let total = unit_price.saturating_mul(qty.max(1) as i64);
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        sqlx::query(
            "INSERT INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
             VALUES ($1, 250, 0, 32, $2) ON CONFLICT (account_id) DO NOTHING",
        )
        .bind(account_id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let res = sqlx::query(
            "UPDATE player_wallets SET banked_cash = banked_cash - $1, updated_at = $2
             WHERE account_id = $3 AND banked_cash >= $1",
        )
        .bind(total)
        .bind(now)
        .bind(account_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;
        if res.rows_affected() == 0 {
            return Err(CoreError::Validation(format!(
                "insufficient banked cash (need ${total})"
            )));
        }

        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES ($1, $2, $3, $4, $5, 0, $6)",
        )
        .bind(Uuid::now_v7())
        .bind(account_id)
        .bind(server_id)
        .bind(CurrencySource::ShopBuy.as_str())
        .bind(-total)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let item = pg_add_item_tx(
            &mut tx,
            account_id,
            item_id,
            qty.max(1),
            dest,
            max_durability,
            max_stack.max(1),
            now,
        )
        .await?;

        tx.commit().await.map_err(map_err)?;
        Ok((item, total))
    }

    async fn shop_sell_item(
        &self,
        account_id: AccountId,
        server_id: &str,
        instance_id: Uuid,
        qty: u32,
        unit_price: i64,
    ) -> CoreResult<i64> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        let row = sqlx::query(
            "SELECT quantity FROM player_items WHERE instance_id = $1 AND account_id = $2 FOR UPDATE",
        )
        .bind(instance_id)
        .bind(account_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;
        let Some(r) = row else {
            return Err(CoreError::NotFound("item instance not found".into()));
        };
        let cur_qty: i32 = r.get("quantity");
        let sell_qty = (qty.max(1) as i32).min(cur_qty);
        let payout = unit_price.saturating_mul(sell_qty as i64);

        if sell_qty >= cur_qty {
            sqlx::query("DELETE FROM player_items WHERE instance_id = $1 AND account_id = $2")
                .bind(instance_id)
                .bind(account_id)
                .execute(&mut *tx)
                .await
                .map_err(map_err)?;
        } else {
            sqlx::query(
                "UPDATE player_items SET quantity = quantity - $1, updated_at = $2 WHERE instance_id = $3",
            )
            .bind(sell_qty)
            .bind(now)
            .bind(instance_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        sqlx::query(
            "INSERT INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
             VALUES ($1, 250, 0, 32, $2) ON CONFLICT (account_id) DO NOTHING",
        )
        .bind(account_id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;
        sqlx::query(
            "UPDATE player_wallets SET banked_cash = banked_cash + $1, updated_at = $2 WHERE account_id = $3",
        )
        .bind(payout)
        .bind(now)
        .bind(account_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;
        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES ($1, $2, $3, $4, $5, 0, $6)",
        )
        .bind(Uuid::now_v7())
        .bind(account_id)
        .bind(server_id)
        .bind(CurrencySource::ShopSell.as_str())
        .bind(payout)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        Ok(payout)
    }

    async fn repair_equipped_items(
        &self,
        account_id: AccountId,
        server_id: &str,
        cost_per_point: i64,
    ) -> CoreResult<(i32, i64)> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        let rows = sqlx::query(
            "SELECT durability, max_durability FROM player_items
             WHERE account_id = $1 AND location = 'equipped' AND max_durability > 0 AND durability < max_durability",
        )
        .bind(account_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_err)?;

        let mut total_missing = 0_i32;
        for r in &rows {
            let d: i32 = r.get("durability");
            let m: i32 = r.get("max_durability");
            total_missing += (m - d).max(0);
        }
        if total_missing == 0 {
            tx.commit().await.map_err(map_err)?;
            return Ok((0, 0));
        }
        let cost = (total_missing as i64).saturating_mul(cost_per_point.max(0));
        if cost > 0 {
            let res = sqlx::query(
                "UPDATE player_wallets SET banked_cash = banked_cash - $1, updated_at = $2
                 WHERE account_id = $3 AND banked_cash >= $1",
            )
            .bind(cost)
            .bind(now)
            .bind(account_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            if res.rows_affected() == 0 {
                return Err(CoreError::Validation(format!(
                    "insufficient banked cash for repair (need ${cost})"
                )));
            }
            sqlx::query(
                "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
                 VALUES ($1, $2, $3, $4, $5, 0, $6)",
            )
            .bind(Uuid::now_v7())
            .bind(account_id)
            .bind(server_id)
            .bind(CurrencySource::Repair.as_str())
            .bind(-cost)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        sqlx::query(
            "UPDATE player_items SET durability = max_durability, updated_at = $1
             WHERE account_id = $2 AND location = 'equipped' AND max_durability > 0",
        )
        .bind(now)
        .bind(account_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        Ok((total_missing, cost))
    }

    async fn apply_death_penalty(
        &self,
        account_id: AccountId,
        server_id: &str,
        carried_cash_lost: i64,
        banked_repair_fee: i64,
        bag_losses: &[(Uuid, u32)],
        durability_loss: i32,
    ) -> CoreResult<()> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        if carried_cash_lost > 0 || banked_repair_fee > 0 {
            sqlx::query(
                "UPDATE player_wallets
                 SET carried_cash = GREATEST(0, carried_cash - $1),
                     banked_cash = GREATEST(0, banked_cash - $2),
                     updated_at = $3
                 WHERE account_id = $4",
            )
            .bind(carried_cash_lost.max(0))
            .bind(banked_repair_fee.max(0))
            .bind(now)
            .bind(account_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            sqlx::query(
                "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(Uuid::now_v7())
            .bind(account_id)
            .bind(server_id)
            .bind(CurrencySource::DeathPenalty.as_str())
            .bind(-banked_repair_fee.max(0))
            .bind(-carried_cash_lost.max(0))
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        for (inst_id, qty_lost) in bag_losses {
            let row = sqlx::query(
                "SELECT quantity FROM player_items WHERE instance_id = $1 AND account_id = $2 AND location = 'bag' FOR UPDATE",
            )
            .bind(*inst_id)
            .bind(account_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_err)?;
            if let Some(r) = row {
                let cur: i32 = r.get("quantity");
                let loss = (*qty_lost as i32).min(cur);
                if loss >= cur {
                    sqlx::query("DELETE FROM player_items WHERE instance_id = $1")
                        .bind(*inst_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(map_err)?;
                } else {
                    sqlx::query(
                        "UPDATE player_items SET quantity = quantity - $1, updated_at = $2 WHERE instance_id = $3",
                    )
                    .bind(loss)
                    .bind(now)
                    .bind(*inst_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(map_err)?;
                }
            }
        }

        if durability_loss > 0 {
            sqlx::query(
                "UPDATE player_items SET durability = GREATEST(0, durability - $1), updated_at = $2
                 WHERE account_id = $3 AND location = 'equipped' AND max_durability > 0",
            )
            .bind(durability_loss)
            .bind(now)
            .bind(account_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        tx.commit().await.map_err(map_err)?;
        Ok(())
    }

    async fn list_market_listings(&self, limit: i64) -> CoreResult<Vec<MarketListing>> {
        let rows = sqlx::query(
            "SELECT listing_id, seller_account_id, item_instance_id, item_id, quantity, price_cash, created_at, sold_at, buyer_account_id, cancelled_at
             FROM market_listings WHERE sold_at IS NULL AND cancelled_at IS NULL ORDER BY created_at DESC LIMIT $1",
        )
        .bind(limit.clamp(1, 100))
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(rows
            .into_iter()
            .map(|r| MarketListing {
                listing_id: r.get("listing_id"),
                seller_account_id: r.get("seller_account_id"),
                item_instance_id: r.get("item_instance_id"),
                item_id: r.get("item_id"),
                quantity: r.get::<i32, _>("quantity") as u32,
                price_cash: r.get("price_cash"),
                created_at: r.get("created_at"),
                sold_at: r.get("sold_at"),
                buyer_account_id: r.get("buyer_account_id"),
                cancelled_at: r.get("cancelled_at"),
            })
            .collect())
    }

    async fn create_market_listing(
        &self,
        seller_id: AccountId,
        instance_id: Uuid,
        price_cash: i64,
    ) -> CoreResult<MarketListing> {
        if price_cash <= 0 {
            return Err(CoreError::Validation("price must be > 0".into()));
        }
        let now = Utc::now();
        let listing_id = Uuid::now_v7();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        let row = sqlx::query(
            "SELECT item_id, quantity FROM player_items WHERE instance_id = $1 AND account_id = $2 AND location != 'equipped'",
        )
        .bind(instance_id)
        .bind(seller_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;
        let Some(r) = row else {
            return Err(CoreError::NotFound(
                "unequipped item instance not found".into(),
            ));
        };
        let item_id: String = r.get("item_id");
        let quantity: i32 = r.get("quantity");

        sqlx::query(
            "INSERT INTO market_listings (listing_id, seller_account_id, item_instance_id, item_id, quantity, price_cash, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(listing_id)
        .bind(seller_id)
        .bind(instance_id)
        .bind(&item_id)
        .bind(quantity)
        .bind(price_cash)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        Ok(MarketListing {
            listing_id,
            seller_account_id: seller_id,
            item_instance_id: instance_id,
            item_id,
            quantity: quantity as u32,
            price_cash,
            created_at: now,
            sold_at: None,
            buyer_account_id: None,
            cancelled_at: None,
        })
    }

    async fn cancel_market_listing(
        &self,
        seller_id: AccountId,
        listing_id: Uuid,
    ) -> CoreResult<()> {
        let res = sqlx::query(
            "UPDATE market_listings SET cancelled_at = $1
             WHERE listing_id = $2 AND seller_account_id = $3 AND sold_at IS NULL AND cancelled_at IS NULL",
        )
        .bind(Utc::now())
        .bind(listing_id)
        .bind(seller_id)
        .execute(&self.pool)
        .await
        .map_err(map_err)?;
        if res.rows_affected() == 0 {
            return Err(CoreError::NotFound("active listing not found".into()));
        }
        Ok(())
    }

    async fn buy_market_listing(
        &self,
        buyer_id: AccountId,
        server_id: &str,
        listing_id: Uuid,
        fee_pct: f32,
    ) -> CoreResult<MarketListing> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        let row = sqlx::query(
            "SELECT seller_account_id, item_instance_id, item_id, quantity, price_cash, created_at
             FROM market_listings WHERE listing_id = $1 AND sold_at IS NULL AND cancelled_at IS NULL FOR UPDATE",
        )
        .bind(listing_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;
        let Some(r) = row else {
            return Err(CoreError::NotFound("active listing not found".into()));
        };
        let seller_id: AccountId = r.get("seller_account_id");
        if seller_id == buyer_id {
            return Err(CoreError::Validation("cannot buy your own listing".into()));
        }
        let inst_id: Uuid = r.get("item_instance_id");
        let item_id: String = r.get("item_id");
        let quantity: i32 = r.get("quantity");
        let price: i64 = r.get("price_cash");
        let created_at: DateTime<Utc> = r.get("created_at");
        let fee = ((price as f32) * fee_pct.clamp(0.0, 0.5)).round() as i64;
        let seller_payout = (price - fee).max(0);

        let debit = sqlx::query(
            "UPDATE player_wallets SET banked_cash = banked_cash - $1, updated_at = $2
             WHERE account_id = $3 AND banked_cash >= $1",
        )
        .bind(price)
        .bind(now)
        .bind(buyer_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;
        if debit.rows_affected() == 0 {
            return Err(CoreError::Validation("insufficient banked cash".into()));
        }

        sqlx::query(
            "UPDATE player_wallets SET banked_cash = banked_cash + $1, updated_at = $2 WHERE account_id = $3",
        )
        .bind(seller_payout)
        .bind(now)
        .bind(seller_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        sqlx::query(
            "UPDATE player_items SET account_id = $1, location = 'stash', equipped_slot = NULL, updated_at = $2
             WHERE instance_id = $3 AND account_id = $4",
        )
        .bind(buyer_id)
        .bind(now)
        .bind(inst_id)
        .bind(seller_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        sqlx::query(
            "UPDATE market_listings SET sold_at = $1, buyer_account_id = $2
             WHERE listing_id = $3 AND sold_at IS NULL AND cancelled_at IS NULL",
        )
        .bind(now)
        .bind(buyer_id)
        .bind(listing_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES ($1, $2, $3, $4, $5, 0, $6)",
        )
        .bind(Uuid::now_v7())
        .bind(buyer_id)
        .bind(server_id)
        .bind(CurrencySource::MarketPurchase.as_str())
        .bind(-price)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;
        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES ($1, $2, $3, $4, $5, 0, $6)",
        )
        .bind(Uuid::now_v7())
        .bind(seller_id)
        .bind(server_id)
        .bind(CurrencySource::MarketSale.as_str())
        .bind(seller_payout)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        Ok(MarketListing {
            listing_id,
            seller_account_id: seller_id,
            item_instance_id: inst_id,
            item_id,
            quantity: quantity as u32,
            price_cash: price,
            created_at,
            sold_at: Some(now),
            buyer_account_id: Some(buyer_id),
            cancelled_at: None,
        })
    }

    async fn create_trade_offer(
        &self,
        from_id: AccountId,
        to_id: AccountId,
        offered_cash: i64,
        requested_cash: i64,
        offered_item: Option<Uuid>,
        requested_item: Option<Uuid>,
    ) -> CoreResult<TradeOffer> {
        if from_id == to_id {
            return Err(CoreError::Validation("cannot trade with yourself".into()));
        }
        let trade_id = Uuid::now_v7();
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO trade_offers (trade_id, from_account_id, to_account_id, offered_cash, requested_cash, offered_item_instance_id, requested_item_instance_id, status, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'pending', $8)",
        )
        .bind(trade_id)
        .bind(from_id)
        .bind(to_id)
        .bind(offered_cash.max(0))
        .bind(requested_cash.max(0))
        .bind(offered_item)
        .bind(requested_item)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(TradeOffer {
            trade_id,
            from_account_id: from_id,
            to_account_id: to_id,
            offered_cash: offered_cash.max(0),
            requested_cash: requested_cash.max(0),
            offered_item_instance_id: offered_item,
            requested_item_instance_id: requested_item,
            status: "pending".to_string(),
            created_at: now,
            resolved_at: None,
        })
    }

    async fn list_trade_offers(&self, account_id: AccountId) -> CoreResult<Vec<TradeOffer>> {
        let rows = sqlx::query(
            "SELECT trade_id, from_account_id, to_account_id, offered_cash, requested_cash, offered_item_instance_id, requested_item_instance_id, status, created_at, resolved_at
             FROM trade_offers WHERE (from_account_id = $1 OR to_account_id = $1) AND status = 'pending' ORDER BY created_at DESC LIMIT 30",
        )
        .bind(account_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(rows
            .into_iter()
            .map(|r| TradeOffer {
                trade_id: r.get("trade_id"),
                from_account_id: r.get("from_account_id"),
                to_account_id: r.get("to_account_id"),
                offered_cash: r.get("offered_cash"),
                requested_cash: r.get("requested_cash"),
                offered_item_instance_id: r.get("offered_item_instance_id"),
                requested_item_instance_id: r.get("requested_item_instance_id"),
                status: r.get("status"),
                created_at: r.get("created_at"),
                resolved_at: r.get("resolved_at"),
            })
            .collect())
    }

    async fn respond_trade_offer(
        &self,
        actor_id: AccountId,
        server_id: &str,
        trade_id: Uuid,
        accept: bool,
    ) -> CoreResult<TradeOffer> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        let row = sqlx::query(
            "SELECT from_account_id, to_account_id, offered_cash, requested_cash, offered_item_instance_id, requested_item_instance_id, created_at
             FROM trade_offers WHERE trade_id = $1 AND status = 'pending' FOR UPDATE",
        )
        .bind(trade_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;
        let Some(r) = row else {
            return Err(CoreError::NotFound("pending trade offer not found".into()));
        };
        let from_id: AccountId = r.get("from_account_id");
        let to_id: AccountId = r.get("to_account_id");
        let offered_cash: i64 = r.get("offered_cash");
        let requested_cash: i64 = r.get("requested_cash");
        let off_item: Option<Uuid> = r.get("offered_item_instance_id");
        let req_item: Option<Uuid> = r.get("requested_item_instance_id");
        let created_at: DateTime<Utc> = r.get("created_at");

        if !accept {
            if actor_id != to_id && actor_id != from_id {
                return Err(CoreError::Forbidden("not part of this trade".into()));
            }
            let status = if actor_id == from_id { "cancelled" } else { "declined" };
            sqlx::query("UPDATE trade_offers SET status = $1, resolved_at = $2 WHERE trade_id = $3")
                .bind(status)
                .bind(now)
                .bind(trade_id)
                .execute(&mut *tx)
                .await
                .map_err(map_err)?;
            tx.commit().await.map_err(map_err)?;
            return Ok(TradeOffer {
                trade_id,
                from_account_id: from_id,
                to_account_id: to_id,
                offered_cash,
                requested_cash,
                offered_item_instance_id: off_item,
                requested_item_instance_id: req_item,
                status: status.to_string(),
                created_at,
                resolved_at: Some(now),
            });
        }

        if actor_id != to_id {
            return Err(CoreError::Forbidden("only the recipient can accept a trade".into()));
        }

        if offered_cash > 0 {
            let res = sqlx::query(
                "UPDATE player_wallets SET banked_cash = banked_cash - $1, updated_at = $2 WHERE account_id = $3 AND banked_cash >= $1",
            )
            .bind(offered_cash)
            .bind(now)
            .bind(from_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            if res.rows_affected() == 0 {
                return Err(CoreError::Validation("sender lacks offered cash".into()));
            }
            sqlx::query("UPDATE player_wallets SET banked_cash = banked_cash + $1, updated_at = $2 WHERE account_id = $3")
                .bind(offered_cash)
                .bind(now)
                .bind(to_id)
                .execute(&mut *tx)
                .await
                .map_err(map_err)?;
        }
        if requested_cash > 0 {
            let res = sqlx::query(
                "UPDATE player_wallets SET banked_cash = banked_cash - $1, updated_at = $2 WHERE account_id = $3 AND banked_cash >= $1",
            )
            .bind(requested_cash)
            .bind(now)
            .bind(to_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            if res.rows_affected() == 0 {
                return Err(CoreError::Validation("you lack requested cash".into()));
            }
            sqlx::query("UPDATE player_wallets SET banked_cash = banked_cash + $1, updated_at = $2 WHERE account_id = $3")
                .bind(requested_cash)
                .bind(now)
                .bind(from_id)
                .execute(&mut *tx)
                .await
                .map_err(map_err)?;
        }
        if let Some(iid) = off_item {
            let res = sqlx::query(
                "UPDATE player_items SET account_id = $1, location = 'stash', equipped_slot = NULL, updated_at = $2
                 WHERE instance_id = $3 AND account_id = $4 AND location != 'equipped'",
            )
            .bind(to_id)
            .bind(now)
            .bind(iid)
            .bind(from_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            if res.rows_affected() == 0 {
                return Err(CoreError::Validation("offered item no longer available".into()));
            }
        }
        if let Some(iid) = req_item {
            let res = sqlx::query(
                "UPDATE player_items SET account_id = $1, location = 'stash', equipped_slot = NULL, updated_at = $2
                 WHERE instance_id = $3 AND account_id = $4 AND location != 'equipped'",
            )
            .bind(from_id)
            .bind(now)
            .bind(iid)
            .bind(to_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            if res.rows_affected() == 0 {
                return Err(CoreError::Validation("requested item no longer available".into()));
            }
        }

        if offered_cash != requested_cash {
            sqlx::query(
                "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
                 VALUES ($1, $2, $3, $4, $5, 0, $6)",
            )
            .bind(Uuid::now_v7())
            .bind(from_id)
            .bind(server_id)
            .bind(CurrencySource::Trade.as_str())
            .bind(requested_cash - offered_cash)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            sqlx::query(
                "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
                 VALUES ($1, $2, $3, $4, $5, 0, $6)",
            )
            .bind(Uuid::now_v7())
            .bind(to_id)
            .bind(server_id)
            .bind(CurrencySource::Trade.as_str())
            .bind(offered_cash - requested_cash)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        sqlx::query("UPDATE trade_offers SET status = 'accepted', resolved_at = $1 WHERE trade_id = $2")
            .bind(now)
            .bind(trade_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        Ok(TradeOffer {
            trade_id,
            from_account_id: from_id,
            to_account_id: to_id,
            offered_cash,
            requested_cash,
            offered_item_instance_id: off_item,
            requested_item_instance_id: req_item,
            status: "accepted".to_string(),
            created_at,
            resolved_at: Some(now),
        })
    }

    async fn attach_weapon_mod(
        &self,
        account_id: AccountId,
        weapon_instance_id: Uuid,
        mod_instance_id: Uuid,
        max_mods: usize,
    ) -> CoreResult<PlayerItem> {
        if weapon_instance_id == mod_instance_id {
            return Err(CoreError::Validation(
                "cannot attach an item to itself".into(),
            ));
        }
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        let w_row = sqlx::query(
            "SELECT instance_id, account_id, item_id, quantity, location, durability, max_durability, mods_json, equipped_slot, updated_at
             FROM player_items WHERE instance_id = $1 AND account_id = $2 FOR UPDATE",
        )
        .bind(weapon_instance_id)
        .bind(account_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?
        .ok_or_else(|| CoreError::NotFound("target weapon not found".into()))?;
        let mut weapon = row_to_item_pg(&w_row);

        if weapon.mods.len() >= max_mods.max(1) {
            return Err(CoreError::Validation(format!(
                "weapon already has the maximum of {max_mods} mods attached"
            )));
        }

        let m_row = sqlx::query(
            "SELECT item_id, quantity FROM player_items WHERE instance_id = $1 AND account_id = $2 FOR UPDATE",
        )
        .bind(mod_instance_id)
        .bind(account_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?
        .ok_or_else(|| CoreError::NotFound("mod item not found".into()))?;
        let mod_item_id: String = m_row.get("item_id");
        let mod_qty: i32 = m_row.get("quantity");

        if weapon.mods.iter().any(|existing| existing == &mod_item_id) {
            return Err(CoreError::Conflict(format!(
                "weapon already has `{mod_item_id}` attached"
            )));
        }

        let removed = if mod_qty > 1 {
            sqlx::query(
                "UPDATE player_items SET quantity = quantity - 1, updated_at = $1
                 WHERE instance_id = $2 AND account_id = $3 AND quantity > 1",
            )
            .bind(now)
            .bind(mod_instance_id)
            .bind(account_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?
            .rows_affected()
        } else {
            sqlx::query(
                "DELETE FROM player_items WHERE instance_id = $1 AND account_id = $2 AND quantity = 1",
            )
            .bind(mod_instance_id)
            .bind(account_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?
            .rows_affected()
        };
        if removed == 0 {
            return Err(CoreError::Conflict("mod item no longer available".into()));
        }

        weapon.mods.push(mod_item_id);
        let mods_json = serde_json::to_string(&weapon.mods)
            .map_err(|e| CoreError::Internal(format!("serialize mods: {e}")))?;
        sqlx::query("UPDATE player_items SET mods_json = $1, updated_at = $2 WHERE instance_id = $3 AND account_id = $4")
            .bind(&mods_json)
            .bind(now)
            .bind(weapon_instance_id)
            .bind(account_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        weapon.updated_at = now;
        Ok(weapon)
    }

    async fn detach_weapon_mod(
        &self,
        account_id: AccountId,
        weapon_instance_id: Uuid,
        mod_item_id: &str,
        dest: ItemLocation,
        max_durability: i32,
        max_stack: u32,
    ) -> CoreResult<PlayerItem> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        let w_row = sqlx::query(
            "SELECT instance_id, account_id, item_id, quantity, location, durability, max_durability, mods_json, equipped_slot, updated_at
             FROM player_items WHERE instance_id = $1 AND account_id = $2 FOR UPDATE",
        )
        .bind(weapon_instance_id)
        .bind(account_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?
        .ok_or_else(|| CoreError::NotFound("target weapon not found".into()))?;
        let mut weapon = row_to_item_pg(&w_row);

        let pos = weapon
            .mods
            .iter()
            .position(|m| m.eq_ignore_ascii_case(mod_item_id))
            .ok_or_else(|| CoreError::NotFound(format!("mod `{mod_item_id}` not attached")))?;
        let removed_mod = weapon.mods.remove(pos);

        let mods_json = serde_json::to_string(&weapon.mods)
            .map_err(|e| CoreError::Internal(format!("serialize mods: {e}")))?;
        sqlx::query("UPDATE player_items SET mods_json = $1, updated_at = $2 WHERE instance_id = $3 AND account_id = $4")
            .bind(&mods_json)
            .bind(now)
            .bind(weapon_instance_id)
            .bind(account_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;

        pg_add_item_tx(
            &mut tx,
            account_id,
            &removed_mod,
            1,
            dest,
            max_durability,
            max_stack,
            now,
        )
        .await?;

        tx.commit().await.map_err(map_err)?;
        weapon.updated_at = now;
        Ok(weapon)
    }

    async fn upgrade_stash_slots(
        &self,
        account_id: AccountId,
        server_id: &str,
        add_slots: u32,
        cost: i64,
        max_slots: u32,
    ) -> CoreResult<PlayerWallet> {
        let now = Utc::now();
        let mut tx = self.pool.begin().await.map_err(map_err)?;

        let cur = sqlx::query(
            "SELECT banked_cash, carried_cash, stash_slots FROM player_wallets WHERE account_id = $1 FOR UPDATE",
        )
        .bind(account_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?
        .ok_or_else(|| CoreError::NotFound("wallet not found; open /wallet first".into()))?;
        let cur_slots: i32 = cur.get("stash_slots");
        if cur_slots as u32 >= max_slots {
            return Err(CoreError::Validation(format!(
                "stash is already at maximum capacity ({max_slots} slots)"
            )));
        }
        let next_slots = (cur_slots as u32).saturating_add(add_slots).min(max_slots);

        let updated = sqlx::query(
            "UPDATE player_wallets SET banked_cash = banked_cash - $1, stash_slots = $2, updated_at = $3
             WHERE account_id = $4 AND banked_cash >= $1",
        )
        .bind(cost)
        .bind(next_slots as i32)
        .bind(now)
        .bind(account_id)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?
        .rows_affected();
        if updated == 0 {
            return Err(CoreError::Validation(format!(
                "insufficient banked cash (requires ${cost})"
            )));
        }

        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES ($1, $2, $3, $4, $5, 0, $6)",
        )
        .bind(Uuid::now_v7())
        .bind(account_id)
        .bind(server_id)
        .bind(CurrencySource::StashUpgrade.as_str())
        .bind(-cost)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let row = sqlx::query(
            "SELECT banked_cash, carried_cash, stash_slots FROM player_wallets WHERE account_id = $1",
        )
        .bind(account_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_err)?;
        tx.commit().await.map_err(map_err)?;

        Ok(PlayerWallet {
            account_id,
            banked_cash: row.get("banked_cash"),
            carried_cash: row.get("carried_cash"),
            stash_slots: row.get::<i32, _>("stash_slots") as u32,
            updated_at: now,
        })
    }

    async fn economy_overview(&self) -> CoreResult<EconomyOverview> {
        let w = sqlx::query(
            "SELECT COUNT(*)::BIGINT AS cnt, COALESCE(SUM(banked_cash), 0)::BIGINT AS banked, COALESCE(SUM(carried_cash), 0)::BIGINT AS carried FROM player_wallets",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(map_err)?;
        let items = sqlx::query("SELECT COUNT(*)::BIGINT AS cnt FROM player_items")
            .fetch_one(&self.pool)
            .await
            .map_err(map_err)?;
        let market = sqlx::query(
            "SELECT COUNT(*)::BIGINT AS cnt FROM market_listings WHERE sold_at IS NULL AND cancelled_at IS NULL",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(map_err)?;
        let trades = sqlx::query("SELECT COUNT(*)::BIGINT AS cnt FROM trade_offers WHERE status = 'pending'")
            .fetch_one(&self.pool)
            .await
            .map_err(map_err)?;

        Ok(EconomyOverview {
            wallets_count: w.get("cnt"),
            total_banked_cash: w.get("banked"),
            total_carried_cash: w.get("carried"),
            total_items: items.get("cnt"),
            open_market_listings: market.get("cnt"),
            pending_trades: trades.get("cnt"),
        })
    }
}

async fn pg_add_item_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: AccountId,
    item_id: &str,
    quantity: u32,
    location: ItemLocation,
    max_durability: i32,
    max_stack: u32,
    now: DateTime<Utc>,
) -> CoreResult<PlayerItem> {
    if max_stack > 1 {
        let existing = sqlx::query(
            "SELECT instance_id, quantity FROM player_items
             WHERE account_id = $1 AND item_id = $2 AND location = $3 AND quantity < $4
             ORDER BY updated_at DESC LIMIT 1 FOR UPDATE",
        )
        .bind(account_id)
        .bind(item_id)
        .bind(location.as_str())
        .bind(max_stack as i32)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_err)?;
        if let Some(r) = existing {
            let inst_id: Uuid = r.get("instance_id");
            let cur_qty: i32 = r.get("quantity");
            let new_qty = (cur_qty + quantity as i32).min(max_stack as i32);
            sqlx::query("UPDATE player_items SET quantity = $1, updated_at = $2 WHERE instance_id = $3")
                .bind(new_qty)
                .bind(now)
                .bind(inst_id)
                .execute(&mut **tx)
                .await
                .map_err(map_err)?;
            return Ok(PlayerItem {
                instance_id: inst_id,
                account_id,
                item_id: item_id.to_string(),
                quantity: new_qty as u32,
                location,
                durability: max_durability,
                max_durability,
                mods: Vec::new(),
                equipped_slot: None,
                updated_at: now,
            });
        }
    }

    let inst_id = Uuid::now_v7();
    let final_qty = quantity.min(max_stack.max(1));
    sqlx::query(
        "INSERT INTO player_items (instance_id, account_id, item_id, quantity, location, durability, max_durability, mods_json, equipped_slot, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, '[]', NULL, $8)",
    )
    .bind(inst_id)
    .bind(account_id)
    .bind(item_id)
    .bind(final_qty as i32)
    .bind(location.as_str())
    .bind(max_durability)
    .bind(max_durability)
    .bind(now)
    .execute(&mut **tx)
    .await
    .map_err(map_err)?;

    Ok(PlayerItem {
        instance_id: inst_id,
        account_id,
        item_id: item_id.to_string(),
        quantity: final_qty,
        location,
        durability: max_durability,
        max_durability,
        mods: Vec::new(),
        equipped_slot: None,
        updated_at: now,
    })
}

fn row_to_item_pg(r: &sqlx::postgres::PgRow) -> PlayerItem {
    let loc_s: String = r.get("location");
    let mods_s: String = r.get("mods_json");
    let mods: Vec<String> = serde_json::from_str(&mods_s).unwrap_or_default();
    PlayerItem {
        instance_id: r.get("instance_id"),
        account_id: r.get("account_id"),
        item_id: r.get("item_id"),
        quantity: r.get::<i32, _>("quantity").max(1) as u32,
        location: ItemLocation::parse(&loc_s),
        durability: r.get("durability"),
        max_durability: r.get("max_durability"),
        mods,
        equipped_slot: r.get("equipped_slot"),
        updated_at: r.get("updated_at"),
    }
}
