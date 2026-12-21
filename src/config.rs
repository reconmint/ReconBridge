use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_API_BASE: &str = "https://reconmint.in";
pub const DEFAULT_TALLY_URL: &str = "http://127.0.0.1:9000";
pub const FALLBACK_DEVICE_NAME: &str = "ReconMint Bridge";
pub const CONFIG_PATH_ENV: &str = "RECONMINT_BRIDGE_CONFIG";

/// Persisted bridge configuration stored in `config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_api_base")]
    pub api_base: String,
    /// Device token returned by the pairing flow (`rmb_...`). Empty = unpaired.
    #[serde(default)]
    pub device_token: String,
    #[serde(default = "default_tally_url")]
    pub tally_url: String,
    #[serde(default = "default_device_name")]
    pub device_name: String,
}

fn default_api_base() -> String {
    DEFAULT_API_BASE.to_string()
}

fn default_tally_url() -> String {
    DEFAULT_TALLY_URL.to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            api_base: default_api_base(),
            device_token: String::new(),
            tally_url: default_tally_url(),
            device_name: default_device_name(),
        }
    }
}

impl Config {
    /// True when a device token has been saved by the pairing flow.
    pub fn is_paired(&self) -> bool {
        !self.device_token.trim().is_empty()
    }

    /// Load config from `path`; a missing file yields the defaults.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(raw) => {
                let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
                let cfg: Config = serde_json::from_str(raw)
                    .with_context(|| format!("Invalid config JSON at {}", path.display()))?;
                Ok(cfg)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(err) => {
                Err(err).with_context(|| format!("Failed to read config at {}", path.display()))
            }
        }
    }

    /// Save config as pretty JSON, creating parent directories as needed.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).with_context(|| {
                    format!("Failed to create config directory {}", parent.display())
                })?;
            }
        }
        let mut data = serde_json::to_string_pretty(self)?;
        data.push('\n');

        let mut tmp_name = path
            .file_name()
            .map(|name| name.to_os_string())
            .unwrap_or_else(|| "config.json".into());
        tmp_name.push(".tmp");
        let tmp = path.with_file_name(tmp_name);
        std::fs::write(&tmp, data.as_bytes())
            .with_context(|| format!("Failed to write config at {}", tmp.display()))?;
        if std::fs::rename(&tmp, path).is_err() {
            // Fall back to an in-place write if the destination cannot be replaced via rename.
            std::fs::write(path, data.as_bytes())
                .with_context(|| format!("Failed to write config at {}", path.display()))?;
            let _ = std::fs::remove_file(&tmp);
        }
        Ok(())
    }
}

