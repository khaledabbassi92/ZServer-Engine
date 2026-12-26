use crate::migrations::{self, Dialect, SQLITE_MIGRATIONS};
use crate::models::{
    AccountRecord, BootstrapState, CommandAuditRecord, PlayerProfileRecord, PunishmentRecord,
    PunishmentType, RankIntegrityIssue, RankIntegrityIssueKind, RankIntegrityReport,
    RankScopeFilter, ServerInstanceRecord, INITIAL_OVERSEER_MARKER_KEY,
};
use crate::store::PlatformStore;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{sqlite::SqlitePoolOptions, Row, Sqlite, SqliteConnection, SqlitePool, Transaction};
use std::path::Path;
use uuid::Uuid;
use zs_core::security::validate_new_username;
use zs_core::{AccountId, CoreError, CoreResult, SessionId};
use zs_progression::{
    CurrencySource, EconomyOverview, ExtractOutcome, ItemLocation, MarketListing,
    PlayerInventoryFoundation, PlayerItem, PlayerStats, PlayerWallet, TradeOffer, XpSource,
};
use zs_ranks::{PlayerRankAssignment, RankAuditEntry};

#[derive(Clone)]
pub struct SqliteStore {
    pool: SqlitePool,
}

impl SqliteStore {
    pub async fn connect(url: &str, max_connections: u32) -> CoreResult<Self> {
        if let Some(file_part) = url.strip_prefix("sqlite://") {
            let clean = file_part.split('?').next().unwrap_or(file_part);
            if clean != ":memory:" && !clean.is_empty() {
                if let Some(parent) = Path::new(clean).parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent).map_err(|e| {
                            CoreError::Persistence(format!("failed creating db dir: {e}"))
                        })?;
                    }
                }
            }
        }
        // `foreign_keys` and `busy_timeout` are per-connection in SQLite, so apply them
        // to every pooled connection rather than only the first one checked out.
        let pool = SqlitePoolOptions::new()
            .max_connections(max_connections)
            .after_connect(|conn, _meta| {
                Box::pin(async move {
                    sqlx::query("PRAGMA foreign_keys = ON;")
                        .execute(&mut *conn)
                        .await?;
                    sqlx::query("PRAGMA busy_timeout = 5000;")
                        .execute(&mut *conn)
                        .await?;
                    Ok(())
                })
            })
            .connect(url)
            .await
            .map_err(|e| CoreError::Persistence(format!("sqlite connect failed: {e}")))?;

        if !url.contains(":memory:") {
            sqlx::query("PRAGMA journal_mode = WAL;")
                .execute(&pool)
                .await
                .map_err(|e| CoreError::Persistence(format!("pragma journal_mode failed: {e}")))?;
        }

        let store = Self { pool };
        store.migrate().await?;
        store.ensure_economy_schema().await?;
        store.expire_stale_ranks().await?;
        Ok(store)
    }

    /// Auto-repairs older local databases created before `player_wallets.bank_cash` was renamed
    /// to `banked_cash` (when an earlier migration also claimed version 3), preserving balances
    /// and guaranteeing all economy tables and indexes exist.
    async fn ensure_economy_schema(&self) -> CoreResult<()> {
        let rows = sqlx::query("PRAGMA table_info(player_wallets)")
            .fetch_all(&self.pool)
            .await
            .map_err(map_err)?;
        let cols: std::collections::HashSet<String> = rows
            .into_iter()
            .map(|r| r.get::<String, _>("name"))
            .collect();

        if !cols.is_empty() {
            if cols.contains("bank_cash") && !cols.contains("banked_cash") {
                let carried_expr = if cols.contains("carried_cash") {
                    "MAX(0, COALESCE(carried_cash, 0))"
                } else {
                    "0"
                };
                let stash_expr = if cols.contains("stash_slots") {
                    "MAX(1, COALESCE(stash_slots, 32))"
                } else {
                    "32"
                };
                let updated_expr = if cols.contains("updated_at") {
                    "COALESCE(updated_at, ?)"
                } else {
                    "?"
                };
                let now_str = Utc::now().to_rfc3339();
                let copy_sql = format!(
                    "INSERT INTO player_wallets_v2 (account_id, banked_cash, carried_cash, stash_slots, updated_at)
                     SELECT account_id, MAX(0, COALESCE(bank_cash, 0)), {carried_expr}, {stash_expr}, {updated_expr}
                     FROM player_wallets
                     WHERE EXISTS (SELECT 1 FROM accounts a WHERE a.id = player_wallets.account_id)"
                );

                let mut tx = begin_write(&self.pool).await?;
                sqlx::query(
                    "CREATE TABLE player_wallets_v2 (
                        account_id TEXT PRIMARY KEY NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                        banked_cash INTEGER NOT NULL DEFAULT 250 CHECK (banked_cash >= 0),
                        carried_cash INTEGER NOT NULL DEFAULT 0 CHECK (carried_cash >= 0),
                        stash_slots INTEGER NOT NULL DEFAULT 32 CHECK (stash_slots >= 1),
                        updated_at TEXT NOT NULL
                    )",
                )
                .execute(&mut *tx)
                .await
                .map_err(map_err)?;
                sqlx::query(&copy_sql)
                    .bind(&now_str)
                    .execute(&mut *tx)
                    .await
                    .map_err(map_err)?;
                sqlx::query("DROP TABLE player_wallets")
                    .execute(&mut *tx)
                    .await
                    .map_err(map_err)?;
                sqlx::query("ALTER TABLE player_wallets_v2 RENAME TO player_wallets")
                    .execute(&mut *tx)
                    .await
                    .map_err(map_err)?;
                tx.commit().await.map_err(map_err)?;
                tracing::warn!(
                    "auto-migrated legacy player_wallets.bank_cash column to banked_cash"
                );
            } else if !cols.contains("stash_slots") {
                sqlx::query(
                    "ALTER TABLE player_wallets ADD COLUMN stash_slots INTEGER NOT NULL DEFAULT 32 CHECK (stash_slots >= 1)",
                )
                .execute(&self.pool)
                .await
                .map_err(map_err)?;
                tracing::warn!("auto-added missing player_wallets.stash_slots column");
            }
        }

        // Idempotent CREATE TABLE/INDEX IF NOT EXISTS ensures missing economy tables are restored.
        for stmt in migrations::statements(include_str!(
            "../migrations_sqlite/0003_economy_sectors.sql"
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

fn parse_uuid(s: &str) -> CoreResult<Uuid> {
    Uuid::parse_str(s).map_err(|e| CoreError::Persistence(format!("invalid uuid `{s}`: {e}")))
}

fn parse_dt(s: &str) -> CoreResult<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| CoreError::Persistence(format!("invalid datetime `{s}`: {e}")))
}

/// Starts a write transaction that takes SQLite's write lock immediately (`BEGIN IMMEDIATE`).
///
/// A plain deferred transaction that reads first and writes later can fail with
/// `SQLITE_BUSY_SNAPSHOT` when another writer commits in between. Taking the lock up front makes
/// concurrent administrative operations queue behind each other (bounded by the busy timeout)
/// instead of failing halfway.
async fn begin_write(pool: &SqlitePool) -> CoreResult<Transaction<'static, Sqlite>> {
    pool.begin_with("BEGIN IMMEDIATE").await.map_err(map_err)
}

struct AuditRow<'a> {
    target: &'a str,
    actor: Option<&'a str>,
    action: &'a str,
    rank_id: &'a str,
    scope: Option<&'a str>,
    reason: &'a str,
    at: &'a str,
}

