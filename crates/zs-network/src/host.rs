use crate::protocol::{ClientMessage, ServerMessage, PROTOCOL_VERSION};
use async_trait::async_trait;
use chrono::Utc;
use prometheus::{Encoder, IntCounter, IntGauge, Registry, TextEncoder};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, watch, RwLock};
use uuid::Uuid;
use zs_commands::runtime::OnlinePlayerSummary;
use zs_commands::{
    register_builtin_commands, CommandCaller, CommandEngine, CommandSource, ServerControlBridge,
};
use zs_core::security::{validate_new_username, validate_password_len, MAX_PASSWORD_LEN};
use zs_core::{
    AccountId, AdminConfig, ContentPack, CoreError, CoreResult, DifficultyPreset,
    NonceReplayGuard, ServerConfig, TokenBucket, Vec3, ZoneKind,
};
use zs_persistence::{
    constant_time_eq, hash_password, sha256_hex, verify_password, AdminSessionClaims,
    BootstrapState, PlatformStore, PunishmentType, ServerInstanceRecord, TokenAuthority,
};
use zs_progression::{
    calculate_kill_cash, compute_death_loss, resolve_combined_loadout, roll_loot_drop,
    CombinedLoadout, CurrencySource, ItemLocation, PlayerCard, PlayerStats, ProgressionEngine,
    XpSource,
};
use zs_ranks::RankRegistry;
use zs_zombie::{FireIntent, ZombieWorld};

impl Default for ServerMetrics {
    fn default() -> Self {
        Self::new()
    }
}


/// Identity metadata returned for an independent `config/admin.toml` web admin session.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AdminSessionInfo {
    pub username: String,
    pub display_name: String,
    pub role_id: String,
    pub expires_at: chrono::DateTime<Utc>,
    pub source: &'static str,
}

/// Result of running initial OVERSEER provisioning from `admin.toml` on startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminProvisionOutcome {
    /// `admin.enabled` is `false`.
    Disabled,
    /// An OVERSEER already exists or the one-time bootstrap marker has already been claimed.
    AlreadyClaimed,
    /// Bootstrap is open, but no password source (`password_env`, `password_hash`, `password`) was set.
    NoCredentialsConfigured,
    /// Initial OVERSEER account was created and assigned `OVERSEER` atomically.
    Provisioned {
        account_id: AccountId,
        username: String,
    },
}

pub struct ServerMetrics {
    pub registry: Registry,
    pub active_players: IntGauge,
    pub active_zombies: IntGauge,
    pub current_wave: IntGauge,
    pub ticks_total: IntCounter,
    pub combat_kills_total: IntCounter,
}

impl ServerMetrics {
    pub fn new() -> Self {
        let registry = Registry::new();
        let active_players =
            IntGauge::new("aegis_active_players", "Currently connected operators").unwrap();
        let active_zombies =
            IntGauge::new("aegis_active_zombies", "Currently active zombie entities").unwrap();
        let current_wave = IntGauge::new("aegis_current_wave", "Current wave number").unwrap();
        let ticks_total = IntCounter::new("aegis_ticks_total", "Total simulation ticks").unwrap();
        let combat_kills_total =
            IntCounter::new("aegis_combat_kills_total", "Total zombie kills validated").unwrap();

        let _ = registry.register(Box::new(active_players.clone()));
        let _ = registry.register(Box::new(active_zombies.clone()));
        let _ = registry.register(Box::new(current_wave.clone()));
        let _ = registry.register(Box::new(ticks_total.clone()));
        let _ = registry.register(Box::new(combat_kills_total.clone()));

        Self {
            registry,
            active_players,
            active_zombies,
            current_wave,
            ticks_total,
            combat_kills_total,
        }
    }

    pub fn render_prometheus(&self) -> String {
        let encoder = TextEncoder::new();
        let families = self.registry.gather();
        let mut buf = Vec::new();
        let _ = encoder.encode(&families, &mut buf);
        String::from_utf8_lossy(&buf).to_string()
    }
}

#[derive(Clone)]
pub struct CachedLoadout {
    pub combined: CombinedLoadout,
    pub permitted_weapons: HashSet<String>,
    pub bag_slots: u32,
}

#[derive(Clone)]
pub struct ConnectedSession {
    pub conn_id: Uuid,
    pub account_id: AccountId,
    pub username: String,
    pub primary_tag: Option<String>,
    pub staff_tag: Option<String>,
    pub loadout: CachedLoadout,
    pub connected_at: Instant,
    pub tx: mpsc::Sender<ServerMessage>,
}

#[derive(Clone)]
struct GraceRecoveryEntry {
    disconnected_at: Instant,
    position: Vec3,
    hp: f32,
    alive: bool,
}

/// Rank granted by the one-time web bootstrap claim.
pub const BOOTSTRAP_RANK_ID: &str = "OVERSEER";
/// Rank every new account starts with.
const DEFAULT_RANK_ID: &str = "RECON-ASSET";
/// Concurrent Argon2 operations allowed. Hashing is deliberately expensive; bounding it keeps a
/// flood of auth requests from starving the simulation and network tasks.
const MAX_CONCURRENT_PASSWORD_OPS: usize = 4;

pub struct GameServerHost {
    pub server_id: String,
    pub display_name: String,
    pub config: RwLock<ServerConfig>,
    pub admin_config: RwLock<AdminConfig>,
    pub content: RwLock<ContentPack>,
    pub store: Arc<dyn PlatformStore>,
    pub tokens: TokenAuthority,
    pub ranks: Arc<RwLock<RankRegistry>>,
    pub progression: Arc<ProgressionEngine>,
    pub commands: CommandEngine,
    pub world: RwLock<ZombieWorld>,
    pub sessions: RwLock<HashMap<AccountId, ConnectedSession>>,
    grace_cache: Mutex<HashMap<AccountId, GraceRecoveryEntry>>,
    rate_limiter: Mutex<TokenBucket>,
    /// Strict per-key limiter for credential attempts (burst 8, then one per 2 seconds).
    auth_limiter: Mutex<TokenBucket>,
    password_slots: tokio::sync::Semaphore,
    /// Valid hash of a throwaway password, verified against when the username does not exist so
    /// that unknown-user and wrong-password logins take the same time.
    dummy_password_hash: String,
    nonce_guard: Mutex<NonceReplayGuard>,
    pub broadcast_tx: broadcast::Sender<ServerMessage>,
    pub shutdown_tx: watch::Sender<bool>,
    pub metrics: ServerMetrics,
}

impl GameServerHost {
    pub fn new(
        config: ServerConfig,
        content: ContentPack,
        store: Arc<dyn PlatformStore>,
    ) -> CoreResult<Arc<Self>> {
        let ranks = Arc::new(RwLock::new(RankRegistry::from_definitions(
            content.ranks.clone(),
            content.synergies.clone(),
        )?));
        let progression = Arc::new(ProgressionEngine::from_config(&config.gameplay));
        let tokens = TokenAuthority::from_env_or_random(&config.network.token_secret_env);

        let mut commands = CommandEngine::new();
        register_builtin_commands(&mut commands);

        let mut config = config;
        if let Some(preset_id) = config.sector.sector_preset_id.clone() {
            if let Some(preset) = content.sectors.get(&preset_id) {
                apply_sector_preset(&mut config.sector, preset);
            }
        }

        let mut world = ZombieWorld::new(
            config.gameplay.difficulty,
            config.gameplay.intermission_secs,
            config.gameplay.enable_hive_mind_adaptation,
        );
        world.empty_lobby_grace_secs = config.reconnect_grace_secs as f32;
        world.safe_zone = config.sector.enabled && config.sector.zone_kind == ZoneKind::SafeZone;
        world.sector_tier = config.sector.sector_tier;
        world.loot_multiplier = config.sector.loot_multiplier;
        world.bio_fog_dps = config.sector.bio_fog_dps;
        world.supply_crates_enabled =
            config.sector.enabled && config.sector.supply_crates_enabled && !world.safe_zone;
        world.max_supply_crates = config.sector.max_supply_crates;
        world.supply_crate_spawn_interval_secs =
            config.sector.supply_crate_spawn_interval_secs as f32;
        sync_world_open_sector(&mut world, &config.sector);

        let rate_limiter = TokenBucket::new(
            config.network.rate_limit_per_sec,
            config.network.rate_limit_burst,
        );
        let nonce_guard = NonceReplayGuard::new(4096, Duration::from_secs(120));
        let (broadcast_tx, _) = broadcast::channel(512);
        let (shutdown_tx, _) = watch::channel(false);

        let server_id = config.server_id.clone();
        let display_name = config.display_name.clone();
        Ok(Arc::new(Self {
            server_id,
            display_name,
            config: RwLock::new(config),
            admin_config: RwLock::new(AdminConfig::default()),
            content: RwLock::new(content),
            store,
            tokens,
            ranks,
            progression,
            commands,
            world: RwLock::new(world),
            sessions: RwLock::new(HashMap::new()),
            grace_cache: Mutex::new(HashMap::new()),
            rate_limiter: Mutex::new(rate_limiter),
            auth_limiter: Mutex::new(TokenBucket::new(0.5, 8.0)),
            password_slots: tokio::sync::Semaphore::new(MAX_CONCURRENT_PASSWORD_OPS),
            dummy_password_hash: hash_password("timing-equalizer-not-a-real-password")?,
            nonce_guard: Mutex::new(nonce_guard),
            broadcast_tx,
            shutdown_tx,
            metrics: ServerMetrics::new(),
        }))
    }

