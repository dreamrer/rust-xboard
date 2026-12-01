use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use rand::RngExt;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::error::{AppError, AppResult};

/// PEM-encoded ECH (Encrypted Client Hello) key pair returned by `GET /server/manage/generateEchKey`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EchKeyPair {
    pub key: String,
    pub config: String,
}

/// Computes RFC 7748 `X25519(k, u)` via audited `x25519-dalek` (`M14`).
pub fn x25519(scalar: &[u8; 32], u_coord: &[u8; 32]) -> [u8; 32] {
    x25519_dalek::x25519(*scalar, *u_coord)
}

/// Computes X25519 public key from a 32-byte private key (`sodium_crypto_scalarmult_base`).
pub fn x25519_public_from_private(private_key: &[u8; 32]) -> [u8; 32] {
    x25519_dalek::x25519(*private_key, x25519_dalek::X25519_BASEPOINT_BYTES)
}

fn chunk_base64_64(data: &[u8]) -> String {
    let encoded = BASE64_STD.encode(data);
    let mut out = String::with_capacity(encoded.len() + encoded.len() / 64 + 2);
    for chunk in encoded.as_bytes().chunks(64) {
        if let Ok(s) = std::str::from_utf8(chunk) {
            out.push_str(s);
            out.push('\n');
        }
    }
    out
}

/// Generates an ECH (draft-ietf-tls-esni-18) PEM key pair matching `ManageController::generateEchKey`.
pub fn generate_ech_key_pair(public_name: &str) -> AppResult<EchKeyPair> {
    let trimmed = public_name.trim();
    if trimmed.is_empty() || trimmed.len() > 253 {
        return Err(AppError::validation(
            "public_name must be a valid domain (1-253 bytes)",
        ));
    }

    let mut private_key = [0u8; 32];
    rand::rng().fill(&mut private_key);
    let config_id: u8 = rand::rng().random();
    build_ech_key_pair_deterministic(trimmed, &private_key, config_id)
}

pub fn build_ech_key_pair_deterministic(
    public_name: &str,
    private_key: &[u8; 32],
    config_id: u8,
) -> AppResult<EchKeyPair> {
    let public_key = x25519_public_from_private(private_key);
    let name_bytes = public_name.as_bytes();
    let name_len = u8::try_from(name_bytes.len()).map_err(|_| {
        AppError::validation("public_name must be a valid domain (1-253 bytes)")
    })?;

    // ECHConfigContents (draft-ietf-tls-esni-18)
    let mut contents = Vec::with_capacity(64 + name_bytes.len());
    contents.push(config_id); // config_id
    contents.extend_from_slice(&0x0020u16.to_be_bytes()); // kem_id: DHKEM(X25519)
    contents.extend_from_slice(&32u16.to_be_bytes()); // public_key len
    contents.extend_from_slice(&public_key);
    contents.extend_from_slice(&8u16.to_be_bytes()); // cipher_suites byte length
    contents.extend_from_slice(&0x0001u16.to_be_bytes()); // HKDF-SHA256
    contents.extend_from_slice(&0x0001u16.to_be_bytes()); // AES-128-GCM
    contents.extend_from_slice(&0x0001u16.to_be_bytes()); // HKDF-SHA256
    contents.extend_from_slice(&0x0003u16.to_be_bytes()); // ChaCha20Poly1305
    contents.push(0); // max_name_length
    contents.push(name_len);
    contents.extend_from_slice(name_bytes);
    contents.extend_from_slice(&0u16.to_be_bytes()); // extensions: empty

    let contents_len = u16::try_from(contents.len())
        .map_err(|_| AppError::Internal(anyhow::anyhow!("ECH contents overflow")))?;

    // ECHConfig = version(0xfe0d) + length + contents
    let mut ech_config = Vec::with_capacity(4 + contents.len());
    ech_config.extend_from_slice(&0xfe0du16.to_be_bytes());
    ech_config.extend_from_slice(&contents_len.to_be_bytes());
    ech_config.extend_from_slice(&contents);

    let ech_config_len = u16::try_from(ech_config.len())
        .map_err(|_| AppError::Internal(anyhow::anyhow!("ECH config overflow")))?;

    // ECHConfigList = total_length + ech_config
    let mut ech_config_list = Vec::with_capacity(2 + ech_config.len());
    ech_config_list.extend_from_slice(&ech_config_len.to_be_bytes());
    ech_config_list.extend_from_slice(&ech_config);

    // ECH Keys payload = private_key_len(2) + key(32) + config_len(2) + config
    let mut ech_keys_payload = Vec::with_capacity(36 + ech_config.len());
    ech_keys_payload.extend_from_slice(&32u16.to_be_bytes());
    ech_keys_payload.extend_from_slice(private_key);
    ech_keys_payload.extend_from_slice(&ech_config_len.to_be_bytes());
    ech_keys_payload.extend_from_slice(&ech_config);

    let key_pem = format!(
        "-----BEGIN ECH KEYS-----\n{}-----END ECH KEYS-----",
        chunk_base64_64(&ech_keys_payload)
    );
    let config_pem = format!(
        "-----BEGIN ECH CONFIGS-----\n{}-----END ECH CONFIGS-----",
        chunk_base64_64(&ech_config_list)
    );

    Ok(EchKeyPair {
        key: key_pem,
        config: config_pem,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x25519_matches_rfc7748_section_6_1_vectors() {
        let alice_priv: [u8; 32] = hex::decode(
            "77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a",
        )
        .unwrap()
        .try_into()
        .unwrap();
        let expected_alice_pub =
            "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a";
        let actual_alice_pub = x25519_public_from_private(&alice_priv);
        assert_eq!(hex::encode(actual_alice_pub), expected_alice_pub);

        let bob_priv: [u8; 32] = hex::decode(
            "5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb",
        )
        .unwrap()
        .try_into()
        .unwrap();
        let expected_bob_pub =
            "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f";
        let actual_bob_pub = x25519_public_from_private(&bob_priv);
        assert_eq!(hex::encode(actual_bob_pub), expected_bob_pub);

        let shared_ab = x25519(&alice_priv, &actual_bob_pub);
        let shared_ba = x25519(&bob_priv, &actual_alice_pub);
        let expected_shared =
            "4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742";
        assert_eq!(hex::encode(shared_ab), expected_shared);
        assert_eq!(shared_ab, shared_ba);
    }

    #[test]
    fn generate_ech_key_pair_outputs_valid_pem_blocks() {
        let pair = generate_ech_key_pair("ech.example.com").unwrap();
        assert!(pair.key.starts_with("-----BEGIN ECH KEYS-----\n"));
        assert!(pair.key.ends_with("-----END ECH KEYS-----"));
        assert!(pair.config.starts_with("-----BEGIN ECH CONFIGS-----\n"));
        assert!(pair.config.ends_with("-----END ECH CONFIGS-----"));

        let b64: String = pair
            .config
            .lines()
            .filter(|l| !l.starts_with("-----"))
            .collect();
        let decoded = BASE64_STD.decode(b64).unwrap();
        assert_eq!(&decoded[2..4], &[0xfe, 0x0d]);
    }
}
