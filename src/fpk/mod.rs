use anyhow::Result;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tar::{Builder, Header};

/// 1x1 dark-indigo valid PNG placeholder icon (used when no custom PNG is supplied).
const DEFAULT_ICON_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0x38, 0x53, 0x9E, 0x00,
    0x00, 0x01, 0x33, 0x00, 0xAE, 0x99, 0x3F, 0x4A, 0x78, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

const CMD_SCRIPTS: [&str; 9] = [
    "cmd/main",
    "cmd/install_init",
    "cmd/install_callback",
    "cmd/uninstall_init",
    "cmd/uninstall_callback",
    "cmd/upgrade_init",
    "cmd/upgrade_callback",
    "cmd/config_init",
    "cmd/config_callback",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortcutFpkSpec {
    pub app_id: String,
    pub display_name: String,
    pub version: String,
    pub entry_url: String,
    /// "iframe" or "url"
    pub open_mode: String,
    pub description: String,
    #[serde(skip)]
    pub icon_png: Option<Vec<u8>>,
}

pub fn is_valid_png(bytes: &[u8]) -> bool {
    bytes.len() > 8 && bytes[..8] == [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
}

/// Build an fnOS-compliant micro-wrapper `.fpk` archive in memory.
pub fn build_shortcut_fpk(spec: &ShortcutFpkSpec) -> Result<Vec<u8>> {
    let app_id = sanitize_app_id(&spec.app_id);
    let open_mode = if spec.open_mode == "url" {
        "url"
    } else {
        "iframe"
    };
    let icon_bytes: &[u8] = match spec.icon_png.as_deref() {
        Some(b) if is_valid_png(b) => b,
        _ => DEFAULT_ICON_PNG,
    };

    let ui_config = json!({
        ".url": {
            format!("{app_id}.Application"): {
                "title": spec.display_name,
                "icon": "images/icon_{0}.png",
                "type": open_mode,
                "url": spec.entry_url,
                "allUsers": true
            }
        }
    });
    let ui_config_bytes = serde_json::to_vec_pretty(&ui_config)?;

    let mut app_tgz_buf = Vec::new();
    {
        let enc = GzEncoder::new(&mut app_tgz_buf, Compression::default());
        let mut tar = Builder::new(enc);
        append_file(&mut tar, "ui/config", &ui_config_bytes, 0o644)?;
        append_file(&mut tar, "ui/images/icon_64.png", icon_bytes, 0o644)?;
        append_file(&mut tar, "ui/images/icon_256.png", icon_bytes, 0o644)?;
        tar.finish()?;
    }

    let checksum = format!("{:x}", md5::compute(&app_tgz_buf));

    let manifest = format!(
        "appname = {app_id}\n\
         version = {}\n\
         display_name = {}\n\
         desc = {}\n\
         platform = x86\n\
         source = thirdparty\n\
         maintainer = aimen\n\
         desktop_uidir = ui\n\
         desktop_applaunchname = {app_id}.Application\n\
         checksum = {checksum}\n",
        spec.version, spec.display_name, spec.description
    );

    let privilege = json!({
        "defaults": {
            "run-as": "package"
        }
    });
    let privilege_bytes = serde_json::to_vec_pretty(&privilege)?;
    let empty_resource = b"{}\n";

    let cmd_main =
        b"#!/bin/sh\ncase \"$1\" in\n  start|stop|status) exit 0 ;;\n  *) exit 0 ;;\nesac\n";
    let cmd_noop = b"#!/bin/sh\nexit 0\n";

    let mut fpk_buf = Vec::new();
    {
        let enc = GzEncoder::new(&mut fpk_buf, Compression::default());
        let mut tar = Builder::new(enc);

        append_file(&mut tar, "manifest", manifest.as_bytes(), 0o644)?;
        append_file(&mut tar, "app.tgz", &app_tgz_buf, 0o644)?;
        append_file(&mut tar, "ICON.PNG", icon_bytes, 0o644)?;
        append_file(&mut tar, "ICON_256.PNG", icon_bytes, 0o644)?;
        append_file(&mut tar, "config/privilege", &privilege_bytes, 0o644)?;
        append_file(&mut tar, "config/resource", empty_resource, 0o644)?;

        for script in CMD_SCRIPTS {
            let body: &[u8] = if script == "cmd/main" {
                cmd_main
            } else {
                cmd_noop
            };
            append_file(&mut tar, script, body, 0o755)?;
        }

        tar.finish()?;
    }

    Ok(fpk_buf)
}

fn append_file<W: std::io::Write>(
    tar: &mut Builder<W>,
    path: &str,
    data: &[u8],
    mode: u32,
) -> Result<()> {
    let clean = path.trim_start_matches("./");
    let mut header = Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(mode);
    header.set_mtime(1_735_000_000);
    header.set_cksum();
    tar.append_data(&mut header, clean, data)?;
    Ok(())
}

pub fn sanitize_app_id(raw: &str) -> String {
    let mut out = String::from("aimen-sc-");
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch == '-' || ch == '_' {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;
    use std::collections::HashMap;
    use std::io::Read;
    use tar::Archive;

    #[test]
    fn shortcut_fpk_satisfies_fnos_packaging_rules() {
        let bytes = build_shortcut_fpk(&ShortcutFpkSpec {
            app_id: "grafana_prod".into(),
            display_name: "Grafana".into(),
            version: "0.1.0".into(),
            entry_url: "/proxy/dokploy/grafana_prod/".into(),
            open_mode: "iframe".into(),
            description: "Dokploy shortcut via Aimen".into(),
            icon_png: None,
        })
        .expect("fpk build failed");

        let gz = GzDecoder::new(bytes.as_slice());
        let mut archive = Archive::new(gz);
        let mut files: HashMap<String, (u32, Vec<u8>)> = HashMap::new();

        for entry in archive.entries().unwrap() {
            let mut e = entry.unwrap();
            let path = e.path().unwrap().to_string_lossy().to_string();
            assert!(!path.starts_with("./"), "member has ./ prefix: {path}");
            let mode = e.header().mode().unwrap();
            let mut buf = Vec::new();
            e.read_to_end(&mut buf).unwrap();
            files.insert(path, (mode, buf));
        }

        for script in CMD_SCRIPTS {
            let (mode, _) = files.get(script).expect("missing cmd script");
            assert_eq!(mode & 0o111, 0o111, "{script} must be executable");
        }

        let (_, res_bytes) = files.get("config/resource").unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(res_bytes).unwrap();
        assert_eq!(parsed, json!({}));

        let (_, app_tgz) = files.get("app.tgz").unwrap();
        let expected_md5 = format!("{:x}", md5::compute(app_tgz));
        let manifest_str = String::from_utf8(files.get("manifest").unwrap().1.clone()).unwrap();
        assert!(manifest_str.contains(&format!("checksum = {expected_md5}")));
        assert!(!manifest_str.contains("\narch ="));
    }
}