    pub fn check_rate_limit(&self, key: &str, cost: f64) -> CoreResult<()> {
        self.rate_limiter
            .lock()
            .expect("rate_limiter")
            .check(key, cost)
            .map_err(CoreError::RateLimited)
    }

    /// Applies the strict credential-attempt limiter to `key` (e.g. `login:alice`).
    fn check_auth_attempt(&self, key: &str) -> CoreResult<()> {
        let key: String = key.chars().take(80).collect();
        self.auth_limiter
            .lock()
            .expect("auth_limiter")
            .check(&key, 1.0)
            .map_err(CoreError::RateLimited)
    }

    async fn password_slot(&self) -> CoreResult<tokio::sync::SemaphorePermit<'_>> {
        match tokio::time::timeout(Duration::from_secs(5), self.password_slots.acquire()).await {
            Ok(Ok(permit)) => Ok(permit),
            Ok(Err(_)) => Err(CoreError::Internal("password worker pool closed".into())),
            Err(_) => Err(CoreError::RateLimited(1000)),
        }
    }

    /// Argon2 hashing on the blocking pool, bounded by `password_slots`.
    async fn hash_password_blocking(&self, password: &str) -> CoreResult<String> {
        let _slot = self.password_slot().await?;
        let pw = password.to_string();
        tokio::task::spawn_blocking(move || hash_password(&pw))
            .await
            .map_err(|e| CoreError::Internal(format!("password hashing task failed: {e}")))?
    }

    async fn verify_password_blocking(&self, password: &str, hash: &str) -> CoreResult<bool> {
        let _slot = self.password_slot().await?;
        let (pw, hash) = (password.to_string(), hash.to_string());
        tokio::task::spawn_blocking(move || verify_password(&pw, &hash))
            .await
            .map_err(|e| CoreError::Internal(format!("password verify task failed: {e}")))
    }

    pub async fn register_account(
        &self,
        username: &str,
        password: &str,
    ) -> CoreResult<(String, PlayerCard)> {
        let username = validate_new_username(username)?;
        validate_password_len(password)?;
        let pw_hash = self.hash_password_blocking(password).await?;
        let acct = self
            .store
            .create_account(&username, &pw_hash, DEFAULT_RANK_ID)
            .await?;
        self.issue_login_session(acct.id, &acct.username).await
    }

    /// State of the one-time web bootstrap, as seen by the store.
    pub async fn bootstrap_state(&self) -> CoreResult<BootstrapState> {
        self.store.bootstrap_state(BOOTSTRAP_RANK_ID).await
    }


    /// Provisions the initial `OVERSEER` account from `admin.toml` only when bootstrap is still
    /// open and no `OVERSEER` has ever been claimed. Reuses the exact same atomic store claim,
    /// Argon2 hashing, and rank assignment path as `register_overseer_bootstrap`.
    ///
    /// If an `OVERSEER` already exists or was previously claimed, this returns
    /// `Ok(AdminProvisionOutcome::AlreadyClaimed)` without recreating, overwriting, or resetting
    /// any account. Plaintext passwords and hashes are never logged or returned.
    pub async fn provision_initial_admin_from_config(
        &self,
        cfg: &AdminConfig,
    ) -> CoreResult<AdminProvisionOutcome> {
        let admin = &cfg.admin;
        if !admin.enabled {
            return Ok(AdminProvisionOutcome::Disabled);
        }
        cfg.validate()?;

        let role_id = admin.role_id.trim();
        let default_rank_id = admin.default_rank_id.trim();
        if role_id != BOOTSTRAP_RANK_ID {
            return Err(CoreError::Config(format!(
                "admin.role_id must be `{BOOTSTRAP_RANK_ID}` for initial provisioning (got `{role_id}`)"
            )));
        }
        {
            let reg = self.ranks.read().await;
            if reg.get(BOOTSTRAP_RANK_ID).is_none() {
                return Err(CoreError::Config(format!(
                    "rank `{BOOTSTRAP_RANK_ID}` is not defined in the loaded content"
                )));
            }
            if reg.get(default_rank_id).is_none() {
                return Err(CoreError::Config(format!(
                    "admin.default_rank_id `{default_rank_id}` is not defined in the loaded content"
                )));
            }
        }

        // Check bootstrap state first: never overwrite or reset an already-claimed OVERSEER,
        // and do not require admin password env vars on subsequent restarts.
        let bs = self.bootstrap_state().await?;
        if !bs.is_open() {
            tracing::info!(
                target: "audit",
                claim_recorded = bs.claim_recorded,
                active_overseers = bs.active_holders,
                "initial {BOOTSTRAP_RANK_ID} already claimed; skipping admin.toml provisioning"
            );
            return Ok(AdminProvisionOutcome::AlreadyClaimed);
        }

        let username = validate_new_username(&admin.username)?;

        let env_name = admin.password_env.trim();
        let env_password = if !env_name.is_empty() {
            std::env::var(env_name).ok().filter(|v| !v.is_empty())
        } else {
            None
        };

        let pw_hash = if let Some(pw) = env_password {
            validate_password_len(&pw)?;
            self.hash_password_blocking(&pw).await?
        } else if !admin.password_hash.trim().is_empty() {
            let h = admin.password_hash.trim();
            if !h.starts_with("$argon2") {
                return Err(CoreError::Config(
                    "admin.password_hash must be an Argon2 PHC string starting with `$argon2`"
                        .into(),
                ));
            }
            h.to_string()
        } else if !admin.password.is_empty() {
            validate_password_len(&admin.password)?;
            tracing::warn!(
                target: "audit",
                username = %username,
                "provisioning initial {BOOTSTRAP_RANK_ID} from plaintext `admin.password`; prefer `password_env` or `password_hash` in production"
            );
            self.hash_password_blocking(&admin.password).await?
        } else {
            tracing::warn!(
                target: "audit",
                username = %username,
                "admin.toml enabled `{username}` while bootstrap is open, but no password source was configured; skipping provisioning"
            );
            return Ok(AdminProvisionOutcome::NoCredentialsConfigured);
        };

        let acct = match self
            .store
            .claim_initial_overseer(&username, &pw_hash, default_rank_id, BOOTSTRAP_RANK_ID)
            .await
        {
            Ok(a) => a,
            Err(CoreError::Conflict(_)) if !self.bootstrap_state().await?.is_open() => {
                return Ok(AdminProvisionOutcome::AlreadyClaimed);
            }
            Err(e) => return Err(e),
        };

        let display_name = admin.display_name.trim();
        if !display_name.is_empty() && display_name != acct.username {
            self.store
                .update_profile(acct.id, display_name, "", None)
                .await?;
        }

        tracing::info!(
            target: "audit",
            account = %acct.id,
            username = %acct.username,
            role = BOOTSTRAP_RANK_ID,
            "initial {BOOTSTRAP_RANK_ID} account provisioned from admin.toml; bootstrap is now closed"
        );
        Ok(AdminProvisionOutcome::Provisioned {
            account_id: acct.id,
            username: acct.username,
        })
    }

    /// Claims the initial OVERSEER account.
    ///
    /// This is a *bootstrap* of in-game authority, not a web privilege: the resulting account is
    /// authorized exclusively through its OVERSEER rank assignment like any other staff account.
    /// The claim is atomic (see `PlatformStore::claim_initial_overseer`) and one-time: after it,
    /// further OVERSEER grants require an existing authorized actor or the server console.
    pub async fn register_overseer_bootstrap(
        &self,
        username: &str,
        password: &str,
    ) -> CoreResult<(String, PlayerCard)> {
        const CLOSED: &str = "initial OVERSEER account has already been claimed";
        let username = validate_new_username(username)?;
        validate_password_len(password)?;
        if self.ranks.read().await.get(BOOTSTRAP_RANK_ID).is_none() {
            return Err(CoreError::Config(format!(
                "rank `{BOOTSTRAP_RANK_ID}` is not defined in the loaded content"
            )));
        }
        // Cheap early exit before spending an Argon2 hash on a closed endpoint.
        if !self.bootstrap_state().await?.is_open() {
            return Err(CoreError::Forbidden(CLOSED.into()));
        }
        let pw_hash = self.hash_password_blocking(password).await?;
        let acct = match self
            .store
            .claim_initial_overseer(&username, &pw_hash, DEFAULT_RANK_ID, BOOTSTRAP_RANK_ID)
            .await
        {
            Ok(a) => a,
            // Lost a race with another claimant: report it the same way as the early exit.
            Err(CoreError::Conflict(m)) if !self.bootstrap_state().await?.is_open() => {
                return Err(CoreError::Forbidden(m));
            }
            Err(e) => return Err(e),
        };
        tracing::warn!(
            target: "audit",
            account = %acct.id,
            username = %acct.username,
            "initial {BOOTSTRAP_RANK_ID} account claimed via web bootstrap; the endpoint is now closed"
        );
        self.issue_login_session(acct.id, &acct.username).await
    }

    /// Fails with `Forbidden(node)` unless the account holds `node` on this server right now.
    pub async fn require_permission(&self, account_id: AccountId, node: &str) -> CoreResult<()> {
        let assignments = self.store.list_player_ranks(account_id).await?;
        let allowed =
            self.ranks
                .read()
                .await
                .has_permission(&assignments, node, Utc::now(), &self.server_id);
        if allowed {
            Ok(())
        } else {
            Err(CoreError::Forbidden(node.to_string()))
        }
    }

    pub async fn set_admin_config(&self, cfg: AdminConfig) {
        *self.admin_config.write().await = cfg;
    }

    pub async fn admin_config_snapshot(&self) -> AdminConfig {
        self.admin_config.read().await.clone()
    }

    /// Authenticates a website operator directly against `config/admin.toml`,
    /// completely independent of the in-game `accounts` and `sessions` tables.
    pub async fn login_admin_from_config(
        &self,
        username: &str,
        password: &str,
    ) -> CoreResult<(String, AdminSessionInfo)> {
        let invalid = || CoreError::Unauthorized("invalid admin credentials".into());
        let user_trimmed = username.trim();
        let user_norm = user_trimmed.to_ascii_lowercase();
        self.check_auth_attempt(&format!("admin_login:{user_norm}"))?;
        if user_trimmed.is_empty() || password.is_empty() || password.len() > MAX_PASSWORD_LEN {
            return Err(invalid());
        }

        let admin = self.admin_config.read().await.admin.clone();
        if !admin.enabled {
            return Err(CoreError::Forbidden(
                "config admin login is disabled in config/admin.toml".into(),
            ));
        }

        let expected_user = admin.username.trim();
        if expected_user.is_empty() {
            return Err(CoreError::Unauthorized(
                "admin username is not configured in config/admin.toml".into(),
            ));
        }

        let username_ok = constant_time_eq(&user_norm, &expected_user.to_ascii_lowercase());

        let env_name = admin.password_env.trim();
        let env_password = if !env_name.is_empty() {
            std::env::var(env_name).ok().filter(|v| !v.is_empty())
        } else {
            None
        };

        let password_ok = if let Some(expected_pw) = env_password {
            constant_time_eq(password, &expected_pw)
        } else if !admin.password_hash.trim().is_empty() {
            let target_hash = if username_ok {
                admin.password_hash.trim()
            } else {
                self.dummy_password_hash.as_str()
            };
            self.verify_password_blocking(password, target_hash).await?
        } else if !admin.password.is_empty() {
            constant_time_eq(password, &admin.password)
        } else {
            return Err(CoreError::Unauthorized(
                "no admin password source configured in config/admin.toml".into(),
            ));
        };

        if !username_ok || !password_ok {
            return Err(invalid());
        }

        let display_name = if admin.display_name.trim().is_empty() {
            expected_user.to_string()
        } else {
            admin.display_name.trim().to_string()
        };
        let role_id = if admin.role_id.trim().is_empty() {
            BOOTSTRAP_RANK_ID.to_string()
        } else {
            admin.role_id.trim().to_string()
        };
        let ttl_secs = self.config.read().await.network.session_ttl_secs;
        let (token, expires_at) = self.tokens.issue_admin_session_token(
            expected_user,
            &display_name,
            &role_id,
            ttl_secs,
        )?;
        tracing::info!(
            target: "audit",
            username = %expected_user,
            role = %role_id,
            "config admin signed in via /api/v1/admin/login"
        );
        Ok((
            token,
            AdminSessionInfo {
                username: expected_user.to_string(),
                display_name,
                role_id,
                expires_at,
                source: "admin_config",
            },
        ))
    }

    pub async fn verify_admin_bearer_session(&self, token: &str) -> CoreResult<AdminSessionClaims> {
        let claims = self.tokens.verify_admin_session_token(token)?;
        let admin = self.admin_config.read().await.admin.clone();
        if !admin.enabled {
            return Err(CoreError::Forbidden(
                "config admin login is disabled in config/admin.toml".into(),
            ));
        }
        if !constant_time_eq(
            &claims.username.trim().to_ascii_lowercase(),
            &admin.username.trim().to_ascii_lowercase(),
        ) {
            return Err(CoreError::Unauthorized(
                "admin session no longer matches config".into(),
            ));
        }
        Ok(claims)
    }

    pub async fn verify_bearer_session(&self, token: &str) -> CoreResult<(AccountId, String)> {
        let claims = self.tokens.verify_session_token(token)?;
        let token_hash = sha256_hex(token);
        let valid_acct = self.store.is_session_valid(&token_hash, Utc::now()).await?;
        if valid_acct != Some(claims.account_id) {
            return Err(CoreError::Unauthorized("session revoked or expired".into()));
        }
        let acct = self
            .store
            .get_account_by_id(claims.account_id)
            .await?
            .ok_or_else(|| CoreError::Unauthorized("account not found".into()))?;
        if acct.is_disabled {
            return Err(CoreError::Forbidden("account disabled".into()));
        }
        Ok((acct.id, acct.username))
    }

    pub async fn login_account(
        &self,
        username: &str,
        password: &str,
    ) -> CoreResult<(String, PlayerCard)> {
        let invalid = || CoreError::Unauthorized("invalid credentials".into());
        self.check_auth_attempt(&format!("login:{}", username.trim().to_ascii_lowercase()))?;
        if password.len() > MAX_PASSWORD_LEN {
            return Err(invalid());
        }

        let found = self.store.get_account_by_username(username).await?;
        // Always perform one verification, against a dummy hash for unknown users, so response
        // time does not reveal which usernames exist.
        let hash = found
            .as_ref()
            .map(|a| a.password_hash.as_str())
            .unwrap_or(self.dummy_password_hash.as_str());
        let password_ok = self.verify_password_blocking(password, hash).await?;
        let acct = match found {
            Some(a) if password_ok && !a.is_disabled => a,
            _ => return Err(invalid()),
        };

        let server_id = self.config.read().await.server_id.clone();
        self.ensure_not_banned(acct.id, &server_id).await?;
        self.store.touch_last_seen(acct.id, Utc::now()).await?;

        self.issue_login_session(acct.id, &acct.username).await
    }

    async fn issue_login_session(
        &self,
        account_id: AccountId,
        username: &str,
    ) -> CoreResult<(String, PlayerCard)> {
        let (server_id, ttl_secs) = {
            let cfg = self.config.read().await;
            (cfg.server_id.clone(), cfg.network.session_ttl_secs)
        };
        let session_id = Uuid::now_v7();
        let (token, expires_at) = self
            .tokens
            .issue_session_token(session_id, account_id, username, ttl_secs)?;
        let token_hash = sha256_hex(&token);
        self.store
            .create_session(
                session_id,
                account_id,
                &token_hash,
                Some(&server_id),
                expires_at,
            )
            .await?;

        let card = self.build_player_card(account_id).await?;
        Ok((token, card))
    }

    pub async fn ensure_not_banned(
        &self,
        account_id: AccountId,
        server_id: &str,
    ) -> CoreResult<()> {
        let punishments = self.store.list_punishments(account_id, 50).await?;
        let now = Utc::now();
        for p in punishments {
            if matches!(
                p.punishment_type,
                PunishmentType::PermBan | PunishmentType::TempBan
            ) && p.is_active_at(now, server_id)
            {
                return Err(CoreError::Forbidden(format!(
                    "banned: {} (expires={:?})",
                    p.reason, p.expires_at
                )));
            }
        }
        Ok(())
    }

    pub async fn is_muted(
        &self,
        account_id: AccountId,
        server_id: &str,
    ) -> CoreResult<Option<String>> {
        let punishments = self.store.list_punishments(account_id, 30).await?;
        let now = Utc::now();
        for p in punishments {
            if p.punishment_type == PunishmentType::Mute && p.is_active_at(now, server_id) {
                return Ok(Some(p.reason));
            }
        }
        Ok(None)
    }

    pub async fn build_player_card(&self, account_id: AccountId) -> CoreResult<PlayerCard> {
        let acct = self
            .store
            .get_account_by_id(account_id)
            .await?
            .ok_or_else(|| CoreError::NotFound("account not found".into()))?;
        let profile = self
            .store
            .get_profile(account_id)
            .await?
            .ok_or_else(|| CoreError::NotFound("profile not found".into()))?;
        let assignments = self.store.list_player_ranks(account_id).await?;
        let stats = self.store.get_progression(account_id).await?;
        let inventory = self.store.get_inventory(account_id).await?;
        let server_id = self.config.read().await.server_id.clone();

        let reg = self.ranks.read().await;
        let identity = reg.effective_identity(account_id, &assignments, Utc::now(), &server_id);
        let progression = self.progression.snapshot(&stats);

        Ok(PlayerCard {
            account_id,
            username: acct.username,
            display_name: profile.display_name,
            bio: profile.bio,
            identity,
            progression,
            inventory,
        })
    }

    async fn resolve_session_loadout(
        &self,
        account_id: AccountId,
        unlocked_inventory_weapons: &[String],
    ) -> CachedLoadout {
        let (server_id, enable_rank_mods, base_bag_slots) = {
            let cfg = self.config.read().await;
            (
                cfg.server_id.clone(),
                cfg.gameplay.enable_rank_gameplay_modifiers,
                cfg.sector.base_bag_slots,
            )
        };
        let assignments = self
            .store
            .list_player_ranks(account_id)
            .await
            .unwrap_or_default();
        let owned_items = self
            .store
            .list_items(account_id, None)
            .await
            .unwrap_or_default();
        let now = Utc::now();

        let (rank_loadout, permitted_by_rank) = {
            let reg = self.ranks.read().await;
            let content = self.content.read().await;
            let rl = if enable_rank_mods {
                reg.resolve_gameplay_loadout(&assignments, now, &server_id)
            } else {
                zs_core::EffectiveLoadoutStats::default()
            };
            let mut perms = HashSet::new();
            for (wid, wdef) in &content.weapons {
                if let Some(req_perm) = &wdef.required_permission {
                    if reg.has_permission(&assignments, req_perm, now, &server_id) {
                        perms.insert(wid.clone());
                    }
                }
            }
            (rl, perms)
        };

        let combined = {
            let content = self.content.read().await;
            resolve_combined_loadout(
                &rank_loadout,
                &owned_items,
                &content.items,
                base_bag_slots,
                unlocked_inventory_weapons,
            )
        };

        let mut permitted_weapons = permitted_by_rank;
        for wid in &combined.equipped_weapons {
            permitted_weapons.insert(wid.clone());
        }
        let bag_slots = combined.bag_slots;

        CachedLoadout {
            combined,
            permitted_weapons,
            bag_slots,
        }
    }

    pub async fn refresh_player_loadout(&self, account_id: AccountId) {
        let is_online = self.sessions.read().await.contains_key(&account_id);
        if !is_online {
            return;
        }
        let unlocked = self
            .store
            .get_inventory(account_id)
            .await
            .map(|inv| inv.unlocked_weapons)
            .unwrap_or_default();
        let cached = self.resolve_session_loadout(account_id, &unlocked).await;

        {
            let mut world = self.world.write().await;
            world.apply_player_loadout(
                account_id,
                cached.combined.stats.max_hp,
                cached.combined.stats.move_speed_multiplier,
                cached.combined.stats.damage_resistance,
                Some(&cached.combined.stats.starting_weapon),
                true,
            );
            world.set_weapon_damage_multiplier(
                account_id,
                cached.combined.weapon_damage_multiplier,
            );
        }

        if let Some(sess) = self.sessions.write().await.get_mut(&account_id) {
            sess.loadout = cached;
        }
    }

    pub async fn authenticate_connection(
        &self,
        token: &str,
        client_version: u16,
        tx: mpsc::Sender<ServerMessage>,
    ) -> CoreResult<(AccountId, ServerMessage)> {
        let (account_id, _conn_id, msg) = self
            .authenticate_connection_session(token, client_version, tx)
            .await?;
        Ok((account_id, msg))
    }

    pub async fn authenticate_connection_session(
        &self,
        token: &str,
        client_version: u16,
        tx: mpsc::Sender<ServerMessage>,
    ) -> CoreResult<(AccountId, Uuid, ServerMessage)> {
        if client_version != PROTOCOL_VERSION {
            return Err(CoreError::Validation(format!(
                "protocol mismatch: server={PROTOCOL_VERSION}, client={client_version}"
            )));
        }
        let claims = self.tokens.verify_session_token(token)?;
        let token_hash = sha256_hex(token);
        let valid_acct = self.store.is_session_valid(&token_hash, Utc::now()).await?;
        if valid_acct != Some(claims.account_id) {
            return Err(CoreError::Unauthorized("session revoked or unknown".into()));
        }

        let (server_id, tick_rate_hz, max_players, grace_secs) = {
            let cfg = self.config.read().await;
            (
                cfg.server_id.clone(),
                cfg.tick_rate_hz,
                cfg.max_players,
                cfg.reconnect_grace_secs,
            )
        };

        self.ensure_not_banned(claims.account_id, &server_id)
            .await?;

        {
            let sessions = self.sessions.read().await;
            if sessions.len() >= max_players && !sessions.contains_key(&claims.account_id) {
                return Err(CoreError::RateLimited(5000));
            }
        }

        let card = self.build_player_card(claims.account_id).await?;
        let primary_tag = card
            .identity
            .primary_identity
            .as_ref()
            .map(|b| b.short_tag.clone());
        let staff_tag = card
            .identity
            .staff_roles
            .first()
            .map(|b| b.short_tag.clone());

        let recovered = {
            let mut grace = self.grace_cache.lock().expect("grace cache");
            grace
                .remove(&claims.account_id)
                .filter(|entry| entry.disconnected_at.elapsed() <= Duration::from_secs(grace_secs))
        };
        let resumed = recovered.is_some();

        let cached_loadout = self
            .resolve_session_loadout(claims.account_id, &card.inventory.unlocked_weapons)
            .await;

        {
            let mut world = self.world.write().await;
            world.empty_lobby_grace_secs = grace_secs as f32;
            world.upsert_player(
                claims.account_id,
                card.username.clone(),
                card.progression.stats.level,
            );
            world.apply_player_loadout(
                claims.account_id,
                cached_loadout.combined.stats.max_hp,
                cached_loadout.combined.stats.move_speed_multiplier,
                cached_loadout.combined.stats.damage_resistance,
                Some(&cached_loadout.combined.stats.starting_weapon),
                resumed,
            );
            world.set_weapon_damage_multiplier(
                claims.account_id,
                cached_loadout.combined.weapon_damage_multiplier,
            );
            if let Some(entry) = recovered {
                if let Some(p) = world.players.get_mut(&claims.account_id) {
                    p.position = entry.position;
                    p.alive = entry.alive;
                    p.hp = if entry.alive {
                        p.max_hp.min(entry.hp.max(25.0))
                    } else {
                        0.0
                    };
                }
            }
        }

        let conn_id = Uuid::now_v7();
        let replaced = {
            let mut sessions = self.sessions.write().await;
            let prev = sessions.insert(
                claims.account_id,
                ConnectedSession {
                    conn_id,
                    account_id: claims.account_id,
                    username: card.username.clone(),
                    primary_tag,
                    staff_tag,
                    loadout: cached_loadout,
                    connected_at: Instant::now(),
                    tx,
                },
            );
            self.metrics.active_players.set(sessions.len() as i64);
            prev
        };
        if let Some(prev) = replaced {
            let _ = prev.tx.try_send(ServerMessage::Kicked {
                reason: "replaced by a newer session for this account".into(),
            });
        }

        Ok((
            claims.account_id,
            conn_id,
            ServerMessage::Authenticated {
                card,
                server_id,
                tick_rate_hz,
                resumed_session: resumed,
            },
        ))
    }

    /// Disconnects a specific socket connection; stale sockets closing after a reconnect are ignored.
    pub async fn disconnect_connection(&self, account_id: AccountId, conn_id: Uuid) {
        self.disconnect_inner(account_id, Some(conn_id)).await;
    }

    pub async fn disconnect_player(&self, account_id: AccountId) {
        self.disconnect_inner(account_id, None).await;
    }

    async fn disconnect_inner(&self, account_id: AccountId, expected_conn: Option<Uuid>) {
        let session = {
            let mut sessions = self.sessions.write().await;
            if let Some(cid) = expected_conn {
                if sessions.get(&account_id).map(|s| s.conn_id) != Some(cid) {
                    return;
                }
            }
            let removed = sessions.remove(&account_id);
            self.metrics.active_players.set(sessions.len() as i64);
            removed
        };
        let playtime = session
            .map(|s| s.connected_at.elapsed().as_secs())
            .unwrap_or(0);

        let pos_hp = {
            let mut world = self.world.write().await;
            let info = world
                .players
                .get(&account_id)
                .map(|p| (p.position, p.hp, p.alive));
            world.remove_player(account_id);
            info
        };

        if let Some((position, hp, alive)) = pos_hp {
            self.grace_cache.lock().expect("grace cache").insert(
                account_id,
                GraceRecoveryEntry {
                    disconnected_at: Instant::now(),
                    position,
                    hp,
                    alive,
                },
            );
        }

        if playtime > 0 {
            let server_id = self.config.read().await.server_id.clone();
            let delta = PlayerStats {
                playtime_secs: playtime,
                ..Default::default()
            };
            if let Ok(stats) = self.store.get_progression(account_id).await {
                if let Err(e) = self
                    .store
                    .record_xp_and_stats(
                        Uuid::now_v7(),
                        account_id,
                        &server_id,
                        XpSource::Objective,
                        0,
                        stats.level,
                        1.0,
                        1.0,
                        &delta,
                    )
                    .await
                {
                    tracing::warn!(%account_id, "failed to record playtime stats: {e}");
                }
            }
        }
    }

    pub async fn handle_client_message(
        self: &Arc<Self>,
        account_id: AccountId,
        msg: ClientMessage,
    ) -> Option<ServerMessage> {
        if let Err(e) = self.check_rate_limit(&account_id.to_string(), 1.0) {
            return Some(ServerMessage::Error {
                message: e.to_string(),
            });
        }

        match msg {
            ClientMessage::Ping { ts_ms } => Some(ServerMessage::Pong { ts_ms }),
            ClientMessage::MoveIntent { pos, aim_dir, .. } => {
                self.world
                    .write()
                    .await
                    .update_player_movement(account_id, pos, aim_dir);
                None
            }
            ClientMessage::FireIntent {
                weapon_id,
                aim_dir,
                target_entity_id,
                claim_headshot,
                seq,
                nonce,
            } => {
                let fresh = self
                    .nonce_guard
                    .lock()
                    .expect("nonce_guard")
                    .check_and_record(&format!("{account_id}:{nonce}"));
                if !fresh {
                    return Some(ServerMessage::Error {
                        message: "replayed fire nonce rejected".into(),
                    });
                }

                let intent = FireIntent {
                    shooter_id: account_id,
                    weapon_id,
                    aim_dir,
                    target_entity_id,
                    claim_headshot,
                    client_seq: seq,
                };
                // Read cached loadout from the active session (zero DB queries per shot).
                let (bypass_level, has_perm_for_weapon, bag_slots) = {
                    let sessions = self.sessions.read().await;
                    if let Some(sess) = sessions.get(&account_id) {
                        let granted = sess
                            .loadout
                            .combined
                            .equipped_weapons
                            .iter()
                            .any(|w| w == &intent.weapon_id);
                        let permitted = sess.loadout.permitted_weapons.contains(&intent.weapon_id);
                        (granted, granted || permitted, sess.loadout.bag_slots)
                    } else {
                        (false, false, 8)
                    }
                };

                let hit = {
                    let content = self.content.read().await;
                    if let Some(weapon_def) = content.weapons.get(&intent.weapon_id) {
                        if let Some(req_perm) = &weapon_def.required_permission {
                            if !has_perm_for_weapon {
                                return Some(ServerMessage::Error {
                                    message: format!(
                                        "weapon `{}` requires permission `{req_perm}`",
                                        weapon_def.id
                                    ),
                                });
                            }
                        }
                    }
                    let mut world = self.world.write().await;
                    world.process_fire_intent_with_access(&intent, &content, bypass_level)
                };

                match hit {
                    Ok(hit_outcome) => {
                        let mut xp_outcome = None;
                        if hit_outcome.killed {
                            self.metrics.combat_kills_total.inc();
                            let (server_id, diff_mult, global_mult, sector_cfg) = {
                                let cfg = self.config.read().await;
                                (
                                    cfg.server_id.clone(),
                                    cfg.gameplay.difficulty.xp_multiplier(),
                                    cfg.gameplay.global_xp_multiplier,
                                    cfg.sector.clone(),
                                )
                            };
                            let (granted, mult, anti_farm) =
                                self.progression.calculate_kill_reward(
                                    account_id,
                                    hit_outcome.archetype_xp,
                                    hit_outcome.headshot,
                                    hit_outcome.mutation_xp_mult,
                                    diff_mult,
                                    global_mult,
                                );
                            if let Ok(mut stats) = self.store.get_progression(account_id).await {
                                let outcome = self.progression.apply_xp(
                                    &mut stats,
                                    hit_outcome.archetype_xp,
                                    granted,
                                    mult,
                                    anti_farm,
                                    XpSource::ZombieKill,
                                );
                                let stats_delta = PlayerStats {
                                    kills: 1,
                                    headshots: if hit_outcome.headshot { 1 } else { 0 },
                                    damage_dealt: hit_outcome.damage_dealt.round() as u64,
                                    ..Default::default()
                                };
                                if let Err(e) = self
                                    .store
                                    .record_xp_and_stats(
                                        hit_outcome.event_id,
                                        account_id,
                                        &server_id,
                                        XpSource::ZombieKill,
                                        granted as i64,
                                        outcome.new_level,
                                        mult,
                                        anti_farm,
                                        &stats_delta,
                                    )
                                    .await
                                {
                                    tracing::warn!(%account_id, "failed to record kill XP: {e}");
                                }
                                xp_outcome = Some(outcome);
                            }

                            if sector_cfg.enabled
                                && sector_cfg.zone_kind == ZoneKind::QuarantineSector
                            {
                                let is_boss = hit_outcome.archetype_id == "APEX_STRAIN";
                                let cash = calculate_kill_cash(
                                    hit_outcome.archetype_xp,
                                    hit_outcome.headshot,
                                    sector_cfg.loot_multiplier,
                                    hit_outcome.mutation_xp_mult,
                                    is_boss,
                                );
                                let src = if is_boss {
                                    CurrencySource::BossDrop
                                } else {
                                    CurrencySource::KillDrop
                                };
                                let applied = if cash > 0 {
                                    match self
                                        .store
                                        .adjust_currency(
                                            hit_outcome.event_id,
                                            account_id,
                                            &server_id,
                                            src,
                                            0,
                                            cash,
                                        )
                                        .await
                                    {
                                        Ok(ok) => ok,
                                        Err(e) => {
                                            tracing::warn!(
                                                error = %e,
                                                %account_id,
                                                server_id = %server_id,
                                                cash,
                                                "failed to persist kill cash drop"
                                            );
                                            false
                                        }
                                    }
                                } else {
                                    false
                                };
                                let updated_wallet = if applied {
                                    self.store
                                        .get_wallet(
                                            account_id,
                                            sector_cfg.base_stash_slots,
                                            sector_cfg.starting_banked_cash,
                                        )
                                        .await
                                        .ok()
                                } else {
                                    None
                                };

                                let dropped = {
                                    let content = self.content.read().await;
                                    roll_loot_drop(
                                        &content.items,
                                        sector_cfg.sector_tier,
                                        is_boss,
                                        sector_cfg.loot_drop_chance,
                                    )
                                    .and_then(|(item_id, qty)| {
                                        content
                                            .items
                                            .get(&item_id)
                                            .cloned()
                                            .map(|def| (def, qty))
                                    })
                                };

                                let mut notice = if is_boss {
                                    Some(format!("BOSS ELIMINATED: +${cash} carried cash"))
                                } else {
                                    None
                                };
                                let mut loot_event: Option<ServerMessage> = None;

                                if let Some((def, qty)) = dropped {
                                    let bag = self
                                        .store
                                        .list_items(account_id, Some(ItemLocation::Bag))
                                        .await
                                        .unwrap_or_default();
                                    let can_stack = bag
                                        .iter()
                                        .any(|i| i.item_id == def.id && i.quantity < def.max_stack);
                                    if can_stack || (bag.len() as u32) < bag_slots {
                                        match self
                                            .store
                                            .add_item(
                                                account_id,
                                                &def.id,
                                                qty,
                                                ItemLocation::Bag,
                                                def.max_durability,
                                                def.max_stack,
                                            )
                                            .await
                                        {
                                            Ok(_) => {
                                                let loot_msg = format!(
                                                    "Looted {qty}x {} (+${cash} carried)",
                                                    def.display_name
                                                );
                                                notice = Some(loot_msg);
                                                loot_event = Some(ServerMessage::LootDrop {
                                                    item_id: def.id.clone(),
                                                    display_name: def.display_name.clone(),
                                                    quantity: qty,
                                                    cash_awarded: cash,
                                                    bag_full: false,
                                                });
                                            }
                                            Err(e) => {
                                                tracing::warn!(
                                                    error = %e,
                                                    %account_id,
                                                    item_id = %def.id,
                                                    "failed to persist kill loot drop"
                                                );
                                            }
                                        }
                                    } else {
                                        notice = Some(format!(
                                            "Bag full ({}/{} slots)! Missed {}x {}",
                                            bag.len(),
                                            bag_slots,
                                            qty,
                                            def.display_name
                                        ));
                                        loot_event = Some(ServerMessage::LootDrop {
                                            item_id: def.id.clone(),
                                            display_name: def.display_name.clone(),
                                            quantity: qty,
                                            cash_awarded: cash,
                                            bag_full: true,
                                        });
                                    }
                                }

                                if let Some(sess) =
                                    self.sessions.read().await.get(&account_id).cloned()
                                {
                                    if let Some(w) = updated_wallet {
                                        let _ = sess.tx.try_send(ServerMessage::WalletUpdate {
                                            banked_cash: w.banked_cash,
                                            carried_cash: w.carried_cash,
                                            delta_banked: 0,
                                            delta_carried: cash,
                                            reason: if is_boss {
                                                "boss_drop".into()
                                            } else {
                                                "kill_drop".into()
                                            },
                                        });
                                    }
                                    if let Some(ev) = loot_event {
                                        let _ = sess.tx.try_send(ev);
                                    }
                                    if let Some(msg) = notice {
                                        let _ = sess.tx.try_send(ServerMessage::Announcement {
                                            actor: "LOOT".into(),
                                            message: msg,
                                        });
                                    }
                                }
                            }
                        }
                        Some(ServerMessage::CombatResult {
                            hit: hit_outcome,
                            xp: xp_outcome,
                        })
                    }
                    Err(e) => Some(ServerMessage::Error {
                        message: e.to_string(),
                    }),
                }
            }
            ClientMessage::Chat { message } => {
                let server_id = self.config.read().await.server_id.clone();
                if let Ok(Some(reason)) = self.is_muted(account_id, &server_id).await {
                    return Some(ServerMessage::Error {
                        message: format!("comms muted: {reason}"),
                    });
                }
                let trimmed = message.trim();
                if trimmed.is_empty() || trimmed.len() > 280 {
                    return Some(ServerMessage::Error {
                        message: "chat message must be 1..=280 characters".into(),
                    });
                }
                if trimmed.starts_with('/') {
                    return self.execute_player_command(account_id, trimmed).await;
                }
                if let Some(sess) = self.sessions.read().await.get(&account_id).cloned() {
                    let _ = self.broadcast_tx.send(ServerMessage::ChatBroadcast {
                        sender_name: sess.username,
                        primary_tag: sess.primary_tag,
                        staff_tag: sess.staff_tag,
                        message: trimmed.to_string(),
                    });
                }
                None
            }
            ClientMessage::Command { raw } => self.execute_player_command(account_id, &raw).await,
            ClientMessage::Autocomplete { prefix } => {
                Some(ServerMessage::AutocompleteSuggestions {
                    suggestions: self.commands.suggest(&prefix),
                })
            }
            ClientMessage::RequestTransfer { target_server_id } => {
                let servers = self.store.list_server_instances().await.ok()?;
                let Some(target) = servers
                    .into_iter()
                    .find(|s| s.server_id == target_server_id)
                else {
                    return Some(ServerMessage::Error {
                        message: format!("unknown target server `{target_server_id}`"),
                    });
                };

                // Optional keycard gate configured in config/content/sectors.toml
                let required_key = {
                    let cfg = self.config.read().await;
                    if cfg.sector.enabled {
                        self.content
                            .read()
                            .await
                            .sectors
                            .get(&target.server_id)
                            .and_then(|s| s.entry_key_item_id.clone())
                    } else {
                        None
                    }
                };
                if let Some(key_id) = required_key {
                    let items = self
                        .store
                        .list_items(account_id, None)
                        .await
                        .unwrap_or_default();
                    let has_key = items.iter().any(|i| i.item_id == key_id && i.quantity > 0);
                    if !has_key {
                        return Some(ServerMessage::Error {
                            message: format!(
                                "access denied: sector `{}` requires keycard `{key_id}`",
                                target.server_id
                            ),
                        });
                    }
                }

                let from_id = self.config.read().await.server_id.clone();
                let public_endpoint = std::env::var("AEGIS_PUBLIC_ENDPOINT")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(target.endpoint);
                match self.tokens.issue_transfer_ticket(
                    Uuid::now_v7(),
                    account_id,
                    &from_id,
                    &target.server_id,
                    60,
                ) {
                    Ok((ticket, _)) => Some(ServerMessage::TransferTicket {
                        to_server_id: target.server_id,
                        endpoint: public_endpoint,
                        ticket,
                    }),
                    Err(e) => Some(ServerMessage::Error {
                        message: e.to_string(),
                    }),
                }
            }
            ClientMessage::ClaimCrate { crate_id } => {
                let max_distance = self.config.read().await.sector.supply_crate_claim_distance;
                match self
                    .claim_supply_crate_for_player(account_id, crate_id, max_distance)
                    .await
                {
                    Ok(msg) => Some(msg),
                    Err(e) => Some(ServerMessage::Error {
                        message: e.to_string(),
                    }),
                }
            }
            ClientMessage::Authenticate { .. } => None,
        }
    }

    async fn execute_player_command(
        self: &Arc<Self>,
        account_id: AccountId,
        raw: &str,
    ) -> Option<ServerMessage> {
        let username = self
            .sessions
            .read()
            .await
            .get(&account_id)
            .map(|s| s.username.clone())
            .unwrap_or_else(|| account_id.to_string());
        let caller = CommandCaller {
            account_id: Some(account_id),
            label: username,
            source: CommandSource::InGame,
        };
        let bridge: Arc<dyn ServerControlBridge> = self.clone();
        match self
            .commands
            .dispatch(
                &caller,
                raw,
                self.store.clone(),
                self.ranks.clone(),
                self.progression.clone(),
                bridge,
            )
            .await
        {
            Ok(out) => Some(ServerMessage::CommandResult(out)),
            Err(e) => Some(ServerMessage::Error {
                message: e.to_string(),
            }),
        }
    }

    pub async fn run_console_command(
        self: &Arc<Self>,
        raw: &str,
    ) -> CoreResult<zs_commands::CommandOutput> {
        let bridge: Arc<dyn ServerControlBridge> = self.clone();
        self.commands
            .dispatch(
                &CommandCaller::console(),
                raw,
                self.store.clone(),
                self.ranks.clone(),
                self.progression.clone(),
                bridge,
            )
            .await
    }

    /// Background simulation tick & server heartbeat task.
    /// Logs the state of rank data at startup so inconsistencies are visible immediately.
    pub async fn startup_integrity_check(&self) -> CoreResult<()> {
        let closed = self.store.expire_stale_ranks().await?;
        if closed > 0 {
            tracing::info!(closed, "closed expired rank assignments at startup");
        }
        let report = self.store.check_rank_integrity().await?;
        if report.is_consistent() {
            tracing::info!(
                active = report.active_assignments,
                total = report.total_assignments,
                "rank integrity check passed"
            );
        } else {
            for issue in &report.issues {
                tracing::warn!(kind = ?issue.kind, rank = ?issue.rank_id, account = ?issue.account_id, "rank integrity issue: {}", issue.detail);
            }
            tracing::warn!(
                issues = report.issues.len(),
                "rank integrity check found issues; run `/rank diagnose` from the console"
            );
        }
        let bs = self.bootstrap_state().await?;
        if bs.is_open() {
            tracing::warn!(
                "web bootstrap is OPEN: the first caller of /api/v1/auth/bootstrap-overseer becomes {BOOTSTRAP_RANK_ID}"
            );
        }
        Ok(())
    }

    /// Periodic housekeeping: closes expired rank assignments so history shows when each
    /// ended. Authority never depends on this loop (expiry is evaluated at read time); it only
    /// keeps the stored state tidy and the audit trail complete.
    pub async fn run_maintenance_loop(self: Arc<Self>) {
        let mut shutdown = self.shutdown_tx.subscribe();
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    let grace_secs = self.config.read().await.reconnect_grace_secs;
                    let ttl = Duration::from_secs(grace_secs);
                    self.grace_cache
                        .lock()
                        .expect("grace cache")
                        .retain(|_, entry| entry.disconnected_at.elapsed() <= ttl);
                    match self.store.expire_stale_ranks().await {
                        Ok(0) => {}
                        Ok(n) => tracing::info!(closed = n, "closed expired rank assignments"),
                        Err(e) => tracing::error!("rank maintenance failed: {e}"),
                    }
                }
                _ = shutdown.changed() => break,
            }
        }
    }

    pub async fn run_simulation_loop(self: Arc<Self>) {
        let tick_hz = self.config.read().await.tick_rate_hz.max(1);
        let nominal_dt = 1.0 / (tick_hz as f32);
        let mut interval = tokio::time::interval(Duration::from_secs_f32(nominal_dt));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_tick_at = Instant::now();
        let mut shutdown_rx = self.shutdown_tx.subscribe();
        let mut heartbeat_counter: u64 = 0;

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        tracing::info!("simulation loop stopping on shutdown signal");
                        break;
                    }
                }
                _ = interval.tick() => {
                    let now = Instant::now();
                    let dt_secs = now.duration_since(last_tick_at).as_secs_f32().clamp(0.001, 0.25);
                    last_tick_at = now;
                    self.metrics.ticks_total.inc();
                    let events = {
                        let content = self.content.read().await;
                        let mut world = self.world.write().await;
                        world.step(dt_secs, &content)
                    };

                    let (loop_mode_open, surge_loot_mult) = {
                        let cfg = self.config.read().await;
                        (
                            cfg.sector.loop_mode == zs_core::SectorLoopMode::OpenSector,
                            cfg.sector.loot_multiplier,
                        )
                    };

                    if let Some((wave, event, warnings)) = events.wave_started {
                        let _ = self.broadcast_tx.send(ServerMessage::HiveAlert { wave, event, warnings });
                    }

                    if let Some(failed_wave) = events.squad_wiped {
                        let msg = if loop_mode_open {
                            format!("Sector overrun at Threat Level {failed_wave}. Squad redeploying at entry.")
                        } else {
                            let intermission_secs = self.config.read().await.gameplay.intermission_secs;
                            format!("Squad wiped on Wave #{failed_wave}. Retrying in {intermission_secs}s.")
                        };
                        let _ = self.broadcast_tx.send(ServerMessage::Announcement {
                            actor: "SECTOR".into(),
                            message: msg,
                        });
                    }

                    if let Some((wave, event_xp, survivors)) = events.wave_completed {
                        let (server_id, intermission_secs, diff_mult, global_mult) = {
                            let cfg = self.config.read().await;
                            (
                                cfg.server_id.clone(),
                                cfg.gameplay.intermission_secs,
                                cfg.gameplay.difficulty.xp_multiplier(),
                                cfg.gameplay.global_xp_multiplier,
                            )
                        };
                        let bonus_cash = ((60.0 + (wave as f32) * 20.0) * surge_loot_mult).round() as i64;
                        let clear_msg = if loop_mode_open {
                            format!("Threat Level {wave} survived! +${bonus_cash} carried hazard pay — bank anytime with /bank or /extract.")
                        } else {
                            format!("Wave #{wave} cleared! Next wave in {intermission_secs}s.")
                        };
                        let _ = self.broadcast_tx.send(ServerMessage::Announcement {
                            actor: if loop_mode_open { "SECTOR".into() } else { "SYSTEM".into() },
                            message: clear_msg,
                        });
                        if loop_mode_open && bonus_cash > 0 {
                            for pid in &survivors {
                                if let Err(e) = self
                                    .store
                                    .adjust_currency(
                                        Uuid::now_v7(),
                                        *pid,
                                        &server_id,
                                        CurrencySource::KillDrop,
                                        0,
                                        bonus_cash,
                                    )
                                    .await
                                {
                                    tracing::warn!(%pid, "failed to award sector survival bonus: {e}");
                                }
                            }
                        }
                        let (granted, mult) = self.progression.calculate_wave_reward(
                            wave,
                            event_xp,
                            diff_mult,
                            global_mult,
                        );
                        for pid in survivors {
                            if let Ok(mut stats) = self.store.get_progression(pid).await {
                                let out = self.progression.apply_xp(&mut stats, granted, granted, mult, 1.0, XpSource::WaveCompletion);
                                let delta = PlayerStats { waves_survived: 1, ..Default::default() };
                                if let Err(e) = self.store.record_xp_and_stats(
                                    Uuid::now_v7(),
                                    pid,
                                    &server_id,
                                    XpSource::WaveCompletion,
                                    granted as i64,
                                    out.new_level,
                                    mult,
                                    1.0,
                                    &delta,
                                ).await {
                                    tracing::warn!(%pid, "failed to record wave completion XP: {e}");
                                }
                            }
                        }
                    }

                    for dead_id in events.player_deaths {
                        let (server_id, sector_cfg) = {
                            let cfg = self.config.read().await;
                            (cfg.server_id.clone(), cfg.sector.clone())
                        };
                        if let Ok(stats) = self.store.get_progression(dead_id).await {
                            let delta = PlayerStats { deaths: 1, ..Default::default() };
                            let _ = self.store.record_xp_and_stats(
                                Uuid::now_v7(),
                                dead_id,
                                &server_id,
                                XpSource::Objective,
                                0,
                                stats.level,
                                1.0,
                                1.0,
                                &delta,
                            ).await;
                        }
                        if sector_cfg.enabled
                            && sector_cfg.zone_kind == ZoneKind::QuarantineSector
                        {
                            let wallet = self
                                .store
                                .get_wallet(
                                    dead_id,
                                    sector_cfg.base_stash_slots,
                                    sector_cfg.starting_banked_cash,
                                )
                                .await;
                            let bag_items = self
                                .store
                                .list_items(dead_id, Some(ItemLocation::Bag))
                                .await
                                .unwrap_or_default();
                            if let Ok(w) = wallet {
                                let durability_loss: i32 = 8;
                                let repair_flat =
                                    (durability_loss as i64) * sector_cfg.repair_cost_per_point;
                                let (cash_lost, repair_fee, lost_items) = compute_death_loss(
                                    sector_cfg.death_penalty_mode,
                                    w.carried_cash,
                                    sector_cfg.death_carried_loss_pct,
                                    &bag_items,
                                    sector_cfg.death_bag_loss_pct,
                                    repair_flat,
                                );
                                let bag_losses: Vec<(Uuid, u32)> = lost_items
                                    .iter()
                                    .map(|(inst, _, qty)| (*inst, *qty))
                                    .collect();
                                match self
                                    .store
                                    .apply_death_penalty(
                                        dead_id,
                                        &server_id,
                                        cash_lost,
                                        repair_fee,
                                        &bag_losses,
                                        durability_loss,
                                    )
                                    .await
                                {
                                    Err(e) => {
                                        tracing::warn!(%dead_id, "failed to apply sector death penalty: {e}");
                                    }
                                    Ok(()) => {
                                    self.refresh_player_loadout(dead_id).await;
                                    if sector_cfg.loop_mode == zs_core::SectorLoopMode::OpenSector {
                                        self.world.write().await.revive_player(dead_id, Vec3::new(0.0, 0.0, 0.0));
                                    }
                                    let lost_summary = if lost_items.is_empty() {
                                        "0 bag items".to_string()
                                    } else {
                                        lost_items
                                            .iter()
                                            .map(|(_, id, q)| format!("{q}x {id}"))
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    };
                                    let msg = match sector_cfg.death_penalty_mode {
                                        zs_core::DeathPenaltyMode::CarriedPercent => format!(
                                            "DOWNED! Lost ${cash_lost} carried cash, {lost_summary}, and {durability_loss} gear durability."
                                        ),
                                        zs_core::DeathPenaltyMode::RepairFeeOnly => format!(
                                            "DOWNED! Repair fee ${repair_fee} billed to bank and {durability_loss} gear durability lost."
                                        ),
                                    };
                                    if let Some(sess) =
                                        self.sessions.read().await.get(&dead_id).cloned()
                                    {
                                        let summary_items = lost_items
                                            .iter()
                                            .map(|(_, id, q)| (id.clone(), *q))
                                            .collect();
                                        let _ = sess.tx.try_send(ServerMessage::DeathSummary {
                                            mode: sector_cfg.death_penalty_mode,
                                            carried_cash_lost: cash_lost,
                                            repair_fee,
                                            bag_items_lost: summary_items,
                                            durability_lost: durability_loss,
                                        });
                                        let _ = sess.tx.try_send(ServerMessage::Announcement {
                                            actor: "SECTOR".into(),
                                            message: msg,
                                        });
                                    }
                                    }
                                }
                            }
                        }
                    }

                    let snap = self.world.read().await.snapshot();
                    self.metrics.active_zombies.set(snap.alive_zombies as i64);
                    self.metrics.current_wave.set(snap.wave_number as i64);
                    if !self.sessions.read().await.is_empty() {
                        let _ = self.broadcast_tx.send(ServerMessage::WorldSnapshot(snap));
                    }

                    heartbeat_counter += 1;
                    if heartbeat_counter % (tick_hz as u64 * 5) == 0 {
                        let _ = self.publish_heartbeat().await;
                    }
                }
            }
        }
    }

    pub async fn publish_heartbeat(&self) -> CoreResult<()> {
        let cfg = self.config.read().await;
        let players = self.sessions.read().await.len() as i32;
        self.store
            .upsert_server_instance(&ServerInstanceRecord {
                server_id: cfg.server_id.clone(),
                display_name: cfg.display_name.clone(),
                region: cfg.region.clone(),
                mode: format!("{:?}", cfg.mode),
                map_name: cfg.map_name.clone(),
                endpoint: cfg.network.quic_bind.clone(),
                current_players: players,
                max_players: cfg.max_players as i32,
                status: "online".into(),
                last_heartbeat_at: Utc::now(),
            })
            .await
    }

    pub async fn claim_supply_crate_for_player(
        &self,
        account_id: AccountId,
        crate_id: u64,
        max_distance: f32,
    ) -> CoreResult<ServerMessage> {
        let (server_id, sector_cfg) = {
            let cfg = self.config.read().await;
            (cfg.server_id.clone(), cfg.sector.clone())
        };
        if !sector_cfg.enabled
            || !sector_cfg.supply_crates_enabled
            || sector_cfg.zone_kind == ZoneKind::SafeZone
        {
            return Err(CoreError::Validation(
                "supply crates are not active in this zone".into(),
            ));
        }

        let claimed = {
            let mut world = self.world.write().await;
            world.claim_supply_crate(account_id, crate_id, max_distance)?
        };

        let event_id = Uuid::now_v7();
        let min_cash = sector_cfg.supply_crate_cash_min.max(0);
        let max_cash = sector_cfg.supply_crate_cash_max.max(min_cash);
        let span = (max_cash - min_cash) as u64;
        let entropy = u64::from_le_bytes(event_id.as_bytes()[8..16].try_into().unwrap_or([0; 8]));
        let base_cash = if span == 0 {
            min_cash
        } else {
            min_cash + (entropy % (span + 1)) as i64
        };
        let cash = ((base_cash as f32) * sector_cfg.loot_multiplier.max(0.1)).round() as i64;

        let applied = if cash > 0 {
            match self
                .store
                .adjust_currency(
                    event_id,
                    account_id,
                    &server_id,
                    CurrencySource::SupplyCrate,
                    0,
                    cash,
                )
                .await
            {
                Ok(ok) => ok,
                Err(e) => {
                    // Put the crate back so players never lose loot on a database error.
                    self.world.write().await.restore_supply_crate(claimed);
                    return Err(e);
                }
            }
        } else {
            false
        };
        let wallet = self
            .store
            .get_wallet(
                account_id,
                sector_cfg.base_stash_slots,
                sector_cfg.starting_banked_cash,
            )
            .await?;

        let bag_slots = self
            .sessions
            .read()
            .await
            .get(&account_id)
            .map(|s| s.loadout.bag_slots)
            .unwrap_or(sector_cfg.base_bag_slots);

        let dropped = {
            let content = self.content.read().await;
            roll_loot_drop(&content.items, claimed.tier, false, 0.85).and_then(|(id, qty)| {
                content.items.get(&id).cloned().map(|def| (def, qty))
            })
        };

        let mut granted_item_id = None;
        let mut granted_qty = 0u32;
        if let Some((def, qty)) = dropped {
            let bag = self
                .store
                .list_items(account_id, Some(ItemLocation::Bag))
                .await
                .unwrap_or_default();
            let can_stack = bag
                .iter()
                .any(|i| i.item_id == def.id && i.quantity < def.max_stack);
            if can_stack || (bag.len() as u32) < bag_slots {
                match self
                    .store
                    .add_item(
                        account_id,
                        &def.id,
                        qty,
                        ItemLocation::Bag,
                        def.max_durability,
                        def.max_stack,
                    )
                    .await
                {
                    Ok(_) => {
                        granted_item_id = Some(def.id);
                        granted_qty = qty;
                    }
                    Err(e) => {
                        tracing::warn!(
                            error = %e,
                            %account_id,
                            crate_id = claimed.crate_id,
                            item_id = %def.id,
                            "failed to persist supply crate item drop"
                        );
                    }
                }
            }
        }

        let cash_awarded = if applied { cash } else { 0 };
        if applied {
            if let Some(sess) = self.sessions.read().await.get(&account_id).cloned() {
                let _ = sess.tx.try_send(ServerMessage::WalletUpdate {
                    banked_cash: wallet.banked_cash,
                    carried_cash: wallet.carried_cash,
                    delta_banked: 0,
                    delta_carried: cash_awarded,
                    reason: "supply_crate".into(),
                });
            }
        }

        Ok(ServerMessage::CrateClaimed {
            crate_id: claimed.crate_id,
            cash_awarded,
            item_id: granted_item_id,
            quantity: granted_qty,
        })
    }
}

