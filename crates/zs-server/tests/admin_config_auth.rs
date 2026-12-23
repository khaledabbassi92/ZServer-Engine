//! Integration tests for `admin.toml` initial OVERSEER provisioning and login flow.
//! Drives the real `AdminConfig`, `GameServerHost`, Axum router, Argon2 hashing, and
//! file-backed SQLite store across simulated server restarts.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;
use zs_core::{AdminAccountConfig, AdminConfig, ContentPack, CoreError, ServerConfig};
use zs_network::{build_router, AdminProvisionOutcome, GameServerHost};
use zs_persistence::{hash_password, PlatformStore, SqliteStore};

struct Rig {
    host: Arc<GameServerHost>,
    store: Arc<SqliteStore>,
    app: Router,
    db_path: PathBuf,
    cleanup_db: bool,
}

impl Drop for Rig {
    fn drop(&mut self) {
        if self.cleanup_db {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", self.db_path.display()));
            }
        }
    }
}

async fn open_rig(db_path: PathBuf, cleanup_db: bool) -> Rig {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let content = ContentPack::load_from_dir(root.join("config/content")).unwrap();
    let url = format!("sqlite://{}?mode=rwc", db_path.display());
    let store = Arc::new(SqliteStore::connect(&url, 4).await.unwrap());
    let host = GameServerHost::new(ServerConfig::default(), content, store.clone()).unwrap();
    let app = build_router(host.clone());
    Rig {
        host,
        store,
        app,
        db_path,
        cleanup_db,
    }
}

async fn temp_rig() -> Rig {
    let db_path = std::env::temp_dir().join(format!("zs-admin-auth-{}.db", Uuid::new_v4()));
    open_rig(db_path, true).await
}

