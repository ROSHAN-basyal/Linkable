//! Pairing commitment and six-digit code (PROTOCOL.md 2).

use sha2::{Digest, Sha256};

pub const NONCE_LEN: usize = 32;

pub fn commit(phone_nonce: &[u8; NONCE_LEN]) -> [u8; 32] {
    Sha256::new().chain_update(b"LK2-commit").chain_update(phone_nonce).finalize().into()
}

/// The code both screens show, always six digits. `spki_*` are raw SHA-256 values of the certificates
/// actually used in this TLS session.
pub fn code(
    spki_phone: &[u8; 32],
    spki_pc: &[u8; 32],
    phone_nonce: &[u8; NONCE_LEN],
    pc_nonce: &[u8; NONCE_LEN],
) -> String {
    let digest: [u8; 32] = Sha256::new()
        .chain_update(b"LK2-sas")
        .chain_update(spki_phone)
        .chain_update(spki_pc)
        .chain_update(phone_nonce)
        .chain_update(pc_nonce)
        .finalize()
        .into();
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    format!("{:06}", u64::from_be_bytes(first) % 1_000_000)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `device_id` of a certificate's SubjectPublicKeyInfo DER.
pub fn spki_hash(spki_der: &[u8]) -> [u8; 32] {
    Sha256::digest(spki_der).into()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The same file is checked by the Kotlin tests, so both sides must agree.
    #[test]
    fn matches_shared_vectors() {
        let raw = include_str!("../../../../docs/vectors.json");
        let vectors: serde_json::Value = serde_json::from_str(raw).unwrap();
        let bytes = |v: &serde_json::Value| -> [u8; 32] {
            let s = v.as_str().unwrap();
            let out: Vec<u8> = (0..32).map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap()).collect();
            out.try_into().unwrap()
        };
        let cases = vectors["pairing"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let np = bytes(&case["phone_nonce"]);
            assert_eq!(hex(&commit(&np)), case["commit"].as_str().unwrap());
            let code = code(&bytes(&case["spki_phone"]), &bytes(&case["spki_pc"]), &np, &bytes(&case["pc_nonce"]));
            assert_eq!(code, case["code"].as_str().unwrap());
        }
    }
}
