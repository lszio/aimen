mod config;
mod core;
mod fpk;
mod gateway;
mod modules;
mod platform;

use crate::config::AppConfig;
use crate::core::{AppContext, ModuleRegistry};
use crate::modules::{
    desktop::DesktopModule, dokploy::DokployModule, env::EnvModule, harness::HarnessModule,
    herdr::HerdrModule,
};
use anyhow::Result;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config_path = parse_config_path();
    let mut cfg = AppConfig::load_or_default(&config_path)?;
    if let Ok(prefix) = std::env::var("AIMEN_GATEWAY_PREFIX") {
        cfg.server.gateway_prefix = prefix;
    }
    if let Ok(sock) = std::env::var("AIMEN_UNIX_SOCKET") {
        cfg.server.unix_socket = sock;
    }

    let plat = platform::resolve_platform(&cfg.server.platform);
    info!(
        "Aimen starting on platform: {} ({:?})",
        plat.display_name, plat.detected
    );

    let listen_addr = cfg.server.listen_addr.clone();
    let unix_socket = cfg.server.unix_socket.clone();

    let ctx = AppContext::new(config_path, cfg);

    let mut registry = ModuleRegistry::new();
    registry.register(HarnessModule);
    registry.register(HerdrModule);
    registry.register(EnvModule);
    registry.register(DokployModule);
    registry.register(DesktopModule);
    let registry = Arc::new(registry);

    for module in registry.modules() {
        if let Err(err) = module.start(&ctx).await {
            warn!("module `{}` start hook failed: {err}", module.id());
        }
    }

    let app = gateway::build_router(ctx.clone(), registry.clone());

    #[cfg(unix)]
    if !unix_socket.is_empty() {
        let sock_path = PathBuf::from(&unix_socket);
        if sock_path.exists() {
            let _ = std::fs::remove_file(&sock_path);
        }
        if let Some(parent) = sock_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let uds_listener = tokio::net::UnixListener::bind(&sock_path)?;
        let uds_app = app.clone();
        info!("Aimen gateway listening on Unix socket {}", unix_socket);
        tokio::spawn(async move {
            if let Err(err) = axum::serve(uds_listener, uds_app).await {
                tracing::error!("Unix socket server error: {err}");
            }
        });
    }

    let listener = TcpListener::bind(&listen_addr).await?;
    info!("Aimen gateway listening on http://{}", listen_addr);

    let shutdown_ctx = ctx.clone();
    let shutdown_reg = registry.clone();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            info!("Shutting down Aimen modules...");
            for module in shutdown_reg.modules() {
                let _ = module.stop(&shutdown_ctx).await;
            }
        })
        .await?;
    Ok(())
}

fn parse_config_path() -> PathBuf {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--config" || arg == "-c" {
            if let Some(val) = args.next() {
                return PathBuf::from(val);
            }
        }
    }
    if let Ok(env_path) = std::env::var("AIMEN_CONFIG") {
        return PathBuf::from(env_path);
    }
    PathBuf::from("config.toml")
}