async fn call(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut req = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let body = match body {
        Some(b) => {
            req = req.header("content-type", "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
        .await
        .unwrap();
    let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, parsed)
}

fn temp_admin_toml(content: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("zs-admin-cfg-{}.toml", Uuid::new_v4()));
    std::fs::write(&p, content).unwrap();
    p
}

#[tokio::test]
async fn provisions_initial_overseer_from_admin_toml_and_authenticates_over_http() {
    let r = temp_rig().await;
    assert!(r.host.bootstrap_state().await.unwrap().is_open());

    let pw = format!("InitAdmin#{}", Uuid::new_v4().simple());
    let toml_path = temp_admin_toml(&format!(
        r#"[admin]
enabled = true
username = "ops_admin"
display_name = "Ops Admin"
password_env = ""
password_hash = ""
password = "{pw}"
role_id = "OVERSEER"
default_rank_id = "RECON-ASSET"
"#
    ));
    let cfg = AdminConfig::load_from_file(&toml_path).unwrap();
    let _ = std::fs::remove_file(&toml_path);

    let outcome = r
        .host
        .provision_initial_admin_from_config(&cfg)
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        AdminProvisionOutcome::Provisioned { ref username, .. } if username == "ops_admin"
    ));

    // Bootstrap is now permanently closed.
    let bs = r.host.bootstrap_state().await.unwrap();
    assert!(!bs.is_open());
    assert!(bs.claim_recorded);
    assert_eq!(bs.active_holders, 1);

    // Password is stored strictly as an Argon2 hash, never plaintext.
    let acct = r
        .store
        .get_account_by_username("ops_admin")
        .await
        .unwrap()
        .expect("provisioned account must exist");
    assert!(acct.password_hash.starts_with("$argon2"));
    assert!(!acct.password_hash.contains(&pw));

    let profile = r.store.get_profile(acct.id).await.unwrap().unwrap();
    assert_eq!(profile.display_name, "Ops Admin");

    // Existing DB-backed /api/v1/auth/login accepts the provisioned credentials.
    let (st, login_body) = call(
        &r.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({"username": "ops_admin", "password": pw})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{login_body}");
    let token = login_body["token"].as_str().unwrap().to_string();
    let staff_roles = login_body["card"]["identity"]["staff_roles"]
        .as_array()
        .unwrap();
    assert!(staff_roles
        .iter()
        .any(|role| role["rank_id"] == "OVERSEER"));

    // Existing staff verification and admin overview accept the session token.
    let (st, verify_body) = call(
        &r.app,
        "POST",
        "/api/v1/admin/verify-staff",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{verify_body}");
    assert_eq!(verify_body["authorized"], true);

    let (st, overview_body) = call(
        &r.app,
        "GET",
        "/api/v1/admin/overview",
        Some(&token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{overview_body}");

    // One-time web bootstrap endpoint must now reject further claims.
    let (st, _) = call(
        &r.app,
        "POST",
        "/api/v1/auth/bootstrap-overseer",
        None,
        Some(json!({"username": "attacker", "password": "OtherPassword#99"})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn rejects_wrong_password_and_preserves_player_auth() {
    let r = temp_rig().await;
    let pw = format!("AdminPass#{}", Uuid::new_v4().simple());
    let cfg = AdminConfig {
        admin: AdminAccountConfig {
            enabled: true,
            username: "root_ops".into(),
            display_name: "root_ops".into(),
            password_env: String::new(),
            password_hash: String::new(),
            password: pw,
            role_id: "OVERSEER".into(),
            default_rank_id: "RECON-ASSET".into(),
        },
    };
    r.host
        .provision_initial_admin_from_config(&cfg)
        .await
        .unwrap();

    // Incorrect password fails cleanly with 401.
    let (st, _) = call(
        &r.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({"username": "root_ops", "password": "wrong-password-123"})),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Normal player registration, login, and non-staff isolation remain intact.
    let player_pw = format!("PlayerPass#{}", Uuid::new_v4().simple());
    let (st, reg_body) = call(
        &r.app,
        "POST",
        "/api/v1/auth/register",
        None,
        Some(json!({"username": "regular_player", "password": player_pw})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{reg_body}");

    let (st, player_login) = call(
        &r.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({"username": "regular_player", "password": player_pw})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{player_login}");
    let player_token = player_login["token"].as_str().unwrap();

    let (st, _) = call(
        &r.app,
        "POST",
        "/api/v1/admin/verify-staff",
        Some(player_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn repeated_restarts_do_not_recreate_overwrite_or_reset_overseer() {
    let db_path = std::env::temp_dir().join(format!("zs-admin-restart-{}.db", Uuid::new_v4()));
    let pw_first = format!("FirstPass#{}", Uuid::new_v4().simple());
    let pw_second = format!("SecondPass#{}", Uuid::new_v4().simple());

    let (original_id, original_hash) = {
        let r1 = open_rig(db_path.clone(), false).await;
        let cfg1 = AdminConfig {
            admin: AdminAccountConfig {
                enabled: true,
                username: "initial_admin".into(),
                display_name: "Initial".into(),
                password_env: String::new(),
                password_hash: String::new(),
                password: pw_first.clone(),
                role_id: "OVERSEER".into(),
                default_rank_id: "RECON-ASSET".into(),
            },
        };
        let out1 = r1
            .host
            .provision_initial_admin_from_config(&cfg1)
            .await
            .unwrap();
        assert!(matches!(out1, AdminProvisionOutcome::Provisioned { .. }));

        let acct = r1
            .store
            .get_account_by_username("initial_admin")
            .await
            .unwrap()
            .unwrap();
        (acct.id, acct.password_hash)
    };

    // Simulate server restart against the same SQLite database with altered admin.toml.
    let r2 = open_rig(db_path, true).await;
    let cfg2 = AdminConfig {
        admin: AdminAccountConfig {
            enabled: true,
            username: "replacement_admin".into(),
            display_name: "Replacement".into(),
            password_env: String::new(),
            password_hash: String::new(),
            password: pw_second.clone(),
            role_id: "OVERSEER".into(),
            default_rank_id: "RECON-ASSET".into(),
        },
    };
    let out2 = r2
        .host
        .provision_initial_admin_from_config(&cfg2)
        .await
        .unwrap();
    assert_eq!(out2, AdminProvisionOutcome::AlreadyClaimed);

    // Also confirm calling with the SAME username & a new password does not reset it.
    let cfg3 = AdminConfig {
        admin: AdminAccountConfig {
            username: "initial_admin".into(),
            password: pw_second.clone(),
            ..cfg2.admin
        },
    };
    let out3 = r2
        .host
        .provision_initial_admin_from_config(&cfg3)
        .await
        .unwrap();
    assert_eq!(out3, AdminProvisionOutcome::AlreadyClaimed);

    // Replacement account was never created, and original account + hash are untouched.
    assert!(r2
        .store
        .get_account_by_username("replacement_admin")
        .await
        .unwrap()
        .is_none());
    let still_acct = r2
        .store
        .get_account_by_username("initial_admin")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(still_acct.id, original_id);
    assert_eq!(still_acct.password_hash, original_hash);

    // Original password still logs in; reset password is rejected.
    let (st, _) = call(
        &r2.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({"username": "initial_admin", "password": pw_first})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = call(
        &r2.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({"username": "initial_admin", "password": pw_second})),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn existing_overseer_from_web_bootstrap_blocks_admin_toml_provisioning() {
    let r = temp_rig().await;
    let web_pw = format!("WebOverseer#{}", Uuid::new_v4().simple());
    let (st, _) = call(
        &r.app,
        "POST",
        "/api/v1/auth/bootstrap-overseer",
        None,
        Some(json!({"username": "web_owner", "password": web_pw})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let cfg = AdminConfig {
        admin: AdminAccountConfig {
            enabled: true,
            username: "toml_owner".into(),
            display_name: "toml_owner".into(),
            password_env: String::new(),
            password_hash: String::new(),
            password: format!("TomlPass#{}", Uuid::new_v4().simple()),
            role_id: "OVERSEER".into(),
            default_rank_id: "RECON-ASSET".into(),
        },
    };
    let out = r
        .host
        .provision_initial_admin_from_config(&cfg)
        .await
        .unwrap();
    assert_eq!(out, AdminProvisionOutcome::AlreadyClaimed);
    assert!(r
        .store
        .get_account_by_username("toml_owner")
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn supports_env_var_and_argon2_hash_and_redacts_debug_output() {
    let r1 = temp_rig().await;
    let env_name = format!("AEGIS_TEST_ADMIN_PW_{}", Uuid::new_v4().simple());
    let env_pw = format!("EnvAdmin#{}", Uuid::new_v4().simple());
    std::env::set_var(&env_name, &env_pw);

    let cfg_env = AdminConfig {
        admin: AdminAccountConfig {
            enabled: true,
            username: "env_admin".into(),
            display_name: "Env Admin".into(),
            password_env: env_name.clone(),
            password_hash: String::new(),
            password: String::new(),
            role_id: "OVERSEER".into(),
            default_rank_id: "RECON-ASSET".into(),
        },
    };
    let out_env = r1
        .host
        .provision_initial_admin_from_config(&cfg_env)
        .await
        .unwrap();
    std::env::remove_var(&env_name);
    assert!(matches!(out_env, AdminProvisionOutcome::Provisioned { .. }));

    let (st, _) = call(
        &r1.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({"username": "env_admin", "password": env_pw})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Argon2 hash path
    let r2 = temp_rig().await;
    let hash_pw = format!("HashedAdmin#{}", Uuid::new_v4().simple());
    let prehashed = hash_password(&hash_pw).unwrap();
    let cfg_hash = AdminConfig {
        admin: AdminAccountConfig {
            enabled: true,
            username: "hash_admin".into(),
            display_name: "hash_admin".into(),
            password_env: String::new(),
            password_hash: prehashed.clone(),
            password: String::new(),
            role_id: "OVERSEER".into(),
            default_rank_id: "RECON-ASSET".into(),
        },
    };
    let debug_str = format!("{cfg_hash:?}");
    assert!(debug_str.contains("[REDACTED]"));
    assert!(!debug_str.contains(&prehashed));

    let out_hash = r2
        .host
        .provision_initial_admin_from_config(&cfg_hash)
        .await
        .unwrap();
    assert!(matches!(out_hash, AdminProvisionOutcome::Provisioned { .. }));

    let (st, _) = call(
        &r2.app,
        "POST",
        "/api/v1/auth/login",
        None,
        Some(json!({"username": "hash_admin", "password": hash_pw})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn handles_disabled_missing_credentials_and_invalid_config_safely() {
    let r = temp_rig().await;

    // Disabled config is a no-op.
    let disabled = AdminConfig::default();
    assert_eq!(
        r.host
            .provision_initial_admin_from_config(&disabled)
            .await
            .unwrap(),
        AdminProvisionOutcome::Disabled
    );
    assert!(r.host.bootstrap_state().await.unwrap().is_open());

    // Enabled without any password source is a safe no-op.
    let missing_pw = AdminConfig {
        admin: AdminAccountConfig {
            enabled: true,
            username: "pending_admin".into(),
            password_env: format!("UNSET_AEGIS_VAR_{}", Uuid::new_v4().simple()),
            ..AdminAccountConfig::default()
        },
    };
    assert_eq!(
        r.host
            .provision_initial_admin_from_config(&missing_pw)
            .await
            .unwrap(),
        AdminProvisionOutcome::NoCredentialsConfigured
    );
    assert!(r.host.bootstrap_state().await.unwrap().is_open());

    // Short password fails validation without claiming bootstrap.
    let short_pw = AdminConfig {
        admin: AdminAccountConfig {
            enabled: true,
            username: "short_admin".into(),
            password_env: String::new(),
            password: "short".into(),
            ..AdminAccountConfig::default()
        },
    };
    assert!(matches!(
        r.host.provision_initial_admin_from_config(&short_pw).await,
        Err(CoreError::Validation(_))
    ));
    assert!(r.host.bootstrap_state().await.unwrap().is_open());

    // Invalid username fails validation.
    let bad_user = AdminConfig {
        admin: AdminAccountConfig {
            enabled: true,
            username: "bad user".into(),
            password_env: String::new(),
            password: "ValidPassword#123".into(),
            ..AdminAccountConfig::default()
        },
    };
    assert!(r.host
        .provision_initial_admin_from_config(&bad_user)
        .await
        .is_err());

    // Non-Argon2 hash fails config validation.
    let bad_hash = AdminConfig {
        admin: AdminAccountConfig {
            enabled: true,
            username: "bad_hash_admin".into(),
            password_env: String::new(),
            password_hash: "not-an-argon2-hash".into(),
            ..AdminAccountConfig::default()
        },
    };
    assert!(matches!(
        r.host.provision_initial_admin_from_config(&bad_hash).await,
        Err(CoreError::Config(_))
    ));

    // Non-OVERSEER role_id is rejected for initial provisioning.
    let wrong_role = AdminConfig {
        admin: AdminAccountConfig {
            enabled: true,
            username: "wrong_role_admin".into(),
            password_env: String::new(),
            password: "ValidPassword#123".into(),
            role_id: "WATCH-OFFICER".into(),
            ..AdminAccountConfig::default()
        },
    };
    assert!(matches!(
        r.host
            .provision_initial_admin_from_config(&wrong_role)
            .await,
        Err(CoreError::Config(_))
    ));
    assert!(r.host.bootstrap_state().await.unwrap().is_open());
}
