use crate::host::GameServerHost;
use crate::protocol::{ClientMessage, ServerMessage};
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Path, State, WebSocketUpgrade};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::mpsc;
use zs_commands::{CommandCaller, CommandSource, ServerControlBridge};
use zs_core::{AccountId, CoreError};
use zs_persistence::AdminSessionClaims;
use zs_ranks::is_staff_restricted_permission;

#[derive(Deserialize)]
pub struct AuthPayload {
    pub username: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct AuthResponse {
    pub token: String,
    pub card: zs_progression::PlayerCard,
}

#[derive(Deserialize)]
pub struct CommandPayload {
    pub command: String,
}

#[derive(Deserialize)]
pub struct EvaluateRankPayload {
    pub username: String,
    pub permission_node: String,
    pub server_id: Option<String>,
}

#[derive(Serialize)]
pub struct ErrorBody {
    pub error: String,
}

fn core_err_to_response(err: CoreError) -> Response {
    let status = match err {
        CoreError::Validation(_) => StatusCode::BAD_REQUEST,
        CoreError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
        CoreError::Forbidden(_) | CoreError::SecurityViolation(_) => StatusCode::FORBIDDEN,
        CoreError::NotFound(_) => StatusCode::NOT_FOUND,
        CoreError::Conflict(_) => StatusCode::CONFLICT,
        CoreError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (
        status,
        Json(ErrorBody {
            error: err.to_string(),
        }),
    )
        .into_response()
}

fn extract_client_key(headers: &HeaderMap) -> String {
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        if let Some(first) = xff.split(',').next().map(str::trim).filter(|s| !s.is_empty()) {
            return first.chars().take(64).collect();
        }
    }
    if let Some(real_ip) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()) {
        let trimmed = real_ip.trim();
        if !trimmed.is_empty() {
            return trimmed.chars().take(64).collect();
        }
    }
    "direct".to_string()
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    raw.strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

enum AdminOrPlayerCaller {
    ConfigAdmin(AdminSessionClaims),
    Player(AccountId, String),
}

async fn authenticate_bearer(
    host: &GameServerHost,
    headers: &HeaderMap,
) -> Result<(AccountId, String), Response> {
    let token = extract_bearer_token(headers).ok_or_else(|| {
        core_err_to_response(CoreError::Unauthorized(
            "missing Authorization Bearer token".into(),
        ))
    })?;
    host.verify_bearer_session(token)
        .await
        .map_err(core_err_to_response)
}

async fn authenticate_config_admin(
    host: &GameServerHost,
    headers: &HeaderMap,
) -> Result<AdminSessionClaims, Response> {
    let token = extract_bearer_token(headers).ok_or_else(|| {
        core_err_to_response(CoreError::Unauthorized(
            "missing Authorization Bearer token".into(),
        ))
    })?;
    host.verify_admin_bearer_session(token)
        .await
        .map_err(core_err_to_response)
}

async fn authenticate_admin_or_player(
    host: &GameServerHost,
    headers: &HeaderMap,
) -> Result<AdminOrPlayerCaller, Response> {
    let token = extract_bearer_token(headers).ok_or_else(|| {
        core_err_to_response(CoreError::Unauthorized(
            "missing Authorization Bearer token".into(),
        ))
    })?;
    if let Ok(admin) = host.verify_admin_bearer_session(token).await {
        return Ok(AdminOrPlayerCaller::ConfigAdmin(admin));
    }
    host.verify_bearer_session(token)
        .await
        .map(|(id, name)| AdminOrPlayerCaller::Player(id, name))
        .map_err(core_err_to_response)
}

pub fn build_router(host: Arc<GameServerHost>) -> Router {
    Router::new()
        .route("/health", get(health_handler))
        .route("/metrics", get(metrics_handler))
        .route("/api/v1/servers", get(list_servers_handler))
        .route("/api/v1/catalog", get(catalog_handler))
        .route("/api/v1/world", get(world_handler))
        .route(
            "/api/v1/auth/bootstrap-status",
            get(bootstrap_status_handler),
        )
        .route(
            "/api/v1/auth/bootstrap-overseer",
            post(bootstrap_overseer_handler),
        )
        .route("/api/v1/auth/register", post(register_handler))
        .route("/api/v1/auth/login", post(login_handler))
        .route("/api/v1/auth/me", get(me_handler))
        .route("/api/v1/players/{username}/card", get(player_card_handler))
        .route("/api/v1/ranks/evaluate", post(evaluate_rank_handler))
        .route("/api/v1/admin/login", post(admin_login_handler))
        .route("/api/v1/admin/me", get(admin_me_handler))
        .route("/api/v1/admin/overview", get(admin_overview_handler))
        .route("/api/v1/admin/command", post(admin_command_handler))
        .route("/api/v1/admin/verify-staff", post(verify_staff_handler))
        .route("/api/v1/admin/economy", get(admin_economy_handler))
        .route("/api/v1/me/wallet", get(me_wallet_handler))
        .route("/api/v1/me/items", get(me_items_handler))
        .route("/api/v1/me/trades", get(me_trades_handler))
        .route("/api/v1/market", get(market_list_handler))
        .route("/ws", get(ws_upgrade_handler))
        .with_state(host)
}

async fn health_handler(State(host): State<Arc<GameServerHost>>) -> impl IntoResponse {
    let snap = host.world.read().await.snapshot();
    let cfg = host.config.read().await;
    Json(serde_json::json!({
        "status": "ok",
        "server_id": cfg.server_id,
        "display_name": cfg.display_name,
        "mode": cfg.mode,
        "tick": snap.tick,
        "wave": snap.wave_number,
        "players": snap.players.len(),
        "zombies": snap.alive_zombies,
    }))
}

async fn metrics_handler(State(host): State<Arc<GameServerHost>>) -> impl IntoResponse {
    (
        StatusCode::OK,
        [("content-type", "text/plain; version=0.0.4")],
        host.metrics.render_prometheus(),
    )
}

async fn list_servers_handler(State(host): State<Arc<GameServerHost>>) -> Response {
    match host.store.list_server_instances().await {
        Ok(list) => Json(list).into_response(),
        Err(e) => core_err_to_response(e),
    }
}

async fn catalog_handler(State(host): State<Arc<GameServerHost>>) -> impl IntoResponse {
    let content = host.content.read().await;
    let mut zombies: Vec<_> = content.zombies.values().cloned().collect();
    zombies.sort_by_key(|z| z.min_wave);
    let mut weapons: Vec<_> = content.weapons.values().cloned().collect();
    weapons.sort_by_key(|w| w.unlock_level);

    let mut items: Vec<_> = content.items.values().cloned().collect();
    items.sort_by(|a, b| a.min_sector_tier.cmp(&b.min_sector_tier).then(a.id.cmp(&b.id)));
    let mut sectors: Vec<_> = content.sectors.values().cloned().collect();
    sectors.sort_by(|a, b| a.tier.cmp(&b.tier).then(a.id.cmp(&b.id)));

    Json(serde_json::json!({
        "ranks": content.ranks,
        "synergies": content.synergies,
        "zombies": zombies,
        "mutations": content.mutations,
        "weapons": weapons,
        "waves": content.waves,
        "items": items,
        "sectors": sectors,
    }))
}

async fn world_handler(State(host): State<Arc<GameServerHost>>) -> impl IntoResponse {
    let cfg = host.config.read().await;
    let world = host.world.read().await;
    let snapshot = world.snapshot();
    let dominant = world.hive.telemetry.dominant_damage_type();
    Json(serde_json::json!({
        "server_id": cfg.server_id,
        "display_name": cfg.display_name,
        "region": cfg.region,
        "mode": cfg.mode,
        "map_name": cfg.map_name,
        "tick_rate_hz": cfg.tick_rate_hz,
        "max_players": cfg.max_players,
        "global_xp_multiplier": cfg.gameplay.global_xp_multiplier,
        "sector": sector_json(&cfg.sector),
        "snapshot": snapshot,
        "hive_telemetry": {
            "camping_index": world.hive.telemetry.camping_index,
            "dominant_damage": dominant,
            "damage_by_type": world.hive.telemetry.damage_by_type,
            "total_damage": world.hive.telemetry.total_damage,
            "precision_kills": world.hive.telemetry.precision_kills,
            "total_kills": world.hive.telemetry.total_kills,
            "squad_centroid": world.hive.telemetry.squad_centroid,
            "rally_points": world.hive.rally_points,
            "last_alert_message": world.hive.last_alert_message,
        }
    }))
}

fn sector_json(sector: &zs_core::SectorConfig) -> serde_json::Value {
    serde_json::json!({
        "enabled": sector.enabled,
        "sector_preset_id": sector.sector_preset_id,
        "zone_kind": sector.zone_kind,
        "safe_zone": sector.enabled && sector.zone_kind == zs_core::ZoneKind::SafeZone,
        "sector_tier": sector.sector_tier,
        "loot_multiplier": sector.loot_multiplier,
        "loot_drop_chance": sector.loot_drop_chance,
        "death_penalty_mode": sector.death_penalty_mode,
        "death_carried_loss_pct": sector.death_carried_loss_pct,
        "death_bag_loss_pct": sector.death_bag_loss_pct,
        "base_bag_slots": sector.base_bag_slots,
        "base_stash_slots": sector.base_stash_slots,
        "repair_cost_per_point": sector.repair_cost_per_point,
        "market_fee_pct": sector.market_fee_pct,
        "entry_key_item_id": sector.entry_key_item_id,
        "supply_crates_enabled": sector.supply_crates_enabled,
        "allow_trade": sector.allow_trade,
        "allow_market": sector.allow_market,
        "max_weapon_mods": sector.max_weapon_mods,
        "bio_fog_dps": sector.bio_fog_dps,
        "bio_filter_duration_secs": sector.bio_filter_duration_secs,
        "loop_mode": sector.loop_mode,
        "open_sector_target_zombies": sector.open_sector_target_zombies,
        "extract_require_zone": sector.extract_require_zone,
        "extract_zone_x": sector.extract_zone_x,
        "extract_zone_z": sector.extract_zone_z,
        "extract_radius": sector.extract_radius,
    })
}

async fn bootstrap_status_handler(State(host): State<Arc<GameServerHost>>) -> Response {
    match host.bootstrap_state().await {
        Ok(state) => Json(serde_json::json!({
            // `has_overseer`: someone currently holds the rank (kept for existing clients).
            // `bootstrap_open`: the one-time claim can still be made. These differ once the claim
            // has been used, even if the Overseer was later revoked.
            "has_overseer": state.active_holders > 0,
            "bootstrap_open": state.is_open(),
            "server_id": host.server_id,
            "display_name": host.display_name,
        }))
        .into_response(),
        Err(e) => core_err_to_response(e),
    }
}

async fn bootstrap_overseer_handler(
    State(host): State<Arc<GameServerHost>>,
    headers: HeaderMap,
    Json(body): Json<AuthPayload>,
) -> Response {
    let client_key = format!("auth_bootstrap:{}", extract_client_key(&headers));
    if let Err(e) = host.check_rate_limit(&client_key, 1.0) {
        return core_err_to_response(e);
    }
    if body.password.len() < 8 {
        return core_err_to_response(CoreError::Validation(
            "password must be at least 8 characters".into(),
        ));
    }
    match host
        .register_overseer_bootstrap(&body.username, &body.password)
        .await
    {
        Ok((token, card)) => {
            (StatusCode::CREATED, Json(AuthResponse { token, card })).into_response()
        }
        Err(e) => core_err_to_response(e),
    }
}

async fn register_handler(
    State(host): State<Arc<GameServerHost>>,
    headers: HeaderMap,
    Json(body): Json<AuthPayload>,
) -> Response {
    let client_key = format!("auth_register:{}", extract_client_key(&headers));
    if let Err(e) = host.check_rate_limit(&client_key, 1.0) {
        return core_err_to_response(e);
    }
    match host.register_account(&body.username, &body.password).await {
        Ok((token, card)) => {
            (StatusCode::CREATED, Json(AuthResponse { token, card })).into_response()
        }
        Err(e) => core_err_to_response(e),
    }
}

async fn login_handler(
    State(host): State<Arc<GameServerHost>>,
    headers: HeaderMap,
    Json(body): Json<AuthPayload>,
) -> Response {
    let client_key = format!("auth_login:{}", extract_client_key(&headers));
    if let Err(e) = host.check_rate_limit(&client_key, 1.0) {
        return core_err_to_response(e);
    }
    match host.login_account(&body.username, &body.password).await {
        Ok((token, card)) => Json(AuthResponse { token, card }).into_response(),
        Err(e) => core_err_to_response(e),
    }
}

async fn me_handler(State(host): State<Arc<GameServerHost>>, headers: HeaderMap) -> Response {
    let (account_id, _) = match authenticate_bearer(&host, &headers).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match host.build_player_card(account_id).await {
        Ok(card) => {
            let assignments = host
                .store
                .list_player_ranks(account_id)
                .await
                .unwrap_or_default();
            let reg = host.ranks.read().await;
            let staff_priority =
                reg.highest_staff_priority(&assignments, Utc::now(), &host.server_id);
            Json(serde_json::json!({
                "card": card,
                "is_staff": staff_priority.is_some(),
                "staff_priority": staff_priority,
            }))
            .into_response()
        }
        Err(e) => core_err_to_response(e),
    }
}

async fn player_card_handler(
    State(host): State<Arc<GameServerHost>>,
    Path(username): Path<String>,
) -> Response {
    match host.store.get_account_by_username(&username).await {
        Ok(Some(acct)) => match host.build_player_card(acct.id).await {
            Ok(card) => Json(card).into_response(),
            Err(e) => core_err_to_response(e),
        },
        Ok(None) => core_err_to_response(CoreError::NotFound("player not found".into())),
        Err(e) => core_err_to_response(e),
    }
}

async fn evaluate_rank_handler(
    State(host): State<Arc<GameServerHost>>,
    headers: HeaderMap,
    Json(body): Json<EvaluateRankPayload>,
) -> Response {
    let caller = match authenticate_admin_or_player(&host, &headers).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    // Config admins have unlimited inspection access; players may evaluate only themselves unless
    // they hold `mod.inspect`.
    if let AdminOrPlayerCaller::Player(actor_id, actor_name) = caller {
        if !actor_name.eq_ignore_ascii_case(body.username.trim()) {
            if let Err(e) = host.require_permission(actor_id, "mod.inspect").await {
                return core_err_to_response(e);
            }
        }
    }
    let acct = match host.store.get_account_by_username(&body.username).await {
        Ok(Some(a)) => a,
        Ok(None) => {
            return core_err_to_response(CoreError::NotFound(format!(
                "operator `{}` not found",
                body.username
            )))
        }
        Err(e) => return core_err_to_response(e),
    };
    let assignments = match host.store.list_player_ranks(acct.id).await {
        Ok(a) => a,
        Err(e) => return core_err_to_response(e),
    };
    let target_server = body.server_id.as_deref().unwrap_or(&host.server_id);
    let now = Utc::now();
    let reg = host.ranks.read().await;
    let allowed = reg.has_permission(&assignments, &body.permission_node, now, target_server);
    let active_ranks: Vec<String> = reg
        .expand_active_ranks(&assignments, now, target_server)
        .into_iter()
        .map(|r| r.id.clone())
        .collect();
    let staff_restricted = is_staff_restricted_permission(&body.permission_node);
    let effective_loadout = reg.resolve_gameplay_loadout(&assignments, now, target_server);

    Json(serde_json::json!({
        "username": acct.username,
        "server_id": target_server,
        "permission_node": body.permission_node,
        "allowed": allowed,
        "staff_restricted": staff_restricted,
        "active_ranks": active_ranks,
        "effective_loadout": effective_loadout,
    }))
    .into_response()
}

async fn admin_login_handler(
    State(host): State<Arc<GameServerHost>>,
    Json(body): Json<AuthPayload>,
) -> Response {
    match host
        .login_admin_from_config(&body.username, &body.password)
        .await
    {
        Ok((token, admin)) => Json(serde_json::json!({
            "token": token,
            "admin": admin,
        }))
        .into_response(),
        Err(e) => core_err_to_response(e),
    }
}

async fn admin_me_handler(
    State(host): State<Arc<GameServerHost>>,
    headers: HeaderMap,
) -> Response {
    let claims = match authenticate_config_admin(&host, &headers).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    Json(serde_json::json!({
        "authenticated": true,
        "is_staff": true,
        "staff_priority": 1000,
        "admin": {
            "username": claims.username,
            "display_name": claims.display_name,
            "role_id": claims.role_id,
            "expires_at": claims.expires_at,
            "source": "admin_config",
        },
    }))
    .into_response()
}

async fn admin_overview_handler(
    State(host): State<Arc<GameServerHost>>,
    headers: HeaderMap,
) -> Response {
    let caller = match authenticate_admin_or_player(&host, &headers).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    // Config admins have unlimited overview access; game players still need `mod.inspect`.
    if let AdminOrPlayerCaller::Player(actor_id, _) = caller {
        if let Err(e) = host.require_permission(actor_id, "mod.inspect").await {
            return core_err_to_response(e);
        }
    }
    let accounts = match host.store.list_accounts(100).await {
        Ok(a) => a,
        Err(e) => return core_err_to_response(e),
    };
    let mut players = Vec::with_capacity(accounts.len());
    for acct in accounts {
        if let Ok(card) = host.build_player_card(acct.id).await {
            let punishments = host
                .store
                .list_punishments(acct.id, 10)
                .await
                .unwrap_or_default();
            let assignments = host
                .store
                .list_player_ranks(acct.id)
                .await
                .unwrap_or_default();
            let sector_cfg = host.config.read().await.sector.clone();
            let wallet = host
                .store
                .get_wallet(
                    acct.id,
                    sector_cfg.base_stash_slots,
                    sector_cfg.starting_banked_cash,
                )
                .await
                .ok();
            players.push(serde_json::json!({
                "card": card,
                "assignments": assignments,
                "punishments": punishments,
                "wallet": wallet,
                "last_seen_at": acct.last_seen_at,
                "created_at": acct.created_at,
            }));
        }
    }
    let command_audits = host
        .store
        .list_recent_command_audits(40)
        .await
        .unwrap_or_default();
    let servers = host.store.list_server_instances().await.unwrap_or_default();

    Json(serde_json::json!({
        "players": players,
        "command_audits": command_audits,
        "servers": servers,
    }))
    .into_response()
}

async fn admin_command_handler(
    State(host): State<Arc<GameServerHost>>,
    headers: HeaderMap,
    Json(body): Json<CommandPayload>,
) -> Response {
    let caller = match authenticate_admin_or_player(&host, &headers).await {
        Ok(AdminOrPlayerCaller::ConfigAdmin(admin)) => CommandCaller {
            account_id: None,
            label: format!("admin:{}", admin.username),
            source: CommandSource::Console,
        },
        Ok(AdminOrPlayerCaller::Player(account_id, username)) => {
            if let Err(e) = host.check_rate_limit(&format!("admin_cmd:{account_id}"), 1.0) {
                return core_err_to_response(e);
            }
            CommandCaller {
                account_id: Some(account_id),
                label: username,
                source: CommandSource::AdminApi,
            }
        }
        Err(resp) => return resp,
    };
    let bridge: Arc<dyn ServerControlBridge> = host.clone();
    match host
        .commands
        .dispatch(
            &caller,
            &body.command,
            host.store.clone(),
            host.ranks.clone(),
            host.progression.clone(),
            bridge,
        )
        .await
    {
        Ok(output) => Json(output).into_response(),
        Err(e) => core_err_to_response(e),
    }
}

async fn verify_staff_handler(
    State(host): State<Arc<GameServerHost>>,
    headers: HeaderMap,
) -> Response {
    let (account_id, username) = match authenticate_admin_or_player(&host, &headers).await {
        Ok(AdminOrPlayerCaller::ConfigAdmin(admin)) => {
            return Json(serde_json::json!({
                "authorized": true,
                "username": admin.username,
                "display_name": admin.display_name,
                "role_id": admin.role_id,
                "staff_priority": 1000,
                "source": "admin_config",
            }))
            .into_response();
        }
        Ok(AdminOrPlayerCaller::Player(id, name)) => (id, name),
        Err(resp) => return resp,
    };
    let assignments = host
        .store
        .list_player_ranks(account_id)
        .await
        .unwrap_or_default();
    let reg = host.ranks.read().await;
    let prio = reg.highest_staff_priority(&assignments, Utc::now(), &host.server_id);
    if let Some(p) = prio {
        Json(serde_json::json!({
            "authorized": true,
            "username": username,
            "staff_priority": p,
        }))
        .into_response()
    } else {
        core_err_to_response(CoreError::Forbidden("staff authority role required".into()))
    }
}

async fn me_wallet_handler(
    State(host): State<Arc<GameServerHost>>,
    headers: HeaderMap,
) -> Response {
    let (account_id, _) = match authenticate_bearer(&host, &headers).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let sector = host.config.read().await.sector.clone();
    let wallet = match host
        .store
        .get_wallet(
            account_id,
            sector.base_stash_slots,
            sector.starting_banked_cash,
        )
        .await
    {
        Ok(w) => w,
        Err(e) => return core_err_to_response(e),
    };
    let items = host
        .store
        .list_items(account_id, None)
        .await
        .unwrap_or_default();
    let bag_count = items
        .iter()
        .filter(|i| i.location == zs_progression::ItemLocation::Bag)
        .count();
    let stash_count = items
        .iter()
        .filter(|i| i.location == zs_progression::ItemLocation::Stash)
        .count();
    Json(serde_json::json!({
        "wallet": wallet,
        "bag_count": bag_count,
        "stash_count": stash_count,
        "sector": sector_json(&sector),
    }))
    .into_response()
}

async fn me_items_handler(
    State(host): State<Arc<GameServerHost>>,
    headers: HeaderMap,
) -> Response {
    let (account_id, _) = match authenticate_bearer(&host, &headers).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match host.store.list_items(account_id, None).await {
        Ok(items) => Json(serde_json::json!({ "items": items })).into_response(),
        Err(e) => core_err_to_response(e),
    }
}

async fn me_trades_handler(
    State(host): State<Arc<GameServerHost>>,
    headers: HeaderMap,
) -> Response {
    let (account_id, _) = match authenticate_bearer(&host, &headers).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match host.store.list_trade_offers(account_id).await {
        Ok(trades) => Json(serde_json::json!({ "trades": trades })).into_response(),
        Err(e) => core_err_to_response(e),
    }
}

async fn market_list_handler(State(host): State<Arc<GameServerHost>>) -> Response {
    match host.store.list_market_listings(50).await {
        Ok(listings) => Json(serde_json::json!({ "listings": listings })).into_response(),
        Err(e) => core_err_to_response(e),
    }
}

async fn admin_economy_handler(
    State(host): State<Arc<GameServerHost>>,
    headers: HeaderMap,
) -> Response {
    let caller = match authenticate_admin_or_player(&host, &headers).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if let AdminOrPlayerCaller::Player(actor_id, _) = caller {
        if let Err(e) = host.require_permission(actor_id, "mod.inspect").await {
            return core_err_to_response(e);
        }
    }
    let overview = match host.store.economy_overview().await {
        Ok(o) => o,
        Err(e) => return core_err_to_response(e),
    };
    let open_listings = host
        .store
        .list_market_listings(25)
        .await
        .unwrap_or_default();
    let sector = host.config.read().await.sector.clone();
    let mut sectors: Vec<_> = host.content.read().await.sectors.values().cloned().collect();
    sectors.sort_by(|a, b| a.tier.cmp(&b.tier).then(a.id.cmp(&b.id)));
    Json(serde_json::json!({
        "overview": overview,
        "open_listings": open_listings,
        "sector": sector_json(&sector),
        "sectors": sectors,
    }))
    .into_response()
}

async fn ws_upgrade_handler(
    ws: WebSocketUpgrade,
    State(host): State<Arc<GameServerHost>>,
) -> Response {
    ws.on_upgrade(move |socket| handle_ws_connection(socket, host))
}

async fn handle_ws_connection(socket: WebSocket, host: Arc<GameServerHost>) {
    let (mut ws_sender, mut ws_receiver) = socket.split();
    let (tx, mut rx) = mpsc::channel::<ServerMessage>(64);
    let mut bcast_rx = host.broadcast_tx.subscribe();

    // Wait for initial Authenticate message
    let (account_id, conn_id) = match ws_receiver.next().await {
        Some(Ok(Message::Text(txt))) => match serde_json::from_str::<ClientMessage>(&txt) {
            Ok(ClientMessage::Authenticate {
                token,
                client_version,
            }) => match host
                .authenticate_connection_session(&token, client_version, tx.clone())
                .await
            {
                Ok((id, cid, reply)) => {
                    let json = serde_json::to_string(&reply).unwrap_or_default();
                    if ws_sender.send(Message::Text(json.into())).await.is_err() {
                        host.disconnect_connection(id, cid).await;
                        return;
                    }
                    (id, cid)
                }
                Err(e) => {
                    let err = serde_json::to_string(&ServerMessage::Error {
                        message: e.to_string(),
                    })
                    .unwrap_or_default();
                    let _ = ws_sender.send(Message::Text(err.into())).await;
                    return;
                }
            },
            _ => {
                let err = serde_json::to_string(&ServerMessage::Error {
                    message: "first frame must be `authenticate`".into(),
                })
                .unwrap_or_default();
                let _ = ws_sender.send(Message::Text(err.into())).await;
                return;
            }
        },
        _ => return,
    };

    let writer_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                Some(msg) = rx.recv() => {
                    let kick = matches!(msg, ServerMessage::Kicked { .. });
                    let json = serde_json::to_string(&msg).unwrap_or_default();
                    if ws_sender.send(Message::Text(json.into())).await.is_err() || kick {
                        break;
                    }
                }
                res = bcast_rx.recv() => {
                    match res {
                        Ok(bmsg) => {
                            let json = serde_json::to_string(&bmsg).unwrap_or_default();
                            if ws_sender.send(Message::Text(json.into())).await.is_err() {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                            tracing::debug!(skipped, "WS broadcast lagged; resuming stream");
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                else => break,
            }
        }
    });

    while let Some(Ok(frame)) = ws_receiver.next().await {
        match frame {
            Message::Text(txt) => {
                if let Ok(cmsg) = serde_json::from_str::<ClientMessage>(&txt) {
                    if let Some(reply) = host.handle_client_message(account_id, cmsg).await {
                        if tx.send(reply).await.is_err() {
                            break;
                        }
                    }
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    host.disconnect_connection(account_id, conn_id).await;
    writer_task.abort();
}
