use aes_gcm::aead::{Aead, Generate, Nonce};
use aes_gcm::{Aes256Gcm, KeyInit};

use crate::error::{AppError, AppResult};

#[derive(Clone)]
pub struct AiCrypto {
    cipher: Aes256Gcm,
}

impl std::fmt::Debug for AiCrypto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AiCrypto([redacted])")
    }
}

impl AiCrypto {
    pub fn new(hex_key: &str) -> AppResult<Self> {
        let decoded = hex::decode(hex_key.trim()).map_err(|_| {
            AppError::validation("AI_CONFIG_ENCRYPTION_KEY 必须是 64 位十六进制字符串")
        })?;
        if decoded.len() != 32 {
            return Err(AppError::validation(
                "AI_CONFIG_ENCRYPTION_KEY 必须对应 32 字节密钥",
            ));
        }
        let cipher = Aes256Gcm::new_from_slice(&decoded).map_err(|_| {
            AppError::Internal(anyhow::anyhow!(
                "Failed to initialize AI configuration cipher"
            ))
        })?;
        Ok(Self { cipher })
    }

    pub fn encrypt(&self, plaintext: &str) -> AppResult<(Vec<u8>, Vec<u8>, i32)> {
        if plaintext.is_empty() {
            return Err(AppError::validation("API Key 不能为空"));
        }
        let nonce = Nonce::<Aes256Gcm>::generate();
        let ciphertext = self
            .cipher
            .encrypt(&nonce, plaintext.as_bytes())
            .map_err(|_| {
                AppError::Internal(anyhow::anyhow!("Failed to encrypt AI provider API key"))
            })?;
        Ok((ciphertext, nonce.to_vec(), 1))
    }

    pub fn decrypt(&self, ciphertext: &[u8], nonce: &[u8]) -> AppResult<String> {
        if nonce.len() != 12 {
            return Err(AppError::Internal(anyhow::anyhow!(
                "Invalid AI provider key nonce"
            )));
        }
        let nonce = Nonce::<Aes256Gcm>::try_from(nonce)
            .map_err(|_| AppError::Internal(anyhow::anyhow!("Invalid AI provider key nonce")))?;
        let plaintext = self.cipher.decrypt(&nonce, ciphertext).map_err(|_| {
            AppError::Internal(anyhow::anyhow!("Failed to decrypt AI provider API key"))
        })?;
        String::from_utf8(plaintext).map_err(|_| {
            AppError::Internal(anyhow::anyhow!("AI provider API key is not valid UTF-8"))
        })
    }
}
