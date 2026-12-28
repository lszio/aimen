pub mod error;
pub mod pty;
pub mod supervisor;

use crate::config::{load_manifests, AppConfig, DesktopManifest, HarnessManifest};
use crate::core::supervisor::ProcessSupervisor;
use async_trait::async_trait;
use axum::Router;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeStatus {
    pub module_id: String,
    pub display_name: String,
    pub enabled: bool,
    pub available: bool,
    pub detail: String,
}

#[derive(Clone)]
pub struct AppContext {
    pub config_path: PathBuf,
    pub config: Arc<RwLock<AppConfig>>,
    pub supervisor: Arc<ProcessSupervisor>,
    pub http_client: reqwest::Client,
    pub harnesses: Arc<RwLock<BTreeMap<String, HarnessManifest>>>,
    pub desktops: Arc<RwLock<BTreeMap<String, DesktopManifest>>>,
}

impl AppContext {
    pub fn new(config_path: PathBuf, config: AppConfig) -> Self {
        let manifests_dir = PathBuf::from(&config.server.manifests_dir);
        let logs_dir = PathBuf::from(&config.server.data_dir).join("logs");
        let harnesses = load_manifests::<HarnessManifest>(&manifests_dir.join("harnesses"));
        let desktops = load_manifests::<DesktopManifest>(&manifests_dir.join("desktops"));

        let http_client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("failed to construct reqwest client");

        Self {
            config_path,
            config: Arc::new(RwLock::new(config)),
            supervisor: Arc::new(ProcessSupervisor::with_log_dir(logs_dir)),
            http_client,
            harnesses: Arc::new(RwLock::new(harnesses)),
            desktops: Arc::new(RwLock::new(desktops)),
        }
    }

    pub async fn reload_manifests(&self) {
        let manifests_dir = {
            let cfg = self.config.read().await;
            PathBuf::from(&cfg.server.manifests_dir)
        };
        let harnesses = load_manifests::<HarnessManifest>(&manifests_dir.join("harnesses"));
        let desktops = load_manifests::<DesktopManifest>(&manifests_dir.join("desktops"));
        *self.harnesses.write().await = harnesses;
        *self.desktops.write().await = desktops;
    }

    pub fn command_exists(bin: &str) -> bool {
        if bin.contains('/') {
            return Path::new(bin).exists();
        }
        if let Ok(path_var) = std::env::var("PATH") {
            for dir in path_var.split(':') {
                if Path::new(dir).join(bin).exists() {
                    return true;
                }
            }
        }
        false
    }
}

#[async_trait]
pub trait Module: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    async fn probe(&self, ctx: &AppContext) -> ProbeStatus;
    async fn start(&self, _ctx: &AppContext) -> anyhow::Result<()> {
        Ok(())
    }
    async fn stop(&self, _ctx: &AppContext) -> anyhow::Result<()> {
        Ok(())
    }
    fn router(&self, ctx: AppContext) -> Router;
}

pub struct ModuleRegistry {
    modules: Vec<Arc<dyn Module>>,
}

impl ModuleRegistry {
    pub fn new() -> Self {
        Self {
            modules: Vec::new(),
        }
    }

    pub fn register<M: Module + 'static>(&mut self, module: M) {
        self.modules.push(Arc::new(module));
    }

    pub fn modules(&self) -> &[Arc<dyn Module>] {
        &self.modules
    }

    pub async fn probe_all(&self, ctx: &AppContext) -> Vec<ProbeStatus> {
        let mut results = Vec::with_capacity(self.modules.len());
        for m in &self.modules {
            results.push(m.probe(ctx).await);
        }
        results
    }
}