async fn insert_rank_audit(conn: &mut SqliteConnection, row: AuditRow<'_>) -> CoreResult<()> {
    sqlx::query(
        "INSERT INTO rank_audit_log (id, target_account_id, actor_account_id, action, rank_id, scope_server_id, reason, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7().to_string())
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

/// Closes assignments past their expiry (optionally only for one account). Must run inside a
/// write transaction. Returns how many assignments were closed.
async fn close_expired(
    conn: &mut SqliteConnection,
    account: Option<&str>,
    now_str: &str,
) -> CoreResult<u64> {
    let rows = sqlx::query(
        "SELECT assignment_id, account_id, rank_id, scope_server_id FROM player_ranks
         WHERE revoked_at IS NULL AND expires_at IS NOT NULL AND expires_at <= ?1
           AND (?2 IS NULL OR account_id = ?2)",
    )
    .bind(now_str)
    .bind(account)
    .fetch_all(&mut *conn)
    .await
    .map_err(map_err)?;

    let mut closed = 0;
    for r in rows {
        let assignment_id: String = r.get("assignment_id");
        let target: String = r.get("account_id");
        let rank_id: String = r.get("rank_id");
        let scope: Option<String> = r.get("scope_server_id");
        let res = sqlx::query(
            "UPDATE player_ranks SET revoked_at = expires_at WHERE assignment_id = ? AND revoked_at IS NULL",
        )
        .bind(&assignment_id)
        .execute(&mut *conn)
        .await
        .map_err(map_err)?;
        if res.rows_affected() > 0 {
            insert_rank_audit(
                &mut *conn,
                AuditRow {
                    target: &target,
                    actor: None,
                    action: "expire",
                    rank_id: &rank_id,
                    scope: scope.as_deref(),
                    reason: &format!("assignment {assignment_id} reached its expiry"),
                    at: now_str,
                },
            )
            .await?;
            closed += 1;
        }
    }
    Ok(closed)
}

/// Inserts an account with its profile, progression, inventory and default rank. Must run inside
/// a write transaction; the caller commits.
async fn insert_account(
    conn: &mut SqliteConnection,
    username: &str,
    password_hash: &str,
    default_rank_id: &str,
) -> CoreResult<AccountRecord> {
    let username = validate_new_username(username)?;
    let normalized = username.to_ascii_lowercase();
    let id = Uuid::now_v7();
    let now = Utc::now();
    let now_str = now.to_rfc3339();
    let id_str = id.to_string();

    let res = sqlx::query(
        "INSERT INTO accounts (id, username, normalized_username, password_hash, is_disabled, created_at, last_seen_at)
         VALUES (?, ?, ?, ?, 0, ?, ?)",
    )
    .bind(&id_str)
    .bind(&username)
    .bind(&normalized)
    .bind(password_hash)
    .bind(&now_str)
    .bind(&now_str)
    .execute(&mut *conn)
    .await;
    if let Err(e) = res {
        let msg = e.to_string();
        if msg.contains("UNIQUE") {
            return Err(CoreError::Conflict("username is already registered".into()));
        }
        return Err(CoreError::Persistence(msg));
    }

    sqlx::query(
        "INSERT INTO player_profiles (account_id, display_name, bio, preferred_title_rank_id, updated_at)
         VALUES (?, ?, '', ?, ?)",
    )
    .bind(&id_str)
    .bind(&username)
    .bind(default_rank_id)
    .bind(&now_str)
    .execute(&mut *conn)
    .await
    .map_err(map_err)?;

    sqlx::query(
        "INSERT INTO player_progression (account_id, total_xp, level, kills, headshots, deaths, waves_survived, objectives_completed, damage_dealt, playtime_secs, updated_at)
         VALUES (?, 0, 1, 0, 0, 0, 0, 0, 0, 0, ?)",
    )
    .bind(&id_str)
    .bind(&now_str)
    .execute(&mut *conn)
    .await
    .map_err(map_err)?;

    let inv = PlayerInventoryFoundation::default_for(id, now);
    let weapons_json = serde_json::to_string(&inv.unlocked_weapons)
        .map_err(|e| CoreError::Internal(e.to_string()))?;
    sqlx::query(
        "INSERT INTO player_inventory (account_id, unlocked_weapons_json, equipped_primary, equipped_secondary, loadout_slots, updated_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id_str)
    .bind(&weapons_json)
    .bind(&inv.equipped_primary)
    .bind(&inv.equipped_secondary)
    .bind(inv.loadout_slots as i64)
    .bind(&now_str)
    .execute(&mut *conn)
    .await
    .map_err(map_err)?;

    insert_assignment(
        &mut *conn,
        &id_str,
        default_rank_id,
        None,
        "initial deployment clearance",
        &now_str,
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

/// Inserts an active assignment plus its `grant` audit row. Returns the new assignment id.
#[allow(clippy::too_many_arguments)]
async fn insert_assignment(
    conn: &mut SqliteConnection,
    account_id: &str,
    rank_id: &str,
    granted_by: Option<&str>,
    reason: &str,
    now_str: &str,
    expires_str: Option<&str>,
    scope: Option<&str>,
) -> CoreResult<Uuid> {
    let assignment_id = Uuid::now_v7();
    let res = sqlx::query(
        "INSERT INTO player_ranks (assignment_id, account_id, rank_id, granted_by, reason, granted_at, expires_at, revoked_at, scope_server_id)
         VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?)",
    )
    .bind(assignment_id.to_string())
    .bind(account_id)
    .bind(rank_id)
    .bind(granted_by)
    .bind(reason)
    .bind(now_str)
    .bind(expires_str)
    .bind(scope)
    .execute(&mut *conn)
    .await;
    if let Err(e) = res {
        let msg = e.to_string();
        if msg.contains("UNIQUE") {
            return Err(CoreError::Conflict(format!(
                "account already holds active rank `{rank_id}` ({})",
                scope.unwrap_or("global")
            )));
        }
        if msg.contains("FOREIGN KEY") {
            return Err(CoreError::NotFound("account not found".into()));
        }
        return Err(CoreError::Persistence(msg));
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
            at: now_str,
        },
    )
    .await?;
    Ok(assignment_id)
}

#[async_trait]
impl PlatformStore for SqliteStore {
    async fn migrate(&self) -> CoreResult<()> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                applied_at TEXT NOT NULL
            )",
        )
        .execute(&self.pool)
        .await
        .map_err(map_err)?;

        for m in SQLITE_MIGRATIONS {
            let now = Utc::now();
            let mut tx = begin_write(&self.pool).await?;
            // Claim the version first: if another process already applied (or is applying) it,
            // the insert is a no-op and we skip. A failure below rolls the claim back too.
            let claimed = sqlx::query(
                "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?, ?, ?)
                 ON CONFLICT(version) DO NOTHING",
            )
            .bind(m.version)
            .bind(m.name)
            .bind(now.to_rfc3339())
            .execute(&mut *tx)
            .await
            .map_err(map_err)?
            .rows_affected();
            if claimed == 0 {
                continue;
            }
            for stmt in migrations::statements(&migrations::render(m.sql, now, Dialect::Sqlite)) {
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
                "applied sqlite migration"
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
        let mut tx = begin_write(&self.pool).await?;
        let acct = insert_account(&mut tx, username, password_hash, default_rank_id).await?;
        tx.commit().await.map_err(map_err)?;
        Ok(acct)
    }

    async fn get_account_by_username(&self, username: &str) -> CoreResult<Option<AccountRecord>> {
        let norm = username.trim().to_ascii_lowercase();
        let row = sqlx::query(
            "SELECT id, username, normalized_username, password_hash, is_disabled, created_at, last_seen_at
             FROM accounts WHERE normalized_username = ?",
        )
        .bind(&norm)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_err)?;

        row.map(|r| row_to_account(&r)).transpose()
    }

    async fn get_account_by_id(&self, id: AccountId) -> CoreResult<Option<AccountRecord>> {
        let row = sqlx::query(
            "SELECT id, username, normalized_username, password_hash, is_disabled, created_at, last_seen_at
             FROM accounts WHERE id = ?",
        )
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(map_err)?;

        row.map(|r| row_to_account(&r)).transpose()
    }

    async fn touch_last_seen(&self, id: AccountId, now: DateTime<Utc>) -> CoreResult<()> {
        sqlx::query("UPDATE accounts SET last_seen_at = ? WHERE id = ?")
            .bind(now.to_rfc3339())
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(map_err)?;
        Ok(())
    }

    async fn get_profile(&self, id: AccountId) -> CoreResult<Option<PlayerProfileRecord>> {
        let row = sqlx::query(
            "SELECT account_id, display_name, bio, preferred_title_rank_id, updated_at
             FROM player_profiles WHERE account_id = ?",
        )
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(map_err)?;

        row.map(|r| -> CoreResult<PlayerProfileRecord> {
            Ok(PlayerProfileRecord {
                account_id: parse_uuid(r.get("account_id"))?,
                display_name: r.get("display_name"),
                bio: r.get("bio"),
                preferred_title_rank_id: r.get("preferred_title_rank_id"),
                updated_at: parse_dt(r.get("updated_at"))?,
            })
        })
        .transpose()
    }

    async fn update_profile(
        &self,
        id: AccountId,
        display_name: &str,
        bio: &str,
        preferred_title_rank_id: Option<&str>,
    ) -> CoreResult<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "UPDATE player_profiles SET display_name = ?, bio = ?, preferred_title_rank_id = ?, updated_at = ? WHERE account_id = ?",
        )
        .bind(display_name.trim())
        .bind(bio.trim())
        .bind(preferred_title_rank_id)
        .bind(&now)
        .bind(id.to_string())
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
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO sessions (id, account_id, token_hash, current_server_id, created_at, expires_at, revoked_at)
             VALUES (?, ?, ?, ?, ?, ?, NULL)",
        )
        .bind(session_id.to_string())
        .bind(account_id.to_string())
        .bind(token_hash)
        .bind(server_id)
        .bind(&now)
        .bind(expires_at.to_rfc3339())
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
            "SELECT account_id, expires_at, revoked_at FROM sessions WHERE token_hash = ?",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_err)?;

        if let Some(r) = row {
            let revoked: Option<String> = r.get("revoked_at");
            if revoked.is_some() {
                return Ok(None);
            }
            let exp = parse_dt(r.get("expires_at"))?;
            if exp <= now {
                return Ok(None);
            }
            return Ok(Some(parse_uuid(r.get("account_id"))?));
        }
        Ok(None)
    }

    async fn revoke_session(&self, session_id: SessionId) -> CoreResult<()> {
        sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ?")
            .bind(Utc::now().to_rfc3339())
            .bind(session_id.to_string())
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
             FROM player_ranks WHERE account_id = ? ORDER BY granted_at DESC",
        )
        .bind(account_id.to_string())
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let granted_by_s: Option<String> = r.get("granted_by");
            let expires_s: Option<String> = r.get("expires_at");
            let revoked_s: Option<String> = r.get("revoked_at");
            out.push(PlayerRankAssignment {
                assignment_id: parse_uuid(r.get("assignment_id"))?,
                account_id: parse_uuid(r.get("account_id"))?,
                rank_id: r.get("rank_id"),
                granted_by: granted_by_s.as_deref().map(parse_uuid).transpose()?,
                reason: r.get("reason"),
                granted_at: parse_dt(r.get("granted_at"))?,
                expires_at: expires_s.as_deref().map(parse_dt).transpose()?,
                revoked_at: revoked_s.as_deref().map(parse_dt).transpose()?,
                scope_server_id: r.get("scope_server_id"),
            });
        }
        Ok(out)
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
        let now_str = now.to_rfc3339();
        let target_str = target_account_id.to_string();
        let actor_str = granted_by.map(|u| u.to_string());
        let exp_str = expires_at.map(|d| d.to_rfc3339());

        let mut tx = begin_write(&self.pool).await?;
        close_expired(&mut tx, Some(&target_str), &now_str).await?;

        let existing = sqlx::query(
            "SELECT assignment_id FROM player_ranks
             WHERE account_id = ? AND rank_id = ? AND revoked_at IS NULL
               AND COALESCE(scope_server_id, '') = COALESCE(?, '')",
        )
        .bind(&target_str)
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
            &target_str,
            rank_id,
            actor_str.as_deref(),
            reason,
            &now_str,
            exp_str.as_deref(),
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
        let now_str = Utc::now().to_rfc3339();
        let target_str = target_account_id.to_string();
        let actor_str = revoked_by.map(|u| u.to_string());

        let mut tx = begin_write(&self.pool).await?;
        // Anything already past expiry is closed as an expiry, not credited to this revocation.
        close_expired(&mut tx, Some(&target_str), &now_str).await?;

        let rows = sqlx::query(
            "SELECT assignment_id, scope_server_id FROM player_ranks
             WHERE account_id = ? AND rank_id = ? AND revoked_at IS NULL",
        )
        .bind(&target_str)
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
            let assignment_id: String = r.get("assignment_id");
            let res = sqlx::query(
                "UPDATE player_ranks SET revoked_at = ? WHERE assignment_id = ? AND revoked_at IS NULL",
            )
            .bind(&now_str)
            .bind(&assignment_id)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            if res.rows_affected() > 0 {
                insert_rank_audit(
                    &mut tx,
                    AuditRow {
                        target: &target_str,
                        actor: actor_str.as_deref(),
                        action: "revoke",
                        rank_id,
                        scope: row_scope.as_deref(),
                        reason,
                        at: &now_str,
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
        let now_str = Utc::now().to_rfc3339();
        let mut tx = begin_write(&self.pool).await?;
        let closed = close_expired(&mut tx, None, &now_str).await?;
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
        let now_str = Utc::now().to_rfc3339();
        let mut tx = begin_write(&self.pool).await?;

        // (1) The marker row is the atomic guard: its primary key admits exactly one claimant.
        let claimed = sqlx::query(
            "INSERT INTO platform_state (key, value, updated_at) VALUES (?, '', ?)
             ON CONFLICT(key) DO NOTHING",
        )
        .bind(INITIAL_OVERSEER_MARKER_KEY)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?
        .rows_affected();
        if claimed == 0 {
            return Err(CoreError::Conflict(
                "initial OVERSEER account has already been claimed".into(),
            ));
        }

        // (2) Defence in depth for databases whose marker predates this check.
        close_expired(&mut tx, None, &now_str).await?;
        let holders: i64 = sqlx::query(
            "SELECT COUNT(1) AS cnt FROM player_ranks WHERE rank_id = ? AND revoked_at IS NULL",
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

        // (3)+(4) Account and rank in the same transaction: no orphan account on failure.
        let acct = insert_account(&mut tx, username, password_hash, default_rank_id).await?;
        insert_assignment(
            &mut tx,
            &acct.id.to_string(),
            overseer_rank_id,
            None,
            "Initial command console bootstrap claim",
            &now_str,
            None,
            None,
        )
        .await?;
        sqlx::query("UPDATE platform_state SET value = ? WHERE key = ?")
            .bind(acct.id.to_string())
            .bind(INITIAL_OVERSEER_MARKER_KEY)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        tx.commit().await.map_err(map_err)?;
        Ok(acct)
    }

    async fn bootstrap_state(&self, overseer_rank_id: &str) -> CoreResult<BootstrapState> {
        let marker = sqlx::query("SELECT value FROM platform_state WHERE key = ?")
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
                    Some(parse_uuid(&v)?)
                }
            }
            None => None,
        };
        let holders: i64 = sqlx::query(
            "SELECT COUNT(1) AS cnt FROM player_ranks
             WHERE rank_id = ? AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?)",
        )
        .bind(overseer_rank_id)
        .bind(Utc::now().to_rfc3339())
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
        let now_str = Utc::now().to_rfc3339();
        let mut report = RankIntegrityReport::default();

        let counts = sqlx::query(
            "SELECT COUNT(1) AS total,
                    COALESCE(SUM(CASE WHEN revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?) THEN 1 ELSE 0 END), 0) AS active
             FROM player_ranks",
        )
        .bind(&now_str)
        .fetch_one(&self.pool)
        .await
        .map_err(map_err)?;
        report.total_assignments = counts.get::<i64, _>("total") as u64;
        report.active_assignments = counts.get::<i64, _>("active") as u64;

        let holders = sqlx::query(
            "SELECT rank_id, COUNT(1) AS cnt FROM player_ranks
             WHERE revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?)
             GROUP BY rank_id ORDER BY rank_id",
        )
        .bind(&now_str)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;
        report.active_rank_holders = holders
            .iter()
            .map(|r| (r.get::<String, _>("rank_id"), r.get::<i64, _>("cnt") as u64))
            .collect();

        let dups = sqlx::query(
            "SELECT account_id, rank_id, scope_server_id, COUNT(1) AS cnt FROM player_ranks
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
                account_id: Some(parse_uuid(r.get("account_id"))?),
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
             WHERE revoked_at IS NULL AND expires_at IS NOT NULL AND expires_at <= ?",
        )
        .bind(&now_str)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;
        for r in stale {
            report.issues.push(RankIntegrityIssue {
                kind: RankIntegrityIssueKind::ExpiredNotClosed,
                account_id: Some(parse_uuid(r.get("account_id"))?),
                rank_id: Some(r.get("rank_id")),
                scope_server_id: r.get("scope_server_id"),
                detail: format!(
                    "expired at {} but still open (harmless to authority, closed on next maintenance)",
                    r.get::<String, _>("expires_at")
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
                account_id: Some(parse_uuid(r.get("account_id"))?),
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
                account_id: Some(parse_uuid(r.get("account_id"))?),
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
        let marker = sqlx::query("SELECT 1 AS x FROM platform_state WHERE key = ?")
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
                detail: "OVERSEER assignments exist but the bootstrap claim is not recorded; the web bootstrap could reopen if they are revoked"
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
             FROM rank_audit_log WHERE target_account_id = ? ORDER BY created_at DESC LIMIT ?",
        )
        .bind(target_account_id.to_string())
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let actor_s: Option<String> = r.get("actor_account_id");
            out.push(RankAuditEntry {
                id: parse_uuid(r.get("id"))?,
                target_account_id: parse_uuid(r.get("target_account_id"))?,
                actor_account_id: actor_s.as_deref().map(parse_uuid).transpose()?,
                action: r.get("action"),
                rank_id: r.get("rank_id"),
                scope_server_id: r.get("scope_server_id"),
                reason: r.get("reason"),
                created_at: parse_dt(r.get("created_at"))?,
            });
        }
        Ok(out)
    }

    async fn get_progression(&self, account_id: AccountId) -> CoreResult<PlayerStats> {
        let row = sqlx::query(
            "SELECT total_xp, level, kills, headshots, deaths, waves_survived, objectives_completed, damage_dealt, playtime_secs
             FROM player_progression WHERE account_id = ?",
        )
        .bind(account_id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(map_err)?
        .ok_or_else(|| CoreError::NotFound("player progression missing".into()))?;

        Ok(PlayerStats {
            total_xp: row.get::<i64, _>("total_xp").max(0) as u64,
            level: row.get::<i64, _>("level").max(1) as u32,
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
             FROM player_inventory WHERE account_id = ?",
        )
        .bind(account_id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(map_err)?
        .ok_or_else(|| CoreError::NotFound("player inventory missing".into()))?;

        let raw_json: String = row.get("unlocked_weapons_json");
        let unlocked_weapons: Vec<String> = serde_json::from_str(&raw_json)
            .map_err(|e| CoreError::Persistence(format!("invalid inventory json: {e}")))?;

        Ok(PlayerInventoryFoundation {
            account_id,
            unlocked_weapons,
            equipped_primary: row.get("equipped_primary"),
            equipped_secondary: row.get("equipped_secondary"),
            loadout_slots: row.get::<i64, _>("loadout_slots").clamp(1, 16) as u8,
            updated_at: parse_dt(row.get("updated_at"))?,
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
        let now_str = Utc::now().to_rfc3339();
        let source_str = serde_json::to_string(&source)
            .unwrap_or_else(|_| "\"zombie_kill\"".into())
            .trim_matches('"')
            .to_string();

        let mut tx = begin_write(&self.pool).await?;

        // Idempotent ledger insert: blocks duplicate/replayed XP events
        let ledger_res = sqlx::query(
            "INSERT OR IGNORE INTO xp_ledger (event_id, account_id, server_id, source, delta_xp, multiplier_applied, anti_farm_factor, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(event_id.to_string())
        .bind(account_id.to_string())
        .bind(server_id)
        .bind(&source_str)
        .bind(delta_xp)
        .bind(multiplier_applied as f64)
        .bind(anti_farm_factor as f64)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        if ledger_res.rows_affected() == 0 {
            tx.rollback().await.map_err(map_err)?;
            return Ok(false);
        }

        sqlx::query(
            "UPDATE player_progression
             SET total_xp = MAX(0, total_xp + ?),
                 level = ?,
                 kills = kills + ?,
                 headshots = headshots + ?,
                 deaths = deaths + ?,
                 waves_survived = waves_survived + ?,
                 objectives_completed = objectives_completed + ?,
                 damage_dealt = damage_dealt + ?,
                 playtime_secs = playtime_secs + ?,
                 updated_at = ?
             WHERE account_id = ?",
        )
        .bind(delta_xp)
        .bind(new_level as i64)
        .bind(stats_delta.kills as i64)
        .bind(stats_delta.headshots as i64)
        .bind(stats_delta.deaths as i64)
        .bind(stats_delta.waves_survived as i64)
        .bind(stats_delta.objectives_completed as i64)
        .bind(stats_delta.damage_dealt as i64)
        .bind(stats_delta.playtime_secs as i64)
        .bind(&now_str)
        .bind(account_id.to_string())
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
            "UPDATE player_progression SET total_xp = ?, level = ?, updated_at = ? WHERE account_id = ?",
        )
        .bind(total_xp as i64)
        .bind(level as i64)
        .bind(Utc::now().to_rfc3339())
        .bind(account_id.to_string())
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
        let now_str = now.to_rfc3339();
        let exp_str = expires_at.map(|d| d.to_rfc3339());
        let issuer_str = issuer_account_id.map(|u| u.to_string());

        sqlx::query(
            "INSERT INTO punishments (id, target_account_id, issuer_account_id, punishment_type, scope_server_id, reason, created_at, expires_at, lifted_at, lifted_by, lift_reason)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, NULL, NULL)",
        )
        .bind(id.to_string())
        .bind(target_account_id.to_string())
        .bind(&issuer_str)
        .bind(punishment_type.as_str())
        .bind(scope_server_id)
        .bind(reason)
        .bind(&now_str)
        .bind(&exp_str)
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
            "UPDATE punishments SET lifted_at = ?, lifted_by = ?, lift_reason = ?
             WHERE target_account_id = ? AND punishment_type = ? AND lifted_at IS NULL",
        )
        .bind(Utc::now().to_rfc3339())
        .bind(lifted_by.map(|u| u.to_string()))
        .bind(lift_reason)
        .bind(target_account_id.to_string())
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
             FROM punishments WHERE target_account_id = ? ORDER BY created_at DESC LIMIT ?",
        )
        .bind(target_account_id.to_string())
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let issuer_s: Option<String> = r.get("issuer_account_id");
            let exp_s: Option<String> = r.get("expires_at");
            let lifted_s: Option<String> = r.get("lifted_at");
            let lifted_by_s: Option<String> = r.get("lifted_by");
            let p_type_str: String = r.get("punishment_type");
            let p_type = PunishmentType::parse(&p_type_str).unwrap_or(PunishmentType::Warn);

            out.push(PunishmentRecord {
                id: parse_uuid(r.get("id"))?,
                target_account_id: parse_uuid(r.get("target_account_id"))?,
                issuer_account_id: issuer_s.as_deref().map(parse_uuid).transpose()?,
                punishment_type: p_type,
                scope_server_id: r.get("scope_server_id"),
                reason: r.get("reason"),
                created_at: parse_dt(r.get("created_at"))?,
                expires_at: exp_s.as_deref().map(parse_dt).transpose()?,
                lifted_at: lifted_s.as_deref().map(parse_dt).transpose()?,
                lifted_by: lifted_by_s.as_deref().map(parse_uuid).transpose()?,
                lift_reason: r.get("lift_reason"),
            });
        }
        Ok(out)
    }

    async fn list_accounts(&self, limit: i64) -> CoreResult<Vec<AccountRecord>> {
        let rows = sqlx::query(
            "SELECT id, username, normalized_username, password_hash, is_disabled, created_at, last_seen_at
             FROM accounts ORDER BY created_at DESC LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            out.push(row_to_account(&r)?);
        }
        Ok(out)
    }

    async fn list_recent_command_audits(&self, limit: i64) -> CoreResult<Vec<CommandAuditRecord>> {
        let rows = sqlx::query(
            "SELECT id, actor_account_id, actor_label, source, server_id, raw_command, succeeded, outcome_summary, created_at
             FROM command_audit_log ORDER BY created_at DESC LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let actor_s: Option<String> = r.get("actor_account_id");
            out.push(CommandAuditRecord {
                id: parse_uuid(r.get("id"))?,
                actor_account_id: actor_s.as_deref().map(parse_uuid).transpose()?,
                actor_label: r.get("actor_label"),
                source: r.get("source"),
                server_id: r.get("server_id"),
                raw_command: r.get("raw_command"),
                succeeded: r.get::<i64, _>("succeeded") != 0,
                outcome_summary: r.get("outcome_summary"),
                created_at: parse_dt(r.get("created_at"))?,
            });
        }
        Ok(out)
    }

    async fn has_active_staff_role(&self, rank_id: &str) -> CoreResult<bool> {
        let now_str = Utc::now().to_rfc3339();
        let row = sqlx::query(
            "SELECT COUNT(1) AS cnt FROM player_ranks
             WHERE rank_id = ? AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?)",
        )
        .bind(rank_id)
        .bind(&now_str)
        .fetch_one(&self.pool)
        .await
        .map_err(map_err)?;
        Ok(row.get::<i64, _>("cnt") > 0)
    }

    async fn log_command(&self, entry: &CommandAuditRecord) -> CoreResult<()> {
        sqlx::query(
            "INSERT INTO command_audit_log (id, actor_account_id, actor_label, source, server_id, raw_command, succeeded, outcome_summary, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(entry.id.to_string())
        .bind(entry.actor_account_id.map(|u| u.to_string()))
        .bind(&entry.actor_label)
        .bind(&entry.source)
        .bind(&entry.server_id)
        .bind(&entry.raw_command)
        .bind(if entry.succeeded { 1i64 } else { 0i64 })
        .bind(&entry.outcome_summary)
        .bind(entry.created_at.to_rfc3339())
        .execute(&self.pool)
        .await
        .map_err(map_err)?;
        Ok(())
    }

    async fn upsert_server_instance(&self, record: &ServerInstanceRecord) -> CoreResult<()> {
        sqlx::query(
            "INSERT INTO server_instances (server_id, display_name, region, mode, map_name, endpoint, current_players, max_players, status, last_heartbeat_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(server_id) DO UPDATE SET
               display_name = excluded.display_name,
               region = excluded.region,
               mode = excluded.mode,
               map_name = excluded.map_name,
               endpoint = excluded.endpoint,
               current_players = excluded.current_players,
               max_players = excluded.max_players,
               status = excluded.status,
               last_heartbeat_at = excluded.last_heartbeat_at",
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
        .bind(record.last_heartbeat_at.to_rfc3339())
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

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            out.push(ServerInstanceRecord {
                server_id: r.get("server_id"),
                display_name: r.get("display_name"),
                region: r.get("region"),
                mode: r.get("mode"),
                map_name: r.get("map_name"),
                endpoint: r.get("endpoint"),
                current_players: r.get("current_players"),
                max_players: r.get("max_players"),
                status: r.get("status"),
                last_heartbeat_at: parse_dt(r.get("last_heartbeat_at"))?,
            });
        }
        Ok(out)
    }

    async fn get_wallet(
        &self,
        account_id: AccountId,
        base_stash_slots: u32,
        starting_cash: i64,
    ) -> CoreResult<PlayerWallet> {
        let now = Utc::now();
        sqlx::query(
            "INSERT OR IGNORE INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
             VALUES (?, ?, 0, ?, ?)",
        )
        .bind(account_id.to_string())
        .bind(starting_cash.max(0))
        .bind(base_stash_slots.max(1) as i64)
        .bind(now.to_rfc3339())
        .execute(&self.pool)
        .await
        .map_err(map_err)?;

        let r = sqlx::query(
            "SELECT account_id, banked_cash, carried_cash, stash_slots, updated_at
             FROM player_wallets WHERE account_id = ?",
        )
        .bind(account_id.to_string())
        .fetch_one(&self.pool)
        .await
        .map_err(map_err)?;

        Ok(PlayerWallet {
            account_id: parse_uuid(r.get("account_id"))?,
            banked_cash: r.get("banked_cash"),
            carried_cash: r.get("carried_cash"),
            stash_slots: r.get::<i64, _>("stash_slots").max(1) as u32,
            updated_at: parse_dt(r.get("updated_at"))?,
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
        let now_str = now.to_rfc3339();
        let acct_str = account_id.to_string();
        let mut tx = begin_write(&self.pool).await?;

        sqlx::query(
            "INSERT OR IGNORE INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
             VALUES (?, 250, 0, 32, ?)",
        )
        .bind(&acct_str)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let inserted = sqlx::query(
            "INSERT OR IGNORE INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(event_id.to_string())
        .bind(&acct_str)
        .bind(server_id)
        .bind(source.as_str())
        .bind(delta_banked)
        .bind(delta_carried)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        if inserted.rows_affected() == 0 {
            tx.commit().await.map_err(map_err)?;
            return Ok(false);
        }

        let res = sqlx::query(
            "UPDATE player_wallets
             SET banked_cash = banked_cash + ?, carried_cash = carried_cash + ?, updated_at = ?
             WHERE account_id = ? AND banked_cash + ? >= 0 AND carried_cash + ? >= 0",
        )
        .bind(delta_banked)
        .bind(delta_carried)
        .bind(&now_str)
        .bind(&acct_str)
        .bind(delta_banked)
        .bind(delta_carried)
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
        let now_str = now.to_rfc3339();
        let acct_str = account_id.to_string();
        let mut tx = begin_write(&self.pool).await?;

        sqlx::query(
            "INSERT OR IGNORE INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
             VALUES (?, 250, 0, 32, ?)",
        )
        .bind(&acct_str)
        .bind(&now_str)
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
             SET banked_cash = banked_cash + ?, carried_cash = carried_cash + ?, updated_at = ?
             WHERE account_id = ? AND banked_cash + ? >= 0 AND carried_cash + ? >= 0",
        )
        .bind(db)
        .bind(dc)
        .bind(&now_str)
        .bind(&acct_str)
        .bind(db)
        .bind(dc)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        if res.rows_affected() == 0 {
            return Err(CoreError::Validation("insufficient funds for transfer".into()));
        }

        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&acct_str)
        .bind(server_id)
        .bind(source.as_str())
        .bind(db)
        .bind(dc)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let r = sqlx::query(
            "SELECT account_id, banked_cash, carried_cash, stash_slots, updated_at
             FROM player_wallets WHERE account_id = ?",
        )
        .bind(&acct_str)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        Ok(PlayerWallet {
            account_id: parse_uuid(r.get("account_id"))?,
            banked_cash: r.get("banked_cash"),
            carried_cash: r.get("carried_cash"),
            stash_slots: r.get::<i64, _>("stash_slots").max(1) as u32,
            updated_at: parse_dt(r.get("updated_at"))?,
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
        let now_str = Utc::now().to_rfc3339();
        let from_str = from_id.to_string();
        let to_str = to_id.to_string();
        let mut tx = begin_write(&self.pool).await?;

        for acct in [&from_str, &to_str] {
            sqlx::query(
                "INSERT OR IGNORE INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
                 VALUES (?, 250, 0, 32, ?)",
            )
            .bind(acct)
            .bind(&now_str)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        let debit_res = if use_banked {
            sqlx::query(
                "UPDATE player_wallets
                 SET banked_cash = banked_cash - ?, updated_at = ?
                 WHERE account_id = ? AND banked_cash >= ?",
            )
            .bind(amount)
            .bind(&now_str)
            .bind(&from_str)
            .bind(amount)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?
        } else {
            sqlx::query(
                "UPDATE player_wallets
                 SET carried_cash = carried_cash - ?, updated_at = ?
                 WHERE account_id = ? AND carried_cash >= ?",
            )
            .bind(amount)
            .bind(&now_str)
            .bind(&from_str)
            .bind(amount)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?
        };

        if debit_res.rows_affected() == 0 {
            return Err(CoreError::Validation("insufficient funds".into()));
        }

        if use_banked {
            sqlx::query(
                "UPDATE player_wallets SET banked_cash = banked_cash + ?, updated_at = ? WHERE account_id = ?",
            )
            .bind(amount)
            .bind(&now_str)
            .bind(&to_str)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        } else {
            sqlx::query(
                "UPDATE player_wallets SET carried_cash = carried_cash + ?, updated_at = ? WHERE account_id = ?",
            )
            .bind(amount)
            .bind(&now_str)
            .bind(&to_str)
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
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&from_str)
        .bind(server_id)
        .bind(CurrencySource::Trade.as_str())
        .bind(neg_b)
        .bind(neg_c)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&to_str)
        .bind(server_id)
        .bind(CurrencySource::Trade.as_str())
        .bind(pos_b)
        .bind(pos_c)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let sr = sqlx::query(
            "SELECT account_id, banked_cash, carried_cash, stash_slots, updated_at
             FROM player_wallets WHERE account_id = ?",
        )
        .bind(&from_str)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_err)?;
        let rr = sqlx::query(
            "SELECT account_id, banked_cash, carried_cash, stash_slots, updated_at
             FROM player_wallets WHERE account_id = ?",
        )
        .bind(&to_str)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_err)?;

        tx.commit().await.map_err(map_err)?;
        Ok((
            PlayerWallet {
                account_id: parse_uuid(sr.get("account_id"))?,
                banked_cash: sr.get("banked_cash"),
                carried_cash: sr.get("carried_cash"),
                stash_slots: sr.get::<i64, _>("stash_slots").max(1) as u32,
                updated_at: parse_dt(sr.get("updated_at"))?,
            },
            PlayerWallet {
                account_id: parse_uuid(rr.get("account_id"))?,
                banked_cash: rr.get("banked_cash"),
                carried_cash: rr.get("carried_cash"),
                stash_slots: rr.get::<i64, _>("stash_slots").max(1) as u32,
                updated_at: parse_dt(rr.get("updated_at"))?,
            },
        ))
    }

    async fn extract_to_safe_zone(
        &self,
        account_id: AccountId,
        server_id: &str,
    ) -> CoreResult<ExtractOutcome> {
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let acct_str = account_id.to_string();
        let mut tx = begin_write(&self.pool).await?;

        sqlx::query(
            "INSERT OR IGNORE INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
             VALUES (?, 250, 0, 32, ?)",
        )
        .bind(&acct_str)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let row = sqlx::query(
            "SELECT banked_cash, carried_cash FROM player_wallets WHERE account_id = ?",
        )
        .bind(&acct_str)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_err)?;
        let banked: i64 = row.get("banked_cash");
        let carried: i64 = row.get("carried_cash");

        if carried > 0 {
            sqlx::query(
                "UPDATE player_wallets SET banked_cash = banked_cash + ?, carried_cash = 0, updated_at = ? WHERE account_id = ?",
            )
            .bind(carried)
            .bind(&now_str)
            .bind(&acct_str)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            sqlx::query(
                "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(Uuid::now_v7().to_string())
            .bind(&acct_str)
            .bind(server_id)
            .bind(CurrencySource::Extract.as_str())
            .bind(carried)
            .bind(-carried)
            .bind(&now_str)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        let moved = sqlx::query(
            "UPDATE player_items SET location = 'stash', updated_at = ? WHERE account_id = ? AND location = 'bag'",
        )
        .bind(&now_str)
        .bind(&acct_str)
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
                     FROM player_items WHERE account_id = ? AND location = ? ORDER BY updated_at DESC",
                )
                .bind(account_id.to_string())
                .bind(loc.as_str())
                .fetch_all(&self.pool)
                .await
                .map_err(map_err)?
            }
            None => {
                sqlx::query(
                    "SELECT instance_id, account_id, item_id, quantity, location, durability, max_durability, mods_json, equipped_slot, updated_at
                     FROM player_items WHERE account_id = ? ORDER BY location ASC, updated_at DESC",
                )
                .bind(account_id.to_string())
                .fetch_all(&self.pool)
                .await
                .map_err(map_err)?
            }
        };

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            out.push(row_to_item_sqlite(&r)?);
        }
        Ok(out)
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
        let now_str = now.to_rfc3339();
        let acct_str = account_id.to_string();
        let mut tx = begin_write(&self.pool).await?;

        let item = sqlite_add_item_tx(
            &mut tx,
            &acct_str,
            account_id,
            item_id,
            quantity.max(1),
            location,
            max_durability,
            max_stack.max(1),
            &now_str,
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
        let qty = quantity.max(1) as i64;
        let acct_str = account_id.to_string();
        let now_str = Utc::now().to_rfc3339();
        let mut tx = begin_write(&self.pool).await?;

        let row = sqlx::query(
            "SELECT instance_id, quantity FROM player_items
             WHERE account_id = ? AND item_id = ? AND location IN ('bag', 'stash') AND quantity >= ?
             ORDER BY CASE location WHEN 'bag' THEN 0 ELSE 1 END, updated_at ASC LIMIT 1",
        )
        .bind(&acct_str)
        .bind(item_id)
        .bind(qty)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;

        let Some(r) = row else {
            tx.commit().await.map_err(map_err)?;
            return Ok(false);
        };
        let inst_id: String = r.get("instance_id");
        let cur_qty: i64 = r.get("quantity");
        if cur_qty == qty {
            sqlx::query("DELETE FROM player_items WHERE instance_id = ?")
                .bind(&inst_id)
                .execute(&mut *tx)
                .await
                .map_err(map_err)?;
        } else {
            sqlx::query(
                "UPDATE player_items SET quantity = quantity - ?, updated_at = ? WHERE instance_id = ?",
            )
            .bind(qty)
            .bind(&now_str)
            .bind(&inst_id)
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
        let acct_str = account_id.to_string();
        let inst_str = instance_id.to_string();
        let now_str = Utc::now().to_rfc3339();
        let mut tx = begin_write(&self.pool).await?;

        let exists = sqlx::query(
            "SELECT instance_id FROM player_items WHERE instance_id = ? AND account_id = ?",
        )
        .bind(&inst_str)
        .bind(&acct_str)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;
        if exists.is_none() {
            return Err(CoreError::NotFound("item instance not found".into()));
        }

        sqlx::query(
            "UPDATE player_items SET location = 'stash', equipped_slot = NULL, updated_at = ?
             WHERE account_id = ? AND location = 'equipped' AND equipped_slot = ?",
        )
        .bind(&now_str)
        .bind(&acct_str)
        .bind(slot)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        sqlx::query(
            "UPDATE player_items SET location = 'equipped', equipped_slot = ?, updated_at = ?
             WHERE instance_id = ? AND account_id = ?",
        )
        .bind(slot)
        .bind(&now_str)
        .bind(&inst_str)
        .bind(&acct_str)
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
        let now_str = now.to_rfc3339();
        let acct_str = account_id.to_string();
        let mut tx = begin_write(&self.pool).await?;

        sqlx::query(
            "INSERT OR IGNORE INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
             VALUES (?, 250, 0, 32, ?)",
        )
        .bind(&acct_str)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let res = sqlx::query(
            "UPDATE player_wallets SET banked_cash = banked_cash - ?, updated_at = ?
             WHERE account_id = ? AND banked_cash >= ?",
        )
        .bind(total)
        .bind(&now_str)
        .bind(&acct_str)
        .bind(total)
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
             VALUES (?, ?, ?, ?, ?, 0, ?)",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&acct_str)
        .bind(server_id)
        .bind(CurrencySource::ShopBuy.as_str())
        .bind(-total)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let item = sqlite_add_item_tx(
            &mut tx,
            &acct_str,
            account_id,
            item_id,
            qty.max(1),
            dest,
            max_durability,
            max_stack.max(1),
            &now_str,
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
        let now_str = Utc::now().to_rfc3339();
        let acct_str = account_id.to_string();
        let inst_str = instance_id.to_string();
        let mut tx = begin_write(&self.pool).await?;

        let row = sqlx::query(
            "SELECT quantity FROM player_items WHERE instance_id = ? AND account_id = ?",
        )
        .bind(&inst_str)
        .bind(&acct_str)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;
        let Some(r) = row else {
            return Err(CoreError::NotFound("item instance not found".into()));
        };
        let cur_qty: i64 = r.get("quantity");
        let sell_qty = (qty.max(1) as i64).min(cur_qty);
        let payout = unit_price.saturating_mul(sell_qty);

        if sell_qty >= cur_qty {
            sqlx::query("DELETE FROM player_items WHERE instance_id = ? AND account_id = ?")
                .bind(&inst_str)
                .bind(&acct_str)
                .execute(&mut *tx)
                .await
                .map_err(map_err)?;
        } else {
            sqlx::query(
                "UPDATE player_items SET quantity = quantity - ?, updated_at = ? WHERE instance_id = ?",
            )
            .bind(sell_qty)
            .bind(&now_str)
            .bind(&inst_str)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        sqlx::query(
            "INSERT OR IGNORE INTO player_wallets (account_id, banked_cash, carried_cash, stash_slots, updated_at)
             VALUES (?, 250, 0, 32, ?)",
        )
        .bind(&acct_str)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;
        sqlx::query(
            "UPDATE player_wallets SET banked_cash = banked_cash + ?, updated_at = ? WHERE account_id = ?",
        )
        .bind(payout)
        .bind(&now_str)
        .bind(&acct_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;
        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES (?, ?, ?, ?, ?, 0, ?)",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&acct_str)
        .bind(server_id)
        .bind(CurrencySource::ShopSell.as_str())
        .bind(payout)
        .bind(&now_str)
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
        let now_str = Utc::now().to_rfc3339();
        let acct_str = account_id.to_string();
        let mut tx = begin_write(&self.pool).await?;

        let rows = sqlx::query(
            "SELECT instance_id, durability, max_durability FROM player_items
             WHERE account_id = ? AND location = 'equipped' AND max_durability > 0 AND durability < max_durability",
        )
        .bind(&acct_str)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_err)?;

        let mut total_missing = 0_i32;
        for r in &rows {
            let d: i64 = r.get("durability");
            let m: i64 = r.get("max_durability");
            total_missing += (m - d).max(0) as i32;
        }
        if total_missing == 0 {
            tx.commit().await.map_err(map_err)?;
            return Ok((0, 0));
        }

        let cost = (total_missing as i64).saturating_mul(cost_per_point.max(0));
        if cost > 0 {
            let res = sqlx::query(
                "UPDATE player_wallets SET banked_cash = banked_cash - ?, updated_at = ?
                 WHERE account_id = ? AND banked_cash >= ?",
            )
            .bind(cost)
            .bind(&now_str)
            .bind(&acct_str)
            .bind(cost)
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
                 VALUES (?, ?, ?, ?, ?, 0, ?)",
            )
            .bind(Uuid::now_v7().to_string())
            .bind(&acct_str)
            .bind(server_id)
            .bind(CurrencySource::Repair.as_str())
            .bind(-cost)
            .bind(&now_str)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        sqlx::query(
            "UPDATE player_items SET durability = max_durability, updated_at = ?
             WHERE account_id = ? AND location = 'equipped' AND max_durability > 0",
        )
        .bind(&now_str)
        .bind(&acct_str)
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
        let now_str = Utc::now().to_rfc3339();
        let acct_str = account_id.to_string();
        let mut tx = begin_write(&self.pool).await?;

        if carried_cash_lost > 0 || banked_repair_fee > 0 {
            sqlx::query(
                "UPDATE player_wallets
                 SET carried_cash = MAX(0, carried_cash - ?),
                     banked_cash = MAX(0, banked_cash - ?),
                     updated_at = ?
                 WHERE account_id = ?",
            )
            .bind(carried_cash_lost.max(0))
            .bind(banked_repair_fee.max(0))
            .bind(&now_str)
            .bind(&acct_str)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;

            sqlx::query(
                "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(Uuid::now_v7().to_string())
            .bind(&acct_str)
            .bind(server_id)
            .bind(CurrencySource::DeathPenalty.as_str())
            .bind(-banked_repair_fee.max(0))
            .bind(-carried_cash_lost.max(0))
            .bind(&now_str)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        for (inst_id, qty_lost) in bag_losses {
            let inst_str = inst_id.to_string();
            let row = sqlx::query(
                "SELECT quantity FROM player_items WHERE instance_id = ? AND account_id = ? AND location = 'bag'",
            )
            .bind(&inst_str)
            .bind(&acct_str)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_err)?;
            if let Some(r) = row {
                let cur: i64 = r.get("quantity");
                let loss = (*qty_lost as i64).min(cur);
                if loss >= cur {
                    sqlx::query("DELETE FROM player_items WHERE instance_id = ?")
                        .bind(&inst_str)
                        .execute(&mut *tx)
                        .await
                        .map_err(map_err)?;
                } else {
                    sqlx::query(
                        "UPDATE player_items SET quantity = quantity - ?, updated_at = ? WHERE instance_id = ?",
                    )
                    .bind(loss)
                    .bind(&now_str)
                    .bind(&inst_str)
                    .execute(&mut *tx)
                    .await
                    .map_err(map_err)?;
                }
            }
        }

        if durability_loss > 0 {
            sqlx::query(
                "UPDATE player_items SET durability = MAX(0, durability - ?), updated_at = ?
                 WHERE account_id = ? AND location = 'equipped' AND max_durability > 0",
            )
            .bind(durability_loss as i64)
            .bind(&now_str)
            .bind(&acct_str)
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
             FROM market_listings WHERE sold_at IS NULL AND cancelled_at IS NULL ORDER BY created_at DESC LIMIT ?",
        )
        .bind(limit.clamp(1, 100))
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let sold_s: Option<String> = r.get("sold_at");
            let buyer_s: Option<String> = r.get("buyer_account_id");
            let cancel_s: Option<String> = r.get("cancelled_at");
            out.push(MarketListing {
                listing_id: parse_uuid(r.get("listing_id"))?,
                seller_account_id: parse_uuid(r.get("seller_account_id"))?,
                item_instance_id: parse_uuid(r.get("item_instance_id"))?,
                item_id: r.get("item_id"),
                quantity: r.get::<i64, _>("quantity") as u32,
                price_cash: r.get("price_cash"),
                created_at: parse_dt(r.get("created_at"))?,
                sold_at: sold_s.as_deref().map(parse_dt).transpose()?,
                buyer_account_id: buyer_s.as_deref().map(parse_uuid).transpose()?,
                cancelled_at: cancel_s.as_deref().map(parse_dt).transpose()?,
            });
        }
        Ok(out)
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
        let now_str = now.to_rfc3339();
        let seller_str = seller_id.to_string();
        let inst_str = instance_id.to_string();
        let listing_id = Uuid::now_v7();
        let mut tx = begin_write(&self.pool).await?;

        let row = sqlx::query(
            "SELECT item_id, quantity FROM player_items WHERE instance_id = ? AND account_id = ? AND location != 'equipped'",
        )
        .bind(&inst_str)
        .bind(&seller_str)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;
        let Some(r) = row else {
            return Err(CoreError::NotFound(
                "unequipped item instance not found".into(),
            ));
        };
        let item_id: String = r.get("item_id");
        let quantity: i64 = r.get("quantity");

        sqlx::query(
            "INSERT INTO market_listings (listing_id, seller_account_id, item_instance_id, item_id, quantity, price_cash, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(listing_id.to_string())
        .bind(&seller_str)
        .bind(&inst_str)
        .bind(&item_id)
        .bind(quantity)
        .bind(price_cash)
        .bind(&now_str)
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
        let now_str = Utc::now().to_rfc3339();
        let res = sqlx::query(
            "UPDATE market_listings SET cancelled_at = ?
             WHERE listing_id = ? AND seller_account_id = ? AND sold_at IS NULL AND cancelled_at IS NULL",
        )
        .bind(&now_str)
        .bind(listing_id.to_string())
        .bind(seller_id.to_string())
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
        let now_str = now.to_rfc3339();
        let buyer_str = buyer_id.to_string();
        let list_str = listing_id.to_string();
        let mut tx = begin_write(&self.pool).await?;

        let row = sqlx::query(
            "SELECT seller_account_id, item_instance_id, item_id, quantity, price_cash, created_at
             FROM market_listings WHERE listing_id = ? AND sold_at IS NULL AND cancelled_at IS NULL",
        )
        .bind(&list_str)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;
        let Some(r) = row else {
            return Err(CoreError::NotFound("active listing not found".into()));
        };
        let seller_id = parse_uuid(r.get("seller_account_id"))?;
        if seller_id == buyer_id {
            return Err(CoreError::Validation("cannot buy your own listing".into()));
        }
        let seller_str = seller_id.to_string();
        let inst_id = parse_uuid(r.get("item_instance_id"))?;
        let item_id: String = r.get("item_id");
        let quantity: i64 = r.get("quantity");
        let price: i64 = r.get("price_cash");
        let created_at = parse_dt(r.get("created_at"))?;
        let fee = ((price as f32) * fee_pct.clamp(0.0, 0.5)).round() as i64;
        let seller_payout = (price - fee).max(0);

        let debit = sqlx::query(
            "UPDATE player_wallets SET banked_cash = banked_cash - ?, updated_at = ?
             WHERE account_id = ? AND banked_cash >= ?",
        )
        .bind(price)
        .bind(&now_str)
        .bind(&buyer_str)
        .bind(price)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;
        if debit.rows_affected() == 0 {
            return Err(CoreError::Validation("insufficient banked cash".into()));
        }

        sqlx::query(
            "UPDATE player_wallets SET banked_cash = banked_cash + ?, updated_at = ? WHERE account_id = ?",
        )
        .bind(seller_payout)
        .bind(&now_str)
        .bind(&seller_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        sqlx::query(
            "UPDATE player_items SET account_id = ?, location = 'stash', equipped_slot = NULL, updated_at = ?
             WHERE instance_id = ? AND account_id = ?",
        )
        .bind(&buyer_str)
        .bind(&now_str)
        .bind(inst_id.to_string())
        .bind(&seller_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        sqlx::query(
            "UPDATE market_listings SET sold_at = ?, buyer_account_id = ?
             WHERE listing_id = ? AND sold_at IS NULL AND cancelled_at IS NULL",
        )
        .bind(&now_str)
        .bind(&buyer_str)
        .bind(&list_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES (?, ?, ?, ?, ?, 0, ?)",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&buyer_str)
        .bind(server_id)
        .bind(CurrencySource::MarketPurchase.as_str())
        .bind(-price)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;
        sqlx::query(
            "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
             VALUES (?, ?, ?, ?, ?, 0, ?)",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&seller_str)
        .bind(server_id)
        .bind(CurrencySource::MarketSale.as_str())
        .bind(seller_payout)
        .bind(&now_str)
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
        let now_str = now.to_rfc3339();
        sqlx::query(
            "INSERT INTO trade_offers (trade_id, from_account_id, to_account_id, offered_cash, requested_cash, offered_item_instance_id, requested_item_instance_id, status, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, 'pending', ?)",
        )
        .bind(trade_id.to_string())
        .bind(from_id.to_string())
        .bind(to_id.to_string())
        .bind(offered_cash.max(0))
        .bind(requested_cash.max(0))
        .bind(offered_item.map(|u| u.to_string()))
        .bind(requested_item.map(|u| u.to_string()))
        .bind(&now_str)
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
        let acct_str = account_id.to_string();
        let rows = sqlx::query(
            "SELECT trade_id, from_account_id, to_account_id, offered_cash, requested_cash, offered_item_instance_id, requested_item_instance_id, status, created_at, resolved_at
             FROM trade_offers WHERE (from_account_id = ? OR to_account_id = ?) AND status = 'pending' ORDER BY created_at DESC LIMIT 30",
        )
        .bind(&acct_str)
        .bind(&acct_str)
        .fetch_all(&self.pool)
        .await
        .map_err(map_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let off_s: Option<String> = r.get("offered_item_instance_id");
            let req_s: Option<String> = r.get("requested_item_instance_id");
            let res_s: Option<String> = r.get("resolved_at");
            out.push(TradeOffer {
                trade_id: parse_uuid(r.get("trade_id"))?,
                from_account_id: parse_uuid(r.get("from_account_id"))?,
                to_account_id: parse_uuid(r.get("to_account_id"))?,
                offered_cash: r.get("offered_cash"),
                requested_cash: r.get("requested_cash"),
                offered_item_instance_id: off_s.as_deref().map(parse_uuid).transpose()?,
                requested_item_instance_id: req_s.as_deref().map(parse_uuid).transpose()?,
                status: r.get("status"),
                created_at: parse_dt(r.get("created_at"))?,
                resolved_at: res_s.as_deref().map(parse_dt).transpose()?,
            });
        }
        Ok(out)
    }

    async fn respond_trade_offer(
        &self,
        actor_id: AccountId,
        server_id: &str,
        trade_id: Uuid,
        accept: bool,
    ) -> CoreResult<TradeOffer> {
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let tid_str = trade_id.to_string();
        let mut tx = begin_write(&self.pool).await?;

        let row = sqlx::query(
            "SELECT from_account_id, to_account_id, offered_cash, requested_cash, offered_item_instance_id, requested_item_instance_id, created_at
             FROM trade_offers WHERE trade_id = ? AND status = 'pending'",
        )
        .bind(&tid_str)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?;
        let Some(r) = row else {
            return Err(CoreError::NotFound("pending trade offer not found".into()));
        };
        let from_id = parse_uuid(r.get("from_account_id"))?;
        let to_id = parse_uuid(r.get("to_account_id"))?;
        let offered_cash: i64 = r.get("offered_cash");
        let requested_cash: i64 = r.get("requested_cash");
        let off_item = r
            .get::<Option<String>, _>("offered_item_instance_id")
            .as_deref()
            .map(parse_uuid)
            .transpose()?;
        let req_item = r
            .get::<Option<String>, _>("requested_item_instance_id")
            .as_deref()
            .map(parse_uuid)
            .transpose()?;
        let created_at = parse_dt(r.get("created_at"))?;

        if !accept {
            if actor_id != to_id && actor_id != from_id {
                return Err(CoreError::Forbidden("not part of this trade".into()));
            }
            let status = if actor_id == from_id { "cancelled" } else { "declined" };
            sqlx::query("UPDATE trade_offers SET status = ?, resolved_at = ? WHERE trade_id = ?")
                .bind(status)
                .bind(&now_str)
                .bind(&tid_str)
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
                "UPDATE player_wallets SET banked_cash = banked_cash - ?, updated_at = ? WHERE account_id = ? AND banked_cash >= ?",
            )
            .bind(offered_cash)
            .bind(&now_str)
            .bind(from_id.to_string())
            .bind(offered_cash)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            if res.rows_affected() == 0 {
                return Err(CoreError::Validation("sender lacks offered cash".into()));
            }
            sqlx::query("UPDATE player_wallets SET banked_cash = banked_cash + ?, updated_at = ? WHERE account_id = ?")
                .bind(offered_cash)
                .bind(&now_str)
                .bind(to_id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(map_err)?;
        }
        if requested_cash > 0 {
            let res = sqlx::query(
                "UPDATE player_wallets SET banked_cash = banked_cash - ?, updated_at = ? WHERE account_id = ? AND banked_cash >= ?",
            )
            .bind(requested_cash)
            .bind(&now_str)
            .bind(to_id.to_string())
            .bind(requested_cash)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            if res.rows_affected() == 0 {
                return Err(CoreError::Validation("you lack requested cash".into()));
            }
            sqlx::query("UPDATE player_wallets SET banked_cash = banked_cash + ?, updated_at = ? WHERE account_id = ?")
                .bind(requested_cash)
                .bind(&now_str)
                .bind(from_id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(map_err)?;
        }
        if let Some(iid) = off_item {
            let res = sqlx::query(
                "UPDATE player_items SET account_id = ?, location = 'stash', equipped_slot = NULL, updated_at = ?
                 WHERE instance_id = ? AND account_id = ? AND location != 'equipped'",
            )
            .bind(to_id.to_string())
            .bind(&now_str)
            .bind(iid.to_string())
            .bind(from_id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            if res.rows_affected() == 0 {
                return Err(CoreError::Validation("offered item no longer available".into()));
            }
        }
        if let Some(iid) = req_item {
            let res = sqlx::query(
                "UPDATE player_items SET account_id = ?, location = 'stash', equipped_slot = NULL, updated_at = ?
                 WHERE instance_id = ? AND account_id = ? AND location != 'equipped'",
            )
            .bind(from_id.to_string())
            .bind(&now_str)
            .bind(iid.to_string())
            .bind(to_id.to_string())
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
                 VALUES (?, ?, ?, ?, ?, 0, ?)",
            )
            .bind(Uuid::now_v7().to_string())
            .bind(from_id.to_string())
            .bind(server_id)
            .bind(CurrencySource::Trade.as_str())
            .bind(requested_cash - offered_cash)
            .bind(&now_str)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
            sqlx::query(
                "INSERT INTO currency_ledger (event_id, account_id, server_id, source, delta_banked, delta_carried, created_at)
                 VALUES (?, ?, ?, ?, ?, 0, ?)",
            )
            .bind(Uuid::now_v7().to_string())
            .bind(to_id.to_string())
            .bind(server_id)
            .bind(CurrencySource::Trade.as_str())
            .bind(offered_cash - requested_cash)
            .bind(&now_str)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;
        }

        sqlx::query("UPDATE trade_offers SET status = 'accepted', resolved_at = ? WHERE trade_id = ?")
            .bind(&now_str)
            .bind(&tid_str)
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
        let acct_str = account_id.to_string();
        let w_str = weapon_instance_id.to_string();
        let m_str = mod_instance_id.to_string();
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let mut tx = begin_write(&self.pool).await?;

        let w_row = sqlx::query(
            "SELECT instance_id, account_id, item_id, quantity, location, durability, max_durability, mods_json, equipped_slot, updated_at
             FROM player_items WHERE instance_id = ? AND account_id = ?",
        )
        .bind(&w_str)
        .bind(&acct_str)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?
        .ok_or_else(|| CoreError::NotFound("target weapon not found".into()))?;
        let mut weapon = row_to_item_sqlite(&w_row)?;

        if weapon.mods.len() >= max_mods.max(1) {
            return Err(CoreError::Validation(format!(
                "weapon already has the maximum of {max_mods} mods attached"
            )));
        }

        let m_row = sqlx::query(
            "SELECT item_id, quantity FROM player_items WHERE instance_id = ? AND account_id = ?",
        )
        .bind(&m_str)
        .bind(&acct_str)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?
        .ok_or_else(|| CoreError::NotFound("mod item not found".into()))?;
        let mod_item_id: String = m_row.get("item_id");
        let mod_qty: i64 = m_row.get("quantity");

        if weapon.mods.iter().any(|existing| existing == &mod_item_id) {
            return Err(CoreError::Conflict(format!(
                "weapon already has `{mod_item_id}` attached"
            )));
        }

        // Consume 1 mod item atomically
        let removed = if mod_qty > 1 {
            sqlx::query(
                "UPDATE player_items SET quantity = quantity - 1, updated_at = ?
                 WHERE instance_id = ? AND account_id = ? AND quantity > 1",
            )
            .bind(&now_str)
            .bind(&m_str)
            .bind(&acct_str)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?
            .rows_affected()
        } else {
            sqlx::query(
                "DELETE FROM player_items WHERE instance_id = ? AND account_id = ? AND quantity = 1",
            )
            .bind(&m_str)
            .bind(&acct_str)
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
        sqlx::query("UPDATE player_items SET mods_json = ?, updated_at = ? WHERE instance_id = ? AND account_id = ?")
            .bind(&mods_json)
            .bind(&now_str)
            .bind(&w_str)
            .bind(&acct_str)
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
        let acct_str = account_id.to_string();
        let w_str = weapon_instance_id.to_string();
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let mut tx = begin_write(&self.pool).await?;

        let w_row = sqlx::query(
            "SELECT instance_id, account_id, item_id, quantity, location, durability, max_durability, mods_json, equipped_slot, updated_at
             FROM player_items WHERE instance_id = ? AND account_id = ?",
        )
        .bind(&w_str)
        .bind(&acct_str)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?
        .ok_or_else(|| CoreError::NotFound("target weapon not found".into()))?;
        let mut weapon = row_to_item_sqlite(&w_row)?;

        let pos = weapon
            .mods
            .iter()
            .position(|m| m.eq_ignore_ascii_case(mod_item_id))
            .ok_or_else(|| CoreError::NotFound(format!("mod `{mod_item_id}` not attached")))?;
        let removed_mod = weapon.mods.remove(pos);

        let mods_json = serde_json::to_string(&weapon.mods)
            .map_err(|e| CoreError::Internal(format!("serialize mods: {e}")))?;
        sqlx::query("UPDATE player_items SET mods_json = ?, updated_at = ? WHERE instance_id = ? AND account_id = ?")
            .bind(&mods_json)
            .bind(&now_str)
            .bind(&w_str)
            .bind(&acct_str)
            .execute(&mut *tx)
            .await
            .map_err(map_err)?;

        sqlite_add_item_tx(
            &mut tx,
            &acct_str,
            account_id,
            &removed_mod,
            1,
            dest,
            max_durability,
            max_stack,
            &now_str,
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
        let acct_str = account_id.to_string();
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let mut tx = begin_write(&self.pool).await?;

        let cur = sqlx::query(
            "SELECT banked_cash, carried_cash, stash_slots FROM player_wallets WHERE account_id = ?",
        )
        .bind(&acct_str)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_err)?
        .ok_or_else(|| CoreError::NotFound("wallet not found; open /wallet first".into()))?;
        let cur_slots: i64 = cur.get("stash_slots");
        if cur_slots as u32 >= max_slots {
            return Err(CoreError::Validation(format!(
                "stash is already at maximum capacity ({max_slots} slots)"
            )));
        }
        let next_slots = (cur_slots as u32).saturating_add(add_slots).min(max_slots);

        let updated = sqlx::query(
            "UPDATE player_wallets SET banked_cash = banked_cash - ?, stash_slots = ?, updated_at = ?
             WHERE account_id = ? AND banked_cash >= ?",
        )
        .bind(cost)
        .bind(next_slots as i64)
        .bind(&now_str)
        .bind(&acct_str)
        .bind(cost)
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
             VALUES (?, ?, ?, ?, ?, 0, ?)",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&acct_str)
        .bind(server_id)
        .bind(CurrencySource::StashUpgrade.as_str())
        .bind(-cost)
        .bind(&now_str)
        .execute(&mut *tx)
        .await
        .map_err(map_err)?;

        let row = sqlx::query(
            "SELECT banked_cash, carried_cash, stash_slots FROM player_wallets WHERE account_id = ?",
        )
        .bind(&acct_str)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_err)?;
        tx.commit().await.map_err(map_err)?;

        Ok(PlayerWallet {
            account_id,
            banked_cash: row.get("banked_cash"),
            carried_cash: row.get("carried_cash"),
            stash_slots: row.get::<i64, _>("stash_slots") as u32,
            updated_at: now,
        })
    }

    async fn economy_overview(&self) -> CoreResult<EconomyOverview> {
        let w = sqlx::query(
            "SELECT COUNT(*) AS cnt, COALESCE(SUM(banked_cash), 0) AS banked, COALESCE(SUM(carried_cash), 0) AS carried FROM player_wallets",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(map_err)?;
        let items = sqlx::query("SELECT COUNT(*) AS cnt FROM player_items")
            .fetch_one(&self.pool)
            .await
            .map_err(map_err)?;
        let market = sqlx::query(
            "SELECT COUNT(*) AS cnt FROM market_listings WHERE sold_at IS NULL AND cancelled_at IS NULL",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(map_err)?;
        let trades = sqlx::query("SELECT COUNT(*) AS cnt FROM trade_offers WHERE status = 'pending'")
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

async fn sqlite_add_item_tx(
    tx: &mut Transaction<'_, Sqlite>,
    acct_str: &str,
    account_id: AccountId,
    item_id: &str,
    quantity: u32,
    location: ItemLocation,
    max_durability: i32,
    max_stack: u32,
    now_str: &str,
    now: DateTime<Utc>,
) -> CoreResult<PlayerItem> {
    if max_stack > 1 {
        let existing = sqlx::query(
            "SELECT instance_id, quantity FROM player_items
             WHERE account_id = ? AND item_id = ? AND location = ? AND quantity < ?
             ORDER BY updated_at DESC LIMIT 1",
        )
        .bind(acct_str)
        .bind(item_id)
        .bind(location.as_str())
        .bind(max_stack as i64)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_err)?;
        if let Some(r) = existing {
            let inst_str: String = r.get("instance_id");
            let cur_qty: i64 = r.get("quantity");
            let new_qty = (cur_qty + quantity as i64).min(max_stack as i64);
            sqlx::query("UPDATE player_items SET quantity = ?, updated_at = ? WHERE instance_id = ?")
                .bind(new_qty)
                .bind(now_str)
                .bind(&inst_str)
                .execute(&mut **tx)
                .await
                .map_err(map_err)?;
            return Ok(PlayerItem {
                instance_id: parse_uuid(&inst_str)?,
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
         VALUES (?, ?, ?, ?, ?, ?, ?, '[]', NULL, ?)",
    )
    .bind(inst_id.to_string())
    .bind(acct_str)
    .bind(item_id)
    .bind(final_qty as i64)
    .bind(location.as_str())
    .bind(max_durability as i64)
    .bind(max_durability as i64)
    .bind(now_str)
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

fn row_to_item_sqlite(r: &sqlx::sqlite::SqliteRow) -> CoreResult<PlayerItem> {
    let loc_s: String = r.get("location");
    let mods_s: String = r.get("mods_json");
    let mods: Vec<String> = serde_json::from_str(&mods_s).unwrap_or_default();
    Ok(PlayerItem {
        instance_id: parse_uuid(r.get("instance_id"))?,
        account_id: parse_uuid(r.get("account_id"))?,
        item_id: r.get("item_id"),
        quantity: r.get::<i64, _>("quantity").max(1) as u32,
        location: ItemLocation::parse(&loc_s),
        durability: r.get::<i64, _>("durability") as i32,
        max_durability: r.get::<i64, _>("max_durability") as i32,
        mods,
        equipped_slot: r.get("equipped_slot"),
        updated_at: parse_dt(r.get("updated_at"))?,
    })
}

fn row_to_account(r: &sqlx::sqlite::SqliteRow) -> CoreResult<AccountRecord> {
    Ok(AccountRecord {
        id: parse_uuid(r.get("id"))?,
        username: r.get("username"),
        normalized_username: r.get("normalized_username"),
        password_hash: r.get("password_hash"),
        is_disabled: r.get::<i64, _>("is_disabled") != 0,
        created_at: parse_dt(r.get("created_at"))?,
        last_seen_at: parse_dt(r.get("last_seen_at"))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::hash_password;

    #[tokio::test]
    async fn sqlite_transactional_account_ranks_and_idempotent_xp() {
        let store = SqliteStore::connect("sqlite::memory:", 1).await.unwrap();
        let pw = hash_password("SecurePass99!").unwrap();
        let acct = store
            .create_account("OperativeAlpha", &pw, "RECON-ASSET")
            .await
            .unwrap();

        let ranks = store.list_player_ranks(acct.id).await.unwrap();
        assert_eq!(ranks.len(), 1);
        assert_eq!(ranks[0].rank_id, "RECON-ASSET");

        // Grant additional rank and verify audit log
        store
            .grant_rank(acct.id, "BIO-PATRON", None, "Supporter pack", None, None)
            .await
            .unwrap();
        let ranks_after = store.list_player_ranks(acct.id).await.unwrap();
        assert_eq!(ranks_after.len(), 2);

        let audit = store.list_rank_audit(acct.id, 10).await.unwrap();
        assert_eq!(audit.len(), 2);

        // Idempotent XP ledger prevents duplicate replay
        let event_id = Uuid::now_v7();
        let delta = PlayerStats {
            kills: 1,
            headshots: 1,
            damage_dealt: 120,
            ..Default::default()
        };
        let first = store
            .record_xp_and_stats(
                event_id,
                acct.id,
                "sector-01-alpha",
                XpSource::ZombieKill,
                50,
                1,
                1.0,
                1.0,
                &delta,
            )
            .await
            .unwrap();
        let replay = store
            .record_xp_and_stats(
                event_id,
                acct.id,
                "sector-01-alpha",
                XpSource::ZombieKill,
                50,
                1,
                1.0,
                1.0,
                &delta,
            )
            .await
            .unwrap();
        assert!(first);
        assert!(!replay);

        let stats = store.get_progression(acct.id).await.unwrap();
        assert_eq!(stats.total_xp, 50);
        assert_eq!(stats.kills, 1);
        assert_eq!(stats.headshots, 1);
    }

    #[tokio::test]
    async fn repairs_legacy_bank_cash_wallet_schema() {
        let store = SqliteStore::connect("sqlite::memory:", 1).await.unwrap();
        let pw = hash_password("SecurePass99!").unwrap();
        let acct = store
            .create_account("LegacyRunner", &pw, "RECON-ASSET")
            .await
            .unwrap();

        // Simulate an older DB where migration version 3 created `bank_cash` instead of `banked_cash`
        // and omitted newer economy tables.
        for stmt in [
            "DROP TABLE IF EXISTS trade_offers",
            "DROP TABLE IF EXISTS market_listings",
            "DROP TABLE IF EXISTS player_items",
            "DROP TABLE IF EXISTS currency_ledger",
            "DROP TABLE IF EXISTS player_wallets",
            "CREATE TABLE player_wallets (
                account_id TEXT PRIMARY KEY NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                bank_cash INTEGER NOT NULL DEFAULT 250 CHECK (bank_cash >= 0),
                carried_cash INTEGER NOT NULL DEFAULT 0 CHECK (carried_cash >= 0),
                lifetime_earned INTEGER NOT NULL DEFAULT 0,
                lifetime_lost INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            )",
        ] {
            sqlx::query(stmt).execute(&store.pool).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO player_wallets (account_id, bank_cash, carried_cash, updated_at)
             VALUES (?, 777, 123, ?)",
        )
        .bind(acct.id.to_string())
        .bind(Utc::now().to_rfc3339())
        .execute(&store.pool)
        .await
        .unwrap();

        store.ensure_economy_schema().await.unwrap();

        let wallet = store.get_wallet(acct.id, 32, 250).await.unwrap();
        assert_eq!(wallet.banked_cash, 777);
        assert_eq!(wallet.carried_cash, 123);
        assert_eq!(wallet.stash_slots, 32);

        let applied = store
            .adjust_currency(
                Uuid::now_v7(),
                acct.id,
                "sector-01-alpha",
                CurrencySource::SupplyCrate,
                0,
                50,
            )
            .await
            .unwrap();
        assert!(applied);
        let updated = store.get_wallet(acct.id, 32, 250).await.unwrap();
        assert_eq!(updated.carried_cash, 173);
        assert!(store.list_items(acct.id, None).await.unwrap().is_empty());
    }
}
