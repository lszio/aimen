pub mod proxy;
pub mod vnc_ws;

use crate::config::AppConfig;
use crate::core::error::ApiError;
use crate::core::{AppContext, ModuleRegistry};
use crate::platform;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use rust_embed::RustEmbed;
use serde_json::json;
use std::sync::Arc;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

#[derive(RustEmbed)]
#[folder = "web/"]
struct WebAssets;

#[derive(Clone)]
struct CoreState {
    ctx: AppContext,
    registry: Arc<ModuleRegistry>,
}

pub fn build_router(ctx: AppContext, registry: Arc<ModuleRegistry>) -> Router {
    let core_state = CoreState {
        ctx: ctx.clone(),
        registry: registry.clone(),
    };

    let core_api = Router::new()
        .route("/api/core/status", get(get_core_status))
        .route("/api/core/config", get(get_config).put(update_config))
        .route("/api/core/diagnostics", get(get_diagnostics))
        .route("/api/core/reload-manifests", post(reload_manifests))
        .route("/api/core/processes", get(list_processes))
        .route("/api/core/logs/{id}", get(get_process_logs))
        .with_state(core_state);

    let mut app = Router::new()
        .route("/", get(serve_index))
        .route("/assets/{*path}", get(serve_asset))
        .merge(core_api);

    for module in registry.modules() {
        app = app.merge(module.router(ctx.clone()));
    }

    app.layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
}

async fn serve_index() -> impl IntoResponse {
    serve_embedded("index.html")
}

async fn serve_asset(Path(path): Path<String>) -> impl IntoResponse {
    serve_embedded(&path)
}

fn serve_embedded(path: &str) -> Response<Body> {
    match WebAssets::get(path) {
        Some(file) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, mime.as_ref())
                .body(Body::from(file.data.into_owned()))
                .unwrap()
        }
        None => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from("asset not found"))
            .unwrap(),
    }
}

async fn get_core_status(State(state): State<CoreState>) -> impl IntoResponse {
    let probes = state.registry.probe_all(&state.ctx).await;
    let cfg = state.ctx.config.read().await.clone();
    let procs = state.ctx.supervisor.list().await;
    let plat = platform::resolve_platform(&cfg.server.platform);
    let has_local_novnc = WebAssets::get("vendor/novnc/vnc.html").is_some();
    Json(json!({
        "name": "aimen",
        "version": env!("CARGO_PKG_VERSION"),
        "schema_version": cfg.schema_version,
        "platform": plat,
        "profile": cfg.profile,
        "gateway_prefix": cfg.server.gateway_prefix,
        "has_local_novnc": has_local_novnc,
        "modules": probes,
        "processes": procs
    }))
}

async fn get_config(State(state): State<CoreState>) -> impl IntoResponse {
    let cfg = state.ctx.config.read().await.clone();
    Json(cfg)
}

async fn update_config(
    State(state): State<CoreState>,
    Json(mut new_cfg): Json<AppConfig>,
) -> Result<Json<serde_json::Value>, ApiError> {
    new_cfg.apply_profile_defaults();
    new_cfg.save(&state.ctx.config_path)?;
    *state.ctx.config.write().await = new_cfg.clone();
    state.ctx.reload_manifests().await;
    Ok(Json(json!({ "ok": true, "config": new_cfg })))
}

async fn get_diagnostics(State(state): State<CoreState>) -> impl IntoResponse {
    let mut cfg = state.ctx.config.read().await.clone();
    if !cfg.modules.dokploy.api_key.is_empty() {
        cfg.modules.dokploy.api_key = "***REDACTED***".to_string();
    }
    let plat = platform::resolve_platform(&cfg.server.platform);
    let probes = state.registry.probe_all(&state.ctx).await;
    let procs = state.ctx.supervisor.list().await;
    Json(json!({
        "generated_at": chrono::Utc::now(),
        "version": env!("CARGO_PKG_VERSION"),
        "platform": plat,
        "config": cfg,
        "modules": probes,
        "processes": procs
    }))
}

async fn reload_manifests(State(state): State<CoreState>) -> impl IntoResponse {
    state.ctx.reload_manifests().await;
    let harnesses = state.ctx.harnesses.read().await.len();
    let desktops = state.ctx.desktops.read().await.len();
    Json(json!({
        "ok": true,
        "harnesses_loaded": harnesses,
        "desktops_loaded": desktops
    }))
}

async fn list_processes(State(state): State<CoreState>) -> impl IntoResponse {
    Json(state.ctx.supervisor.list().await)
}

async fn get_process_logs(
    State(state): State<CoreState>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let lines = state.ctx.supervisor.logs(&id).await;
    Json(json!({ "id": id, "lines": lines }))
}
