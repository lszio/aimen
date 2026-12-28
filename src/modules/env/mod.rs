pub mod guix;
pub mod nix;

use crate::config::{EnvModuleConfig, EnvProviderKind};
use crate::core::{AppContext, Module, ProbeStatus};
use crate::modules::env::guix::GuixProvider;
use crate::modules::env::nix::NixProvider;
use async_trait::async_trait;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvEngineProbe {
    pub provider: String,
    pub display_name: String,
    pub binary_found: bool,
    pub daemon_running: bool,
    pub store_root: String,
    pub store_exists: bool,
    pub detail: String,
}

/// Unified declarative environment provider abstraction (Guix / Nix).
pub trait EnvProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn store_root(&self) -> &'static str;
    fn probe(&self, cfg: &EnvModuleConfig) -> EnvEngineProbe;
    fn bootstrap_command(&self, cfg: &EnvModuleConfig, store_mount_dir: Option<&str>) -> String;
    fn profile_path(&self, cfg: &EnvModuleConfig, profile: &str) -> String;
    fn apply_profile_command(
        &self,
        cfg: &EnvModuleConfig,
        profile: &str,
        packages: &[String],
    ) -> String;
    fn rollback_command(&self, cfg: &EnvModuleConfig, profile: &str) -> String;
    fn gc_command(&self, cfg: &EnvModuleConfig) -> String;
    fn env_prelude(&self, cfg: &EnvModuleConfig, profile: &str) -> String;
}

pub fn provider_for(kind: &EnvProviderKind) -> Box<dyn EnvProvider> {
    match kind {
        EnvProviderKind::Guix => Box::new(GuixProvider),
        EnvProviderKind::Nix => Box::new(NixProvider),
    }
}

pub fn sanitize_name(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

/// Generates a data-volume bind mount prelude so `/gnu` or `/nix` never fills up fnOS root `/`.
pub fn bind_mount_prelude(store_mount_dir: Option<&str>, subdir: &str, store_root: &str) -> String {
    let Some(base) = store_mount_dir.map(str::trim).filter(|s| !s.is_empty()) else {
        return String::new();
    };
    let host_dir = format!("{}/{}", base.trim_end_matches('/'), subdir);
    format!(
        "mkdir -p '{host_dir}' '{store_root}' && \
         (mountpoint -q '{store_root}' || mount --bind '{host_dir}' '{store_root}') && \
         (grep -qs ' {store_root} ' /etc/fstab || echo '{host_dir} {store_root} none bind 0 0' >> /etc/fstab) && "
    )
}

fn is_running_as_root() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .map(|uid| uid == "0")
        })
        .unwrap_or(false)
}

pub struct EnvModule;

#[derive(Debug, Deserialize)]
struct EnvConfigUpdate {
    provider: EnvProviderKind,
    #[serde(default)]
    store_mount_dir: Option<String>,
    #[serde(default)]
    guix_substitute_urls: Option<String>,
    #[serde(default)]
    nix_substituters: Option<String>,
    #[serde(default)]
    prefer_binary_only: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct BootstrapReq {
    provider: Option<EnvProviderKind>,
    store_mount_dir: Option<String>,
    #[serde(default)]
    execute: bool,
}

#[derive(Debug, Deserialize)]
struct ApplyProfileReq {
    profile: String,
    packages: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RollbackProfileReq {
    profile: String,
}

#[async_trait]
impl Module for EnvModule {
    fn id(&self) -> &'static str {
        "env"
    }

    fn display_name(&self) -> &'static str {
        "环境底座 (Guix / Nix)"
    }

    async fn probe(&self, ctx: &AppContext) -> ProbeStatus {
        let cfg = ctx.config.read().await.modules.env.clone();
        let active = provider_for(&cfg.provider);
        let p = active.probe(&cfg);
        ProbeStatus {
            module_id: self.id().into(),
            display_name: self.display_name().into(),
            enabled: cfg.enabled,
            available: p.binary_found && p.daemon_running,
            detail: format!("当前引擎 {}：{}", p.display_name, p.detail),
        }
    }

