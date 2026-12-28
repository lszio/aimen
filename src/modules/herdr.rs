use crate::config::HerdrModuleConfig;
use crate::core::pty::handle_pty_socket;
use crate::core::{AppContext, Module, ProbeStatus};
use async_trait::async_trait;
use axum::extract::{State, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::path::Path;

pub struct HerdrModule;

#[derive(Debug, Deserialize)]
struct HerdrConfigUpdate {
    #[serde(default)]
    hc_socket: Option<String>,
    #[serde(default)]
    extra_path: Option<String>,
    #[serde(default)]
    install_cmd: Option<String>,
    #[serde(default)]
    auto_start_hc: Option<bool>,
}

fn expand_path_with_extra(extra: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/root".to_string());
    let base = std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".to_string());
    let expanded = extra.replace("$HOME", &home);
    if expanded.trim().is_empty() {
        base
    } else {
        format!("{expanded}:{base}")
    }
}

fn binary_in_path(bin: &str, path_str: &str) -> bool {
    if bin.contains('/') {
        return Path::new(bin).exists();
    }
    path_str
        .split(':')
        .filter(|d| !d.is_empty())
        .any(|dir| Path::new(dir).join(bin).exists())
}

fn herdr_env_vars(cfg: &HerdrModuleConfig) -> Vec<(String, String)> {
    let merged_path = expand_path_with_extra(&cfg.extra_path);
    vec![
        ("PATH".to_string(), merged_path),
        ("HC_SOCKET".to_string(), cfg.hc_socket.clone()),
    ]
}

#[async_trait]
impl Module for HerdrModule {
    fn id(&self) -> &'static str {
        "herdr"
    }

    fn display_name(&self) -> &'static str {
        "Herdr Studio (会话与多代理终端)"
    }

    async fn probe(&self, ctx: &AppContext) -> ProbeStatus {
        let cfg = ctx.config.read().await.modules.herdr.clone();
        let merged_path = expand_path_with_extra(&cfg.extra_path);
        let herdr_ok = binary_in_path(&cfg.herdr_bin, &merged_path);
        let hc_ok = binary_in_path(&cfg.hc_bin, &merged_path);
        let sock_ok = Path::new(&cfg.hc_socket).exists();

        let detail = if herdr_ok && sock_ok {
            format!("herdr/hc 已就绪，已连接到 HC_SOCKET ({})", cfg.hc_socket)
        } else if herdr_ok || hc_ok {
            format!("已检测到二进制，HC_SOCKET ({}) 未启动", cfg.hc_socket)
        } else {
            "未检测到 herdr / hc 二进制，支持面板一键安装或配置 extra_path".to_string()
        };

        ProbeStatus {
            module_id: self.id().into(),
            display_name: self.display_name().into(),
            enabled: cfg.enabled,
            available: herdr_ok || hc_ok,
            detail,
        }
    }

    async fn start(&self, ctx: &AppContext) -> anyhow::Result<()> {
        let cfg = ctx.config.read().await.modules.herdr.clone();
        if cfg.enabled && cfg.auto_start_hc {
            let merged_path = expand_path_with_extra(&cfg.extra_path);
            if binary_in_path(&cfg.hc_bin, &merged_path) && !Path::new(&cfg.hc_socket).exists() {
                let cmd = format!("{} daemon --socket '{}'", cfg.hc_bin, cfg.hc_socket);
                let _ = ctx
                    .supervisor
                    .spawn_shell("herdr-core", &cmd, herdr_env_vars(&cfg))
                    .await;
            }
        }
        Ok(())
    }

    async fn stop(&self, ctx: &AppContext) -> anyhow::Result<()> {
        ctx.supervisor.stop("herdr-core").await
    }

    fn router(&self, ctx: AppContext) -> Router {
        Router::new()
            .route("/api/herdr/status", get(herdr_status))
            .route("/api/herdr/config", post(update_herdr_config))
            .route("/api/herdr/install", post(install_herdr))
            .route("/api/herdr/hc/start", post(start_hc_daemon))
            .route("/api/herdr/hc/stop", post(stop_hc_daemon))
            .route("/api/herdr/terminal", get(herdr_terminal_ws))
            .with_state(ctx)
    }
}

