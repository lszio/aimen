use crate::core::{AppContext, Module, ProbeStatus};
use crate::gateway::vnc_ws::bridge_vnc_websocket;
use crate::modules::env;
use async_trait::async_trait;
use axum::extract::{State, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

pub struct DesktopModule;

#[derive(Debug, Deserialize, Default)]
struct DesktopActionReq {
    desktop_id: Option<String>,
    geometry: Option<String>,
    use_env_provider: Option<bool>,
}

#[async_trait]
impl Module for DesktopModule {
    fn id(&self) -> &'static str {
        "desktop"
    }

    fn display_name(&self) -> &'static str {
        "VNC 可选桌面系统"
    }

    async fn probe(&self, ctx: &AppContext) -> ProbeStatus {
        let cfg = ctx.config.read().await.clone();
        let dcfg = cfg.modules.desktop;
        let running = ctx.supervisor.status("desktop-session").await.running;
        let env_probe = env::provider_for(&cfg.modules.env.provider).probe(&cfg.modules.env);
        let has_vnc = AppContext::command_exists("Xtigervnc")
            || AppContext::command_exists("wayvnc")
            || env_probe.binary_found;
        let detail = if running {
            format!(
                "桌面会话运行中（{} @ {}:{}）",
                dcfg.default_desktop, dcfg.vnc_host, dcfg.vnc_port
            )
        } else if has_vnc {
            format!(
                "就绪，默认桌面 {}（引擎 {} + 内置 VNC 隧道）",
                dcfg.default_desktop, env_probe.provider
            )
        } else {
            "未检测到本地 VNC 或环境底座，请先在「环境底座」初始化 Guix/Nix".to_string()
        };
        ProbeStatus {
            module_id: self.id().into(),
            display_name: self.display_name().into(),
            enabled: dcfg.enabled,
            available: has_vnc,
            detail,
        }
    }

    fn router(&self, ctx: AppContext) -> Router {
        Router::new()
            .route("/api/desktop", get(get_desktop_status))
            .route("/api/desktop/prepare", post(prepare_desktop_env))
            .route("/api/desktop/start", post(start_desktop))
            .route("/api/desktop/stop", post(stop_desktop))
            .route("/desktop/ws", get(desktop_vnc_ws))
            .with_state(ctx)
    }
}

async fn get_desktop_status(State(ctx): State<AppContext>) -> impl IntoResponse {
    let cfg = ctx.config.read().await.clone();
    let dcfg = cfg.modules.desktop;
    let env_cfg = cfg.modules.env;
    let manifests = ctx.desktops.read().await.clone();
    let proc_status = ctx.supervisor.status("desktop-session").await;

    let presets: Vec<_> = manifests
        .into_iter()
        .map(|(id, m)| {
            let profile_name = format!("desktop-{id}");
            let profile_ready = env::profile_exists(&env_cfg, &profile_name);
            let packages = m.packages_for(&env_cfg.provider).to_vec();
            json!({
                "id": id,
                "name": m.name,
                "description": m.description,
                "backend": m.backend,
                "packages": packages,
                "profile_ready": profile_ready,
                "session_cmd": m.session_cmd
            })
        })
        .collect();

    Json(json!({
        "enabled": dcfg.enabled,
        "default_desktop": dcfg.default_desktop,
        "use_env_provider": dcfg.use_env_provider,
        "env_provider": env_cfg.provider,
        "vnc_host": dcfg.vnc_host,
        "vnc_port": dcfg.vnc_port,
        "display": dcfg.display,
        "geometry": dcfg.geometry,
        "expose_raw_vnc": dcfg.expose_raw_vnc,
        "vnc_ws_path": "/desktop/ws",
        "running": proc_status.running,
        "pid": proc_status.pid,
        "presets": presets
    }))
}

