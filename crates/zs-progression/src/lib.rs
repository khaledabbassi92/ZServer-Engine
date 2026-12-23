pub mod anti_farm;
pub mod curve;
pub mod economy;
pub mod models;
pub mod service;

pub use anti_farm::AntiFarmTracker;
pub use curve::XpCurve;
pub use economy::{
    calculate_kill_cash, compute_death_loss, resolve_combined_loadout, roll_loot_drop,
    stash_upgrade_cost, CombinedLoadout, CurrencySource, DeathPenaltyOutcome, EconomyOverview,
    ExtractOutcome, ItemLocation, MarketListing, PlayerItem, PlayerWallet, TradeOffer,
};
pub use models::{
    PlayerCard, PlayerInventoryFoundation, PlayerStats, ProgressionSnapshot, XpAwardOutcome,
    XpSource,
};
pub use service::ProgressionEngine;
