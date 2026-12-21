use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_API_BASE: &str = "https://reconmint.in";
pub const DEFAULT_TALLY_URL: &str = "http://127.0.0.1:9000";
pub const FALLBACK_DEVICE_NAME: &str = "ReconBridge";
pub const CONFIG_PATH_ENV: &str = "RECONMINT_BRIDGE_CONFIG";

/// Persisted bridge configuration stored in `config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_api_base")]
    pub api_base: String,
    /// Device token returned by the pairing flow (`rmb_...`). Empty = unpaired.
    /// In memory only: on disk it is stored DPAPI-sealed (below) on Windows.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device_token: String,
    /// DPAPI-sealed (base64) device token as stored on disk (Windows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_token_sealed: Option<String>,
    /// DPAPI-sealed (base64) X25519 private key for encrypted job packages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_private_key_sealed: Option<String>,
    /// Fallback private-key storage (base64) when DPAPI is unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_private_key_b64: Option<String>,
    /// Base64 X25519 public key registered with the server at pairing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_public_key_b64: Option<String>,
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
            device_token_sealed: None,
            device_private_key_sealed: None,
            device_private_key_b64: None,
            device_public_key_b64: None,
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

    /// Device X25519 private key bytes, unsealed in memory when present.
    pub fn device_private_key(&self) -> Option<[u8; 32]> {
        if let Some(sealed) = self.device_private_key_sealed.as_deref() {
            if let Some(bytes) = unseal_bytes(sealed) {
                if let Ok(key) = <[u8; 32]>::try_from(bytes.as_slice()) {
                    return Some(key);
                }
            }
        }
        let b64 = self.device_private_key_b64.as_deref()?;
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let bytes = STANDARD.decode(b64).ok()?;
        <[u8; 32]>::try_from(bytes.as_slice()).ok()
    }

    /// Store a device private key (DPAPI-sealed on Windows when available).
    pub fn set_device_private_key(&mut self, key: &[u8; 32]) {
        if let Some(sealed) = seal_bytes(key) {
            self.device_private_key_sealed = Some(sealed);
            self.device_private_key_b64 = None;
        } else {
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            self.device_private_key_b64 = Some(STANDARD.encode(key));
            self.device_private_key_sealed = None;
        }
        self.device_public_key_b64 =
            Some(crate::crypto::public_key_b64(key));
    }

    /// Generate a device keypair when missing. Returns true when changed
    /// (caller should save + register the public key).
    pub fn ensure_device_keypair(&mut self) -> bool {
        if let Some(existing) = self.device_private_key() {
            if self.device_public_key_b64.is_none() {
                self.device_public_key_b64 =
                    Some(crate::crypto::public_key_b64(&existing));
                return true;
            }
            return false;
        }
        let (private, _public) = crate::crypto::generate_keypair();
        self.set_device_private_key(&private);
        true
    }

    /// Load config from `path`; a missing file yields the defaults.
    /// Sealed tokens are unsealed in memory; legacy plaintext tokens are
    /// migrated to sealed storage on load (best effort).
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(raw) => {
                let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
                let mut cfg: Config = serde_json::from_str(raw)
                    .with_context(|| format!("Invalid config JSON at {}", path.display()))?;
                if let Some(sealed) = cfg.device_token_sealed.clone() {
                    // Stored sealed: recover the in-memory token. If sealing
                    // is unavailable/corrupt, stay unpaired (re-pair) but
                    // keep the blob so a later save does not destroy it.
                    if cfg.device_token.is_empty() {
                        if let Some(token) = unseal_secret(&sealed) {
                            cfg.device_token = token;
                        }
                    }
                } else if !cfg.device_token.is_empty() {
                    // Legacy plaintext: seal + rewrite now (best effort).
                    if let Some(sealed) = seal_secret(&cfg.device_token) {
                        cfg.device_token_sealed = Some(sealed);
                        cfg.device_token = String::new();
                        let _ = cfg.save(path);
                        if let Some(token) = cfg
                            .device_token_sealed
                            .as_deref()
                            .and_then(unseal_secret)
                        {
                            cfg.device_token = token;
                        }
                    }
                }
                // Migrate a fallback plaintext private key to sealed storage.
                if cfg.device_private_key_sealed.is_none() {
                    if let Some(key) = cfg.device_private_key() {
                        cfg.set_device_private_key(&key);
                        let _ = cfg.save(path);
                    }
                }
                Ok(cfg)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(err) => {
                Err(err).with_context(|| format!("Failed to read config at {}", path.display()))
            }
        }
    }

    /// Save config as pretty JSON, creating parent directories as needed.
    /// On Windows the device token is DPAPI-sealed before writing when
    /// sealing is available; the in-memory token is never persisted plain.
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut to_write = self.clone();
        if !to_write.device_token.is_empty() {
            if let Some(sealed) = seal_secret(&to_write.device_token) {
                to_write.device_token_sealed = Some(sealed);
                to_write.device_token = String::new();
            }
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).with_context(|| {
                    format!("Failed to create config directory {}", parent.display())
                })?;
            }
        }
        let mut data = serde_json::to_string_pretty(&to_write)?;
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