async fn herdr_status(State(ctx): State<AppContext>) -> impl IntoResponse {
    let cfg = ctx.config.read().await.modules.herdr.clone();
    let merged_path = expand_path_with_extra(&cfg.extra_path);
    let herdr_ok = binary_in_path(&cfg.herdr_bin, &merged_path);
    let hc_ok = binary_in_path(&cfg.hc_bin, &merged_path);
    let sock_ok = Path::new(&cfg.hc_socket).exists();
    let hc_proc = ctx.supervisor.status("herdr-core").await;

    Json(json!({
        "enabled": cfg.enabled,
        "herdr_bin": cfg.herdr_bin,
        "hc_bin": cfg.hc_bin,
        "herdr_found": herdr_ok,
        "hc_found": hc_ok,
        "hc_socket": cfg.hc_socket,
        "socket_exists": sock_ok,
        "extra_path": cfg.extra_path,
        "install_cmd": cfg.install_cmd,
        "auto_start_hc": cfg.auto_start_hc,
        "hc_running": hc_proc.running,
        "hc_pid": hc_proc.pid,
        "terminal_ws": "/api/herdr/terminal"
    }))
}

async fn update_herdr_config(
    State(ctx): State<AppContext>,
    Json(req): Json<HerdrConfigUpdate>,
) -> impl IntoResponse {
    let mut cfg = ctx.config.write().await;
    if let Some(s) = req.hc_socket {
        cfg.modules.herdr.hc_socket = s.trim().to_string();
    }
    if let Some(p) = req.extra_path {
        cfg.modules.herdr.extra_path = p.trim().to_string();
    }
    if let Some(cmd) = req.install_cmd {
        cfg.modules.herdr.install_cmd = cmd.trim().to_string();
    }
    if let Some(auto) = req.auto_start_hc {
        cfg.modules.herdr.auto_start_hc = auto;
    }
    if let Err(err) = cfg.save(&ctx.config_path) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        );
    }
    (StatusCode::OK, Json(json!({ "ok": true })))
}

async fn install_herdr(State(ctx): State<AppContext>) -> impl IntoResponse {
    let cfg = ctx.config.read().await.modules.herdr.clone();
    if cfg.install_cmd.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "install_cmd is empty" })),
        );
    }
    match ctx
        .supervisor
        .spawn_shell("install-herdr", &cfg.install_cmd, herdr_env_vars(&cfg))
        .await
    {
        Ok(info) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "task_id": "install-herdr", "process": info })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn start_hc_daemon(State(ctx): State<AppContext>) -> impl IntoResponse {
    let cfg = ctx.config.read().await.modules.herdr.clone();
    let cmd = format!("{} daemon --socket '{}'", cfg.hc_bin, cfg.hc_socket);
    match ctx
        .supervisor
        .spawn_shell("herdr-core", &cmd, herdr_env_vars(&cfg))
        .await
    {
        Ok(info) => (StatusCode::OK, Json(json!({ "ok": true, "process": info }))),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn stop_hc_daemon(State(ctx): State<AppContext>) -> impl IntoResponse {
    match ctx.supervisor.stop("herdr-core").await {
        Ok(_) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn herdr_terminal_ws(
    State(ctx): State<AppContext>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    let cfg = ctx.config.read().await.modules.herdr.clone();
    let merged_path = expand_path_with_extra(&cfg.extra_path);
    let has_herdr = binary_in_path(&cfg.herdr_bin, &merged_path);
    let cmd = if has_herdr {
        format!(
            "export PATH='{merged_path}'; export HC_SOCKET='{}'; exec {}",
            cfg.hc_socket, cfg.herdr_bin
        )
    } else {
        format!(
            "export PATH='{merged_path}'; export HC_SOCKET='{}'; echo '[Aimen Herdr] 未找到 herdr 二进制，已注入 HC_SOCKET 环境变量并进入 Shell'; exec ${{SHELL:-/bin/sh}}",
            cfg.hc_socket
        )
    };
    ws.on_upgrade(move |socket| handle_pty_socket(socket, cmd))
}
