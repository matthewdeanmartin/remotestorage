//! Desktop builds need nothing here. `bundled-web` copies the Angular
//! manager bundle (`make bundle-web`) into the binary; the ESP32 firmware
//! also embeds its certificate and takes Wi-Fi settings from the
//! environment or from gitignored `.env` files (this directory, then the
//! file named by `MINIFRAMEWORK_ENV`). Values are never printed.
use std::path::{Path, PathBuf};

/// Reads `KEY=value` / `KEY = "value"` lines (comments, `export`, quotes).
fn parse(text: &str, want: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != want {
            continue;
        }
        let value = value.trim();
        let unquoted = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')));
        let value = match unquoted {
            Some(v) => v.to_string(),
            None => value.split('#').next().unwrap_or("").trim().to_string(),
        };
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}

/// Names accepted for each setting: one household `.env` serves every board.
fn aliases(key: &str) -> &'static [&'static str] {
    match key {
        "RS_WIFI_SSID" => &[
            "RS_WIFI_SSID",
            "MINIFRAMEWORK_WIFI_SSID",
            "WIFI_SSID",
            "MASTOMINI_WIFI_SSID",
            "NANACOIN_WIFI_SSID",
        ],
        "RS_WIFI_PASSWORD" => &[
            "RS_WIFI_PASSWORD",
            "MINIFRAMEWORK_WIFI_PASSWORD",
            "WIFI_PASSWORD",
            "MASTOMINI_WIFI_PASSWORD",
            "NANACOIN_WIFI_PASSWORD",
        ],
        "RS_LAN_APP_ORIGINS" => &["RS_LAN_APP_ORIGINS"],
        "RS_BUILD" => &["RS_BUILD"],
        _ => &[],
    }
}

const KEYS: [&str; 4] = [
    "RS_WIFI_SSID",
    "RS_WIFI_PASSWORD",
    "RS_LAN_APP_ORIGINS",
    "RS_BUILD",
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    if std::env::var_os("CARGO_FEATURE_BUNDLED_WEB").is_some() {
        let assets = root.join(".embuild/web/assets.rs");
        assert!(
            assets.exists(),
            "bundled-web needs the manager bundle: run `make bundle-web` first"
        );
        println!("cargo:rerun-if-changed={}", assets.display());
        std::fs::copy(&assets, out.join("assets.rs")).unwrap();
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("espidf") {
        return;
    }

    for ext in ["crt", "key"] {
        let source = root.join(format!("certs/remotestorage.{ext}"));
        println!("cargo:rerun-if-changed={}", source.display());
        std::fs::copy(&source, out.join(format!("server.{ext}")))
            .unwrap_or_else(|_| panic!("no {}: run `make certs`", source.display()));
    }

    #[cfg(feature = "esp32")]
    embuild::espidf::sysenv::output();

    println!("cargo:rerun-if-env-changed=MINIFRAMEWORK_ENV");
    let mut files: Vec<PathBuf> = vec![root.join(".env")];
    if let Some(extra) = std::env::var_os("MINIFRAMEWORK_ENV") {
        files.push(PathBuf::from(extra));
    }
    let sources: Vec<(PathBuf, String)> = files
        .into_iter()
        .filter_map(|path| {
            let text = std::fs::read_to_string(&path).ok()?;
            println!("cargo:rerun-if-changed={}", path.display());
            Some((path, text))
        })
        .collect();
    for key in KEYS {
        println!("cargo:rerun-if-env-changed={key}");
        if let Some(value) = aliases(key).iter().find_map(|k| std::env::var(k).ok()) {
            println!("cargo:rustc-env={key}={value}");
            continue;
        }
        let found = sources.iter().find_map(|(path, text)| {
            aliases(key)
                .iter()
                .find_map(|name| parse(text, name))
                .map(|value| (path.as_path(), value))
        });
        if let Some((path, value)) = found {
            let shown: &Path = path.strip_prefix(&root).unwrap_or(path);
            println!("cargo:warning={key} taken from {}", shown.display());
            println!("cargo:rustc-env={key}={value}");
        }
    }
}