#[async_trait]
impl ServerControlBridge for GameServerHost {
    fn server_id(&self) -> &str {
        &self.server_id
    }

    fn server_display_name(&self) -> &str {
        &self.display_name
    }

    async fn list_online_players(&self) -> Vec<OnlinePlayerSummary> {
        let sessions = self.sessions.read().await;
        let world = self.world.read().await;
        sessions
            .values()
            .map(|s| {
                let p = world.players.get(&s.account_id);
                OnlinePlayerSummary {
                    account_id: s.account_id,
                    username: s.username.clone(),
                    primary_tag: s.primary_tag.clone(),
                    staff_tag: s.staff_tag.clone(),
                    level: p.map(|e| e.level).unwrap_or(1),
                    hp: p.map(|e| e.hp).unwrap_or(100.0),
                    alive: p.map(|e| e.alive).unwrap_or(true),
                }
            })
            .collect()
    }

    async fn kick_online_player(&self, account_id: AccountId, reason: &str) -> bool {
        if let Some(sess) = self.sessions.read().await.get(&account_id).cloned() {
            let _ = sess
                .tx
                .send(ServerMessage::Kicked {
                    reason: reason.to_string(),
                })
                .await;
            true
        } else {
            false
        }
    }

    async fn broadcast_announcement(&self, actor: &str, message: &str) {
        let _ = self.broadcast_tx.send(ServerMessage::Announcement {
            actor: actor.to_string(),
            message: message.to_string(),
        });
    }

