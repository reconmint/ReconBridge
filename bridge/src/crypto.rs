//! Per-device job-package decryption (X25519 + ChaCha20-Poly1305).
//!
//! The device generates an X25519 keypair at pairing time. The private key
//! never leaves this PC (DPAPI-sealed in config on Windows); the public key
//! is registered with the server, which encrypts each claimed job package
//! to it with a fresh ephemeral keypair. Only this PC can decrypt.
//!
//! Wire format (must match backend/app/bridge/crypto.py):
//!   shared = X25519(device_private, ephemeral_public)
//!   key    = SHA256(shared || b"reconbridge-job-v1")
//!   plaintext = ChaCha20Poly1305(key).decrypt(nonce12, ciphertext+tag)
//! All blobs are standard base64.
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

pub const KEY_INFO: &[u8] = b"reconbridge-job-v1";

fn decode_b64(value: &str, label: &str) -> Result<Vec<u8>, String> {
    let compact: String = value.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    BASE64_STANDARD
        .decode(compact.as_bytes())
        .map_err(|err| format!("Invalid {label} (base64): {err}"))
}

fn derive_key(shared_secret: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(shared_secret);
    hasher.update(KEY_INFO);
    hasher.finalize().into()
}

/// Generate a fresh device keypair: (private bytes, public bytes).
pub fn generate_keypair() -> ([u8; 32], [u8; 32]) {
    let mut rng = rand::rngs::OsRng;
    let mut private = [0u8; 32];
    use rand::RngCore as _;
    rng.fill_bytes(&mut private);
    let public = public_key_bytes(&private);
    (private, public)
}

/// Derive the public key bytes for a device private key.
pub fn public_key_bytes(private: &[u8; 32]) -> [u8; 32] {
    let secret = StaticSecret::from(*private);
    *PublicKey::from(&secret).as_bytes()
}

/// Base64 of the public key bytes for a device private key.
pub fn public_key_b64(private: &[u8; 32]) -> String {
    BASE64_STANDARD.encode(public_key_bytes(private))
}

/// Decrypt a job package encrypted to this device's public key.
pub fn decrypt_package(
    device_private: &[u8; 32],
    ephemeral_public_b64: &str,
    nonce_b64: &str,
    ciphertext_b64: &str,
) -> Result<Vec<u8>, String> {
    let ephemeral_raw = decode_b64(ephemeral_public_b64, "ephemeral public key")?;
    let ephemeral_bytes: [u8; 32] = ephemeral_raw
        .as_slice()
        .try_into()
        .map_err(|_| "Invalid ephemeral public key: expected 32 bytes.".to_string())?;
    let nonce_raw = decode_b64(nonce_b64, "nonce")?;
    if nonce_raw.len() != 12 {
        return Err("Invalid nonce: expected 12 bytes.".to_string());
    }
    let ciphertext = decode_b64(ciphertext_b64, "ciphertext")?;

    let secret = StaticSecret::from(*device_private);
    let ephemeral_public = PublicKey::from(ephemeral_bytes);
    let shared = secret.diffie_hellman(&ephemeral_public);
    // An all-zero shared secret means a low-order ephemeral point: reject.
    if shared.as_bytes().iter().all(|byte| *byte == 0) {
        return Err("Invalid ephemeral public key (bad point).".to_string());
    }
    let key = derive_key(shared.as_bytes());
    let cipher = ChaCha20Poly1305::new(key.as_slice().into());
    cipher
        .decrypt(Nonce::from_slice(&nonce_raw), ciphertext.as_slice())
        .map_err(|_| "Package decryption failed (wrong key or tampered data).".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encrypt_for_test(
        device_public: &[u8; 32],
        plaintext: &[u8],
        ephemeral_private: [u8; 32],
        nonce: [u8; 12],
    ) -> (String, String, String) {
        let ephemeral_secret = StaticSecret::from(ephemeral_private);
        let ephemeral_public = PublicKey::from(&ephemeral_secret);
        let shared = ephemeral_secret.diffie_hellman(&PublicKey::from(*device_public));
        let key = derive_key(shared.as_bytes());
        let cipher = ChaCha20Poly1305::new(key.as_slice().into());
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce), plaintext)
            .expect("test encryption");
        (
            BASE64_STANDARD.encode(ephemeral_public.as_bytes()),
            BASE64_STANDARD.encode(nonce),
            BASE64_STANDARD.encode(ciphertext),
        )
    }

    #[test]
    fn roundtrip_encrypt_decrypt() {
        let (device_private, device_public) = generate_keypair();
        let (eph, nonce, ct) = encrypt_for_test(
            &device_public,
            b"PK\x03\x04test-package",
            [7u8; 32],
            [3u8; 12],
        );
        let plain = decrypt_package(&device_private, &eph, &nonce, &ct).unwrap();
        assert_eq!(plain, b"PK\x03\x04test-package");
    }

    #[test]
    fn rejects_wrong_key_and_tampered_ciphertext() {
        let (device_private, device_public) = generate_keypair();
        let (other_private, _) = generate_keypair();
        let (eph, nonce, ct) = encrypt_for_test(&device_public, b"secret", [9u8; 32], [1u8; 12]);
        assert!(decrypt_package(&other_private, &eph, &nonce, &ct).is_err());
        let mut tampered = BASE64_STANDARD.decode(ct.as_bytes()).unwrap();
        tampered[0] ^= 1;
        let tampered_b64 = BASE64_STANDARD.encode(tampered);
        assert!(decrypt_package(&device_private, &eph, &nonce, &tampered_b64).is_err());
    }

    #[test]
    fn rejects_malformed_blobs() {
        let (device_private, device_public) = generate_keypair();
        let (eph, nonce, ct) = encrypt_for_test(&device_public, b"x", [5u8; 32], [2u8; 12]);
        assert!(decrypt_package(&device_private, "!!!", &nonce, &ct).is_err());
        assert!(decrypt_package(&device_private, &eph, "AA==", &ct).is_err());
        assert!(decrypt_package(&device_private, &eph, &nonce, "").is_err());
    }

    // Vector generated by backend/app/bridge/crypto.py (fixed ephemeral +
    // nonce): proves Python<->Rust wire compatibility.
    #[test]
    fn decrypts_python_generated_vector() {
        let device_private: [u8; 32] = [
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
            0xff, 0x00,
        ];
        let (eph, nonce, ct) = python_vector();
        let plain = decrypt_package(&device_private, &eph, &nonce, &ct).unwrap();
        assert_eq!(plain, b"PK\x03\x04reconmint-bridge-test-zip-bytes");
    }

    fn python_vector() -> (String, String, String) {
        // ephemeral priv = bytes([7]*32), nonce = bytes(range(12)).
        (
            "E75P6uryBMf9M1j8nAByGIHRdCeBKCJ+xnTzf3/pe20=".to_string(),
            "AAECAwQFBgcICQoL".to_string(),
            "AY6Qr0fNYLkd4zlvaj4JGE61Jh0/9krNy7ZkcVA0XelfbudhRZiBsfXC7+mwud1rSaZZ".to_string(),
        )
    }
}
