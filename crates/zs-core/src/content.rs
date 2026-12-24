use crate::error::{CoreError, CoreResult};
use crate::types::{AuthorityTier, DamageType, PermissionEffect};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankPermissionRule {
    pub node: String,
    #[serde(default = "default_allow")]
    pub effect: PermissionEffect,
    pub scope_server_id: Option<String>,
}

fn default_allow() -> PermissionEffect {
    PermissionEffect::Allow
}

pub const BASE_PLAYER_MAX_HP: f32 = 100.0;
pub const MAX_RANK_HP_BONUS: f32 = 100.0;
pub const MAX_TOTAL_PLAYER_HP_BONUS: f32 = 200.0;
pub const MAX_RANK_DAMAGE_RESISTANCE: f32 = 0.45;
pub const MIN_RANK_MOVE_SPEED: f32 = 0.5;
pub const MAX_RANK_MOVE_SPEED: f32 = 1.25;
pub const DEFAULT_STARTING_WEAPON: &str = "MK18_CARBINE";

fn default_one() -> f32 {
    1.0
}

/// Optional gameplay perks attached to PlayerIdentity ranks and synergies.
/// Staff authority roles are strictly forbidden from carrying non-neutral modifiers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RankGameplayModifiers {
    /// Additional max HP contribution; rank grouping and synergy stacking are resolved centrally.
    #[serde(default)]
    pub max_hp_bonus: f32,
    /// Incoming damage reduction factor in `0.0..=MAX_RANK_DAMAGE_RESISTANCE` (highest-rank-wins).
    #[serde(default)]
    pub damage_resistance: f32,
    /// Movement speed multiplier in `MIN_RANK_MOVE_SPEED..=MAX_RANK_MOVE_SPEED` (highest-rank-wins).
    #[serde(default = "default_one")]
    pub move_speed_multiplier: f32,
    /// Optional default weapon equipped on spawn (highest-priority rank wins).
    #[serde(default)]
    pub starting_weapon: Option<String>,
    /// Extra weapon IDs unlocked by this rank (union across active ranks; bypasses level gate).
    #[serde(default)]
    pub granted_weapons: Vec<String>,
}

impl Default for RankGameplayModifiers {
    fn default() -> Self {
        Self {
            max_hp_bonus: 0.0,
            damage_resistance: 0.0,
            move_speed_multiplier: 1.0,
            starting_weapon: None,
            granted_weapons: Vec::new(),
        }
    }
}

impl RankGameplayModifiers {
    pub fn is_neutral(&self) -> bool {
        self.max_hp_bonus.abs() <= f32::EPSILON
            && self.damage_resistance.abs() <= f32::EPSILON
            && (self.move_speed_multiplier - 1.0).abs() <= f32::EPSILON
            && self.starting_weapon.is_none()
            && self.granted_weapons.is_empty()
    }
}

/// Pure simulation loadout computed from a player's active PlayerIdentity ranks & synergies.
/// Passed to `zs-zombie` so the simulation crate remains completely unaware of ranks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EffectiveLoadoutStats {
    pub max_hp: f32,
    pub max_hp_bonus: f32,
    pub damage_resistance: f32,
    pub move_speed_multiplier: f32,
    pub starting_weapon: String,
    pub granted_weapons: Vec<String>,
    pub source_ranks: Vec<String>,
}

