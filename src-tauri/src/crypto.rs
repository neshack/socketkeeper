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
pub const AAD: &[u8] = b"socketkeeper-vault-v1";
pub const AAD_V2_PAYLOAD: &[u8] = b"socketkeeper-vault-v2-payload";
pub const AAD_V2_SLOT_PASSWORD: &[u8] = b"socketkeeper-vault-v2-slot-password";
pub const AAD_V2_SLOT_RECOVERY: &[u8] = b"socketkeeper-vault-v2-slot-recovery";

/// 32-character unambiguous alphabet (omits 0, O, 1, I) for 5-bit-per-char encoding.
const RECOVERY_ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const RECOVERY_BYTES: usize = 20; // 160 bits -> 32 base32 chars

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

#[cfg_attr(not(test), allow(dead_code))]
pub fn seal(key: &[u8; KEY_LEN], plaintext: &[u8]) -> Result<(Vec<u8>, Vec<u8>), AppError> {
    seal_with_aad(key, plaintext, AAD)
}

pub fn open(key: &[u8; KEY_LEN], nonce: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, AppError> {
    open_with_aad(key, nonce, ciphertext, AAD)
}

pub fn seal_with_aad(
    key: &[u8; KEY_LEN],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), AppError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let nonce = random_bytes(NONCE_LEN);
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| AppError::Crypto("encryption failed".into()))?;
    Ok((nonce, ciphertext))
}

pub fn open_with_aad(
    key: &[u8; KEY_LEN],
    nonce: &[u8],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, AppError> {
    if nonce.len() != NONCE_LEN {
        return Err(AppError::Crypto("bad nonce length".into()));
    }
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| AppError::BadPassword)
}

pub fn generate_dek() -> Zeroizing<[u8; KEY_LEN]> {
    let mut dek = Zeroizing::new([0u8; KEY_LEN]);
    OsRng.fill_bytes(dek.as_mut());
    dek
}

/// Generates a 160-bit recovery key formatted as `SK-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX`.
pub fn generate_recovery_key() -> Zeroizing<String> {
    let mut bytes = Zeroizing::new([0u8; RECOVERY_BYTES]);
    OsRng.fill_bytes(bytes.as_mut());

    // Pack 160 bits (20 bytes) cleanly into 32 5-bit symbols.
    let mut raw = Zeroizing::new(String::with_capacity(32));
    let mut buffer: u16 = 0;
    let mut bits: u8 = 0;
    for &b in bytes.iter() {
        buffer = (buffer << 8) | u16::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            let idx = ((buffer >> bits) & 0x1f) as usize;
            raw.push(RECOVERY_ALPHABET[idx] as char);
        }
    }

    let mut formatted = Zeroizing::new(String::with_capacity(42));
    formatted.push_str("SK");
    for chunk in raw.as_bytes().chunks(4) {
        formatted.push('-');
        formatted.push_str(std::str::from_utf8(chunk).unwrap_or_default());
    }
    formatted
}

/// Normalizes user-entered recovery keys (case-insensitive, optional hyphens/spaces/SK prefix)
/// into the canonical 32-character symbol string.
pub fn normalize_recovery_key(raw: &str) -> Result<Zeroizing<String>, AppError> {
    let mut cleaned = Zeroizing::new(String::with_capacity(raw.len()));
    for c in raw.chars() {
        if !c.is_whitespace() && c != '-' {
            cleaned.push(c.to_ascii_uppercase());
        }
    }
    let body = if cleaned.len() == 34 && cleaned.starts_with("SK") {
        &cleaned[2..]
    } else {
        cleaned.as_str()
    };
    if body.len() != 32 || !body.bytes().all(|b| RECOVERY_ALPHABET.contains(&b)) {
        return Err(AppError::BadRecoveryKey);
    }
    Ok(Zeroizing::new(body.to_string()))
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

    #[test]
    fn aad_mismatch_is_rejected() {
        let key = generate_dek();
        let (nonce, ct) = seal_with_aad(&key, b"payload", AAD_V2_PAYLOAD).unwrap();
        assert!(open_with_aad(&key, &nonce, &ct, AAD_V2_SLOT_PASSWORD).is_err());
        assert_eq!(
            open_with_aad(&key, &nonce, &ct, AAD_V2_PAYLOAD).unwrap(),
            b"payload"
        );
    }

    #[test]
    fn recovery_key_roundtrips_through_normalization() {
        let key = generate_recovery_key();
        assert!(key.starts_with("SK-"));
        assert_eq!(key.len(), 42);
        let canonical = normalize_recovery_key(&key).unwrap();
        assert_eq!(canonical.len(), 32);

        let messy = key.to_lowercase().replace('-', " ");
        assert_eq!(*normalize_recovery_key(&messy).unwrap(), *canonical);
        assert_eq!(
            *normalize_recovery_key(canonical.as_str()).unwrap(),
            *canonical
        );
        assert!(normalize_recovery_key("SK-0000-0000").is_err());
        assert!(normalize_recovery_key("SK-1111-1111-1111-1111-1111-1111-1111-1111").is_err());
    }
}