    async fn set_difficulty(&self, preset: DifficultyPreset) -> CoreResult<()> {
        self.config.write().await.gameplay.difficulty = preset;
        self.world.write().await.difficulty = preset;
        Ok(())
    }

    async fn set_global_xp_multiplier(&self, mult: f32) -> CoreResult<()> {
        let mut cfg = self.config.write().await;
        if mult <= 0.0 || mult > cfg.gameplay.max_xp_multiplier_cap {
            return Err(CoreError::Validation(format!(
                "multiplier must be in (0.0, {}]",
                cfg.gameplay.max_xp_multiplier_cap
            )));
        }
        cfg.gameplay.global_xp_multiplier = mult;
        Ok(())
    }

    async fn force_start_next_wave(&self) -> CoreResult<(u32, Option<String>)> {
        let content = self.content.read().await;
        let mut world = self.world.write().await;
        let (wave, ev, alerts) = world.start_next_wave(&content);
        let _ = self.broadcast_tx.send(ServerMessage::HiveAlert {
            wave,
            event: ev.clone(),
            warnings: alerts,
        });
        Ok((wave, ev))
    }

    async fn spawn_zombie(&self, archetype_id: &str, count: usize) -> CoreResult<usize> {
        let content = self.content.read().await;
        let mut world = self.world.write().await;
        for i in 0..count {
            world.spawn_zombie_by_id(
                archetype_id,
                Vec3::new((i as f32) * 1.5, 0.0, 14.0),
                &content,
            )?;
        }
        Ok(count)
    }