async fn prepare_desktop_env(
    State(ctx): State<AppContext>,
    body: Option<Json<DesktopActionReq>>,
) -> impl IntoResponse {
    let req = body.map(|b| b.0).unwrap_or_default();
    let cfg = ctx.config.read().await.clone();
    let desktop_id = req
        .desktop_id
        .unwrap_or_else(|| cfg.modules.desktop.default_desktop.clone());

    let Some(manifest) = ctx.desktops.read().await.get(&desktop_id).cloned() else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": format!("unknown desktop preset `{desktop_id}`") })),
        );
    };

    let env_cfg = &cfg.modules.env;
    let provider = env::provider_for(&env_cfg.provider);
    let pkgs = manifest.packages_for(&env_cfg.provider);
    let profile_name = format!("desktop-{desktop_id}");
    let cmd = provider.apply_profile_command(env_cfg, &profile_name, pkgs);

    let task_id = format!("prepare-desktop-{}-{desktop_id}", provider.id());
    match ctx.supervisor.spawn_shell(&task_id, &cmd, vec![]).await {
        Ok(info) => (
            StatusCode::OK,
            Json(
                json!({ "ok": true, "provider": provider.id(), "task_id": task_id, "process": info }),
            ),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn start_desktop(
    State(ctx): State<AppContext>,
    body: Option<Json<DesktopActionReq>>,
) -> impl IntoResponse {
    let req = body.map(|b| b.0).unwrap_or_default();
    let mut cfg = ctx.config.write().await;
    if let Some(did) = req.desktop_id {
        cfg.modules.desktop.default_desktop = did;
    }
    if let Some(geo) = req.geometry {
        cfg.modules.desktop.geometry = geo;
    }
    if let Some(ue) = req.use_env_provider {
        cfg.modules.desktop.use_env_provider = ue;
    }
    let _ = cfg.save(&ctx.config_path);

    let dcfg = cfg.modules.desktop.clone();
    let env_cfg = cfg.modules.env.clone();
    drop(cfg);

    let Some(manifest) = ctx
        .desktops
        .read()
        .await
        .get(&dcfg.default_desktop)
        .cloned()
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(
                json!({ "ok": false, "error": format!("unknown desktop preset `{}`", dcfg.default_desktop) }),
            ),
        );
    };

    let env_prelude = if dcfg.use_env_provider {
        let provider = env::provider_for(&env_cfg.provider);
        provider.env_prelude(&env_cfg, &format!("desktop-{}", dcfg.default_desktop))
    } else {
        String::new()
    };

    let bind_host = if dcfg.expose_raw_vnc {
        "0.0.0.0"
    } else {
        &dcfg.vnc_host
    };

    let launch_cmd = if manifest.backend == "wayland-wayvnc" {
        format!(
            "{env_prelude}export XDG_RUNTIME_DIR=\"${{XDG_RUNTIME_DIR:-/tmp/aimen-runtime}}\"; mkdir -p \"$XDG_RUNTIME_DIR\"; chmod 700 \"$XDG_RUNTIME_DIR\"; \
            ({session}) & COMP_PID=$!; sleep 2; \
            wayvnc {bind_host} {port} & VNC_PID=$!; \
            trap 'kill $VNC_PID $COMP_PID 2>/dev/null' EXIT INT TERM; wait $COMP_PID",
            session = manifest.session_cmd,
            port = dcfg.vnc_port
        )
    } else {
        let local_flag = if dcfg.expose_raw_vnc {
            ""
        } else {
            "-localhost yes"
        };
        format!(
            "{env_prelude}Xtigervnc {display} -rfbport {port} -geometry {geo} -depth 24 -SecurityTypes None {local_flag} & VNC_PID=$!; \
            sleep 1; export DISPLAY={display}; \
            ({session}) & SESS_PID=$!; \
            trap 'kill $SESS_PID $VNC_PID 2>/dev/null' EXIT INT TERM; wait $VNC_PID",
            display = dcfg.display,
            port = dcfg.vnc_port,
            geo = dcfg.geometry,
            session = manifest.session_cmd
        )
    };

    match ctx
        .supervisor
        .spawn_shell("desktop-session", &launch_cmd, vec![])
        .await
    {
        Ok(info) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "desktop": dcfg.default_desktop,
                "vnc_ws_path": "/desktop/ws",
                "process": info
            })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn stop_desktop(State(ctx): State<AppContext>) -> impl IntoResponse {
    match ctx.supervisor.stop("desktop-session").await {
        Ok(_) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn desktop_vnc_ws(State(ctx): State<AppContext>, ws: WebSocketUpgrade) -> impl IntoResponse {
    let (host, port) = {
        let cfg = ctx.config.read().await;
        (
            cfg.modules.desktop.vnc_host.clone(),
            cfg.modules.desktop.vnc_port,
        )
    };
    ws.protocols(["binary"])
        .on_upgrade(move |socket| bridge_vnc_websocket(socket, host, port))
}
