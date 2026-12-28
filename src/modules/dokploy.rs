use crate::config::DokployShortcutConfig;
use crate::core::error::ApiError;
use crate::core::{AppContext, Module, ProbeStatus};
use crate::fpk::{build_shortcut_fpk, is_valid_png, sanitize_app_id, ShortcutFpkSpec};
use crate::gateway::proxy::proxy_http;
use crate::platform;
use async_trait::async_trait;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderValue, Request, Response, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{any, delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;

pub struct DokployModule;

#[derive(Debug, Deserialize)]
struct DokployConfigUpdate {
    base_url: String,
    api_key: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredService {
    pub id: String,
    pub name: String,
    pub project: String,
    pub kind: String,
    pub suggested_url: String,
}

#[async_trait]
impl Module for DokployModule {
    fn id(&self) -> &'static str {
        "dokploy"
    }

    fn display_name(&self) -> &'static str {
        "Dokploy 桥接与跨平台快捷方式"
    }

    async fn probe(&self, ctx: &AppContext) -> ProbeStatus {
        let cfg = ctx.config.read().await.modules.dokploy.clone();
        let reachable =
            check_dokploy_reachable(&ctx.http_client, &cfg.base_url, &cfg.api_key).await;
        let detail = if reachable {
            format!(
                "已连通 {}（{} 个快捷方式）",
                cfg.base_url,
                cfg.shortcuts.len()
            )
        } else {
            format!("未连通 {}，请检查服务状态或 API Key", cfg.base_url)
        };
        ProbeStatus {
            module_id: self.id().into(),
            display_name: self.display_name().into(),
            enabled: cfg.enabled,
            available: reachable,
            detail,
        }
    }

    fn router(&self, ctx: AppContext) -> Router {
        Router::new()
            .route("/api/dokploy/status", get(dokploy_status))
            .route("/api/dokploy/config", post(update_dokploy_config))
            .route("/api/dokploy/projects", get(list_dokploy_projects))
            .route("/api/dokploy/discover", get(discover_dokploy_services))
            .route(
                "/api/dokploy/shortcuts",
                get(list_shortcuts).post(upsert_shortcut),
            )
            .route("/api/dokploy/shortcuts/{id}", delete(delete_shortcut))
            .route(
                "/api/dokploy/shortcuts/{id}/fpk",
                get(download_shortcut_fpk),
            )
            .route(
                "/api/dokploy/shortcuts/{id}/desktop",
                get(download_shortcut_xdg),
            )
            .route("/proxy/dokploy/{id}", any(proxy_shortcut_root))
            .route("/proxy/dokploy/{id}/{*rest}", any(proxy_shortcut_subpath))
            .with_state(ctx)
    }
}

async fn check_dokploy_reachable(client: &reqwest::Client, base_url: &str, api_key: &str) -> bool {
    let url = format!("{}/api/project.all", base_url.trim_end_matches('/'));
    let mut req = client.get(&url);
    if !api_key.is_empty() {
        req = req.header("x-api-key", api_key);
    }
    match req.timeout(std::time::Duration::from_secs(2)).send().await {
        Ok(resp) => resp.status().as_u16() < 500,
        Err(_) => false,
    }
}

async fn dokploy_status(State(ctx): State<AppContext>) -> impl IntoResponse {
    let cfg = ctx.config.read().await.modules.dokploy.clone();
    let reachable = check_dokploy_reachable(&ctx.http_client, &cfg.base_url, &cfg.api_key).await;
    Json(json!({
        "enabled": cfg.enabled,
        "base_url": cfg.base_url,
        "has_api_key": !cfg.api_key.is_empty(),
        "reachable": reachable,
        "shortcuts": cfg.shortcuts
    }))
}

async fn update_dokploy_config(
    State(ctx): State<AppContext>,
    Json(payload): Json<DokployConfigUpdate>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut cfg = ctx.config.write().await;
    cfg.modules.dokploy.base_url = payload.base_url.trim_end_matches('/').to_string();
    cfg.modules.dokploy.api_key = payload.api_key;
    cfg.save(&ctx.config_path)?;
    Ok(Json(json!({ "ok": true })))
}

async fn list_dokploy_projects(State(ctx): State<AppContext>) -> impl IntoResponse {
    let cfg = ctx.config.read().await.modules.dokploy.clone();
    let url = format!("{}/api/project.all", cfg.base_url.trim_end_matches('/'));
    let mut req = ctx.http_client.get(&url);
    if !cfg.api_key.is_empty() {
        req = req.header("x-api-key", &cfg.api_key);
    }
    match req.timeout(std::time::Duration::from_secs(5)).send().await {
        Ok(resp) => {
            let status = resp.status();
            let val = resp
                .json::<serde_json::Value>()
                .await
                .unwrap_or_else(|_| json!([]));
            (
                StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::OK),
                Json(json!({ "ok": status.is_success(), "projects": val })),
            )
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "ok": false, "error": err.to_string(), "projects": [] })),
        ),
    }
}