    async fn world_snapshot(&self) -> zs_zombie::WorldSnapshot {
        self.world.read().await.snapshot()
    }

    async fn reload_content(&self) -> CoreResult<String> {
        let content_dir = self.config.read().await.content_dir.clone();
        let new_pack = ContentPack::load_from_dir(content_dir)?;
        let new_ranks =
            RankRegistry::from_definitions(new_pack.ranks.clone(), new_pack.synergies.clone())?;

        // Re-apply sector preset if configured
        let sector_snap = {
            let mut cfg = self.config.write().await;
            if let Some(preset_id) = cfg.sector.sector_preset_id.clone() {
                if let Some(preset) = new_pack.sectors.get(&preset_id) {
                    apply_sector_preset(&mut cfg.sector, preset);
                }
            }
            cfg.sector.clone()
        };

        *self.ranks.write().await = new_ranks;
        *self.content.write().await = new_pack;
        {
            let mut world = self.world.write().await;
            world.safe_zone = sector_snap.enabled && sector_snap.zone_kind == ZoneKind::SafeZone;
            world.sector_tier = sector_snap.sector_tier;
            world.loot_multiplier = sector_snap.loot_multiplier;
            world.bio_fog_dps = sector_snap.bio_fog_dps;
            world.supply_crates_enabled =
                sector_snap.enabled && sector_snap.supply_crates_enabled && !world.safe_zone;
            world.max_supply_crates = sector_snap.max_supply_crates;
            world.supply_crate_spawn_interval_secs =
                sector_snap.supply_crate_spawn_interval_secs as f32;
            sync_world_open_sector(&mut world, &sector_snap);
        }

        let online_ids: Vec<AccountId> = self.sessions.read().await.keys().copied().collect();
        for id in online_ids {
            self.refresh_player_loadout(id).await;
        }
        Ok("Reloaded content packs, sectors, rank registry, and online loadouts.".to_string())
    }

