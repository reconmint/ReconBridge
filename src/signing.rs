//! Self-check helpers for the "pending code signing" period.
//!
//! While the SignPath Foundation application is pending, shipped builds are
//! unsigned and Windows SmartScreen may warn on first run. `status`/pairing
//! output therefore prints this exe's SHA-256 and signature state with calm
//! guidance, so a user (or support) can verify they are running the official
//! file and understand the popup. Once signed builds ship, the same output
//! flips to the verified state automatically.
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;

/// SHA-256 (uppercase hex) of a file, streamed. `None` when unreadable.
pub fn sha256_hex(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect(),
    )
}

/// True when Windows verifies a trusted Authenticode signature for the file.
#[cfg(windows)]
pub fn has_trusted_signature(path: &Path) -> bool {
    use std::ffi::c_void;
    #[repr(C)]
    struct WinTrustFileInfo {
        cb_struct: u32,
        pcwch_filename: *const u16,
        h_file: *mut c_void,
        pg_known_subject: *mut c_void,
    }
    #[repr(C)]
    struct WinTrustData {
        cb_struct: u32,
        p_policy_callback_data: *mut c_void,
        p_sip_client_data: *mut c_void,
        dw_ui_choice: u32,
        fdw_revocation_checks: u32,
        dw_union_choice: u32,
        p_file: *mut WinTrustFileInfo,
        dw_state_action: u32,
        h_wvt_state_data: *mut c_void,
        pwsz_url_reference: *const u16,
        dw_prov_flags: u32,
        dw_ui_context: u32,
    }
    extern "system" {
        fn WinVerifyTrust(
            hwnd: *mut c_void,
            pg_action_id: *const u8,
            p_wvt_data: *mut WinTrustData,
        ) -> i32;
    }
    // WINTRUST_ACTION_GENERIC_VERIFY_V2 (00AAC56B-CD44-11D0-8CC2-00C04FC2D02D)
    const ACTION_GUID: [u8; 16] = [
        0x6B, 0xC5, 0xAA, 0x00, 0x44, 0xCD, 0xD0, 0x11, 0x8C, 0xC2, 0x00, 0xC0, 0x4F, 0xC2, 0xD0,
        0x2D,
    ];
    let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    let mut file_info = WinTrustFileInfo {
        cb_struct: std::mem::size_of::<WinTrustFileInfo>() as u32,
        pcwch_filename: wide.as_ptr(),
        h_file: std::ptr::null_mut(),
        pg_known_subject: std::ptr::null_mut(),
    };
    let mut data = WinTrustData {
        cb_struct: std::mem::size_of::<WinTrustData>() as u32,
        p_policy_callback_data: std::ptr::null_mut(),
        p_sip_client_data: std::ptr::null_mut(),
        dw_ui_choice: 2, // WTD_UI_NONE: never show UI
        fdw_revocation_checks: 0,
        dw_union_choice: 1, // WTD_CHOICE_FILE
        p_file: &mut file_info,
        dw_state_action: 0, // WTD_STATEACTION_VERIFY
        h_wvt_state_data: std::ptr::null_mut(),
        pwsz_url_reference: std::ptr::null(),
        dw_prov_flags: 0,
        dw_ui_context: 0,
    };
    let rc = unsafe {
        WinVerifyTrust(
            std::ptr::null_mut(),
            ACTION_GUID.as_ptr(),
            &mut data,
        )
    };
    rc == 0
}

#[cfg(not(windows))]
pub fn has_trusted_signature(_path: &Path) -> bool {
    false
}

/// Guidance lines for `status`/pairing output (pending-signing aware).
pub fn self_check_lines() -> Vec<String> {
    let exe = std::env::current_exe().unwrap_or_default();
    let mut lines = Vec::new();
    if let Some(hash) = sha256_hex(&exe) {
        lines.push(format!("Exe SHA-256 : {hash}"));
    }
    if has_trusted_signature(&exe) {
        lines.push(
            "Code signing: verified by Windows (trusted signature; SignPath Foundation certificate)"
                .to_string(),
        );
    } else {
        lines.push(
            "Code signing: unsigned build — SignPath Foundation application pending approval."
                .to_string(),
        );
        lines.push(
            "Windows SmartScreen may warn on first run (\"Windows protected your PC\")."
                .to_string(),
        );
        lines.push(
            "This is expected for a new unsigned app, not a problem with this download —"
                .to_string(),
        );
        lines.push(
            "click \"More info\" -> \"Run anyway\". Compare the SHA-256 above with reconmint.in/connect to verify your copy."
                .to_string(),
        );
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_of_known_file_matches() {
        let dir = std::env::temp_dir().join(format!("rb-signing-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("probe.bin");
        std::fs::write(&path, b"abc").unwrap();
        // SHA-256("abc") standard test vector.
        assert_eq!(
            sha256_hex(&path).as_deref(),
            Some("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsigned_or_missing_files_are_not_trusted() {
        let dir = std::env::temp_dir().join(format!("rb-signing-test2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("probe.bin");
        std::fs::write(&path, b"not a signed exe").unwrap();
        assert!(!has_trusted_signature(&path));
        assert!(!has_trusted_signature(&dir.join("missing.exe")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn self_check_lines_report_hash_and_state() {
        let lines = self_check_lines();
        assert!(lines.iter().any(|l| l.starts_with("Exe SHA-256")));
        assert!(lines.iter().any(|l| l.starts_with("Code signing:")));
    }
}
