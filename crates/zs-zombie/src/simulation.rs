use crate::hive_mind::HiveBlackboard;
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;
use zs_core::content::{ContentPack, WaveEventDefinition, ZombieArchetypeDef, ZombieTacticalRole};
use zs_core::{
    AccountId, CoreError, CoreResult, DifficultyPreset, Vec3, BASE_PLAYER_MAX_HP,
    DEFAULT_STARTING_WEAPON, MAX_RANK_DAMAGE_RESISTANCE, MAX_RANK_MOVE_SPEED, MIN_RANK_MOVE_SPEED,
};

fn default_one() -> f32 {
    1.0
}
fn default_extract_radius() -> f32 {
    8.0
}
fn default_true_bool() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WavePhase {
    Lobby,
    Intermission,
    ActiveWave,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerEntityState {
    pub account_id: AccountId,
    pub username: String,
    pub position: Vec3,
    pub aim_dir: Vec3,
    pub hp: f32,
    pub max_hp: f32,
    #[serde(default = "default_one")]
    pub move_speed_multiplier: f32,
    #[serde(default)]
    pub damage_resistance: f32,
    #[serde(default = "default_one")]
    pub weapon_damage_multiplier: f32,
    pub alive: bool,
    pub equipped_weapon: String,
    pub last_fire_ms: u64,
    pub level: u32,
    #[serde(default)]
    pub bio_filter_until_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupplyCrateState {
    pub crate_id: u64,
    pub position: Vec3,
    pub tier: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZombieEntityState {
    pub entity_id: u64,
    pub archetype_id: String,
    pub codename: String,
    pub role: ZombieTacticalRole,
    pub position: Vec3,
    pub hp: f32,
    pub max_hp: f32,
    pub move_speed: f32,
    pub attack_damage: f32,
    pub attack_range: f32,
    pub attack_cooldown_ms: u64,
    pub last_attack_ms: u64,
    pub armor_rating: f32,
    pub alert_radius: f32,
    pub xp_reward: u64,
    pub rallied: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FireIntent {
    pub shooter_id: AccountId,
    pub weapon_id: String,
    pub aim_dir: Vec3,
    pub target_entity_id: u64,
    pub claim_headshot: bool,
    pub client_seq: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CombatHitOutcome {
    pub shooter_id: AccountId,
    pub target_entity_id: u64,
    pub damage_dealt: f32,
    pub headshot: bool,
    pub killed: bool,
    pub archetype_id: String,
    pub archetype_xp: u64,
    pub mutation_xp_mult: f32,
    pub event_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldSnapshot {
    pub tick: u64,
    pub wave_number: u32,
    pub phase: WavePhase,
    pub phase_remaining_secs: f32,
    pub difficulty: DifficultyPreset,
    pub active_event: Option<WaveEventDefinition>,
    pub active_mutations: Vec<String>,
    pub alive_players: usize,
    pub alive_zombies: usize,
    pub pending_spawns: usize,
    pub players: Vec<PlayerEntityState>,
    pub zombies: Vec<ZombieEntityState>,
    #[serde(default)]
    pub safe_zone: bool,
    #[serde(default)]
    pub sector_tier: u32,
    #[serde(default = "default_one")]
    pub loot_multiplier: f32,
    #[serde(default)]
    pub supply_crates: Vec<SupplyCrateState>,
    #[serde(default = "default_true_bool")]
    pub open_sector_mode: bool,
    #[serde(default)]
    pub threat_level: u32,
    #[serde(default)]
    pub extract_zone: Vec3,
    #[serde(default = "default_extract_radius")]
    pub extract_radius: f32,
}

const ARENA_HALF_EXTENT: f32 = 30.0;
const ZOMBIE_SEPARATION_RADIUS: f32 = 1.15;

#[derive(Debug, Clone)]
pub struct TickEvents {
    pub wave_completed: Option<(u32, f32, Vec<AccountId>)>,
    pub wave_started: Option<(u32, Option<String>, Vec<String>)>,
    pub player_deaths: Vec<AccountId>,
    pub squad_wiped: Option<u32>,
}

pub struct ZombieWorld {
    pub tick: u64,
    pub sim_time_ms: u64,
    pub wave_number: u32,
    pub phase: WavePhase,
    pub phase_timer_secs: f32,
    pub difficulty: DifficultyPreset,
    pub enable_adaptation: bool,
    pub intermission_secs: f32,
    pub empty_lobby_grace_secs: f32,
    pub safe_zone: bool,
    pub sector_tier: u32,
    pub loot_multiplier: f32,
    pub bio_fog_dps: f32,
    pub supply_crates_enabled: bool,
    pub max_supply_crates: usize,
    pub supply_crate_spawn_interval_secs: f32,
    supply_crate_timer_secs: f32,
    pub supply_crates: HashMap<u64, SupplyCrateState>,
    next_crate_id: u64,
    pub open_sector_mode: bool,
    pub target_active_zombies: usize,
    pub respawn_interval_secs: f32,
    respawn_timer_secs: f32,
    pub surge_interval_secs: f32,
    surge_timer_secs: f32,
    pub threat_level: u32,
    pub extract_zone: Vec3,
    pub extract_radius: f32,
    empty_lobby_timer_secs: f32,
    pub players: HashMap<AccountId, PlayerEntityState>,
    pub zombies: HashMap<u64, ZombieEntityState>,
    pub pending_spawn_queue: Vec<String>,
    pub spawn_accumulator_secs: f32,
    pub active_event: Option<WaveEventDefinition>,
    pub hive: HiveBlackboard,
    next_entity_id: u64,
}

impl ZombieWorld {
    pub fn new(
        difficulty: DifficultyPreset,
        intermission_secs: u32,
        enable_adaptation: bool,
    ) -> Self {
        Self {
            tick: 0,
            sim_time_ms: 0,
            wave_number: 0,
            phase: WavePhase::Lobby,
            phase_timer_secs: 0.0,
            difficulty,
            enable_adaptation,
            intermission_secs: intermission_secs as f32,
            empty_lobby_grace_secs: 90.0,
            safe_zone: false,
            sector_tier: 1,
            loot_multiplier: 1.0,
            bio_fog_dps: 2.5,
            supply_crates_enabled: true,
            max_supply_crates: 3,
            supply_crate_spawn_interval_secs: 45.0,
            supply_crate_timer_secs: 15.0,
            supply_crates: HashMap::new(),
            next_crate_id: 1,
            open_sector_mode: true,
            target_active_zombies: 10,
            respawn_interval_secs: 6.0,
            respawn_timer_secs: 1.5,
            surge_interval_secs: 120.0,
            surge_timer_secs: 120.0,
            threat_level: 1,
            extract_zone: Vec3::new(22.0, 0.0, -22.0),
            extract_radius: 8.0,
            empty_lobby_timer_secs: 0.0,
            players: HashMap::new(),
            zombies: HashMap::new(),
            pending_spawn_queue: Vec::new(),
            spawn_accumulator_secs: 0.0,
            active_event: None,
            hive: HiveBlackboard::default(),
            next_entity_id: 1,
        }
    }

    pub fn reset_to_lobby(&mut self) {
        self.phase = WavePhase::Lobby;
        self.phase_timer_secs = 0.0;
        self.empty_lobby_timer_secs = 0.0;
        self.wave_number = 0;
        self.threat_level = 1;
        self.zombies.clear();
        self.pending_spawn_queue.clear();
        self.active_event = None;
        self.spawn_accumulator_secs = 0.0;
        self.hive.active_mutations.clear();
        self.hive.rally_points.clear();
        self.hive.telemetry.reset_wave();
    }

    pub fn upsert_player(&mut self, account_id: AccountId, username: String, level: u32) {
        self.empty_lobby_timer_secs = 0.0;
        self.players
            .entry(account_id)
            .and_modify(|p| {
                p.username = username.clone();
                p.level = level;
            })
            .or_insert_with(|| PlayerEntityState {
                account_id,
                username,
                position: Vec3::new(0.0, 0.0, 0.0),
                aim_dir: Vec3::new(0.0, 0.0, 1.0),
                hp: BASE_PLAYER_MAX_HP,
                max_hp: BASE_PLAYER_MAX_HP,
                move_speed_multiplier: 1.0,
                damage_resistance: 0.0,
                weapon_damage_multiplier: 1.0,
                alive: true,
                equipped_weapon: DEFAULT_STARTING_WEAPON.to_string(),
                last_fire_ms: 0,
                level,
                bio_filter_until_ms: 0,
            });
    }

    /// Applies resolved loadout parameters from the outer server layer.
    /// Keeps `zs-zombie` decoupled from ranks, permissions, or progression rules.
    pub fn apply_player_loadout(
        &mut self,
        account_id: AccountId,
        max_hp: f32,
        move_speed_multiplier: f32,
        damage_resistance: f32,
        starting_weapon: Option<&str>,
        preserve_hp_ratio: bool,
    ) {
        if let Some(p) = self.players.get_mut(&account_id) {
            let safe_max_hp = if max_hp.is_finite() && max_hp > 0.0 {
                max_hp.round()
            } else {
                BASE_PLAYER_MAX_HP
            };
            let prev_max = p.max_hp.max(1.0);
            let ratio = (p.hp / prev_max).clamp(0.0, 1.0);
            p.max_hp = safe_max_hp;
            if p.alive {
                p.hp = if preserve_hp_ratio {
                    (safe_max_hp * ratio).round().clamp(1.0, safe_max_hp)
                } else {
                    safe_max_hp
                };
            }
            p.move_speed_multiplier = if move_speed_multiplier.is_finite() {
                move_speed_multiplier.clamp(MIN_RANK_MOVE_SPEED, MAX_RANK_MOVE_SPEED)
            } else {
                1.0
            };
            p.damage_resistance = if damage_resistance.is_finite() {
                damage_resistance.clamp(0.0, MAX_RANK_DAMAGE_RESISTANCE + 0.15)
            } else {
                0.0
            };
            if let Some(sw) = starting_weapon {
                p.equipped_weapon = sw.to_string();
            }
        }
    }

    pub fn set_weapon_damage_multiplier(&mut self, account_id: AccountId, mult: f32) {
        if let Some(p) = self.players.get_mut(&account_id) {
            p.weapon_damage_multiplier = if mult.is_finite() {
                mult.clamp(0.5, 2.0)
            } else {
                1.0
            };
        }
    }

    pub fn heal_player(&mut self, account_id: AccountId, amount: f32) -> Option<f32> {
        let p = self.players.get_mut(&account_id)?;
        if !p.alive {
            return None;
        }
        let next = (p.hp + amount.max(0.0)).min(p.max_hp);
        p.hp = next;
        Some(next)
    }

    pub fn apply_bio_filter(&mut self, account_id: AccountId, duration_secs: u32) -> Option<u64> {
        let p = self.players.get_mut(&account_id)?;
        let dur_ms = (duration_secs as u64).saturating_mul(1000);
        let base = p.bio_filter_until_ms.max(self.sim_time_ms);
        p.bio_filter_until_ms = base.saturating_add(dur_ms);
        Some(p.bio_filter_until_ms)
    }

    pub fn spawn_supply_crate(&mut self, pos: Option<Vec3>) -> u64 {
        let id = self.next_crate_id;
        self.next_crate_id += 1;
        let position = pos.unwrap_or_else(|| {
            let mut rng = rand::thread_rng();
            let x = rng.gen_range(-18.0..18.0);
            let z = rng.gen_range(-18.0..18.0);
            Vec3::new(x, 0.0, z)
        });
        self.supply_crates.insert(
            id,
            SupplyCrateState {
                crate_id: id,
                position,
                tier: self.sector_tier,
            },
        );
        id
    }

    pub fn claim_supply_crate(
        &mut self,
        account_id: AccountId,
        crate_id: u64,
        max_distance: f32,
    ) -> CoreResult<SupplyCrateState> {
        let player_pos = self
            .players
            .get(&account_id)
            .filter(|p| p.alive)
            .map(|p| p.position)
            .ok_or_else(|| CoreError::Validation("must be alive in sector to claim crate".into()))?;
        let crate_pos = self
            .supply_crates
            .get(&crate_id)
            .map(|c| c.position)
            .ok_or_else(|| CoreError::NotFound(format!("supply crate #{crate_id} not found")))?;
        if max_distance > 0.0 && player_pos.distance_to(&crate_pos) > max_distance {
            return Err(CoreError::Validation(format!(
                "move closer to supply crate #{crate_id} (within {max_distance:.0}m)"
            )));
        }
        self.supply_crates
            .remove(&crate_id)
            .ok_or_else(|| CoreError::NotFound(format!("supply crate #{crate_id} already claimed")))
    }

    pub fn remove_player(&mut self, account_id: AccountId) {
        self.players.remove(&account_id);
        if self.players.is_empty() && self.phase != WavePhase::Lobby {
            // Preserve the active wave during the reconnect grace window instead of wiping immediately.
            self.empty_lobby_timer_secs = self.empty_lobby_grace_secs.max(0.0);
            if self.empty_lobby_timer_secs <= 0.0 {
                self.reset_to_lobby();
            }
        }
    }

    pub fn revive_player(&mut self, account_id: AccountId, spawn_pos: Vec3) -> bool {
        if let Some(p) = self.players.get_mut(&account_id) {
            p.alive = true;
            p.hp = p.max_hp;
            p.position = spawn_pos;
            return true;
        }
        false
    }

    pub fn update_player_movement(&mut self, account_id: AccountId, pos: Vec3, aim: Vec3) {
        if let Some(p) = self.players.get_mut(&account_id) {
            if p.alive && pos.x.is_finite() && pos.y.is_finite() && pos.z.is_finite() {
                let clamped = Vec3::new(
                    pos.x.clamp(-ARENA_HALF_EXTENT, ARENA_HALF_EXTENT),
                    pos.y.clamp(0.0, 8.0),
                    pos.z.clamp(-ARENA_HALF_EXTENT, ARENA_HALF_EXTENT),
                );
                // Enforce move_speed_multiplier on server movement step budget
                let speed_mult = p
                    .move_speed_multiplier
                    .clamp(MIN_RANK_MOVE_SPEED, MAX_RANK_MOVE_SPEED);
                let max_step = 12.0 * speed_mult;
                if p.position.distance_to(&clamped) <= max_step {
                    p.position = clamped;
                }
                p.aim_dir = aim.normalized();
            }
        }
    }

    /// Starts or advances immediately to the next wave.
    pub fn start_next_wave(&mut self, content: &ContentPack) -> (u32, Option<String>, Vec<String>) {
        self.wave_number += 1;
        self.phase = WavePhase::ActiveWave;
        self.phase_timer_secs = 0.0;

        // Revive downed players between waves at 75% HP
        for p in self.players.values_mut() {
            if !p.alive {
                p.alive = true;
                p.hp = (p.max_hp * 0.75).round();
            }
        }

        let alerts = if self.enable_adaptation && self.wave_number > 1 {
            self.hive.evaluate_wave_adaptation(&content.mutations)
        } else {
            Vec::new()
        };

        // Pick dynamic wave event if eligible
        self.active_event = pick_wave_event(self.wave_number, &content.waves.events);

        // Compute wave spawn budget
        let player_count = self.players.len().max(1) as u32;
        let base_budget = content.waves.base_budget
            + (self.wave_number * content.waves.budget_per_wave)
            + (player_count * content.waves.budget_per_player);
        let scaled_budget =
            ((base_budget as f32) * self.difficulty.spawn_budget_multiplier()).round() as u32;

        self.pending_spawn_queue = build_wave_roster(
            self.wave_number,
            scaled_budget,
            content,
            self.active_event.as_ref(),
        );

        let event_name = self.active_event.as_ref().map(|e| e.codename.clone());
        (self.wave_number, event_name, alerts)
    }

    pub fn spawn_zombie_by_id(
        &mut self,
        archetype_id: &str,
        pos: Vec3,
        content: &ContentPack,
    ) -> CoreResult<u64> {
        let def = content
            .zombies
            .get(archetype_id)
            .ok_or_else(|| CoreError::NotFound(format!("unknown zombie `{archetype_id}`")))?;
        Ok(self.spawn_zombie_from_def(def, pos))
    }

    fn spawn_zombie_from_def(&mut self, def: &ZombieArchetypeDef, pos: Vec3) -> u64 {
        let id = self.next_entity_id;
        self.next_entity_id += 1;

        let mut hp_mult = self.difficulty.hp_multiplier();
        let mut speed_mult = self.difficulty.speed_multiplier();
        for m in &self.hive.active_mutations {
            hp_mult *= m.hp_multiplier;
            speed_mult *= m.speed_multiplier;
        }
        // Gentle per-wave scaling layered beneath adaptive mutations & tactical roles
        let wave_hp_factor = 1.0 + (self.wave_number.saturating_sub(1) as f32 * 0.08);
        let max_hp = (def.base_hp * hp_mult * wave_hp_factor).round();

        self.zombies.insert(
            id,
            ZombieEntityState {
                entity_id: id,
                archetype_id: def.id.clone(),
                codename: def.codename.clone(),
                role: def.role,
                position: pos,
                hp: max_hp,
                max_hp,
                move_speed: def.move_speed * speed_mult,
                attack_damage: def.attack_damage * (0.9 + 0.1 * self.difficulty.hp_multiplier()),
                attack_range: def.attack_range,
                attack_cooldown_ms: def.attack_cooldown_ms,
                last_attack_ms: 0,
                armor_rating: def.armor_rating,
                alert_radius: def.alert_radius,
                xp_reward: def.xp_reward,
                rallied: false,
            },
        );
        id
    }

    /// Server-authoritative weapon validation and damage application.
    pub fn process_fire_intent(
        &mut self,
        intent: &FireIntent,
        content: &ContentPack,
    ) -> CoreResult<CombatHitOutcome> {
        self.process_fire_intent_with_access(intent, content, false)
    }

    /// Server-authoritative fire validation where the caller may indicate that an external
    /// loadout grant bypasses the weapon's level requirement.
    pub fn process_fire_intent_with_access(
        &mut self,
        intent: &FireIntent,
        content: &ContentPack,
        bypass_level_check: bool,
    ) -> CoreResult<CombatHitOutcome> {
        let weapon = content
            .weapons
            .get(&intent.weapon_id)
            .ok_or_else(|| CoreError::NotFound(format!("unknown weapon `{}`", intent.weapon_id)))?;

        let shooter_pos = {
            let shooter = self
                .players
                .get(&intent.shooter_id)
                .ok_or_else(|| CoreError::NotFound("shooter not active in world".into()))?;

            if !shooter.alive {
                return Err(CoreError::Validation("downed players cannot fire".into()));
            }
            if !bypass_level_check && shooter.level < weapon.unlock_level {
                return Err(CoreError::Forbidden(format!(
                    "weapon.unlock.level_{}",
                    weapon.unlock_level
                )));
            }
            // Server-side fire rate enforcement (with tiny 25ms jitter margin)
            if self.sim_time_ms.saturating_sub(shooter.last_fire_ms) + 25 < weapon.fire_interval_ms
            {
                return Err(CoreError::RateLimited(weapon.fire_interval_ms));
            }
            shooter.position
        };

        let target = self
            .zombies
            .get(&intent.target_entity_id)
            .ok_or_else(|| CoreError::NotFound("target zombie already eliminated".into()))?;

        let dist = shooter_pos.distance_to(&target.position);
        if dist > weapon.max_range {
            return Err(CoreError::Validation("target out of weapon range".into()));
        }

        // Validate aim alignment cone
        let to_target = target.position.sub(&shooter_pos).normalized();
        let aim = intent.aim_dir.normalized();
        let dot = to_target.x * aim.x + to_target.y * aim.y + to_target.z * aim.z;
        if dist > 2.5 && dot < 0.72 {
            return Err(CoreError::Validation(
                "shot vector outside target hit cone".into(),
            ));
        }

        // Consume fire cooldown only after target, range, and aim-cone checks succeed.
        if let Some(shooter) = self.players.get_mut(&intent.shooter_id) {
            shooter.last_fire_ms = self.sim_time_ms;
        }
        let target = self
            .zombies
            .get_mut(&intent.target_entity_id)
            .ok_or_else(|| CoreError::NotFound("target zombie already eliminated".into()))?;

        // Headshot validated by tight aim alignment
        let verified_headshot = intent.claim_headshot && dot >= 0.94;
        let hs_mult = if verified_headshot {
            weapon.headshot_multiplier
        } else {
            1.0
        };
        let armor_factor = 1.0 - target.armor_rating.clamp(0.0, 0.75);
        let mutation_res = self.hive.damage_resistance_multiplier(weapon.damage_type);
        let dmg_mult = self
            .players
            .get(&intent.shooter_id)
            .map(|p| p.weapon_damage_multiplier)
            .unwrap_or(1.0)
            .clamp(0.5, 2.0);
        let final_damage =
            (weapon.base_damage * hs_mult * armor_factor * mutation_res * dmg_mult).max(2.0);

        target.hp -= final_damage;
        let killed = target.hp <= 0.0;
        let archetype_id = target.archetype_id.clone();
        let archetype_xp = target.xp_reward;

        self.hive
            .telemetry
            .record_damage(weapon.damage_type, final_damage as f64);
        if killed {
            self.hive.telemetry.total_kills += 1;
            if verified_headshot {
                self.hive.telemetry.precision_kills += 1;
            }
            self.zombies.remove(&intent.target_entity_id);
        }

        Ok(CombatHitOutcome {
            shooter_id: intent.shooter_id,
            target_entity_id: intent.target_entity_id,
            damage_dealt: final_damage,
            headshot: verified_headshot,
            killed,
            archetype_id,
            archetype_xp,
            mutation_xp_mult: self.hive.active_xp_multiplier(),
            event_id: Uuid::now_v7(),
        })
    }

    /// Advances simulation by `dt_secs`.
    pub fn step(&mut self, dt_secs: f32, content: &ContentPack) -> TickEvents {
        self.tick += 1;
        self.sim_time_ms += (dt_secs * 1000.0).round() as u64;

        let mut events = TickEvents {
            wave_completed: None,
            wave_started: None,
            player_deaths: Vec::new(),
            squad_wiped: None,
        };

        if self.players.is_empty() {
            if self.phase != WavePhase::Lobby {
                self.empty_lobby_timer_secs -= dt_secs;
                if self.empty_lobby_timer_secs <= 0.0 {
                    self.reset_to_lobby();
                }
            }
            return events;
        }

        if self.phase == WavePhase::ActiveWave {
            let alive_positions: Vec<Vec3> = self
                .players
                .values()
                .filter(|p| p.alive)
                .map(|p| p.position)
                .collect();
            self.hive
                .telemetry
                .update_squad_movement(&alive_positions, dt_secs);
        }

        if self.safe_zone {
            self.phase = WavePhase::Lobby;
            self.phase_timer_secs = 0.0;
            self.zombies.clear();
            self.pending_spawn_queue.clear();
            return events;
        }

        match self.phase {
            WavePhase::Lobby => {
                if self.open_sector_mode {
                    self.phase = WavePhase::ActiveWave;
                    self.wave_number = self.wave_number.max(1);
                    self.threat_level = self.threat_level.max(1);
                    self.phase_timer_secs = 0.0;
                    self.respawn_timer_secs = 0.5;
                    self.surge_timer_secs = self.surge_interval_secs.max(30.0);
                    let seeded = self.enqueue_open_sector_patrol(content);
                    if seeded > 0 {
                        events.wave_started = Some((self.threat_level, None, Vec::new()));
                    }
                } else {
                    self.phase = WavePhase::Intermission;
                    self.phase_timer_secs = 3.0;
                }
            }
            WavePhase::Intermission => {
                if self.open_sector_mode {
                    self.phase = WavePhase::ActiveWave;
                    self.phase_timer_secs = 0.0;
                } else {
                    self.phase_timer_secs -= dt_secs;
                    if self.phase_timer_secs <= 0.0 {
                        let (w, ev, alerts) = self.start_next_wave(content);
                        events.wave_started = Some((w, ev, alerts));
                    }
                }
            }
            WavePhase::ActiveWave => {
                if self.open_sector_mode {
                    self.respawn_timer_secs -= dt_secs;
                    if self.respawn_timer_secs <= 0.0 {
                        self.enqueue_open_sector_patrol(content);
                        self.respawn_timer_secs = self.respawn_interval_secs.max(2.0);
                    }
                    self.surge_timer_secs -= dt_secs;
                    if self.surge_timer_secs <= 0.0 {
                        let survivors: Vec<AccountId> = self
                            .players
                            .values()
                            .filter(|p| p.alive)
                            .map(|p| p.account_id)
                            .collect();
                        let event_xp = self
                            .active_event
                            .as_ref()
                            .map(|e| e.xp_multiplier)
                            .unwrap_or(1.0);
                        if !survivors.is_empty() {
                            events.wave_completed = Some((self.threat_level, event_xp, survivors));
                        }
                        self.threat_level = self.threat_level.saturating_add(1);
                        self.wave_number = self.threat_level;
                        let alerts = if self.enable_adaptation {
                            self.hive.evaluate_wave_adaptation(&content.mutations)
                        } else {
                            Vec::new()
                        };
                        self.active_event =
                            pick_wave_event(self.threat_level, &content.waves.events);
                        self.enqueue_open_sector_surge(content);
                        events.wave_started = Some((
                            self.threat_level,
                            self.active_event.as_ref().map(|e| e.codename.clone()),
                            alerts,
                        ));
                        self.surge_timer_secs = self.surge_interval_secs.max(30.0);
                    }
                }

                self.tick_spawning(dt_secs, content);
                self.tick_zombie_ai_and_attacks(dt_secs, &mut events.player_deaths);

                // Periodic supply crate drops inside quarantine sectors.
                if self.supply_crates_enabled
                    && self.supply_crates.len() < self.max_supply_crates
                {
                    self.supply_crate_timer_secs -= dt_secs;
                    if self.supply_crate_timer_secs <= 0.0 {
                        self.spawn_supply_crate(None);
                        self.supply_crate_timer_secs = self.supply_crate_spawn_interval_secs.max(10.0);
                    }
                }

                // BIO_FOG environmental hazard mitigated by active BIO_FILTER buff.
                if self.bio_fog_dps > 0.0
                    && self
                        .active_event
                        .as_ref()
                        .map(|e| e.id == "BIO_FOG")
                        .unwrap_or(false)
                {
                    let sim_ms = self.sim_time_ms;
                    let dmg = self.bio_fog_dps * dt_secs;
                    for p in self.players.values_mut() {
                        if p.alive && p.bio_filter_until_ms <= sim_ms {
                            p.hp -= dmg;
                            if p.hp <= 0.0 {
                                p.hp = 0.0;
                                p.alive = false;
                                events.player_deaths.push(p.account_id);
                            }
                        }
                    }
                }

                if self.players.values().all(|p| !p.alive) {
                    if self.open_sector_mode {
                        let threat = self.threat_level;
                        events.squad_wiped = Some(threat);
                        self.threat_level = threat.saturating_sub(1).max(1);
                        self.wave_number = self.threat_level;
                        self.zombies.clear();
                        self.pending_spawn_queue.clear();
                        self.active_event = None;
                        self.respawn_timer_secs = 2.0;
                        self.surge_timer_secs = self.surge_interval_secs.max(30.0);
                        for p in self.players.values_mut() {
                            p.hp = p.max_hp;
                            p.alive = true;
                            p.position = Vec3::new(0.0, 0.0, 0.0);
                        }
                    } else {
                        let failed_wave = self.wave_number;
                        events.squad_wiped = Some(failed_wave);
                        self.wave_number = failed_wave.saturating_sub(1);
                        self.zombies.clear();
                        self.pending_spawn_queue.clear();
                        self.active_event = None;
                        self.phase = WavePhase::Intermission;
                        self.phase_timer_secs = self.intermission_secs;
                        for p in self.players.values_mut() {
                            p.hp = p.max_hp;
                            p.alive = true;
                        }
                    }
                } else if !self.open_sector_mode
                    && self.zombies.is_empty()
                    && self.pending_spawn_queue.is_empty()
                {
                    let event_xp = self
                        .active_event
                        .as_ref()
                        .map(|e| e.xp_multiplier)
                        .unwrap_or(1.0);
                    let survivors: Vec<AccountId> = self
                        .players
                        .values()
                        .filter(|p| p.alive)
                        .map(|p| p.account_id)
                        .collect();
                    events.wave_completed = Some((self.wave_number, event_xp, survivors));
                    self.phase = WavePhase::Intermission;
                    self.phase_timer_secs = self.intermission_secs;
                    self.active_event = None;
                }
            }
        }

        events
    }

    fn enqueue_open_sector_patrol(&mut self, content: &ContentPack) -> usize {
        let player_count = self.players.values().filter(|p| p.alive).count().max(1);
        let desired = (self.target_active_zombies + (player_count - 1) * 3)
            .min(content.waves.max_concurrent_zombies.max(1));
        let active_plus_pending = self.zombies.len() + self.pending_spawn_queue.len();
        if active_plus_pending >= desired {
            return 0;
        }
        let needed = (desired - active_plus_pending).min(6);
        let tier_wave = self
            .sector_tier
            .max(1)
            .saturating_add(self.threat_level.saturating_sub(1));
        let eligible: Vec<&ZombieArchetypeDef> = content
            .zombies
            .values()
            .filter(|z| z.role != ZombieTacticalRole::ApexBoss && z.min_wave <= tier_wave)
            .collect();
        let fallback: Vec<&ZombieArchetypeDef> = content
            .zombies
            .values()
            .filter(|z| z.role != ZombieTacticalRole::ApexBoss)
            .collect();
        let pool = if eligible.is_empty() { &fallback } else { &eligible };
        if pool.is_empty() {
            return 0;
        }
        let mut rng = rand::thread_rng();
        let mut queued = 0;
        for _ in 0..needed {
            let pick = pool[rng.gen_range(0..pool.len())];
            self.pending_spawn_queue.push(pick.id.clone());
            queued += 1;
        }
        queued
    }

    fn enqueue_open_sector_surge(&mut self, content: &ContentPack) {
        let mut rng = rand::thread_rng();
        let extra = (2 + self.sector_tier as usize).min(6);
        let tier_wave = self.sector_tier.max(1).saturating_add(self.threat_level);
        let eligible: Vec<&ZombieArchetypeDef> = content
            .zombies
            .values()
            .filter(|z| z.role != ZombieTacticalRole::ApexBoss && z.min_wave <= tier_wave)
            .collect();
        if !eligible.is_empty() {
            for _ in 0..extra {
                let pick = eligible[rng.gen_range(0..eligible.len())];
                self.pending_spawn_queue.push(pick.id.clone());
            }
        }
        let has_boss = self
            .zombies
            .values()
            .any(|z| z.role == ZombieTacticalRole::ApexBoss);
        if !has_boss && (self.sector_tier >= 2 || self.threat_level % 2 == 0) {
            if let Some(boss) = content
                .zombies
                .values()
                .find(|z| z.role == ZombieTacticalRole::ApexBoss)
            {
                self.pending_spawn_queue.push(boss.id.clone());
            }
        }
    }

    fn tick_spawning(&mut self, dt_secs: f32, content: &ContentPack) {
        if self.pending_spawn_queue.is_empty() {
            return;
        }
        let spawn_rate_mult = self
            .active_event
            .as_ref()
            .map(|e| e.spawn_rate_multiplier)
            .unwrap_or(1.0);
        self.spawn_accumulator_secs =
            (self.spawn_accumulator_secs + dt_secs * spawn_rate_mult).min(2.5);

        let interval = 0.85f32;
        let mut rng = rand::thread_rng();
        while self.spawn_accumulator_secs >= interval
            && !self.pending_spawn_queue.is_empty()
            && self.zombies.len() < content.waves.max_concurrent_zombies
        {
            self.spawn_accumulator_secs -= interval;
            if let Some(arch_id) = self.pending_spawn_queue.pop() {
                if let Some(def) = content.zombies.get(&arch_id) {
                    let angle = rng.gen_range(0.0..std::f32::consts::TAU);
                    let radius = rng.gen_range(18.0..28.0);
                    let pos = Vec3::new(
                        (self.hive.telemetry.squad_centroid.x + angle.cos() * radius)
                            .clamp(-ARENA_HALF_EXTENT, ARENA_HALF_EXTENT),
                        0.0,
                        (self.hive.telemetry.squad_centroid.z + angle.sin() * radius)
                            .clamp(-ARENA_HALF_EXTENT, ARENA_HALF_EXTENT),
                    );
                    self.spawn_zombie_from_def(def, pos);
                }
            }
        }
    }

    fn tick_zombie_ai_and_attacks(&mut self, dt_secs: f32, player_deaths: &mut Vec<AccountId>) {
        // Update Hive-Mind rally points from live Coordinator nodes
        self.hive.rally_points = self
            .zombies
            .values()
            .filter(|z| z.role == ZombieTacticalRole::Coordinator)
            .map(|z| z.position)
            .collect();

        let alive_players: Vec<(AccountId, Vec3)> = self
            .players
            .values()
            .filter(|p| p.alive)
            .map(|p| (p.account_id, p.position))
            .collect();

        if alive_players.is_empty() {
            return;
        }

        let sim_ms = self.sim_time_ms;
        let rally_points = self.hive.rally_points.clone();
        let existing_positions: Vec<(u64, Vec3)> = self
            .zombies
            .iter()
            .map(|(id, z)| (*id, z.position))
            .collect();

        for z in self.zombies.values_mut() {
            // Check coordinator rally aura
            z.rallied = rally_points
                .iter()
                .any(|rp| rp.distance_to(&z.position) <= 14.0);
            let speed_boost = if z.rallied { 1.2 } else { 1.0 };

            // Find nearest alive survivor
            let (target_id, target_pos) = alive_players
                .iter()
                .min_by(|a, b| {
                    a.1.distance_to(&z.position)
                        .partial_cmp(&b.1.distance_to(&z.position))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .copied()
                .unwrap();

            let tactical_goal =
                self.hive
                    .compute_tactical_target(z.position, z.role, target_pos, z.entity_id);
            let mut dir = tactical_goal.sub(&z.position);
            let dist_to_goal = dir.length();

            // Gentle crowding separation so zombies do not stack identically on one coordinate.
            let mut sep = Vec3::default();
            for &(other_id, other_pos) in &existing_positions {
                if other_id == z.entity_id {
                    continue;
                }
                let diff = z.position.sub(&other_pos);
                let d = diff.length();
                if d > 1e-4 && d < ZOMBIE_SEPARATION_RADIUS {
                    let push = (ZOMBIE_SEPARATION_RADIUS - d) / ZOMBIE_SEPARATION_RADIUS;
                    let n = diff.normalized();
                    sep.x += n.x * push;
                    sep.z += n.z * push;
                }
            }

            if dist_to_goal > 0.5 || sep.length() > 0.01 {
                if dist_to_goal > 0.5 {
                    let goal_dir = dir.normalized();
                    dir = Vec3::new(goal_dir.x + sep.x * 0.6, 0.0, goal_dir.z + sep.z * 0.6);
                } else {
                    dir = sep;
                }
                let step_vec = dir.normalized();
                let travel = z.move_speed * speed_boost * dt_secs;
                let step_len = if dist_to_goal > 0.5 {
                    travel.min(dist_to_goal)
                } else {
                    travel * 0.5
                };
                z.position.x = (z.position.x + step_vec.x * step_len)
                    .clamp(-ARENA_HALF_EXTENT, ARENA_HALF_EXTENT);
                z.position.z = (z.position.z + step_vec.z * step_len)
                    .clamp(-ARENA_HALF_EXTENT, ARENA_HALF_EXTENT);
            }

            let dist_to_player = z.position.distance_to(&target_pos);
            if dist_to_player <= z.attack_range
                && sim_ms.saturating_sub(z.last_attack_ms) >= z.attack_cooldown_ms
            {
                z.last_attack_ms = sim_ms;
                if let Some(player) = self.players.get_mut(&target_id) {
                    if !self.safe_zone {
                        let res = player
                            .damage_resistance
                            .clamp(0.0, MAX_RANK_DAMAGE_RESISTANCE + 0.15);
                        let incoming = (z.attack_damage * (1.0 - res)).max(1.0);
                        player.hp -= incoming;
                        if player.hp <= 0.0 && player.alive {
                            player.hp = 0.0;
                            player.alive = false;
                            player_deaths.push(target_id);
                        }
                    }
                }
            }
        }
    }

    pub fn snapshot(&self) -> WorldSnapshot {
        WorldSnapshot {
            tick: self.tick,
            wave_number: self.wave_number,
            phase: self.phase,
            phase_remaining_secs: self.phase_timer_secs.max(0.0),
            difficulty: self.difficulty,
            active_event: self.active_event.clone(),
            active_mutations: self
                .hive
                .active_mutations
                .iter()
                .map(|m| m.codename.clone())
                .collect(),
            alive_players: self.players.values().filter(|p| p.alive).count(),
            alive_zombies: self.zombies.len(),
            pending_spawns: self.pending_spawn_queue.len(),
            players: self.players.values().cloned().collect(),
            zombies: self.zombies.values().cloned().collect(),
            safe_zone: self.safe_zone,
            sector_tier: self.sector_tier,
            loot_multiplier: self.loot_multiplier,
            supply_crates: self.supply_crates.values().cloned().collect(),
            open_sector_mode: self.open_sector_mode,
            threat_level: self.threat_level,
            extract_zone: self.extract_zone,
            extract_radius: self.extract_radius,
        }
    }
}

fn pick_wave_event(wave: u32, events: &[WaveEventDefinition]) -> Option<WaveEventDefinition> {
    let eligible: Vec<&WaveEventDefinition> =
        events.iter().filter(|e| wave >= e.min_wave).collect();
    if eligible.is_empty() || wave % 2 == 1 {
        return None;
    }
    let mut rng = rand::thread_rng();
    let total_weight: u32 = eligible.iter().map(|e| e.weight).sum();
    if total_weight == 0 {
        return None;
    }
    let mut roll = rng.gen_range(0..total_weight);
    for ev in eligible {
        if roll < ev.weight {
            return Some(ev.clone());
        }
        roll -= ev.weight;
    }
    None
}

fn build_wave_roster(
    wave: u32,
    mut budget: u32,
    content: &ContentPack,
    event: Option<&WaveEventDefinition>,
) -> Vec<String> {
    let mut roster = Vec::new();
    let is_boss_wave = (content.waves.boss_wave_interval > 0
        && wave % content.waves.boss_wave_interval == 0)
        || event.map(|e| e.id == "ALPHA_HUNT").unwrap_or(false);

    if is_boss_wave {
        if let Some(boss) = content.zombies.get("APEX_STRAIN") {
            roster.push(boss.id.clone());
            budget = budget.saturating_sub(boss.spawn_cost / 2);
        }
    }

    let mut candidates: Vec<&ZombieArchetypeDef> = content
        .zombies
        .values()
        .filter(|z| z.min_wave <= wave && z.role != ZombieTacticalRole::ApexBoss)
        .collect();
    candidates.sort_by_key(|z| z.spawn_cost);

    if candidates.is_empty() {
        return roster;
    }

    let mut rng = rand::thread_rng();
    let event_id = event.map(|e| e.id.as_str());
    while budget >= candidates[0].spawn_cost && roster.len() < 160 {
        let affordable: Vec<&&ZombieArchetypeDef> = candidates
            .iter()
            .filter(|z| z.spawn_cost <= budget)
            .collect();
        if affordable.is_empty() {
            break;
        }
        let weights: Vec<u32> = affordable
            .iter()
            .map(|z| match event_id {
                Some("BLACKOUT_SURGE") if z.id == "STALKER" => 3,
                Some("BIO_FOG") if z.id == "BILE_CASTER" || z.id == "SYNAPSE_NODE" => 3,
                _ => 1,
            })
            .collect();
        let total_weight: u32 = weights.iter().sum();
        let mut roll = rng.gen_range(0..total_weight);
        let mut pick = affordable[0];
        for (idx, w) in weights.iter().enumerate() {
            if roll < *w {
                pick = affordable[idx];
                break;
            }
            roll -= *w;
        }
        roster.push(pick.id.clone());
        budget -= pick.spawn_cost;
    }

    roster
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn load_test_content() -> ContentPack {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let content_dir = manifest_dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("config/content");
        ContentPack::load_from_dir(content_dir).unwrap()
    }

    #[test]
    fn authoritative_combat_validates_range_and_kills_zombie() {
        let content = load_test_content();
        let mut world = ZombieWorld::new(DifficultyPreset::Hazard, 15, true);
        let pid = Uuid::new_v4();
        world.upsert_player(pid, "Scout01".into(), 10);
        world.sim_time_ms = 2000;

        let zid = world
            .spawn_zombie_by_id("DRONE", Vec3::new(0.0, 0.0, 10.0), &content)
            .unwrap();

        let hit = world
            .process_fire_intent(
                &FireIntent {
                    shooter_id: pid,
                    weapon_id: "M24_MARKSMAN".into(),
                    aim_dir: Vec3::new(0.0, 0.0, 1.0),
                    target_entity_id: zid,
                    claim_headshot: true,
                    client_seq: 1,
                },
                &content,
            )
            .unwrap();

        assert!(hit.headshot);
        assert!(hit.killed);
        assert!(world.zombies.is_empty());

        // Immediate second shot must be rate-limited by fire_interval_ms
        let zid2 = world
            .spawn_zombie_by_id("DRONE", Vec3::new(0.0, 0.0, 10.0), &content)
            .unwrap();
        let spam = world.process_fire_intent(
            &FireIntent {
                shooter_id: pid,
                weapon_id: "M24_MARKSMAN".into(),
                aim_dir: Vec3::new(0.0, 0.0, 1.0),
                target_entity_id: zid2,
                claim_headshot: false,
                client_seq: 2,
            },
            &content,
        );
        assert!(matches!(spam, Err(CoreError::RateLimited(_))));
    }

    #[test]
    fn flanking_coordinator_rally_camping_and_player_death() {
        let content = load_test_content();
        let mut world = ZombieWorld::new(DifficultyPreset::Hazard, 15, true);
        let pid = Uuid::new_v4();
        world.upsert_player(pid, "Frontliner".into(), 10);
        world.phase = WavePhase::ActiveWave;
        world.sim_time_ms = 5000;

        let node_id = world
            .spawn_zombie_by_id("SYNAPSE_NODE", Vec3::new(0.0, 0.0, 12.0), &content)
            .unwrap();
        let stalker_id = world
            .spawn_zombie_by_id("STALKER", Vec3::new(1.0, 0.0, 12.0), &content)
            .unwrap();

        let mut died = false;
        let mut rallied = false;
        for _ in 0..40 {
            let ev = world.step(0.5, &content);
            if world
                .zombies
                .get(&stalker_id)
                .map(|z| z.rallied)
                .unwrap_or(false)
            {
                rallied = true;
            }
            if !ev.player_deaths.is_empty() {
                died = true;
                assert!(ev.squad_wiped.is_some());
                break;
            }
        }
        assert!(!world.zombies.contains_key(&node_id) || rallied);
        assert!(rallied, "STALKER should be rallied by nearby SYNAPSE_NODE");
        assert!(
            died,
            "stationary player should eventually take lethal melee damage"
        );
        assert!(world.hive.telemetry.camping_index > 0.2);
    }

    #[test]
    fn empty_lobby_preserves_wave_during_grace_window() {
        let content = load_test_content();
        let mut world = ZombieWorld::new(DifficultyPreset::Hazard, 15, true);
        world.empty_lobby_grace_secs = 30.0;
        let pid = Uuid::new_v4();
        world.upsert_player(pid, "Solo".into(), 5);
        world.start_next_wave(&content);
        assert_eq!(world.wave_number, 1);
        assert_eq!(world.phase, WavePhase::ActiveWave);

        world.remove_player(pid);
        world.step(10.0, &content);
        assert_eq!(world.phase, WavePhase::ActiveWave);
        assert_eq!(world.wave_number, 1);

        world.upsert_player(pid, "Solo".into(), 5);
        world.step(0.5, &content);
        assert_eq!(world.phase, WavePhase::ActiveWave);

        // Once grace fully expires with no players, wave resets cleanly to Lobby wave 0.
        world.remove_player(pid);
        world.step(31.0, &content);
        assert_eq!(world.phase, WavePhase::Lobby);
        assert_eq!(world.wave_number, 0);
        assert!(world.zombies.is_empty());
        assert!(world.pending_spawn_queue.is_empty());
    }

    #[test]
    fn open_sector_maintains_roaming_pack_and_threat_surge() {
        let content = load_test_content();
        let mut world = ZombieWorld::new(DifficultyPreset::Hazard, 15, true);
        world.open_sector_mode = true;
        world.target_active_zombies = 4;
        world.respawn_interval_secs = 2.0;
        world.surge_interval_secs = 30.0;
        let pid = Uuid::new_v4();
        world.upsert_player(pid, "Scout".into(), 3);

        world.step(0.5, &content);
        assert_eq!(world.phase, WavePhase::ActiveWave);
        assert_eq!(world.threat_level, 1);
        assert!(!world.pending_spawn_queue.is_empty() || !world.zombies.is_empty());

        for _ in 0..8 {
            world.step(0.5, &content);
        }
        assert!(!world.zombies.is_empty());

        let ev = world.step(30.0, &content);
        assert!(ev.wave_started.is_some());
        assert!(world.threat_level >= 2);
    }

    #[test]
    fn missed_or_invalid_shot_does_not_consume_cooldown() {
        let content = load_test_content();
        let mut world = ZombieWorld::new(DifficultyPreset::Hazard, 15, true);
        let pid = Uuid::new_v4();
        world.upsert_player(pid, "Scout02".into(), 10);
        world.sim_time_ms = 2000;

        let miss = world.process_fire_intent(
            &FireIntent {
                shooter_id: pid,
                weapon_id: "M24_MARKSMAN".into(),
                aim_dir: Vec3::new(0.0, 0.0, 1.0),
                target_entity_id: 99999,
                claim_headshot: false,
                client_seq: 1,
            },
            &content,
        );
        assert!(matches!(miss, Err(CoreError::NotFound(_))));
        assert_eq!(world.players.get(&pid).unwrap().last_fire_ms, 0);
    }
}