    async fn request_shutdown(&self, reason: &str) {
        tracing::warn!("server shutdown requested: {reason}");
        let _ = self.shutdown_tx.send(true);
    }

    async fn refresh_player_loadout(&self, account_id: AccountId) {
        GameServerHost::refresh_player_loadout(self, account_id).await;
    }

    async fn heal_player(&self, account_id: AccountId, amount: f32) -> Option<f32> {
        self.world.write().await.heal_player(account_id, amount)
    }

    async fn sector_config(&self) -> zs_core::SectorConfig {
        self.config.read().await.sector.clone()
    }

    async fn content_items(&self) -> HashMap<String, zs_core::ItemDefinition> {
        self.content.read().await.items.clone()
    }

    async fn apply_bio_filter(&self, account_id: AccountId, duration_secs: u32) -> Option<u64> {
        self.world
            .write()
            .await
            .apply_bio_filter(account_id, duration_secs)
    }

    async fn claim_supply_crate(
        &self,
        account_id: AccountId,
        crate_id: u64,
        max_distance: f32,
    ) -> CoreResult<String> {
        match self
            .claim_supply_crate_for_player(account_id, crate_id, max_distance)
            .await?
        {
            ServerMessage::CrateClaimed {
                crate_id,
                cash_awarded,
                item_id,
                quantity,
            } => {
                let item_txt = match item_id {
                    Some(id) => format!(" and {quantity}x {id}"),
                    None => String::new(),
                };
                Ok(format!(
                    "Claimed Supply Crate #{crate_id}: +${cash_awarded} carried cash{item_txt}."
                ))
            }
            _ => Ok(format!("Claimed Supply Crate #{crate_id}.")),
        }
    }