/// Best-effort hostname detection without extra dependencies.
pub fn detect_hostname() -> Option<String> {
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// Default device name: hostname, falling back to `ReconMint Bridge`.
pub fn default_device_name() -> String {
    detect_hostname().unwrap_or_else(|| FALLBACK_DEVICE_NAME.to_string())
}

/// Pure config path resolver (testable without touching the real environment).
pub fn default_config_path_for(
    is_windows: bool,
    appdata: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    if is_windows {
        let base = appdata.filter(|value| !value.trim().is_empty())?;
        Some(
            PathBuf::from(base)
                .join("ReconMint")
                .join("Bridge")
                .join("config.json"),
        )
    } else {
        let base = home.filter(|value| !value.trim().is_empty())?;
        Some(
            PathBuf::from(base)
                .join(".config")
                .join("reconmint-bridge")
                .join("config.json"),
        )
    }
}

/// Windows: `%APPDATA%\ReconMint\Bridge\config.json`.
/// Other OS: `~/.config/reconmint-bridge/config.json`.
pub fn default_config_path() -> PathBuf {
    let appdata = std::env::var("APPDATA").ok();
    let home = std::env::var("HOME").ok();
    default_config_path_for(cfg!(windows), appdata.as_deref(), home.as_deref())
        .unwrap_or_else(|| PathBuf::from("reconmint-bridge-config.json"))
}

/// Resolve the active config path: `--config` > `RECONMINT_BRIDGE_CONFIG` > platform default.
pub fn config_path(cli_override: Option<&Path>) -> PathBuf {
    if let Some(path) = cli_override {
        if !path.as_os_str().is_empty() {
            return path.to_path_buf();
        }
    }
    if let Ok(env_path) = std::env::var(CONFIG_PATH_ENV) {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    default_config_path()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "reconmint-bridge-test-{}-{}-{}",
                label,
                std::process::id(),
                nanos
            ))
            .join("nested")
            .join("config.json")
    }

    #[test]
    fn config_save_and_load_roundtrip() {
        let path = unique_temp_path("roundtrip");
        let cfg = Config {
            api_base: "http://127.0.0.1:8123".to_string(),
            device_token: "rmb_roundtrip_token".to_string(),
            tally_url: "http://localhost:9000".to_string(),
            device_name: "CA-LAPTOP".to_string(),
        };
        cfg.save(&path).expect("save config");
        assert!(path.exists());
        let loaded = Config::load(&path).expect("load config");
        assert_eq!(loaded, cfg);
        assert!(loaded.is_paired());
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn config_missing_file_returns_defaults() {
        let path = unique_temp_path("missing");
        let cfg = Config::load(&path).expect("load default");
        assert_eq!(cfg.api_base, DEFAULT_API_BASE);
        assert_eq!(cfg.tally_url, DEFAULT_TALLY_URL);
        assert!(!cfg.is_paired());
        assert!(!cfg.device_name.trim().is_empty());
    }

    #[test]
    fn config_partial_json_fills_defaults() {
        let path = unique_temp_path("partial");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"device_token":"rmb_partial"}"#).unwrap();
        let cfg = Config::load(&path).expect("load partial");
        assert!(cfg.is_paired());
        assert_eq!(cfg.device_token, "rmb_partial");
        assert_eq!(cfg.api_base, DEFAULT_API_BASE);
        assert_eq!(cfg.tally_url, DEFAULT_TALLY_URL);
        assert!(!cfg.device_name.trim().is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn config_load_tolerates_utf8_bom() {
        let path = unique_temp_path("bom");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"device_token":"rmb_bom","device_name":"BOM-PC"}"#);
        std::fs::write(&path, bytes).unwrap();
        let cfg = Config::load(&path).expect("BOM config loads");
        assert_eq!(cfg.device_token, "rmb_bom");
        assert_eq!(cfg.device_name, "BOM-PC");
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn config_invalid_json_is_an_error() {
        let path = unique_temp_path("invalid");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{not json").unwrap();
        let err = Config::load(&path).expect_err("invalid config must fail");
        let message = format!("{err:#}");
        assert!(message.contains("Invalid config JSON"), "{message}");
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn default_config_path_windows_and_unix() {
        let win = default_config_path_for(
            true,
            Some(r"C:\Users\ca\AppData\Roaming"),
            Some(r"C:\Users\ca"),
        )
        .expect("windows path");
        assert_eq!(
            win,
            PathBuf::from(r"C:\Users\ca\AppData\Roaming")
                .join("ReconMint")
                .join("Bridge")
                .join("config.json")
        );
        let unix = default_config_path_for(false, None, Some("/home/ca")).expect("unix path");
        assert_eq!(
            unix,
            PathBuf::from("/home/ca")
                .join(".config")
                .join("reconmint-bridge")
                .join("config.json")
        );
        assert!(default_config_path_for(true, None, Some("/home/ca")).is_none());
        assert!(default_config_path_for(false, Some("x"), None).is_none());
    }

    #[test]
    fn config_path_cli_override_wins() {
        let override_path = PathBuf::from(r"C:\temp\bridge\custom.json");
        assert_eq!(config_path(Some(&override_path)), override_path);
    }
}