/// DPAPI-seal a secret for this Windows user (base64). `None` when DPAPI is
/// unavailable (non-Windows or sealing failed) — callers fall back to the
/// legacy plaintext field so behaviour is unchanged off Windows.
#[cfg(windows)]
fn seal_bytes(plain: &[u8]) -> Option<String> {
    dpapi_crypt(plain, true).map(|bytes| {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        STANDARD.encode(bytes)
    })
}

#[cfg(not(windows))]
fn seal_bytes(_plain: &[u8]) -> Option<String> {
    None
}

#[cfg(windows)]
fn unseal_bytes(sealed_b64: &str) -> Option<Vec<u8>> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let bytes = STANDARD.decode(sealed_b64).ok()?;
    dpapi_crypt(&bytes, false)
}

#[cfg(not(windows))]
fn unseal_bytes(_sealed_b64: &str) -> Option<Vec<u8>> {
    None
}

fn seal_secret(plain: &str) -> Option<String> {
    seal_bytes(plain.as_bytes())
}

/// Reverse [`seal_secret`].
fn unseal_secret(sealed_b64: &str) -> Option<String> {
    String::from_utf8(unseal_bytes(sealed_b64)?).ok()
}

#[cfg(windows)]
fn dpapi_crypt(input: &[u8], protect: bool) -> Option<Vec<u8>> {
    use std::ffi::c_void;
    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }
    extern "system" {
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            p_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
        fn LocalFree(hmem: *mut c_void) -> *mut c_void;
    }
    // CRYPTPROTECT_UI_FORBIDDEN: no UI prompts, ever.
    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x01;
    let mut input_blob = DataBlob {
        cb_data: input.len() as u32,
        pb_data: input.as_ptr() as *mut u8,
    };
    let mut out_blob = DataBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &input_blob,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        } else {
            CryptUnprotectData(
                &input_blob,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        }
    };
    if ok == 0 || out_blob.pb_data.is_null() {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize) }.to_vec();
    unsafe {
        LocalFree(out_blob.pb_data as *mut c_void);
    }
    // input_blob.pb_data borrows `input`; nothing to free.
    let _ = &mut input_blob;
    Some(bytes)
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
            device_token_sealed: None,
            device_private_key_sealed: None,
            device_private_key_b64: None,
            device_public_key_b64: None,
            tally_url: "http://localhost:9000".to_string(),
            device_name: "CA-LAPTOP".to_string(),
        };
        cfg.save(&path).expect("save config");
        assert!(path.exists());
        let loaded = Config::load(&path).expect("load config");
        // Loaded in-memory fields match (sealed form on disk may differ).
        assert_eq!(loaded.api_base, cfg.api_base);
        assert_eq!(loaded.device_token, cfg.device_token);
        assert_eq!(loaded.tally_url, cfg.tally_url);
        assert_eq!(loaded.device_name, cfg.device_name);
        #[cfg(windows)]
        {
            let raw = std::fs::read_to_string(&path).unwrap();
            assert!(
                !raw.contains("rmb_roundtrip_token"),
                "token must never be persisted in plaintext: {raw}"
            );
            assert!(raw.contains("device_token_sealed"), "sealed token expected: {raw}");
        }
        assert!(loaded.is_paired());
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn legacy_plaintext_token_is_migrated_to_sealed_on_load() {
        let path = unique_temp_path("migrate");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"device_token":"rmb_legacy_secret","device_name":"OLD-PC"}"#)
            .unwrap();
        let cfg = Config::load(&path).expect("load legacy config");
        assert_eq!(cfg.device_token, "rmb_legacy_secret");
        assert!(cfg.is_paired());
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("rmb_legacy_secret"), "plaintext must be migrated out: {raw}");
        assert!(raw.contains("device_token_sealed"), "sealed form expected: {raw}");
        // And it round-trips through the sealed form.
        let again = Config::load(&path).expect("reload migrated config");
        assert_eq!(again.device_token, "rmb_legacy_secret");
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn device_keypair_generates_once_and_roundtrips() {
        let mut cfg = Config::default();
        assert!(cfg.device_private_key().is_none());
        assert!(cfg.ensure_device_keypair());
        let key = cfg.device_private_key().expect("private key present");
        let public = cfg.device_public_key_b64.clone().expect("public key present");
        assert_eq!(public, crate::crypto::public_key_b64(&key));
        // Second ensure is a no-op (same key).
        assert!(!cfg.ensure_device_keypair());
        assert_eq!(cfg.device_private_key(), Some(key));

        let path = unique_temp_path("keypair");
        cfg.save(&path).expect("save config");
        let loaded = Config::load(&path).expect("load config");
        assert_eq!(loaded.device_private_key(), Some(key));
        assert_eq!(loaded.device_public_key_b64.as_deref(), Some(public.as_str()));
        #[cfg(windows)]
        {
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            let raw = std::fs::read_to_string(&path).unwrap();
            assert!(
                !raw.contains(&STANDARD.encode(key)),
                "private key must never be persisted plain: {raw}"
            );
            assert!(raw.contains("device_private_key_sealed"));
        }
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