    fn router(&self, ctx: AppContext) -> Router {
        Router::new()
            .route("/api/env/status", get(env_status))
            .route("/api/env/config", post(update_env_config))
            .route("/api/env/bootstrap", post(bootstrap_env))
            .route("/api/env/profile/apply", post(apply_profile))
            .route("/api/env/profile/rollback", post(rollback_profile))
            .route("/api/env/gc", post(run_gc))
            .with_state(ctx)
    }
}

async fn env_status(State(ctx): State<AppContext>) -> impl IntoResponse {
    let cfg = ctx.config.read().await.modules.env.clone();
    let guix_probe = GuixProvider.probe(&cfg);
    let nix_probe = NixProvider.probe(&cfg);

    let mut profiles = Vec::new();
    if let Ok(entries) = fs::read_dir(&cfg.profiles_dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if !name.ends_with("-link") {
                    profiles.push(name.to_string());
                }
            }
        }
    }
    profiles.sort();

    let active_provider = provider_for(&cfg.provider);
    let preview_cmd = active_provider.bootstrap_command(
        &cfg,
        if cfg.store_mount_dir.is_empty() {
            None
        } else {
            Some(cfg.store_mount_dir.as_str())
        },
    );

    Json(json!({
        "enabled": cfg.enabled,
        "provider": cfg.provider,
        "profiles_dir": cfg.profiles_dir,
        "store_mount_dir": cfg.store_mount_dir,
        "guix_substitute_urls": cfg.guix_substitute_urls,
        "nix_substituters": cfg.nix_substituters,
        "prefer_binary_only": cfg.prefer_binary_only,
        "is_root": is_running_as_root(),
        "engines": {
            "guix": guix_probe,
            "nix": nix_probe
        },
        "profiles": profiles,
        "bootstrap_command_preview": preview_cmd
    }))
}

async fn update_env_config(
    State(ctx): State<AppContext>,
    Json(req): Json<EnvConfigUpdate>,
) -> impl IntoResponse {
    let mut cfg = ctx.config.write().await;
    cfg.modules.env.provider = req.provider;
    if let Some(dir) = req.store_mount_dir {
        cfg.modules.env.store_mount_dir = dir.trim().to_string();
    }
    if let Some(urls) = req.guix_substitute_urls {
        cfg.modules.env.guix_substitute_urls = urls.trim().to_string();
    }
    if let Some(subs) = req.nix_substituters {
        cfg.modules.env.nix_substituters = subs.trim().to_string();
    }
    if let Some(bin_only) = req.prefer_binary_only {
        cfg.modules.env.prefer_binary_only = bin_only;
    }
    if let Err(err) = cfg.save(&ctx.config_path) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        );
    }
    (StatusCode::OK, Json(json!({ "ok": true })))
}

