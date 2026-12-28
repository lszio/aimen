use crate::core::pty::handle_pty_socket;
use crate::core::{AppContext, Module, ProbeStatus};
use crate::gateway::proxy::{proxy_http, proxy_ws};
use crate::modules::env;
use async_trait::async_trait;
use axum::body::Body;
use axum::extract::{FromRequestParts, Path, State, WebSocketUpgrade};
use axum::http::{Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

pub struct HarnessModule;

#[derive(Debug, Deserialize, Default)]
struct InstallReq {
    #[serde(default)]
    use_env_provider: bool,
}

#[async_trait]
impl Module for HarnessModule {
    fn id(&self) -> &'static str {
        "harness"
    }

    fn display_name(&self) -> &'static str {
        "AI Harness 管理"
    }

    async fn probe(&self, ctx: &AppContext) -> ProbeStatus {
        let enabled = ctx.config.read().await.modules.harness.enabled;
        let harnesses = ctx.harnesses.read().await;
        let installed = harnesses
            .values()
            .filter(|h| AppContext::command_exists(&h.binary))
            .count();
        ProbeStatus {
            module_id: self.id().into(),
            display_name: self.display_name().into(),
            enabled,
            available: true,
            detail: format!(
                "已加载 {} 个清单，本机检测到 {} 个已安装",
                harnesses.len(),
                installed
            ),
        }
    }

    fn router(&self, ctx: AppContext) -> Router {
        Router::new()
            .route("/api/harness", get(list_harnesses))
            .route("/api/harness/{id}/install", post(install_harness))
            .route("/api/harness/{id}/start", post(start_harness))
            .route("/api/harness/{id}/stop", post(stop_harness))
            .route("/api/harness/{id}/terminal", get(harness_terminal_ws))
            .route("/h/{id}", any(proxy_harness_root))
            .route("/h/{id}/{*rest}", any(proxy_harness_subpath))
            .with_state(ctx)
    }
}

async fn list_harnesses(State(ctx): State<AppContext>) -> impl IntoResponse {
    let env_cfg = ctx.config.read().await.modules.env.clone();
    let manifests = ctx.harnesses.read().await.clone();
    let mut items = Vec::with_capacity(manifests.len());
    for (id, m) in manifests {
        let proc_id = format!("harness-{id}");
        let status = ctx.supervisor.status(&proc_id).await;
        let installed = AppContext::command_exists(&m.binary);
        let env_pkgs = m.packages_for(&env_cfg.provider).to_vec();
        items.push(json!({
            "id": id,
            "name": m.name,
            "description": m.description,
            "mode": m.mode,
            "binary": m.binary,
            "default_port": m.default_port,
            "installed": installed,
            "running": status.running,
            "pid": status.pid,
            "proxy_url": if m.mode == "service" { format!("/h/{id}/") } else { String::new() },
            "terminal_ws": format!("/api/harness/{id}/terminal"),
            "install_cmd": m.install_cmd,
            "env_provider": env_cfg.provider,
            "env_packages": env_pkgs
        }));
    }
    Json(json!({ "harnesses": items }))
}

