use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use rand_core::{OsRng, RngCore};
use zeroize::Zeroizing;

use crate::error::AppError;

pub const SALT_LEN: usize = 16;
pub const NONCE_LEN: usize = 24;
pub const KEY_LEN: usize = 32;

/// Binds every ciphertext to this application and vault version, so a blob
/// cannot be silently transplanted into another context.
const AAD: &[u8] = b"socketkeeper-vault-v1";

#[derive(Debug, Clone, Copy)]
pub struct KdfParams {
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl Default for KdfParams {
    fn default() -> Self {
        Self {
            m_cost_kib: 64 * 1024,
            t_cost: 3,
            p_cost: 1,
        }
    }
}

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    OsRng.fill_bytes(&mut buf);
    buf
}

/// Argon2id over the master password. The result is the vault key and never
/// leaves this process in a non-zeroized form.
pub fn derive_key(
    password: &str,
    salt: &[u8],
    params: &KdfParams,
) -> Result<Zeroizing<[u8; KEY_LEN]>, AppError> {
    let kdf = Params::new(
        params.m_cost_kib,
        params.t_cost,
        params.p_cost,
        Some(KEY_LEN),
    )
    .map_err(|e| AppError::Crypto(e.to_string()))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, kdf);
    let mut out = Zeroizing::new([0u8; KEY_LEN]);
    argon
        .hash_password_into(password.as_bytes(), salt, out.as_mut())
        .map_err(|e| AppError::Crypto(e.to_string()))?;
    Ok(out)
}

pub fn seal(key: &[u8; KEY_LEN], plaintext: &[u8]) -> Result<(Vec<u8>, Vec<u8>), AppError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let nonce = random_bytes(NONCE_LEN);
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad: AAD,
            },
        )
        .map_err(|_| AppError::Crypto("encryption failed".into()))?;
    Ok((nonce, ciphertext))
}

pub fn open(key: &[u8; KEY_LEN], nonce: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, AppError> {
    if nonce.len() != NONCE_LEN {
        return Err(AppError::Crypto("bad nonce length".into()));
    }
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad: AAD,
            },
        )
        .map_err(|_| AppError::BadPassword)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fast_params() -> KdfParams {
        KdfParams {
            m_cost_kib: 8 * 1024,
            t_cost: 1,
            p_cost: 1,
        }
    }

    #[test]
    fn derived_key_is_deterministic_for_same_salt() {
        let salt = [7u8; SALT_LEN];
        let a = derive_key("correct horse", &salt, &fast_params()).unwrap();
        let b = derive_key("correct horse", &salt, &fast_params()).unwrap();
        assert_eq!(*a, *b);
    }

    #[test]
    fn derived_key_changes_with_password_and_salt() {
        let a = derive_key("one", &[1u8; SALT_LEN], &fast_params()).unwrap();
        let b = derive_key("two", &[1u8; SALT_LEN], &fast_params()).unwrap();
        let c = derive_key("one", &[2u8; SALT_LEN], &fast_params()).unwrap();
        assert_ne!(*a, *b);
        assert_ne!(*a, *c);
    }

    #[test]
    fn seal_and_open_roundtrip() {
        let key = derive_key("pw", &[3u8; SALT_LEN], &fast_params()).unwrap();
        let (nonce, ct) = seal(&key, b"hello vault").unwrap();
        assert_ne!(&ct, b"hello vault");
        assert_eq!(open(&key, &nonce, &ct).unwrap(), b"hello vault");
    }

    #[test]
    fn tampered_ciphertext_is_rejected() {
        let key = derive_key("pw", &[4u8; SALT_LEN], &fast_params()).unwrap();
        let (nonce, mut ct) = seal(&key, b"hello vault").unwrap();
        ct[0] ^= 0x01;
        assert!(open(&key, &nonce, &ct).is_err());
    }

    #[test]
    fn wrong_key_is_rejected() {
        let a = derive_key("a", &[5u8; SALT_LEN], &fast_params()).unwrap();
        let b = derive_key("b", &[5u8; SALT_LEN], &fast_params()).unwrap();
        let (nonce, ct) = seal(&a, b"secret").unwrap();
        assert!(open(&b, &nonce, &ct).is_err());
    }
}