    async fn list_supply_crates(&self) -> Vec<zs_zombie::SupplyCrateState> {
        self.world
            .read()
            .await
            .supply_crates
            .values()
            .cloned()
            .collect()
    }

    async fn list_sectors(&self) -> Vec<zs_core::SectorDefinition> {
        let mut sectors: Vec<_> = self.content.read().await.sectors.values().cloned().collect();
        sectors.sort_by(|a, b| a.tier.cmp(&b.tier).then(a.id.cmp(&b.id)));
        sectors
    }

    async fn switch_sector_preset(&self, preset_id: &str) -> CoreResult<String> {
        let preset = self
            .content
            .read()
            .await
            .sectors
            .get(preset_id.trim())
            .cloned()
            .ok_or_else(|| CoreError::NotFound(format!("unknown sector preset `{preset_id}`")))?;

        let sector_snap = {
            let mut cfg = self.config.write().await;
            cfg.sector.sector_preset_id = Some(preset.id.clone());
            apply_sector_preset(&mut cfg.sector, &preset);
            cfg.sector.clone()
        };

        {
            let mut world = self.world.write().await;
            world.safe_zone = sector_snap.enabled && sector_snap.zone_kind == ZoneKind::SafeZone;
            world.sector_tier = sector_snap.sector_tier;
            world.loot_multiplier = sector_snap.loot_multiplier;
            world.bio_fog_dps = sector_snap.bio_fog_dps;
            world.supply_crates_enabled =
                sector_snap.enabled && sector_snap.supply_crates_enabled && !world.safe_zone;
            world.max_supply_crates = sector_snap.max_supply_crates;
            world.supply_crate_spawn_interval_secs =
                sector_snap.supply_crate_spawn_interval_secs as f32;
            sync_world_open_sector(&mut world, &sector_snap);
            if world.safe_zone {
                world.zombies.clear();
                world.pending_spawn_queue.clear();
                world.phase = zs_zombie::WavePhase::Lobby;
            }
        }

        let online_ids: Vec<AccountId> = self.sessions.read().await.keys().copied().collect();
        for id in online_ids {
            self.refresh_player_loadout(id).await;
        }

        let msg = format!(
            "Sector switched to {} ({:?}, Tier {}, {:.2}x loot, {:.0}% carried loss).",
            preset.display_name,
            preset.zone_kind,
            preset.tier,
            preset.loot_multiplier,
            sector_snap.death_carried_loss_pct * 100.0
        );
        let _ = self.broadcast_tx.send(ServerMessage::Announcement {
            actor: "SECTOR".into(),
            message: msg.clone(),
        });
        Ok(msg)
    }