pub fn extract_discovered_services(projects_json: &serde_json::Value) -> Vec<DiscoveredService> {
    let mut out = Vec::new();
    let Some(projects) = projects_json.as_array() else {
        return out;
    };
    for proj in projects {
        let proj_name = proj
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("default")
            .to_string();

        for (field, kind) in [("applications", "application"), ("compose", "compose")] {
            if let Some(items) = proj.get(field).and_then(|v| v.as_array()) {
                for item in items {
                    let name = item
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("service")
                        .to_string();
                    let raw_id = item
                        .get("appName")
                        .or_else(|| item.get("applicationId"))
                        .or_else(|| item.get("composeId"))
                        .and_then(|v| v.as_str())
                        .unwrap_or(&name);
                    let id: String = raw_id
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                        .collect::<String>()
                        .to_lowercase();

                    let suggested_url = item
                        .get("domains")
                        .and_then(|d| d.as_array())
                        .and_then(|arr| arr.first())
                        .and_then(|dom| {
                            let host = dom.get("host").and_then(|v| v.as_str())?;
                            let https = dom.get("https").and_then(|v| v.as_bool()).unwrap_or(false);
                            let port = dom.get("port").and_then(|v| v.as_u64());
                            let scheme = if https { "https" } else { "http" };
                            match port {
                                Some(p) if p != 80 && p != 443 => {
                                    Some(format!("{scheme}://{host}:{p}"))
                                }
                                _ => Some(format!("{scheme}://{host}")),
                            }
                        })
                        .unwrap_or_else(|| "http://127.0.0.1:8080".to_string());

                    if !id.is_empty() {
                        out.push(DiscoveredService {
                            id,
                            name,
                            project: proj_name.clone(),
                            kind: kind.to_string(),
                            suggested_url,
                        });
                    }
                }
            }
        }
    }
    out
}

async fn discover_dokploy_services(State(ctx): State<AppContext>) -> impl IntoResponse {
    let cfg = ctx.config.read().await.modules.dokploy.clone();
    let url = format!("{}/api/project.all", cfg.base_url.trim_end_matches('/'));
    let mut req = ctx.http_client.get(&url);
    if !cfg.api_key.is_empty() {
        req = req.header("x-api-key", &cfg.api_key);
    }
    match req.timeout(std::time::Duration::from_secs(5)).send().await {
        Ok(resp) if resp.status().is_success() => {
            let val = resp
                .json::<serde_json::Value>()
                .await
                .unwrap_or_else(|_| json!([]));
            let services = extract_discovered_services(&val);
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "services": services })),
            )
        }
        Ok(resp) => (
            StatusCode::BAD_GATEWAY,
            Json(
                json!({ "ok": false, "error": format!("Dokploy HTTP {}", resp.status()), "services": [] }),
            ),
        ),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "ok": false, "error": err.to_string(), "services": [] })),
        ),
    }
}

async fn list_shortcuts(State(ctx): State<AppContext>) -> impl IntoResponse {
    let shortcuts = ctx.config.read().await.modules.dokploy.shortcuts.clone();
    Json(json!({ "shortcuts": shortcuts }))
}

async fn upsert_shortcut(
    State(ctx): State<AppContext>,
    Json(sc): Json<DokployShortcutConfig>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if sc.id.trim().is_empty() || sc.target_url.trim().is_empty() {
        return Err(ApiError::bad_request("id and target_url are required"));
    }
    let mut cfg = ctx.config.write().await;
    if let Some(existing) = cfg
        .modules
        .dokploy
        .shortcuts
        .iter_mut()
        .find(|s| s.id == sc.id)
    {
        *existing = sc.clone();
    } else {
        cfg.modules.dokploy.shortcuts.push(sc.clone());
    }
    cfg.save(&ctx.config_path)?;
    Ok(Json(json!({
        "ok": true,
        "shortcut": sc,
        "proxy_path": format!("/proxy/dokploy/{}/", sc.id),
        "fpk_download": format!("/api/dokploy/shortcuts/{}/fpk", sc.id),
        "desktop_download": format!("/api/dokploy/shortcuts/{}/desktop", sc.id)
    })))
}

async fn delete_shortcut(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut cfg = ctx.config.write().await;
    cfg.modules.dokploy.shortcuts.retain(|s| s.id != id);
    cfg.save(&ctx.config_path)?;
    Ok(Json(json!({ "ok": true })))
}

