use crate::config::EnvModuleConfig;
use crate::core::AppContext;
use crate::modules::env::{bind_mount_prelude, sanitize_name, EnvEngineProbe, EnvProvider};
use std::path::Path;

pub struct GuixProvider;

impl EnvProvider for GuixProvider {
    fn id(&self) -> &'static str {
        "guix"
    }

    fn display_name(&self) -> &'static str {
        "GNU Guix"
    }

    fn store_root(&self) -> &'static str {
        "/gnu"
    }

    fn probe(&self, cfg: &EnvModuleConfig) -> EnvEngineProbe {
        let bin_ok = AppContext::command_exists(&cfg.guix_bin);
        let daemon_ok = Path::new("/var/guix/daemon-socket/socket").exists();
        let store_exists = Path::new(self.store_root()).exists();
        let detail = if bin_ok && daemon_ok {
            "guix 命令与 guix-daemon 均已就绪".to_string()
        } else if bin_ok {
            "检测到 guix 命令，但未发现 guix-daemon socket".to_string()
        } else {
            "未安装 Guix，可使用一键安装向导初始化".to_string()
        };
        EnvEngineProbe {
            provider: self.id().to_string(),
            display_name: self.display_name().to_string(),
            binary_found: bin_ok,
            daemon_running: daemon_ok,
            store_root: self.store_root().to_string(),
            store_exists,
            detail,
        }
    }

    fn bootstrap_command(&self, cfg: &EnvModuleConfig, store_mount_dir: Option<&str>) -> String {
        let mount_prelude = bind_mount_prelude(store_mount_dir, "gnu", self.store_root());
        format!(
            "{mount_prelude}\
             curl -fsSL https://git.savannah.gnu.org/cgit/guix.git/plain/etc/guix-install.sh -o /tmp/guix-install.sh && \
             chmod +x /tmp/guix-install.sh && \
             GUIX_ALLOW_OVERWRITE=1 yes | sh /tmp/guix-install.sh && \
             mkdir -p '{}'",
            cfg.profiles_dir
        )
    }

    fn profile_path(&self, cfg: &EnvModuleConfig, profile: &str) -> String {
        format!("{}/guix-{}", cfg.profiles_dir, sanitize_name(profile))
    }

    fn apply_profile_command(
        &self,
        cfg: &EnvModuleConfig,
        profile: &str,
        packages: &[String],
    ) -> String {
        let path = self.profile_path(cfg, profile);
        let pkgs = packages.join(" ");
        format!(
            "mkdir -p '{}' && {} package --substitute-urls='{}' -p '{}' -i {}",
            cfg.profiles_dir, cfg.guix_bin, cfg.guix_substitute_urls, path, pkgs
        )
    }

    fn rollback_command(&self, cfg: &EnvModuleConfig, profile: &str) -> String {
        let path = self.profile_path(cfg, profile);
        format!("{} package -p '{}' --roll-back", cfg.guix_bin, path)
    }

    fn gc_command(&self, cfg: &EnvModuleConfig) -> String {
        format!(
            "{} gc --delete-generations=1m && {} gc",
            cfg.guix_bin, cfg.guix_bin
        )
    }

    fn env_prelude(&self, cfg: &EnvModuleConfig, profile: &str) -> String {
        let path = self.profile_path(cfg, profile);
        if Path::new(&path).exists() {
            format!(
                "export GUIX_PROFILE='{path}'; [ -f \"$GUIX_PROFILE/etc/profile\" ] && . \"$GUIX_PROFILE/etc/profile\"; export PATH=\"$GUIX_PROFILE/bin:$PATH\"; "
            )
        } else {
            String::new()
        }
    }
}