async fn install_harness(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    body: Option<Json<InstallReq>>,
) -> impl IntoResponse {
    let manifest = match ctx.harnesses.read().await.get(&id).cloned() {
        Some(m) => m,
        None => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": format!("unknown harness `{id}`") })),
            );
        }
    };

    let req = body.map(|b| b.0).unwrap_or_default();
    let cfg = ctx.config.read().await.clone();
    let env_cfg = &cfg.modules.env;
    let provider = env::provider_for(&env_cfg.provider);
    let probe = provider.probe(env_cfg);
    let pkgs = manifest.packages_for(&env_cfg.provider);

    let use_env = (req.use_env_provider || cfg.modules.harness.prefer_env_provider)
        && env_cfg.enabled
        && probe.binary_found
        && !pkgs.is_empty();

    let cmd = if use_env {
        let profile_name = format!("harness-{id}");
        let apply_cmd = provider.apply_profile_command(env_cfg, &profile_name, pkgs);
        if manifest.install_cmd.trim().is_empty() {
            apply_cmd
        } else {
            format!("{apply_cmd} && {}", manifest.install_cmd)
        }
    } else {
        manifest.install_cmd.clone()
    };

    if cmd.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "install_cmd is empty in manifest" })),
        );
    }

    let task_id = format!("install-harness-{id}");
    match ctx.supervisor.spawn_shell(&task_id, &cmd, vec![]).await {
        Ok(info) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "task_id": task_id, "process": info })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn start_harness(State(ctx): State<AppContext>, Path(id): Path<String>) -> impl IntoResponse {
    let manifest = match ctx.harnesses.read().await.get(&id).cloned() {
        Some(m) => m,
        None => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": format!("unknown harness `{id}`") })),
            );
        }
    };

    let env_cfg = ctx.config.read().await.modules.env.clone();
    let provider = env::provider_for(&env_cfg.provider);
    let prelude = provider.env_prelude(&env_cfg, &format!("harness-{id}"));

    let run_cmd = manifest
        .start_cmd
        .iter()
        .map(|part| part.replace("{port}", &manifest.default_port.to_string()))
        .collect::<Vec<_>>()
        .join(" ");
    let full_cmd = format!("{prelude}{run_cmd}");

    let proc_id = format!("harness-{id}");
    match ctx
        .supervisor
        .spawn_shell(&proc_id, &full_cmd, vec![])
        .await
    {
        Ok(info) => (StatusCode::OK, Json(json!({ "ok": true, "process": info }))),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn stop_harness(State(ctx): State<AppContext>, Path(id): Path<String>) -> impl IntoResponse {
    let proc_id = format!("harness-{id}");
    match ctx.supervisor.stop(&proc_id).await {
        Ok(_) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn harness_terminal_ws(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    let env_cfg = ctx.config.read().await.modules.env.clone();
    let provider = env::provider_for(&env_cfg.provider);

    let cmd = if id == "shell" {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string())
    } else if let Some(m) = ctx.harnesses.read().await.get(&id).cloned() {
        let prelude = provider.env_prelude(&env_cfg, &format!("harness-{id}"));
        let raw = if m.start_cmd.is_empty() {
            m.binary
        } else {
            m.start_cmd
                .iter()
                .map(|part| part.replace("{port}", &m.default_port.to_string()))
                .collect::<Vec<_>>()
                .join(" ")
        };
        format!("{prelude}{raw}")
    } else {
        "sh".to_string()
    };

    ws.on_upgrade(move |socket| handle_pty_socket(socket, cmd))
}

async fn proxy_harness_root(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    req: Request<Body>,
) -> impl IntoResponse {
    proxy_harness_inner(ctx, id, String::new(), req).await
}

async fn proxy_harness_subpath(
    State(ctx): State<AppContext>,
    Path((id, rest)): Path<(String, String)>,
    req: Request<Body>,
) -> impl IntoResponse {
    proxy_harness_inner(ctx, id, rest, req).await
}

async fn proxy_harness_inner(
    ctx: AppContext,
    id: String,
    rest: String,
    req: Request<Body>,
) -> impl IntoResponse {
    let manifest = match ctx.harnesses.read().await.get(&id).cloned() {
        Some(m) if m.default_port > 0 => m,
        _ => {
            return (
                StatusCode::NOT_FOUND,
                format!("harness `{id}` does not expose an HTTP service port"),
            )
                .into_response();
        }
    };

    let is_ws = req
        .headers()
        .get("upgrade")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("websocket"))
        .unwrap_or(false);

    if is_ws {
        let query = req
            .uri()
            .query()
            .map(|q| format!("?{q}"))
            .unwrap_or_default();
        let (mut parts, _body) = req.into_parts();
        if let Ok(ws_upgrade) = WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
            let ws_url = format!(
                "ws://127.0.0.1:{}/{}{}",
                manifest.default_port,
                rest.trim_start_matches('/'),
                query
            );
            return ws_upgrade
                .on_upgrade(move |socket| proxy_ws(socket, ws_url))
                .into_response();
        }
        return (StatusCode::BAD_REQUEST, "invalid websocket upgrade").into_response();
    }

    let upstream = format!("http://127.0.0.1:{}", manifest.default_port);
    proxy_http(&ctx.http_client, &upstream, &rest, req).await
}
