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

/// Resolve a claimed job to plaintext package bytes: decrypts the
/// encrypted form with the device private key when present, otherwise
/// base64-decodes the legacy plaintext form.
pub fn package_bytes(
    job: &Job,
    device_private_key: Option<&[u8; 32]>,
) -> std::result::Result<Vec<u8>, String> {
    if let Some(encrypted) = &job.encrypted_package {
        let key = device_private_key
            .ok_or_else(|| "Job is encrypted but this PC has no device key. Re-pair ReconBridge.".to_string())?;
        return crate::crypto::decrypt_package(
            key,
            &encrypted.ephemeral_public_b64,
            &encrypted.nonce_b64,
            &encrypted.ciphertext_b64,
        );
    }
    decode_package_b64(&job.package_b64)
}

/// Decode and push a claimed job package to local TallyPrime. Never fails:
/// decode/zip/Tally errors are returned as a failed `PushResult` for the backend.
pub fn process_job_package(
    tally: &TallyClient,
    job: &Job,
    device_private_key: Option<&[u8; 32]>,
) -> PushResult {
    let company = job.company.trim();
    match package_bytes(job, device_private_key) {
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
    fn encrypted_job_never_falls_back_to_plaintext() {
        use crate::api::EncryptedPackage;
        use crate::crypto::generate_keypair;
        let (device_private, _public) = generate_keypair();
        let job = Job {
            job_id: "j".into(),
            download_id: String::new(),
            company: String::new(),
            filename: String::new(),
            package_b64: BASE64_STANDARD.encode(b"legacy-plaintext"),
            encrypted_package: Some(EncryptedPackage {
                ephemeral_public_b64: String::new(),
                nonce_b64: String::new(),
                ciphertext_b64: String::new(),
            }),
        };
        // Malformed encrypted payload errors even though package_b64 is set;
        // without a device key it errors too (no silent plaintext fallback).
        assert!(package_bytes(&job, None).is_err());
        assert!(package_bytes(&job, Some(&device_private)).is_err());
    }

    #[test]
    fn rejects_invalid_or_empty_base64() {
        assert!(decode_package_b64("").is_err());
        assert!(decode_package_b64("   \n").is_err());
        assert!(decode_package_b64("!!!not base64!!!").is_err());
    }
}
