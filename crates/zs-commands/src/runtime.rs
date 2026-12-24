use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use zs_core::{AccountId, CoreResult, DifficultyPreset};
use zs_zombie::WorldSnapshot;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OnlinePlayerSummary {
    pub account_id: AccountId,
    pub username: String,
    pub primary_tag: Option<String>,
    pub staff_tag: Option<String>,
    pub level: u32,
    pub hp: f32,
    pub alive: bool,
}

/// Bridge allowing commands to inspect and control the live authoritative server & simulation.
#[async_trait]
pub trait ServerControlBridge: Send + Sync {
    fn server_id(&self) -> &str;
    fn server_display_name(&self) -> &str;
    async fn list_online_players(&self) -> Vec<OnlinePlayerSummary>;
    async fn kick_online_player(&self, account_id: AccountId, reason: &str) -> bool;
    async fn broadcast_announcement(&self, actor: &str, message: &str);
    async fn set_difficulty(&self, preset: DifficultyPreset) -> CoreResult<()>;
    async fn set_global_xp_multiplier(&self, mult: f32) -> CoreResult<()>;
    async fn force_start_next_wave(&self) -> CoreResult<(u32, Option<String>)>;
    async fn spawn_zombie(&self, archetype_id: &str, count: usize) -> CoreResult<usize>;
    async fn world_snapshot(&self) -> WorldSnapshot;
    async fn reload_content(&self) -> CoreResult<String>;
    async fn request_shutdown(&self, reason: &str);
    async fn refresh_player_loadout(&self, _account_id: AccountId) {}
    async fn heal_player(&self, _account_id: AccountId, _amount: f32) -> Option<f32> {
        None
    }
    async fn sector_config(&self) -> zs_core::SectorConfig {
        zs_core::SectorConfig::default()
    }
    async fn content_items(&self) -> std::collections::HashMap<String, zs_core::ItemDefinition> {
        std::collections::HashMap::new()
    }
    async fn apply_bio_filter(&self, _account_id: AccountId, _duration_secs: u32) -> Option<u64> {
        None
    }
    async fn claim_supply_crate(
        &self,
        _account_id: AccountId,
        _crate_id: u64,
        _max_distance: f32,
    ) -> CoreResult<String> {
        Err(zs_core::CoreError::Validation(
            "supply crates unavailable on this bridge".into(),
        ))
    }
    async fn list_supply_crates(&self) -> Vec<zs_zombie::SupplyCrateState> {
        Vec::new()
    }
    async fn list_sectors(&self) -> Vec<zs_core::SectorDefinition> {
        Vec::new()
    }
    async fn switch_sector_preset(&self, _preset_id: &str) -> CoreResult<String> {
        Err(zs_core::CoreError::Validation(
            "sector switching unavailable on this bridge".into(),
        ))
    }
    async fn revive_player(&self, _account_id: AccountId) -> bool {
        false
    }
}
