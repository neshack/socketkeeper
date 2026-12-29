use serde::{Serialize, Serializer};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("the vault is locked")]
    Locked,
    #[error("a vault already exists at this location")]
    VaultExists,
    #[error("no vault found")]
    VaultMissing,
    #[error("wrong master password or damaged vault")]
    BadPassword,
    #[error("invalid recovery key or recovery is not configured")]
    BadRecoveryKey,
    #[error("that key could not be read: {0}")]
    BadKey(String),
    #[error("that key format is not supported yet")]
    UnsupportedKey,
    #[error("profile not found")]
    ProfileNotFound,
    #[error("key not found")]
    KeyNotFound,
    #[error("bridge failed: {0}")]
    Bridge(String),
    #[error("file error: {0}")]
    Io(String),
    #[error("cryptography error: {0}")]
    Crypto(String),
    #[error("vault error: {0}")]
    Store(String),
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        AppError::Io(e.to_string())
    }
}

impl From<serde_json::Error> for AppError {
    fn from(e: serde_json::Error) -> Self {
        AppError::Store(format!(
            "invalid JSON data (line {}, column {})",
            e.line(),
            e.column()
        ))
    }
}

/// Errors cross the IPC boundary as a plain message. Every message in this enum
/// is written to be safe to display: none of them interpolate secret material.
impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}