    async fn revive_player(&self, account_id: AccountId) -> bool {
        self.world
            .write()
            .await
            .revive_player(account_id, Vec3::new(0.0, 0.0, 0.0))
    }
}

fn apply_sector_preset(cfg: &mut zs_core::SectorConfig, preset: &zs_core::SectorDefinition) {
    cfg.zone_kind = preset.zone_kind;
    cfg.sector_tier = preset.tier;
    cfg.loot_multiplier = preset.loot_multiplier;
    cfg.loot_drop_chance = preset.loot_drop_chance;
    cfg.entry_key_item_id = preset.entry_key_item_id.clone();
    if let Some(pct) = preset.death_carried_loss_pct {
        cfg.death_carried_loss_pct = pct;
    }
    if let Some(pct) = preset.death_bag_loss_pct {
        cfg.death_bag_loss_pct = pct;
    }
    if let Some(cap) = preset.target_active_zombies {
        cfg.open_sector_target_zombies = cap;
    }
}

fn sync_world_open_sector(world: &mut ZombieWorld, sector: &zs_core::SectorConfig) {
    world.open_sector_mode = sector.loop_mode == zs_core::SectorLoopMode::OpenSector;
    world.target_active_zombies = sector.open_sector_target_zombies.max(1);
    world.respawn_interval_secs = sector.open_sector_respawn_interval_secs.max(2) as f32;
    world.surge_interval_secs = sector.open_sector_surge_interval_secs.max(30) as f32;
}
