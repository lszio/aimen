use crate::config::EnvModuleConfig;
use crate::core::AppContext;
use crate::modules::env::{bind_mount_prelude, sanitize_name, EnvEngineProbe, EnvProvider};
use std::path::Path;

pub struct NixProvider;

impl EnvProvider for NixProvider {
    fn id(&self) -> &'static str {
        "nix"
    }

    fn display_name(&self) -> &'static str {
        "Nix (Flakes + Determinate Installer)"
    }

    fn store_root(&self) -> &'static str {
        "/nix"
    }

    fn probe(&self, cfg: &EnvModuleConfig) -> EnvEngineProbe {
        let bin_ok = AppContext::command_exists(&cfg.nix_bin)
            || Path::new("/nix/var/nix/profiles/default/bin/nix").exists();
        let daemon_ok = Path::new("/nix/var/nix/daemon-socket/socket").exists();
        let store_exists = Path::new(self.store_root()).exists();
        let detail = if bin_ok && daemon_ok {
            "nix 命令与 nix-daemon 均已就绪".to_string()
        } else if bin_ok {
            "检测到 nix 命令，但未发现 nix-daemon socket".to_string()
        } else {
            "未安装 Nix，可使用一键安装向导初始化".to_string()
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
        let mount_prelude = bind_mount_prelude(store_mount_dir, "nix", self.store_root());
        let extra_conf = format!(
            "experimental-features = nix-command flakes\\nsubstituters = {}",
            cfg.nix_substituters
        );
        format!(
            "{mount_prelude}\
             curl --proto '=https' --tlsv1.2 -sSf -L https://install.determinate.systems/nix | \
             sh -s -- install --no-confirm --extra-conf \"{extra_conf}\" && \
             mkdir -p '{}'",
            cfg.profiles_dir
        )
    }

    fn profile_path(&self, cfg: &EnvModuleConfig, profile: &str) -> String {
        format!("{}/nix-{}", cfg.profiles_dir, sanitize_name(profile))
    }

    fn apply_profile_command(
        &self,
        cfg: &EnvModuleConfig,
        profile: &str,
        packages: &[String],
    ) -> String {
        let path = self.profile_path(cfg, profile);
        let nix_bin = if AppContext::command_exists(&cfg.nix_bin) {
            cfg.nix_bin.as_str()
        } else {
            "/nix/var/nix/profiles/default/bin/nix"
        };
        let installables = packages
            .iter()
            .map(|p| {
                if p.contains('#') {
                    p.clone()
                } else {
                    format!("nixpkgs#{p}")
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        let max_jobs_flag = if cfg.prefer_binary_only {
            " --option max-jobs 0"
        } else {
            ""
        };
        format!(
            "mkdir -p '{}' && {} profile install --extra-experimental-features 'nix-command flakes' --option substituters '{}'{max_jobs_flag} --profile '{}' {}",
            cfg.profiles_dir, nix_bin, cfg.nix_substituters, path, installables
        )
    }

    fn rollback_command(&self, cfg: &EnvModuleConfig, profile: &str) -> String {
        let path = self.profile_path(cfg, profile);
        format!(
            "{} profile rollback --extra-experimental-features 'nix-command flakes' --profile '{}'",
            cfg.nix_bin, path
        )
    }

    fn gc_command(&self, _cfg: &EnvModuleConfig) -> String {
        "nix-collect-garbage -d".to_string()
    }

    fn env_prelude(&self, cfg: &EnvModuleConfig, profile: &str) -> String {
        let path = self.profile_path(cfg, profile);
        if Path::new(&path).exists() {
            format!(
                "export PATH=\"{path}/bin:/nix/var/nix/profiles/default/bin:$PATH\"; export XDG_DATA_DIRS=\"{path}/share:${{XDG_DATA_DIRS:-/usr/local/share:/usr/share}}\"; "
            )
        } else {
            String::new()
        }
    }
}
