use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PlatformKind {
    Auto,
    Fnos,
    Linux,
    Docker,
    Macos,
    Windows,
}

impl Default for PlatformKind {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PlatformInfo {
    pub detected: PlatformKind,
    pub display_name: &'static str,
    pub shortcut_formats: Vec<&'static str>,
    pub default_store_hint: &'static str,
}

pub fn resolve_platform(configured: &PlatformKind) -> PlatformInfo {
    let detected = match configured {
        PlatformKind::Auto => detect_host_platform(),
        other => other.clone(),
    };

    match detected {
        PlatformKind::Fnos => PlatformInfo {
            detected: PlatformKind::Fnos,
            display_name: "fnOS (飞牛 OS)",
            shortcut_formats: vec!["fnos-fpk", "xdg-desktop"],
            default_store_hint: "/vol1/1000/aimen-store",
        },
        PlatformKind::Docker => PlatformInfo {
            detected: PlatformKind::Docker,
            display_name: "Docker Container",
            shortcut_formats: vec!["fnos-fpk", "xdg-desktop"],
            default_store_hint: "/data/aimen-store",
        },
        PlatformKind::Macos => PlatformInfo {
            detected: PlatformKind::Macos,
            display_name: "macOS",
            shortcut_formats: vec!["fnos-fpk"],
            default_store_hint: "$HOME/.local/share/aimen-store",
        },
        PlatformKind::Windows => PlatformInfo {
            detected: PlatformKind::Windows,
            display_name: "Windows",
            shortcut_formats: vec!["fnos-fpk"],
            default_store_hint: "C:\\aimen-store",
        },
        PlatformKind::Linux | PlatformKind::Auto => PlatformInfo {
            detected: PlatformKind::Linux,
            display_name: "Generic Linux (systemd / Desktop)",
            shortcut_formats: vec!["xdg-desktop", "fnos-fpk"],
            default_store_hint: "/var/lib/aimen/store",
        },
    }
}

fn detect_host_platform() -> PlatformKind {
    if std::env::var("TRIM_APPDEST").is_ok()
        || Path::new("/etc/fnos-release").exists()
        || Path::new("/usr/trim").exists()
    {
        return PlatformKind::Fnos;
    }
    if Path::new("/.dockerenv").exists() {
        return PlatformKind::Docker;
    }
    if cfg!(target_os = "macos") {
        return PlatformKind::Macos;
    }
    if cfg!(target_os = "windows") {
        return PlatformKind::Windows;
    }
    PlatformKind::Linux
}

/// Generate a Freedesktop `.desktop` launcher for Linux desktops (niri, UOS, Ubuntu, XFCE, GNOME).
pub fn build_xdg_desktop_entry(id: &str, display_name: &str, launch_url: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={display_name}\n\
         Comment=Aimen managed shortcut ({id})\n\
         Exec=xdg-open {launch_url}\n\
         Icon=applications-internet\n\
         Terminal=false\n\
         Categories=Network;Development;\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_explicit_platforms_and_builds_xdg_desktop() {
        let fnos = resolve_platform(&PlatformKind::Fnos);
        assert_eq!(fnos.detected, PlatformKind::Fnos);
        assert!(fnos.shortcut_formats.contains(&"fnos-fpk"));

        let linux = resolve_platform(&PlatformKind::Linux);
        assert_eq!(linux.detected, PlatformKind::Linux);
        assert!(linux.shortcut_formats.contains(&"xdg-desktop"));

        let desktop = build_xdg_desktop_entry(
            "grafana",
            "Grafana",
            "http://127.0.0.1:18780/proxy/dokploy/grafana/",
        );
        assert!(desktop.contains("[Desktop Entry]"));
        assert!(desktop.contains("Name=Grafana"));
        assert!(desktop.contains("Exec=xdg-open http://127.0.0.1:18780/proxy/dokploy/grafana/"));
    }
}
