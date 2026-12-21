use crate::api::Job;
use crate::result::PushResult;
use crate::tally::TallyClient;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;

/// Decode the base64 `package_b64` field from a claimed job (whitespace tolerant).
pub fn decode_package_b64(package_b64: &str) -> std::result::Result<Vec<u8>, String> {
    let compact: String = package_b64
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace())
        .collect();
    if compact.is_empty() {
        return Err("Package is empty.".to_string());
    }
    BASE64_STANDARD
        .decode(compact.as_bytes())
        .map_err(|err| format!("Invalid base64 package: {err}"))
}

/// Decode and push a claimed job package to local TallyPrime. Never fails:
/// decode/zip/Tally errors are returned as a failed `PushResult` for the backend.
pub fn process_job_package(tally: &TallyClient, job: &Job) -> PushResult {
    let company = job.company.trim();
    match decode_package_b64(&job.package_b64) {
        Ok(bytes) => tally.push_zip_bytes(&bytes, company),
        Err(message) => PushResult::package_error(tally.url(), company, message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_base64_ignoring_whitespace() {
        let encoded = BASE64_STANDARD.encode(b"hello bridge");
        let wrapped = format!("{}\n  {}\n", &encoded[..4], &encoded[4..]);
        assert_eq!(decode_package_b64(&wrapped).unwrap(), b"hello bridge");
    }

    #[test]
    fn rejects_invalid_or_empty_base64() {
        assert!(decode_package_b64("").is_err());
        assert!(decode_package_b64("   \n").is_err());
        assert!(decode_package_b64("!!!not base64!!!").is_err());
    }
}