async fn try_fetch_png_icon(client: &reqwest::Client, target_url: &str) -> Option<Vec<u8>> {
    let base = target_url.trim_end_matches('/');
    for candidate in [
        format!("{base}/apple-touch-icon.png"),
        format!("{base}/favicon.png"),
        format!("{base}/favicon-32x32.png"),
    ] {
        if let Ok(resp) = client
            .get(&candidate)
            .timeout(std::time::Duration::from_secs(2))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(bytes) = resp.bytes().await {
                    if is_valid_png(&bytes) {
                        return Some(bytes.to_vec());
                    }
                }
            }
        }
    }
    None
}

async fn download_shortcut_fpk(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let (shortcut, gateway_prefix) = {
        let cfg = ctx.config.read().await;
        let sc = cfg
            .modules
            .dokploy
            .shortcuts
            .iter()
            .find(|s| s.id == id)
            .cloned();
        (sc, cfg.server.gateway_prefix.clone())
    };

    let Some(sc) = shortcut else {
        return ApiError::not_found("shortcut not found").into_response();
    };

    let icon_png = try_fetch_png_icon(&ctx.http_client, &sc.target_url).await;
    let prefix = gateway_prefix.trim_end_matches('/');
    let entry_url = format!("{prefix}/proxy/dokploy/{}/", sc.id);
    let spec = ShortcutFpkSpec {
        app_id: sc.id.clone(),
        display_name: sc.name.clone(),
        version: "0.1.0".to_string(),
        entry_url,
        open_mode: sc.open_mode.clone(),
        description: format!("Aimen Dokploy shortcut for {}", sc.name),
        icon_png,
    };

    match build_shortcut_fpk(&spec) {
        Ok(bytes) => {
            let filename = format!("{}.fpk", sanitize_app_id(&sc.id));
            let mut resp = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(Body::from(bytes))
                .unwrap();
            if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
            {
                resp.headers_mut().insert(header::CONTENT_DISPOSITION, disp);
            }
            resp
        }
        Err(err) => ApiError::internal(format!("failed to generate .fpk: {err}")).into_response(),
    }
}

async fn download_shortcut_xdg(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let (shortcut, listen_addr) = {
        let cfg = ctx.config.read().await;
        let sc = cfg
            .modules
            .dokploy
            .shortcuts
            .iter()
            .find(|s| s.id == id)
            .cloned();
        (sc, cfg.server.listen_addr.clone())
    };
    let Some(sc) = shortcut else {
        return ApiError::not_found("shortcut not found").into_response();
    };
    let host_port = listen_addr.replace("0.0.0.0", "127.0.0.1");
    let launch_url = format!("http://{host_port}/proxy/dokploy/{}/", sc.id);
    let body = platform::build_xdg_desktop_entry(&sc.id, &sc.name, &launch_url);
    let filename = format!("aimen-{}.desktop", sc.id);
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/x-desktop; charset=utf-8")
        .body(Body::from(body))
        .unwrap();
    if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, disp);
    }
    resp
}

async fn proxy_shortcut_root(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    req: Request<Body>,
) -> impl IntoResponse {
    proxy_shortcut_inner(ctx, id, String::new(), req).await
}

async fn proxy_shortcut_subpath(
    State(ctx): State<AppContext>,
    Path((id, rest)): Path<(String, String)>,
    req: Request<Body>,
) -> impl IntoResponse {
    proxy_shortcut_inner(ctx, id, rest, req).await
}

async fn proxy_shortcut_inner(
    ctx: AppContext,
    id: String,
    rest: String,
    req: Request<Body>,
) -> impl IntoResponse {
    let target = {
        let cfg = ctx.config.read().await;
        cfg.modules
            .dokploy
            .shortcuts
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.target_url.clone())
    };
    let Some(target_url) = target else {
        return ApiError::not_found(format!("dokploy shortcut `{id}` not registered"))
            .into_response();
    };
    proxy_http(&ctx.http_client, &target_url, &rest, req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_dokploy_applications_and_compose_services() {
        let sample = json!([
            {
                "name": "HomeLab",
                "applications": [
                    {
                        "name": "Grafana",
                        "appName": "grafana-main",
                        "domains": [{ "host": "grafana.local", "https": true, "port": 3000 }]
                    }
                ],
                "compose": [
                    {
                        "name": "MemOS",
                        "composeId": "memos_1",
                        "domains": []
                    }
                ]
            }
        ]);
        let found = extract_discovered_services(&sample);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].id, "grafana-main");
        assert_eq!(found[0].suggested_url, "https://grafana.local:3000");
        assert_eq!(found[1].id, "memos_1");
        assert_eq!(found[1].kind, "compose");
    }
}
