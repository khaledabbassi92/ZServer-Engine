use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use tokio::io::{AsyncBufReadExt, BufReader};
use tracing_subscriber::EnvFilter;
use zs_core::{validate_password_len, AdminConfig, ContentPack, ServerConfig};
use zs_network::{build_router, spawn_quic_listener, GameServerHost};
use zs_persistence::{hash_password, open_store};

mod demo;

async fn load_admin_config(host: &GameServerHost) -> anyhow::Result<()> {
    let admin_config_path = std::env::var("AEGIS_ADMIN_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("config/admin.toml"));

    if !admin_config_path.exists() {
        tracing::warn!(
            "admin config {} not found; website admin login disabled until configured",
            admin_config_path.display()
        );
        return Ok(());
    }

    let admin_cfg = AdminConfig::load_from_file(&admin_config_path)?;
    let enabled = admin_cfg.admin.enabled;
    let username = admin_cfg.admin.username.clone();
    let env_name = admin_cfg.admin.password_env.trim();
    let has_env = !env_name.is_empty()
        && std::env::var(env_name)
            .ok()
            .filter(|v| !v.is_empty())
            .is_some();
    let has_hash = !admin_cfg.admin.password_hash.trim().is_empty();
    let has_plain = !admin_cfg.admin.password.is_empty();

    host.set_admin_config(admin_cfg).await;

    if !enabled {
        tracing::info!(
            "independent website admin login disabled in {}",
            admin_config_path.display()
        );
    } else if has_env {
        tracing::info!(
            "independent website admin `{username}` loaded from {} (using env var password)",
            admin_config_path.display()
        );
    } else if has_hash {
        tracing::info!(
            "independent website admin `{username}` loaded from {} (using Argon2 password_hash)",
            admin_config_path.display()
        );
    } else if has_plain {
        tracing::warn!(
            "independent website admin `{username}` loaded from {} (using plaintext password; prefer password_env or password_hash in production)",
            admin_config_path.display()
        );
    } else {
        tracing::warn!(
            "independent website admin `{username}` enabled in {}, but no password source is configured (set AEGIS_ADMIN_PASSWORD, password_hash, or password)",
            admin_config_path.display()
        );
    }
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<ExitCode> {
    let args: Vec<String> = std::env::args().collect();

    if args.get(1).map(String::as_str) == Some("hash-password") {
        let Some(pw) = args.get(2) else {
            eprintln!("usage: zs-server hash-password <password>");
            return Ok(ExitCode::from(2));
        };
        validate_password_len(pw)?;
        let hash = hash_password(pw)?;
        println!("{hash}");
        return Ok(ExitCode::SUCCESS);
    }

    if args.get(1).map(String::as_str) == Some("demo") {
        let mut custom_db = None;
        let mut i = 2;
        while i < args.len() {
            if args[i] == "--db" {
                if let Some(p) = args.get(i + 1) {
                    custom_db = Some(PathBuf::from(p));
                    i += 2;
                    continue;
                }
            }
            i += 1;
        }
        return Ok(demo::run_demo(custom_db).await);
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn")),
        )
        .init();

    let config_path = std::env::var("AEGIS_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("config/server.toml"));

    let config = if config_path.exists() {
        ServerConfig::load_from_file(&config_path)?
    } else {
        tracing::warn!(
            "config file {} not found; using defaults",
            config_path.display()
        );
        ServerConfig::default()
    };

    let content = ContentPack::load_from_dir(&config.content_dir)?;
    tracing::info!(
        "loaded content pack: {} ranks, {} synergies, {} zombies, {} weapons",
        content.ranks.len(),
        content.synergies.len(),
        content.zombies.len(),
        content.weapons.len()
    );

    let store = open_store(&config.database).await?;
    let host = GameServerHost::new(config.clone(), content, store)?;
    host.startup_integrity_check().await?;
    load_admin_config(&host).await?;
    host.publish_heartbeat().await?;

    // Start QUIC multiplayer listener
    let quic_addr: SocketAddr = config.network.quic_bind.parse()?;
    spawn_quic_listener(quic_addr, host.clone()).await?;

    // Start authoritative simulation tick loop
    let sim_host = host.clone();
    let sim_handle = tokio::spawn(async move {
        sim_host.run_simulation_loop().await;
    });

    // Supervise the simulation: if it dies (panic) the server must not keep accepting players
    // into a world that no longer advances. Log it and shut down so a supervisor can restart us.
    let supervised_host = host.clone();
    let sim_watch = tokio::spawn(async move {
        if let Err(e) = sim_handle.await {
            tracing::error!("simulation loop terminated abnormally: {e}; shutting down");
            let _ = supervised_host.shutdown_tx.send(true);
        }
    });

    tokio::spawn(host.clone().run_maintenance_loop());

    // Start Axum HTTP/WebSocket listener
    let http_addr: SocketAddr = config.network.http_bind.parse()?;
    let app = build_router(host.clone());
    let listener = tokio::net::TcpListener::bind(http_addr).await?;
    tracing::info!(
        "HTTP/WebSocket control & gateway listening on http://{}",
        listener.local_addr()?
    );

    let mut shutdown_rx = host.shutdown_tx.subscribe();
    let server_task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.changed().await;
            })
            .await
    });

    // Interactive console loop (reads commands from stdin if attached)
    let console_host = host.clone();
    tokio::spawn(async move {
        let stdin = tokio::io::stdin();
        let mut lines = BufReader::new(stdin).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match console_host.run_console_command(trimmed).await {
                Ok(out) => {
                    for l in out.lines {
                        println!("{l}");
                    }
                }
                Err(e) => eprintln!("[CONSOLE ERROR] {e}"),
            }
        }
    });

    // Wait for Ctrl+C or /server shutdown --confirm
    let mut main_shutdown = host.shutdown_tx.subscribe();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("SIGINT received; shutting down gracefully");
            let _ = host.shutdown_tx.send(true);
        }
        _ = main_shutdown.changed() => {}
    }

    let _ = sim_watch.await;
    let _ = server_task.await;
    tracing::info!("Aegis Quarantine Server stopped cleanly.");
    Ok(ExitCode::SUCCESS)
}
