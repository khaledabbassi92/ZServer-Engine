use chrono::{DateTime, Utc};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;
use zs_core::content::{EffectiveLoadoutStats, ItemCategory, ItemDefinition};
use zs_core::{
    AccountId, DeathPenaltyMode, MAX_RANK_DAMAGE_RESISTANCE, MAX_RANK_HP_BONUS,
    MAX_RANK_MOVE_SPEED, MIN_RANK_MOVE_SPEED,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemLocation {
    Bag,
    Stash,
    Equipped,
}

impl ItemLocation {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bag => "bag",
            Self::Stash => "stash",
            Self::Equipped => "equipped",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "stash" => Self::Stash,
            "equipped" => Self::Equipped,
            _ => Self::Bag,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurrencySource {
    KillDrop,
    EventBonus,
    BossDrop,
    ShopBuy,
    ShopSell,
    BankDeposit,
    BankWithdraw,
    Extract,
    DeathPenalty,
    Repair,
    MarketSale,
    MarketPurchase,
    Trade,
    SupplyCrate,
    StashUpgrade,
    AdminGrant,
}

impl CurrencySource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::KillDrop => "kill_drop",
            Self::EventBonus => "event_bonus",
            Self::BossDrop => "boss_drop",
            Self::ShopBuy => "shop_buy",
            Self::ShopSell => "shop_sell",
            Self::BankDeposit => "bank_deposit",
            Self::BankWithdraw => "bank_withdraw",
            Self::Extract => "extract",
            Self::DeathPenalty => "death_penalty",
            Self::Repair => "repair",
            Self::MarketSale => "market_sale",
            Self::MarketPurchase => "market_purchase",
            Self::Trade => "trade",
            Self::SupplyCrate => "supply_crate",
            Self::StashUpgrade => "stash_upgrade",
            Self::AdminGrant => "admin_grant",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerWallet {
    pub account_id: AccountId,
    pub banked_cash: i64,
    pub carried_cash: i64,
    pub stash_slots: u32,
    pub updated_at: DateTime<Utc>,
}

impl PlayerWallet {
    pub fn default_for(account_id: AccountId, base_stash_slots: u32, now: DateTime<Utc>) -> Self {
        Self {
            account_id,
            banked_cash: 250,
            carried_cash: 0,
            stash_slots: base_stash_slots,
            updated_at: now,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerItem {
    pub instance_id: Uuid,
    pub account_id: AccountId,
    pub item_id: String,
    pub quantity: u32,
    pub location: ItemLocation,
    pub durability: i32,
    pub max_durability: i32,
    pub mods: Vec<String>,
    pub equipped_slot: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketListing {
    pub listing_id: Uuid,
    pub seller_account_id: AccountId,
    pub item_instance_id: Uuid,
    pub item_id: String,
    pub quantity: u32,
    pub price_cash: i64,
    pub created_at: DateTime<Utc>,
    pub sold_at: Option<DateTime<Utc>>,
    pub buyer_account_id: Option<AccountId>,
    pub cancelled_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradeOffer {
    pub trade_id: Uuid,
    pub from_account_id: AccountId,
    pub to_account_id: AccountId,
    pub offered_cash: i64,
    pub requested_cash: i64,
    pub offered_item_instance_id: Option<Uuid>,
    pub requested_item_instance_id: Option<Uuid>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeathPenaltyOutcome {
    pub mode: DeathPenaltyMode,
    pub carried_cash_lost: i64,
    pub banked_repair_fee: i64,
    pub bag_items_lost: Vec<(String, u32)>,
    pub durability_lost: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractOutcome {
    pub cash_banked: i64,
    pub items_stashed: u32,
    pub new_banked_cash: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EconomyOverview {
    pub wallets_count: i64,
    pub total_banked_cash: i64,
    pub total_carried_cash: i64,
    pub total_items: i64,
    pub open_market_listings: i64,
    pub pending_trades: i64,
}

/// Computes the escalating banked-cash price for the next stash-slot upgrade tier.
pub fn stash_upgrade_cost(
    current_slots: u32,
    base_slots: u32,
    step: u32,
    base_cost: i64,
) -> i64 {
    let tiers_bought = current_slots.saturating_sub(base_slots) / step.max(1);
    (base_cost.max(0) as f64 * 1.5_f64.powi(tiers_bought as i32)).round() as i64
}

/// Computes carried cash awarded for eliminating an infected entity in a quarantine sector.
pub fn calculate_kill_cash(
    archetype_xp: u64,
    headshot: bool,
    loot_multiplier: f32,
    event_multiplier: f32,
    is_boss: bool,
) -> i64 {
    let base = (archetype_xp as f32 * 0.45).max(5.0);
    let hs_bonus = if headshot { 1.25 } else { 1.0 };
    let boss_bonus = if is_boss { 3.5 } else { 1.0 };
    let total = base * hs_bonus * boss_bonus * loot_multiplier.max(0.1) * event_multiplier.max(0.1);
    total.round().max(1.0) as i64
}

/// Rolls an optional item loot drop from `items.toml` respecting sector tier and weights.
pub fn roll_loot_drop(
    items: &HashMap<String, ItemDefinition>,
    sector_tier: u32,
    is_boss: bool,
    drop_chance: f32,
) -> Option<(String, u32)> {
    let mut rng = rand::thread_rng();
    let effective_chance = if is_boss { 1.0 } else { drop_chance.clamp(0.0, 1.0) };
    if rng.gen::<f32>() > effective_chance {
        return None;
    }

    let pool: Vec<&ItemDefinition> = items
        .values()
        .filter(|def| {
            def.loot_weight > 0
                && def.min_sector_tier <= sector_tier
                && (!is_boss || def.min_sector_tier >= sector_tier.saturating_sub(1))
        })
        .collect();
    if pool.is_empty() {
        return None;
    }

    let total_weight: u32 = pool.iter().map(|i| i.loot_weight).sum();
    if total_weight == 0 {
        return None;
    }
    let mut pick = rng.gen_range(0..total_weight);
    for item in pool {
        if pick < item.loot_weight {
            let qty = if item.category == ItemCategory::Loot && is_boss {
                2
            } else {
                1
            };
            return Some((item.id.clone(), qty));
        }
        pick -= item.loot_weight;
    }
    None
}

/// Calculates percentage-based Tarkov-lite loss (or repair-only fee) on death.
pub fn compute_death_loss(
    mode: DeathPenaltyMode,
    carried_cash: i64,
    carried_loss_pct: f32,
    bag_items: &[PlayerItem],
    bag_loss_pct: f32,
    repair_fee_flat: i64,
) -> (i64, i64, Vec<(Uuid, String, u32)>) {
    match mode {
        DeathPenaltyMode::RepairFeeOnly => {
            (0, repair_fee_flat.max(0), Vec::new())
        }
        DeathPenaltyMode::CarriedPercent => {
            let cash_pct = carried_loss_pct.clamp(0.0, 1.0);
            let item_pct = bag_loss_pct.clamp(0.0, 1.0);
            let cash_lost = ((carried_cash.max(0) as f32) * cash_pct).round() as i64;
            let mut rng = rand::thread_rng();
            let mut lost_items = Vec::new();
            for item in bag_items {
                if item.location != ItemLocation::Bag {
                    continue;
                }
                if item.quantity > 1 {
                    let qty_lost = ((item.quantity as f32) * item_pct).round() as u32;
                    if qty_lost > 0 {
                        lost_items.push((item.instance_id, item.item_id.clone(), qty_lost.min(item.quantity)));
                    }
                } else if rng.gen::<f32>() < item_pct {
                    lost_items.push((item.instance_id, item.item_id.clone(), 1));
                }
            }
            (cash_lost.min(carried_cash.max(0)), 0, lost_items)
        }
    }
}

/// Unified loadout resolver: merges rank modifiers (staff-excluded), equipped gear items
/// (durability > 0), and weapon attachments into a single `EffectiveLoadoutStats` passed to
/// `zs-zombie`. Also returns total bag slots and weapon damage multiplier.
#[derive(Debug, Clone)]
pub struct CombinedLoadout {
    pub stats: EffectiveLoadoutStats,
    pub bag_slots: u32,
    pub weapon_damage_multiplier: f32,
    pub equipped_weapons: Vec<String>,
}

pub fn resolve_combined_loadout(
    rank_loadout: &EffectiveLoadoutStats,
    owned_items: &[PlayerItem],
    catalog: &HashMap<String, ItemDefinition>,
    base_bag_slots: u32,
    unlocked_inventory_weapons: &[String],
) -> CombinedLoadout {
    let mut max_hp_bonus = rank_loadout.max_hp_bonus;
    let mut damage_resistance = rank_loadout.damage_resistance;
    let mut move_speed_multiplier = rank_loadout.move_speed_multiplier;
    let mut bag_slots = base_bag_slots;
    let mut weapon_damage_multiplier = 1.0_f32;
    let mut starting_weapon = rank_loadout.starting_weapon.clone();
    let mut source_ranks = rank_loadout.source_ranks.clone();

    let mut equipped_weapons: Vec<String> = unlocked_inventory_weapons.to_vec();
    for gw in &rank_loadout.granted_weapons {
        if !equipped_weapons.contains(gw) {
            equipped_weapons.push(gw.clone());
        }
    }

    for item in owned_items {
        if item.location != ItemLocation::Equipped {
            continue;
        }
        // Broken gear (durability == 0 on degradable items) grants no bonus until repaired.
        if item.max_durability > 0 && item.durability <= 0 {
            continue;
        }
        let Some(def) = catalog.get(&item.item_id) else {
            continue;
        };
        let m = &def.modifiers;
        max_hp_bonus += m.max_hp_bonus;
        damage_resistance += m.damage_resistance;
        if (m.move_speed_multiplier - 1.0).abs() > f32::EPSILON {
            move_speed_multiplier *= m.move_speed_multiplier;
        }
        bag_slots = bag_slots.saturating_add(m.bag_slots_bonus);
        if (m.weapon_damage_multiplier - 1.0).abs() > f32::EPSILON {
            weapon_damage_multiplier *= m.weapon_damage_multiplier;
        }
        if let Some(wid) = &def.weapon_id {
            if !equipped_weapons.contains(wid) {
                equipped_weapons.push(wid.clone());
            }
            if item.equipped_slot.as_deref() == Some("primary") {
                starting_weapon = wid.clone();
            }
        }
        source_ranks.push(format!("gear:{}", def.id));

        for mod_id in &item.mods {
            if let Some(mod_def) = catalog.get(mod_id) {
                let mm = &mod_def.modifiers;
                max_hp_bonus += mm.max_hp_bonus;
                damage_resistance += mm.damage_resistance;
                if (mm.move_speed_multiplier - 1.0).abs() > f32::EPSILON {
                    move_speed_multiplier *= mm.move_speed_multiplier;
                }
                if (mm.weapon_damage_multiplier - 1.0).abs() > f32::EPSILON {
                    weapon_damage_multiplier *= mm.weapon_damage_multiplier;
                }
            }
        }
    }

    let clamped_bonus = max_hp_bonus.clamp(0.0, MAX_RANK_HP_BONUS + 60.0);
    let clamped_res = damage_resistance.clamp(0.0, MAX_RANK_DAMAGE_RESISTANCE + 0.15);
    let clamped_speed = move_speed_multiplier.clamp(MIN_RANK_MOVE_SPEED, MAX_RANK_MOVE_SPEED);
    let clamped_dmg_mult = weapon_damage_multiplier.clamp(0.5, 2.0);

    CombinedLoadout {
        stats: EffectiveLoadoutStats {
            max_hp: (zs_core::BASE_PLAYER_MAX_HP + clamped_bonus).round(),
            max_hp_bonus: clamped_bonus,
            damage_resistance: clamped_res,
            move_speed_multiplier: clamped_speed,
            starting_weapon,
            granted_weapons: equipped_weapons.clone(),
            source_ranks,
        },
        bag_slots,
        weapon_damage_multiplier: clamped_dmg_mult,
        equipped_weapons,
    }
}