async fn bootstrap_env(
    State(ctx): State<AppContext>,
    body: Option<Json<BootstrapReq>>,
) -> impl IntoResponse {
    let req = body.map(|b| b.0).unwrap_or_default();
    let cfg = ctx.config.read().await.modules.env.clone();
    let kind = req.provider.unwrap_or_else(|| cfg.provider.clone());
    let mount_dir = req
        .store_mount_dir
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            if cfg.store_mount_dir.trim().is_empty() {
                None
            } else {
                Some(cfg.store_mount_dir.clone())
            }
        });

    let provider = provider_for(&kind);
    let cmd = provider.bootstrap_command(&cfg, mount_dir.as_deref());
    let is_root = is_running_as_root();

    if !req.execute || !is_root {
        let sudo_cmd = format!("sudo sh -c '{}'", cmd.replace('\'', "'\"'\"'"));
        return (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "executed": false,
                "requires_sudo": !is_root,
                "provider": provider.id(),
                "command": cmd,
                "sudo_command": sudo_cmd,
                "note": if !is_root {
                    "当前进程非 root，请复制 sudo_command 并在内置 PTY 终端执行一次初始化；初始化完成后所有 Profile 操作均免 root。"
                } else {
                    "命令已生成，传入 execute=true 可直接后台执行。"
                }
            })),
        );
    }

    let task_id = format!("env-bootstrap-{}", provider.id());
    match ctx.supervisor.spawn_shell(&task_id, &cmd, vec![]).await {
        Ok(info) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "executed": true,
                "task_id": task_id,
                "process": info
            })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn apply_profile(
    State(ctx): State<AppContext>,
    Json(req): Json<ApplyProfileReq>,
) -> impl IntoResponse {
    if req.profile.trim().is_empty() || req.packages.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "profile and packages are required" })),
        );
    }
    let cfg = ctx.config.read().await.modules.env.clone();
    let provider = provider_for(&cfg.provider);
    let cmd = provider.apply_profile_command(&cfg, &req.profile, &req.packages);
    let task_id = format!(
        "env-apply-{}-{}",
        provider.id(),
        sanitize_name(&req.profile)
    );

    match ctx.supervisor.spawn_shell(&task_id, &cmd, vec![]).await {
        Ok(info) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "task_id": task_id, "command": cmd, "process": info })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn rollback_profile(
    State(ctx): State<AppContext>,
    Json(req): Json<RollbackProfileReq>,
) -> impl IntoResponse {
    let cfg = ctx.config.read().await.modules.env.clone();
    let provider = provider_for(&cfg.provider);
    let cmd = provider.rollback_command(&cfg, &req.profile);
    let task_id = format!("env-rollback-{}", sanitize_name(&req.profile));

    match ctx.supervisor.spawn_shell(&task_id, &cmd, vec![]).await {
        Ok(info) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "task_id": task_id, "command": cmd, "process": info })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn run_gc(State(ctx): State<AppContext>) -> impl IntoResponse {
    let cfg = ctx.config.read().await.modules.env.clone();
    let provider = provider_for(&cfg.provider);
    let cmd = provider.gc_command(&cfg);
    let task_id = format!("env-gc-{}", provider.id());

    match ctx.supervisor.spawn_shell(&task_id, &cmd, vec![]).await {
        Ok(info) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "task_id": task_id, "command": cmd, "process": info })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub fn profile_exists(cfg: &EnvModuleConfig, profile: &str) -> bool {
    let provider = provider_for(&cfg.provider);
    Path::new(&provider.profile_path(cfg, profile)).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guix_and_nix_providers_generate_bind_mount_and_profile_commands() {
        let cfg = EnvModuleConfig::default();

        let guix = provider_for(&EnvProviderKind::Guix);
        let g_boot = guix.bootstrap_command(&cfg, Some("/vol1/1000/aimen-store"));
        assert!(g_boot.contains("mount --bind '/vol1/1000/aimen-store/gnu' '/gnu'"));
        assert!(g_boot.contains("guix-install.sh"));

        let g_apply =
            guix.apply_profile_command(&cfg, "desktop-xfce4", &["xfce".into(), "xterm".into()]);
        assert!(g_apply.contains("guix package"));
        assert!(g_apply.contains("guix-desktop-xfce4"));
        assert!(guix
            .rollback_command(&cfg, "desktop-xfce4")
            .contains("--roll-back"));

        let nix = provider_for(&EnvProviderKind::Nix);
        let n_boot = nix.bootstrap_command(&cfg, Some("/vol1/1000/aimen-store"));
        assert!(n_boot.contains("mount --bind '/vol1/1000/aimen-store/nix' '/nix'"));
        assert!(n_boot.contains("install.determinate.systems/nix"));

        let n_apply = nix.apply_profile_command(
            &cfg,
            "desktop-xfce4",
            &["xfce.xfce4-session".into(), "tigervnc".into()],
        );
        assert!(n_apply.contains("nix profile install"));
        assert!(n_apply.contains("nixpkgs#tigervnc"));
        assert!(n_apply.contains("--option max-jobs 0"));
        assert!(nix.gc_command(&cfg).contains("nix-collect-garbage -d"));
    }
}
