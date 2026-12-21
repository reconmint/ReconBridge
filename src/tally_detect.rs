//! Detect a local TallyPrime installation and describe how to enable its
//! HTTP server on port 9000. Pure helpers are unit-tested; the Windows
//! registry/tasklist probes are thin wrappers around them.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TallyInstall {
    pub exe_path: PathBuf,
    pub version: String,
}

/// One uninstall-registry entry: (DisplayName, DisplayVersion, InstallLocation).
pub type RegistryEntry = (String, String, String);

/// Pick the TallyPrime install from uninstall-registry entries.
pub fn install_from_entries<F: Fn(&Path) -> bool>(
    entries: &[RegistryEntry],
    path_exists: F,
) -> Option<TallyInstall> {
    for (name, version, location) in entries {
        if !name.to_ascii_lowercase().contains("tallyprime") {
            continue;
        }
        let exe = PathBuf::from(location).join("tally.exe");
        if path_exists(&exe) {
            return Some(TallyInstall {
                exe_path: exe,
                version: version.clone(),
            });
        }
        // Registry knows the version even if the exe path probe missed;
        // fall through to the well-known paths below via version hint.
        let _ = version;
    }
    None
}

/// Well-known install locations, in preference order.
pub fn well_known_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(root) = std::env::var(var) {
            paths.push(PathBuf::from(root).join("TallyPrime").join("tally.exe"));
        }
    }
    paths
}

pub fn install_from_well_known_paths<F: Fn(&Path) -> bool>(
    candidates: &[PathBuf],
    version: &str,
    path_exists: F,
) -> Option<TallyInstall> {
    candidates
        .iter()
        .find(|p| path_exists(p))
        .map(|p| TallyInstall {
            exe_path: p.clone(),
            version: version.to_string(),
        })
}

/// Detect a TallyPrime installation on this PC, if any.
pub fn detect_tally_install() -> Option<TallyInstall> {
    #[cfg(windows)]
    {
        if let Some(install) = detect_from_registry() {
            return Some(install);
        }
    }
    install_from_well_known_paths(&well_known_paths(), "", |p| p.exists())
}

#[cfg(windows)]
fn detect_from_registry() -> Option<TallyInstall> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};
    use winreg::RegKey;

    let mut entries: Vec<RegistryEntry> = Vec::new();
    for subkey in [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    ] {
        let Ok(hk) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey_with_flags(subkey, KEY_READ)
        else {
            continue;
        };
        for name in hk.enum_keys().flatten() {
            let Ok(key) = hk.open_subkey(&name) else {
                continue;
            };
            let display: String = key.get_value("DisplayName").unwrap_or_default();
            let version: String = key.get_value("DisplayVersion").unwrap_or_default();
            let location: String = key.get_value("InstallLocation").unwrap_or_default();
            if !display.is_empty() {
                entries.push((display, version, location));
            }
        }
    }
    install_from_entries(&entries, |p| p.exists())
}

/// Is a tally.exe process currently running?
pub fn tally_process_running() -> bool {
    #[cfg(windows)]
    {
        // `tasklist` is part of Windows; no extra crate needed.
        if let Ok(out) = std::process::Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq tally.exe", "/NH"])
            .output()
        {
            let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
            return text.contains("tally.exe");
        }
        false
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Clear steps to enable TallyPrime's HTTP server on port 9000.
/// When `install` is None the steps start with installing TallyPrime.
pub fn enable_port_9000_steps(install: Option<&TallyInstall>) -> Vec<String> {
    let mut steps: Vec<String> = Vec::new();
    if install.is_none() {
        steps.push(
            "TallyPrime was not detected on this PC. To install it, download TallyPrime from https://tallysolutions.com/download/ and complete the setup."
                .to_string(),
        );
    }
    steps.push("Open TallyPrime and open the company you want to push into.".to_string());
    steps.push(
        "Press F1 -> Settings -> Connectivity -> Client/Server configuration.".to_string(),
    );
    steps.push("Set \"TallyPrime acts as\" to Server (or Both).".to_string());
    steps.push("Set Port to 9000, then Accept.".to_string());
    steps.push(
        "Keep TallyPrime open, then run `ReconBridge status` again to confirm it is reachable."
            .to_string(),
    );
    steps
}

/// Human-readable one-line install summary for status output.
pub fn describe_install(install: Option<&TallyInstall>) -> String {
    match install {
        Some(i) if i.version.is_empty() => format!("installed ({})", i.exe_path.display()),
        Some(i) => format!(
            "installed ({}), version {}",
            i.exe_path.display(),
            i.version
        ),
        None => "not detected".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<RegistryEntry> {
        vec![
            (
                "Some Other App".to_string(),
                "1.0".to_string(),
                r"C:\Program Files\Other".to_string(),
            ),
            (
                "TallyPrime".to_string(),
                "7.2.1".to_string(),
                r"C:\Program Files\TallyPrime".to_string(),
            ),
        ]
    }

    #[test]
    fn picks_tallyprime_entry_with_exe() {
        let install = install_from_entries(&entries(), |p| {
            p == Path::new(r"C:\Program Files\TallyPrime\tally.exe")
        })
        .expect("tally install");
        assert_eq!(install.version, "7.2.1");
        assert!(install.exe_path.ends_with("tally.exe"));
    }

    #[test]
    fn no_tallyprime_entry_means_not_installed() {
        let only_other = entries()[..1].to_vec();
        assert!(install_from_entries(&only_other, |_| true).is_none());
    }

    #[test]
    fn missing_exe_falls_back_to_well_known_paths() {
        let candidates = vec![PathBuf::from(r"C:\Program Files\TallyPrime\tally.exe")];
        // Nothing on disk: both probes miss (pure predicates, host-independent).
        assert!(install_from_well_known_paths(&candidates, "", |_| false).is_none());
        assert!(install_from_entries(&entries(), |_| false).is_none());
        // Well-known path present: found with the supplied version.
        let found = install_from_well_known_paths(&candidates, "7.2.1", |_| true).unwrap();
        assert_eq!(found.version, "7.2.1");
        assert_eq!(found.exe_path, candidates[0]);
    }

    #[test]
    fn steps_cover_port_9000_when_installed() {
        let install = TallyInstall {
            exe_path: PathBuf::from(r"C:\Program Files\TallyPrime\tally.exe"),
            version: "7.2.1".to_string(),
        };
        let text = enable_port_9000_steps(Some(&install)).join("\n");
        assert!(text.contains("F1"));
        assert!(text.contains("9000"));
        assert!(text.contains("Server (or Both)"));
        assert!(!text.contains("was not detected"));
    }

    #[test]
    fn steps_start_with_install_hint_when_missing() {
        let text = enable_port_9000_steps(None).join("\n");
        assert!(text.contains("was not detected"));
        assert!(text.contains("tallysolutions.com"));
        assert!(text.contains("9000"));
    }
}
