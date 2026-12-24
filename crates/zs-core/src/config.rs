use crate::error::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameMode {
    OpenSector,
    OutbreakSurvival,
    SectorDefense,
    BlackoutExtraction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SectorLoopMode {
    #[default]
    OpenSector,
    Waves,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DifficultyPreset {
    Containment,
    Hazard,
    ProtocolZero,
    Extinction,
}

impl DifficultyPreset {
    pub fn hp_multiplier(&self) -> f32 {
        match self {
            Self::Containment => 0.85,
            Self::Hazard => 1.0,
            Self::ProtocolZero => 1.35,
            Self::Extinction => 1.75,
        }
    }

    pub fn speed_multiplier(&self) -> f32 {
        match self {
            Self::Containment => 0.92,
            Self::Hazard => 1.0,
            Self::ProtocolZero => 1.12,
            Self::Extinction => 1.24,
        }
    }

    pub fn spawn_budget_multiplier(&self) -> f32 {
        match self {
            Self::Containment => 0.8,
            Self::Hazard => 1.0,
            Self::ProtocolZero => 1.25,
            Self::Extinction => 1.55,
        }
    }

    pub fn xp_multiplier(&self) -> f32 {
        match self {
            Self::Containment => 0.9,
            Self::Hazard => 1.0,
            Self::ProtocolZero => 1.25,
            Self::Extinction => 1.5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseBackend {
    Sqlite,
    Postgres,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneKind {
    SafeZone,
    QuarantineSector,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeathPenaltyMode {
    CarriedPercent,
    RepairFeeOnly,
}

fn default_sector_tier() -> u32 {
    1
}
fn default_carried_loss_pct() -> f32 {
    0.40
}
fn default_bag_loss_pct() -> f32 {
    0.35
}
fn default_bag_slots() -> u32 {
    8
}
fn default_stash_slots() -> u32 {
    32
}
fn default_repair_cost_per_point() -> i64 {
    2
}
fn default_loot_drop_chance() -> f32 {
    0.30
}
fn default_zone_kind() -> ZoneKind {
    ZoneKind::QuarantineSector
}
fn default_death_penalty_mode() -> DeathPenaltyMode {
    DeathPenaltyMode::CarriedPercent
}
fn default_one_f32() -> f32 {
    1.0
}

fn default_true_sec() -> bool {
    true
}
fn default_starting_cash() -> i64 {
    250
}
fn default_market_fee_pct() -> f32 {
    0.05
}
fn default_stash_upgrade_step() -> u32 {
    8
}
fn default_stash_upgrade_base_cost() -> i64 {
    500
}
fn default_max_stash_slots() -> u32 {
    128
}
fn default_bio_filter_duration_secs() -> u32 {
    120
}
fn default_bio_fog_dps() -> f32 {
    2.5
}
fn default_max_supply_crates() -> usize {
    3
}
fn default_supply_crate_spawn_interval_secs() -> u32 {
    45
}
fn default_supply_crate_cash_min() -> i64 {
    40
}
fn default_supply_crate_cash_max() -> i64 {
    140
}
fn default_max_weapon_mods() -> usize {
    3
}
fn default_loop_mode() -> SectorLoopMode {
    SectorLoopMode::OpenSector
}
fn default_open_sector_target_zombies() -> usize {
    10
}
fn default_open_sector_respawn_interval_secs() -> u32 {
    6
}
fn default_open_sector_surge_interval_secs() -> u32 {
    120
}
fn default_extract_zone_x() -> f32 {
    22.0
}
fn default_extract_zone_z() -> f32 {
    -22.0
}
fn default_extract_radius() -> f32 {
    8.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SectorConfig {
    /// Master toggle for open-sector economy, cash drops, loot, shop, trade, and market.
    #[serde(default = "default_true_sec")]
    pub enabled: bool,
    /// Optional preset ID matching `config/content/sectors.toml`.
    #[serde(default)]
    pub sector_preset_id: Option<String>,
    #[serde(default = "default_zone_kind")]
    pub zone_kind: ZoneKind,
    #[serde(default = "default_sector_tier")]
    pub sector_tier: u32,
    #[serde(default = "default_one_f32")]
    pub loot_multiplier: f32,
    #[serde(default = "default_loot_drop_chance")]
    pub loot_drop_chance: f32,
    #[serde(default = "default_death_penalty_mode")]
    pub death_penalty_mode: DeathPenaltyMode,
    /// Fraction [0.0..=1.0] of carried_cash lost on death in `carried_percent` mode.
    #[serde(default = "default_carried_loss_pct")]
    pub death_carried_loss_pct: f32,
    /// Fraction [0.0..=1.0] of bag items lost on death in `carried_percent` mode.
    #[serde(default = "default_bag_loss_pct")]
    pub death_bag_loss_pct: f32,
    #[serde(default = "default_bag_slots")]
    pub base_bag_slots: u32,
    #[serde(default = "default_stash_slots")]
    pub base_stash_slots: u32,
    #[serde(default = "default_stash_upgrade_step")]
    pub stash_upgrade_step: u32,
    #[serde(default = "default_stash_upgrade_base_cost")]
    pub stash_upgrade_base_cost: i64,
    #[serde(default = "default_max_stash_slots")]
    pub max_stash_slots: u32,
    #[serde(default = "default_starting_cash")]
    pub starting_banked_cash: i64,
    #[serde(default = "default_repair_cost_per_point")]
    pub repair_cost_per_point: i64,
    #[serde(default = "default_market_fee_pct")]
    pub market_fee_pct: f32,
    #[serde(default = "default_true_sec")]
    pub allow_trade: bool,
    #[serde(default = "default_true_sec")]
    pub allow_market: bool,
    #[serde(default)]
    pub entry_key_item_id: Option<String>,
    #[serde(default = "default_bio_filter_duration_secs")]
    pub bio_filter_duration_secs: u32,
    #[serde(default = "default_bio_fog_dps")]
    pub bio_fog_dps: f32,
    #[serde(default = "default_true_sec")]
    pub supply_crates_enabled: bool,
    #[serde(default = "default_max_supply_crates")]
    pub max_supply_crates: usize,
    #[serde(default = "default_supply_crate_spawn_interval_secs")]
    pub supply_crate_spawn_interval_secs: u32,
    #[serde(default = "default_supply_crate_cash_min")]
    pub supply_crate_cash_min: i64,
    #[serde(default = "default_supply_crate_cash_max")]
    pub supply_crate_cash_max: i64,
    #[serde(default = "default_max_weapon_mods")]
    pub max_weapon_mods: usize,
    /// Primary gameplay loop: `open_sector` (continuous roaming, crates, threats, extraction)
    /// or `waves` (classic wave survival).
    #[serde(default = "default_loop_mode")]
    pub loop_mode: SectorLoopMode,
    /// Base active infected kept roaming per open sector (scales with players and tier).
    #[serde(default = "default_open_sector_target_zombies")]
    pub open_sector_target_zombies: usize,
    /// Seconds between roaming patrol replenishment checks in open-sector mode.
    #[serde(default = "default_open_sector_respawn_interval_secs")]
    pub open_sector_respawn_interval_secs: u32,
    /// Seconds between escalating threat surges / boss spawns in open-sector mode.
    #[serde(default = "default_open_sector_surge_interval_secs")]
    pub open_sector_surge_interval_secs: u32,
    /// When true, `/extract` in a quarantine sector requires standing inside `extract_radius`
    /// of `(extract_zone_x, extract_zone_z)`. When false, players can extract anywhere safe.
    #[serde(default)]
    pub extract_require_zone: bool,
    #[serde(default = "default_extract_zone_x")]
    pub extract_zone_x: f32,
    #[serde(default = "default_extract_zone_z")]
    pub extract_zone_z: f32,
    #[serde(default = "default_extract_radius")]
    pub extract_radius: f32,
}

impl Default for SectorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            sector_preset_id: None,
            zone_kind: ZoneKind::QuarantineSector,
            sector_tier: 1,
            loot_multiplier: 1.0,
            loot_drop_chance: 0.30,
            death_penalty_mode: DeathPenaltyMode::CarriedPercent,
            death_carried_loss_pct: 0.40,
            death_bag_loss_pct: 0.35,
            base_bag_slots: 8,
            base_stash_slots: 32,
            stash_upgrade_step: 8,
            stash_upgrade_base_cost: 500,
            max_stash_slots: 128,
            starting_banked_cash: 250,
            repair_cost_per_point: 2,
            market_fee_pct: 0.05,
            allow_trade: true,
            allow_market: true,
            entry_key_item_id: None,
            bio_filter_duration_secs: 120,
            bio_fog_dps: 2.5,
            supply_crates_enabled: true,
            max_supply_crates: 3,
            supply_crate_spawn_interval_secs: 45,
            supply_crate_cash_min: 40,
            supply_crate_cash_max: 140,
            max_weapon_mods: 3,
            loop_mode: SectorLoopMode::OpenSector,
            open_sector_target_zombies: 10,
            open_sector_respawn_interval_secs: 6,
            open_sector_surge_interval_secs: 120,
            extract_require_zone: false,
            extract_zone_x: 22.0,
            extract_zone_z: -22.0,
            extract_radius: 8.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub server_id: String,
    pub display_name: String,
    pub region: String,
    pub mode: GameMode,
    pub map_name: String,
    pub max_players: usize,
    pub tick_rate_hz: u32,
    pub reconnect_grace_secs: u64,
    pub content_dir: String,
    pub database: DatabaseConfig,
    pub network: NetworkConfig,
    pub gameplay: GameplayConfig,
    #[serde(default)]
    pub sector: SectorConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseConfig {
    pub backend: DatabaseBackend,
    /// e.g. "sqlite://data/aegis_quarantine.db?mode=rwc" or PostgreSQL URL.
    /// Can be overridden at runtime with `DATABASE_URL`.
    pub url: String,
    pub max_connections: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkConfig {
    pub http_bind: String,
    pub quic_bind: String,
    pub hub_url: Option<String>,
    /// HMAC secret for session/transfer tokens; overridden via `AEGIS_TOKEN_SECRET` env var.
    /// Leave empty in config to auto-generate an ephemeral cryptographic key at boot.
    pub token_secret_env: String,
    pub session_ttl_secs: u64,
    pub rate_limit_per_sec: f64,
    pub rate_limit_burst: f64,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameplayConfig {
    pub difficulty: DifficultyPreset,
    pub global_xp_multiplier: f32,
    pub max_xp_multiplier_cap: f32,
    pub xp_base: f64,
    pub xp_exponent: f64,
    pub xp_linear_step: f64,
    pub headshot_xp_bonus: u64,
    pub wave_completion_base_xp: u64,
    pub objective_base_xp: u64,
    pub anti_farm_window_secs: u64,
    pub anti_farm_soft_cap_kills: u32,
    pub intermission_secs: u32,
    pub enable_hive_mind_adaptation: bool,
    /// When enabled, PlayerIdentity ranks and synergies apply their configured gameplay modifiers.
    /// Staff authority roles are always excluded regardless of this setting.
    #[serde(default = "default_true")]
    pub enable_rank_gameplay_modifiers: bool,
}

impl Default for GameplayConfig {
    fn default() -> Self {
        Self {
            difficulty: DifficultyPreset::Hazard,
            global_xp_multiplier: 1.0,
            max_xp_multiplier_cap: 4.0,
            xp_base: 120.0,
            xp_exponent: 1.55,
            xp_linear_step: 45.0,
            headshot_xp_bonus: 25,
            wave_completion_base_xp: 180,
            objective_base_xp: 150,
            anti_farm_window_secs: 60,
            anti_farm_soft_cap_kills: 45,
            intermission_secs: 15,
            enable_hive_mind_adaptation: true,
            enable_rank_gameplay_modifiers: true,
        }
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            server_id: "sector-01-alpha".to_string(),
            display_name: "SECTOR-01 // CONTAINMENT ALPHA".to_string(),
            region: "eu-west".to_string(),
            mode: GameMode::OpenSector,
            map_name: "quarantine_yard_04".to_string(),
            max_players: 32,
            tick_rate_hz: 20,
            reconnect_grace_secs: 90,
            content_dir: "config/content".to_string(),
            database: DatabaseConfig {
                backend: DatabaseBackend::Sqlite,
                url: "sqlite://data/aegis_quarantine.db?mode=rwc".to_string(),
                max_connections: 16,
            },
            network: NetworkConfig {
                http_bind: "0.0.0.0:8090".to_string(),
                quic_bind: "0.0.0.0:9000".to_string(),
                hub_url: None,
                token_secret_env: "AEGIS_TOKEN_SECRET".to_string(),
                session_ttl_secs: 86_400,
                rate_limit_per_sec: 30.0,
                rate_limit_burst: 60.0,
            },
            gameplay: GameplayConfig::default(),
            sector: SectorConfig::default(),
        }
    }
}

impl ServerConfig {
    pub fn load_from_file(path: impl AsRef<Path>) -> CoreResult<Self> {
        let raw = std::fs::read_to_string(path.as_ref())
            .map_err(|e| CoreError::Config(format!("failed to read server config: {e}")))?;
        let mut cfg: ServerConfig = toml::from_str(&raw)
            .map_err(|e| CoreError::Config(format!("invalid server TOML: {e}")))?;
        if let Ok(db_url) = std::env::var("DATABASE_URL") {
            if !db_url.trim().is_empty() {
                if db_url.starts_with("postgres://") || db_url.starts_with("postgresql://") {
                    cfg.database.backend = DatabaseBackend::Postgres;
                }
                cfg.database.url = db_url;
            }
        }
        if let Ok(http_bind) = std::env::var("AEGIS_HTTP_BIND") {
            if !http_bind.trim().is_empty() {
                cfg.network.http_bind = http_bind;
            }
        }
        if let Ok(quic_bind) = std::env::var("AEGIS_QUIC_BIND") {
            if !quic_bind.trim().is_empty() {
                cfg.network.quic_bind = quic_bind;
            }
        }
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> CoreResult<()> {
        if self.server_id.trim().is_empty() {
            return Err(CoreError::Config("server_id must not be empty".into()));
        }
        if self.max_players == 0 || self.max_players > 512 {
            return Err(CoreError::Config(
                "max_players must be between 1 and 512".into(),
            ));
        }
        if self.tick_rate_hz == 0 || self.tick_rate_hz > 128 {
            return Err(CoreError::Config(
                "tick_rate_hz must be between 1 and 128".into(),
            ));
        }
        if self.gameplay.global_xp_multiplier <= 0.0
            || self.gameplay.global_xp_multiplier > self.gameplay.max_xp_multiplier_cap
        {
            return Err(CoreError::Config(
                "global_xp_multiplier must be > 0 and <= max_xp_multiplier_cap".into(),
            ));
        }
        if !(0.0..=1.0).contains(&self.sector.death_carried_loss_pct)
            || !(0.0..=1.0).contains(&self.sector.death_bag_loss_pct)
        {
            return Err(CoreError::Config(
                "sector death loss percentages must be between 0.0 and 1.0".into(),
            ));
        }
        if self.sector.loot_multiplier <= 0.0 {
            return Err(CoreError::Config(
                "sector.loot_multiplier must be > 0".into(),
            ));
        }
        if !(0.0..=0.5).contains(&self.sector.market_fee_pct) {
            return Err(CoreError::Config(
                "sector.market_fee_pct must be between 0.0 and 0.5".into(),
            ));
        }
        if !self.sector.extract_radius.is_finite() || self.sector.extract_radius <= 0.0 {
            return Err(CoreError::Config(
                "sector.extract_radius must be greater than 0".into(),
            ));
        }
        if self.sector.open_sector_target_zombies == 0 {
            return Err(CoreError::Config(
                "sector.open_sector_target_zombies must be at least 1".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AdminAccountConfig {
    pub enabled: bool,
    pub username: String,
    pub display_name: String,
    pub password_env: String,
    pub password_hash: String,
    pub password: String,
    pub role_id: String,
    pub default_rank_id: String,
}

impl std::fmt::Debug for AdminAccountConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdminAccountConfig")
            .field("enabled", &self.enabled)
            .field("username", &self.username)
            .field("display_name", &self.display_name)
            .field("password_env", &self.password_env)
            .field(
                "password_hash",
                &if self.password_hash.is_empty() {
                    ""
                } else {
                    "[REDACTED]"
                },
            )
            .field(
                "password",
                &if self.password.is_empty() {
                    ""
                } else {
                    "[REDACTED]"
                },
            )
            .field("role_id", &self.role_id)
            .field("default_rank_id", &self.default_rank_id)
            .finish()
    }
}

impl Default for AdminAccountConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            username: String::new(),
            display_name: String::new(),
            password_env: "AEGIS_ADMIN_PASSWORD".into(),
            password_hash: String::new(),
            password: String::new(),
            role_id: "OVERSEER".into(),
            default_rank_id: "RECON-ASSET".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AdminConfig {
    pub admin: AdminAccountConfig,
}

impl AdminConfig {
    pub fn load_from_file(path: impl AsRef<Path>) -> CoreResult<Self> {
        let raw = std::fs::read_to_string(path.as_ref())
            .map_err(|e| CoreError::Config(format!("failed to read admin config: {e}")))?;
        let cfg: AdminConfig = toml::from_str(&raw)
            .map_err(|e| CoreError::Config(format!("invalid admin TOML: {e}")))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> CoreResult<()> {
        if !self.admin.enabled {
            return Ok(());
        }
        crate::security::validate_new_username(&self.admin.username)?;
        if self.admin.role_id.trim().is_empty() {
            return Err(CoreError::Config("admin.role_id must not be empty".into()));
        }
        if self.admin.default_rank_id.trim().is_empty() {
            return Err(CoreError::Config(
                "admin.default_rank_id must not be empty".into(),
            ));
        }
        if !self.admin.password_hash.trim().is_empty()
            && !self.admin.password_hash.trim().starts_with("$argon2")
        {
            return Err(CoreError::Config(
                "admin.password_hash must be an Argon2 PHC string starting with `$argon2`".into(),
            ));
        }
        Ok(())
    }
}
