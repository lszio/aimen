use crate::platform::PlatformKind;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const CURRENT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SystemProfile {
    Lite,
    Ops,
    Workstation,
    Custom,
}

impl Default for SystemProfile {
    fn default() -> Self {
        Self::Workstation
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EnvProviderKind {
    Guix,
    Nix,
}

impl Default for EnvProviderKind {
    fn default() -> Self {
        Self::Guix
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub profile: SystemProfile,
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub modules: ModulesConfig,
}

fn default_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            profile: SystemProfile::Workstation,
            server: ServerConfig::default(),
            modules: ModulesConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn load_or_default(path: &Path) -> Result<Self> {
        if path.exists() {
            let raw = fs::read_to_string(path)
                .with_context(|| format!("failed to read config {}", path.display()))?;
            let mut cfg: AppConfig = toml::from_str(&raw)
                .with_context(|| format!("failed to parse TOML config {}", path.display()))?;
            cfg.schema_version = CURRENT_SCHEMA_VERSION;
            cfg.apply_profile_defaults();
            Ok(cfg)
        } else {
            let mut cfg = AppConfig::default();
            cfg.apply_profile_defaults();
            Ok(cfg)
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let raw = toml::to_string_pretty(self)?;
        let tmp_path = path.with_extension("toml.tmp");
        {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(raw.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp_path, path)?;
        Ok(())
    }

    pub fn apply_profile_defaults(&mut self) {
        match self.profile {
            SystemProfile::Lite => {
                self.modules.harness.enabled = true;
                self.modules.herdr.enabled = true;
                self.modules.env.enabled = false;
                self.modules.dokploy.enabled = false;
                self.modules.desktop.enabled = false;
            }
            SystemProfile::Ops => {
                self.modules.harness.enabled = true;
                self.modules.herdr.enabled = true;
                self.modules.env.enabled = false;
                self.modules.dokploy.enabled = true;
                self.modules.desktop.enabled = false;
            }
            SystemProfile::Workstation => {
                self.modules.harness.enabled = true;
                self.modules.herdr.enabled = true;
                self.modules.env.enabled = true;
                self.modules.dokploy.enabled = true;
                self.modules.desktop.enabled = true;
            }
            SystemProfile::Custom => {}
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    #[serde(default)]
    pub platform: PlatformKind,
    #[serde(default = "default_listen_addr")]
    pub listen_addr: String,
    #[serde(default)]
    pub unix_socket: String,
    #[serde(default)]
    pub gateway_prefix: String,
    #[serde(default = "default_data_dir")]
    pub data_dir: String,
    #[serde(default = "default_manifests_dir")]
    pub manifests_dir: String,
}

fn default_listen_addr() -> String {
    "0.0.0.0:18780".to_string()
}
fn default_data_dir() -> String {
    "./data".to_string()
}
fn default_manifests_dir() -> String {
    "./manifests".to_string()
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            platform: PlatformKind::Auto,
            listen_addr: default_listen_addr(),
            unix_socket: String::new(),
            gateway_prefix: String::new(),
            data_dir: default_data_dir(),
            manifests_dir: default_manifests_dir(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ModulesConfig {
    #[serde(default)]
    pub harness: HarnessModuleConfig,
    #[serde(default)]
    pub herdr: HerdrModuleConfig,
    #[serde(default)]
    pub env: EnvModuleConfig,
    #[serde(default)]
    pub dokploy: DokployModuleConfig,
    #[serde(default)]
    pub desktop: DesktopModuleConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessModuleConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub prefer_env_provider: bool,
}

impl Default for HarnessModuleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            prefer_env_provider: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HerdrModuleConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_herdr_bin")]
    pub herdr_bin: String,
    #[serde(default = "default_hc_bin")]
    pub hc_bin: String,
    #[serde(default = "default_hc_socket")]
    pub hc_socket: String,
    #[serde(default)]
    pub extra_path: String,
    #[serde(default = "default_herdr_install_cmd")]
    pub install_cmd: String,
    #[serde(default)]
    pub auto_start_hc: bool,
}

fn default_herdr_bin() -> String {
    "herdr".to_string()
}
fn default_hc_bin() -> String {
    "hc".to_string()
}
fn default_hc_socket() -> String {
    "/tmp/herdr-core.sock".to_string()
}
fn default_herdr_install_cmd() -> String {
    "curl -fsSL https://herdr.dev/install.sh | sh".to_string()
}

impl Default for HerdrModuleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            herdr_bin: default_herdr_bin(),
            hc_bin: default_hc_bin(),
            hc_socket: default_hc_socket(),
            extra_path: "/usr/local/bin:$HOME/.local/bin:$HOME/.cargo/bin".to_string(),
            install_cmd: default_herdr_install_cmd(),
            auto_start_hc: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvModuleConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub provider: EnvProviderKind,
    #[serde(default = "default_env_profiles_dir")]
    pub profiles_dir: String,
    #[serde(default)]
    pub store_mount_dir: String,
    #[serde(default = "default_guix_bin")]
    pub guix_bin: String,
    #[serde(default = "default_guix_substitute_urls")]
    pub guix_substitute_urls: String,
    #[serde(default = "default_nix_bin")]
    pub nix_bin: String,
    #[serde(default = "default_nix_substituters")]
    pub nix_substituters: String,
    #[serde(default = "default_true")]
    pub prefer_binary_only: bool,
}

fn default_env_profiles_dir() -> String {
    "/var/lib/aimen/env-profiles".to_string()
}
fn default_guix_bin() -> String {
    "guix".to_string()
}
fn default_guix_substitute_urls() -> String {
    "https://ci.guix.gnu.org https://bordeaux.guix.gnu.org".to_string()
}
fn default_nix_bin() -> String {
    "nix".to_string()
}
fn default_nix_substituters() -> String {
    "https://mirrors.tuna.tsinghua.edu.cn/nix-channels/store https://cache.nixos.org".to_string()
}

impl Default for EnvModuleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            provider: EnvProviderKind::Guix,
            profiles_dir: default_env_profiles_dir(),
            store_mount_dir: String::new(),
            guix_bin: default_guix_bin(),
            guix_substitute_urls: default_guix_substitute_urls(),
            nix_bin: default_nix_bin(),
            nix_substituters: default_nix_substituters(),
            prefer_binary_only: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DokployShortcutConfig {
    pub id: String,
    pub name: String,
    pub target_url: String,
    #[serde(default = "default_open_mode")]
    pub open_mode: String,
}

fn default_open_mode() -> String {
    "iframe".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DokployModuleConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_dokploy_url")]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub shortcuts: Vec<DokployShortcutConfig>,
}

fn default_dokploy_url() -> String {
    "http://127.0.0.1:3000".to_string()
}

impl Default for DokployModuleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            base_url: default_dokploy_url(),
            api_key: String::new(),
            shortcuts: vec![DokployShortcutConfig {
                id: "dokploy-console".to_string(),
                name: "Dokploy 控制台".to_string(),
                target_url: default_dokploy_url(),
                open_mode: "iframe".to_string(),
            }],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopModuleConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_desktop_id")]
    pub default_desktop: String,
    #[serde(default = "default_true")]
    pub use_env_provider: bool,
    #[serde(default = "default_vnc_host")]
    pub vnc_host: String,
    #[serde(default = "default_vnc_port")]
    pub vnc_port: u16,
    #[serde(default = "default_display")]
    pub display: String,
    #[serde(default = "default_geometry")]
    pub geometry: String,
    #[serde(default)]
    pub expose_raw_vnc: bool,
}

fn default_desktop_id() -> String {
    "xfce4".to_string()
}
fn default_vnc_host() -> String {
    "127.0.0.1".to_string()
}
fn default_vnc_port() -> u16 {
    5901
}
fn default_display() -> String {
    ":1".to_string()
}
fn default_geometry() -> String {
    "1600x900".to_string()
}
fn default_true() -> bool {
    true
}

impl Default for DesktopModuleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            default_desktop: default_desktop_id(),
            use_env_provider: true,
            vnc_host: default_vnc_host(),
            vnc_port: default_vnc_port(),
            display: default_display(),
            geometry: default_geometry(),
            expose_raw_vnc: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessManifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_harness_mode")]
    pub mode: String,
    pub binary: String,
    #[serde(default)]
    pub default_port: u16,
    #[serde(default)]
    pub install_cmd: String,
    #[serde(default)]
    pub guix_packages: Vec<String>,
    #[serde(default)]
    pub nix_packages: Vec<String>,
    #[serde(default)]
    pub start_cmd: Vec<String>,
    #[serde(default)]
    pub health_path: String,
    #[serde(default)]
    pub proxy_prefix: String,
}

impl HarnessManifest {
    pub fn packages_for(&self, kind: &EnvProviderKind) -> &[String] {
        match kind {
            EnvProviderKind::Guix => &self.guix_packages,
            EnvProviderKind::Nix => {
                if !self.nix_packages.is_empty() {
                    &self.nix_packages
                } else {
                    &self.guix_packages
                }
            }
        }
    }
}

fn default_harness_mode() -> String {
    "service".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopManifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub backend: String,
    #[serde(default)]
    pub guix_packages: Vec<String>,
    #[serde(default)]
    pub nix_packages: Vec<String>,
    pub session_cmd: String,
}

impl DesktopManifest {
    pub fn packages_for(&self, kind: &EnvProviderKind) -> &[String] {
        match kind {
            EnvProviderKind::Guix => &self.guix_packages,
            EnvProviderKind::Nix => {
                if !self.nix_packages.is_empty() {
                    &self.nix_packages
                } else {
                    &self.guix_packages
                }
            }
        }
    }
}

pub fn load_manifests<T: for<'de> Deserialize<'de>>(dir: &Path) -> BTreeMap<String, T> {
    let mut map = BTreeMap::new();
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return map,
    };
    for entry in entries.flatten() {
        let path: PathBuf = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(item) = toml::from_str::<T>(&raw) {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    map.insert(stem.to_string(), item);
                }
            }
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_presets_and_atomic_save_work() {
        let mut cfg = AppConfig::default();
        cfg.profile = SystemProfile::Lite;
        cfg.apply_profile_defaults();
        assert!(cfg.modules.harness.enabled);
        assert!(cfg.modules.herdr.enabled);
        assert!(!cfg.modules.env.enabled);
        assert!(!cfg.modules.dokploy.enabled);
        assert!(!cfg.modules.desktop.enabled);

        let tmp = std::env::temp_dir().join("aimen-atomic-config-test.toml");
        cfg.save(&tmp).expect("atomic save failed");
        let loaded = AppConfig::load_or_default(&tmp).expect("load failed");
        assert_eq!(loaded.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(loaded.profile, SystemProfile::Lite);
        let _ = fs::remove_file(&tmp);
    }
}