impl Default for EffectiveLoadoutStats {
    fn default() -> Self {
        Self {
            max_hp: BASE_PLAYER_MAX_HP,
            max_hp_bonus: 0.0,
            damage_resistance: 0.0,
            move_speed_multiplier: 1.0,
            starting_weapon: DEFAULT_STARTING_WEAPON.to_string(),
            granted_weapons: Vec::new(),
            source_ranks: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankDefinition {
    pub id: String,
    pub display_name: String,
    pub short_tag: String,
    pub color_hex: String,
    pub badge: String,
    pub authority_tier: AuthorityTier,
    pub priority: i32,
    #[serde(default)]
    pub inherits_from: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<RankPermissionRule>,
    #[serde(default)]
    pub min_level_requirement: Option<u32>,
    /// Gameplay-stat branch used to combine the strongest rank from each independent branch.
    /// Ranks in the same branch do not stack with their inherited parents.
    #[serde(default)]
    pub modifier_group: Option<String>,
    #[serde(default)]
    pub modifiers: RankGameplayModifiers,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RankSynergyDefinition {
    pub id: String,
    pub display_name: String,
    pub short_tag: String,
    pub color_hex: String,
    pub required_ranks: Vec<String>,
    pub cosmetic_loadout_tag: String,
    #[serde(default)]
    pub modifiers: RankGameplayModifiers,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RanksContentFile {
    #[serde(default)]
    pub player_identity_ranks: Vec<RankDefinition>,
    #[serde(default)]
    pub staff_authority_roles: Vec<RankDefinition>,
    #[serde(default)]
    pub rank_synergies: Vec<RankSynergyDefinition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZombieTacticalRole {
    Swarm,
    Flanker,
    Vanguard,
    Artillery,
    Coordinator,
    ApexBoss,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZombieArchetypeDef {
    pub id: String,
    pub codename: String,
    pub role: ZombieTacticalRole,
    pub base_hp: f32,
    pub move_speed: f32,
    pub attack_damage: f32,
    pub attack_range: f32,
    pub attack_cooldown_ms: u64,
    pub spawn_cost: u32,
    pub min_wave: u32,
    pub xp_reward: u64,
    pub armor_rating: f32,
    pub alert_radius: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MutationDefinition {
    pub id: String,
    pub codename: String,
    pub trigger_dominant_damage: Option<DamageType>,
    pub trigger_camping_threshold: Option<f32>,
    pub hp_multiplier: f32,
    pub speed_multiplier: f32,
    pub damage_resistance_type: Option<DamageType>,
    pub damage_resistance_factor: f32,
    pub xp_bonus_multiplier: f32,
    pub broadcast_warning: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZombiesContentFile {
    pub archetypes: Vec<ZombieArchetypeDef>,
    #[serde(default)]
    pub mutations: Vec<MutationDefinition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveEventDefinition {
    pub id: String,
    pub codename: String,
    pub min_wave: u32,
    pub weight: u32,
    pub spawn_rate_multiplier: f32,
    pub xp_multiplier: f32,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WavesContentFile {
    pub base_budget: u32,
    pub budget_per_wave: u32,
    pub budget_per_player: u32,
    pub max_concurrent_zombies: usize,
    pub boss_wave_interval: u32,
    #[serde(default)]
    pub events: Vec<WaveEventDefinition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeaponDefinition {
    pub id: String,
    pub display_name: String,
    pub damage_type: DamageType,
    pub base_damage: f32,
    pub headshot_multiplier: f32,
    pub fire_interval_ms: u64,
    pub max_range: f32,
    pub unlock_level: u32,
    /// Optional permission node required to use this weapon (in addition to level or granted_weapons).
    #[serde(default)]
    pub required_permission: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeaponsContentFile {
    pub weapons: Vec<WeaponDefinition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemCategory {
    Weapon,
    Armor,
    Backpack,
    Consumable,
    Keycard,
    WeaponMod,
    Loot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemModifiers {
    #[serde(default)]
    pub max_hp_bonus: f32,
    #[serde(default)]
    pub damage_resistance: f32,
    #[serde(default = "default_one")]
    pub move_speed_multiplier: f32,
    #[serde(default = "default_one")]
    pub weapon_damage_multiplier: f32,
    #[serde(default)]
    pub bag_slots_bonus: u32,
    #[serde(default)]
    pub heal_amount: f32,
}

impl Default for ItemModifiers {
    fn default() -> Self {
        Self {
            max_hp_bonus: 0.0,
            damage_resistance: 0.0,
            move_speed_multiplier: 1.0,
            weapon_damage_multiplier: 1.0,
            bag_slots_bonus: 0,
            heal_amount: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemDefinition {
    pub id: String,
    pub display_name: String,
    pub category: ItemCategory,
    #[serde(default)]
    pub weapon_id: Option<String>,
    #[serde(default)]
    pub buy_price: i64,
    #[serde(default)]
    pub sell_price: i64,
    #[serde(default = "default_stack_one")]
    pub max_stack: u32,
    #[serde(default)]
    pub max_durability: i32,
    #[serde(default)]
    pub loot_weight: u32,
    #[serde(default = "default_tier_one")]
    pub min_sector_tier: u32,
    #[serde(default)]
    pub modifiers: ItemModifiers,
    #[serde(default)]
    pub description: String,
}

fn default_stack_one() -> u32 {
    1
}
fn default_tier_one() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ItemsContentFile {
    #[serde(default)]
    pub items: Vec<ItemDefinition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SectorDefinition {
    pub id: String,
    pub display_name: String,
    pub zone_kind: crate::config::ZoneKind,
    #[serde(default)]
    pub tier: u32,
    #[serde(default)]
    pub loot_multiplier: f32,
    #[serde(default)]
    pub loot_drop_chance: f32,
    #[serde(default)]
    pub entry_key_item_id: Option<String>,
    #[serde(default)]
    pub death_carried_loss_pct: Option<f32>,
    #[serde(default)]
    pub death_bag_loss_pct: Option<f32>,
    #[serde(default)]
    pub target_active_zombies: Option<usize>,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SectorsContentFile {
    #[serde(default)]
    pub sectors: Vec<SectorDefinition>,
}

#[derive(Debug, Clone)]
pub struct ContentPack {
    pub ranks: Vec<RankDefinition>,
    pub synergies: Vec<RankSynergyDefinition>,
    pub zombies: HashMap<String, ZombieArchetypeDef>,
    pub mutations: Vec<MutationDefinition>,
    pub waves: WavesContentFile,
    pub weapons: HashMap<String, WeaponDefinition>,
    pub items: HashMap<String, ItemDefinition>,
    pub sectors: HashMap<String, SectorDefinition>,
}

impl ContentPack {
    pub fn load_from_dir(dir: impl AsRef<Path>) -> CoreResult<Self> {
        let dir = dir.as_ref();

        let ranks_file: RanksContentFile = load_toml(dir.join("ranks.toml"))?;
        let zombies_file: ZombiesContentFile = load_toml(dir.join("zombies.toml"))?;
        let waves_file: WavesContentFile = load_toml(dir.join("waves.toml"))?;
        let weapons_file: WeaponsContentFile = load_toml(dir.join("weapons.toml"))?;
        let items_path = dir.join("items.toml");
        let items_file: ItemsContentFile = if items_path.exists() {
            load_toml(items_path)?
        } else {
            ItemsContentFile::default()
        };
        let sectors_path = dir.join("sectors.toml");
        let sectors_file: SectorsContentFile = if sectors_path.exists() {
            load_toml(sectors_path)?
        } else {
            SectorsContentFile::default()
        };

        let mut ranks = Vec::new();
        for mut r in ranks_file.player_identity_ranks {
            r.authority_tier = AuthorityTier::PlayerIdentity;
            ranks.push(r);
        }
        for mut r in ranks_file.staff_authority_roles {
            r.authority_tier = AuthorityTier::Staff;
            ranks.push(r);
        }

        let zombies = zombies_file
            .archetypes
            .into_iter()
            .map(|z| (z.id.clone(), z))
            .collect();
        let weapons = weapons_file
            .weapons
            .into_iter()
            .map(|w| (w.id.clone(), w))
            .collect();
        let items = items_file
            .items
            .into_iter()
            .map(|i| (i.id.clone(), i))
            .collect();
        let sectors = sectors_file
            .sectors
            .into_iter()
            .map(|s| (s.id.clone(), s))
            .collect();

        let pack = Self {
            ranks,
            synergies: ranks_file.rank_synergies,
            zombies,
            mutations: zombies_file.mutations,
            waves: waves_file,
            weapons,
            items,
            sectors,
        };
        pack.validate()?;
        Ok(pack)
    }

    pub fn validate(&self) -> CoreResult<()> {
        if self.zombies.is_empty() {
            return Err(CoreError::Config(
                "zombies.toml must define at least one archetype".into(),
            ));
        }
        if self.weapons.is_empty() {
            return Err(CoreError::Config(
                "weapons.toml must define at least one weapon".into(),
            ));
        }
        for rank in &self.ranks {
            validate_modifiers(&format!("rank `{}`", rank.id), &rank.modifiers, &self.weapons)?;
        }
        for syn in &self.synergies {
            validate_modifiers(&format!("synergy `{}`", syn.id), &syn.modifiers, &self.weapons)?;
        }
        for item in self.items.values() {
            if item.buy_price < 0 || item.sell_price < 0 {
                return Err(CoreError::Config(format!(
                    "item `{}` prices must be non-negative",
                    item.id
                )));
            }
            if item.max_stack == 0 {
                return Err(CoreError::Config(format!(
                    "item `{}` max_stack must be >= 1",
                    item.id
                )));
            }
            if let Some(wid) = &item.weapon_id {
                if !self.weapons.contains_key(wid) {
                    return Err(CoreError::Config(format!(
                        "item `{}` references unknown weapon_id `{wid}`",
                        item.id
                    )));
                }
            }
        }
        for sector in self.sectors.values() {
            if let Some(key_id) = &sector.entry_key_item_id {
                if !self.items.contains_key(key_id) {
                    return Err(CoreError::Config(format!(
                        "sector `{}` references unknown entry_key_item_id `{key_id}`",
                        sector.id
                    )));
                }
            }
            if let Some(pct) = sector.death_carried_loss_pct {
                if !pct.is_finite() || !(0.0..=1.0).contains(&pct) {
                    return Err(CoreError::Config(format!(
                        "sector `{}` death_carried_loss_pct must be between 0.0 and 1.0",
                        sector.id
                    )));
                }
            }
            if let Some(pct) = sector.death_bag_loss_pct {
                if !pct.is_finite() || !(0.0..=1.0).contains(&pct) {
                    return Err(CoreError::Config(format!(
                        "sector `{}` death_bag_loss_pct must be between 0.0 and 1.0",
                        sector.id
                    )));
                }
            }
            if let Some(cap) = sector.target_active_zombies {
                if cap == 0 {
                    return Err(CoreError::Config(format!(
                        "sector `{}` target_active_zombies must be at least 1",
                        sector.id
                    )));
                }
            }
        }
        Ok(())
    }
}

fn validate_modifiers(
    label: &str,
    m: &RankGameplayModifiers,
    weapons: &HashMap<String, WeaponDefinition>,
) -> CoreResult<()> {
    if !m.max_hp_bonus.is_finite() || m.max_hp_bonus < 0.0 || m.max_hp_bonus > MAX_RANK_HP_BONUS {
        return Err(CoreError::Config(format!(
            "{label} max_hp_bonus ({}) must be in 0.0..={MAX_RANK_HP_BONUS}",
            m.max_hp_bonus
        )));
    }
    if !m.damage_resistance.is_finite()
        || m.damage_resistance < 0.0
        || m.damage_resistance > MAX_RANK_DAMAGE_RESISTANCE
    {
        return Err(CoreError::Config(format!(
            "{label} damage_resistance ({}) must be in 0.0..={MAX_RANK_DAMAGE_RESISTANCE}",
            m.damage_resistance
        )));
    }
    if !m.move_speed_multiplier.is_finite()
        || m.move_speed_multiplier < MIN_RANK_MOVE_SPEED
        || m.move_speed_multiplier > MAX_RANK_MOVE_SPEED
    {
        return Err(CoreError::Config(format!(
            "{label} move_speed_multiplier ({}) must be in {MIN_RANK_MOVE_SPEED}..={MAX_RANK_MOVE_SPEED}",
            m.move_speed_multiplier
        )));
    }
    if let Some(sw) = &m.starting_weapon {
        if !weapons.contains_key(sw) {
            return Err(CoreError::Config(format!(
                "{label} starting_weapon `{sw}` does not exist in weapons.toml"
            )));
        }
    }
    for gw in &m.granted_weapons {
        if !weapons.contains_key(gw) {
            return Err(CoreError::Config(format!(
                "{label} granted_weapons entry `{gw}` does not exist in weapons.toml"
            )));
        }
    }
    Ok(())
}

fn load_toml<T: serde::de::DeserializeOwned>(path: impl AsRef<Path>) -> CoreResult<T> {
    let p = path.as_ref();
    let raw = std::fs::read_to_string(p)
        .map_err(|e| CoreError::Config(format!("failed reading {}: {e}", p.display())))?;
    toml::from_str(&raw)
        .map_err(|e| CoreError::Config(format!("failed parsing {}: {e}", p.display())))
}
