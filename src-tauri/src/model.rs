use serde::{Deserialize, Serialize};

/// A stored connection profile. Secrets are never part of this struct.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub label: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthRef,
    /// Epoch milliseconds.
    pub created_at: i64,
    pub last_opened_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AuthRef {
    Key { key_id: String },
    Password,
    Agent,
}

/// A key as persisted inside the encrypted vault. `openssh_pem` is secret and
/// must never cross the IPC boundary; commands return `KeySummary` instead.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyRecord {
    pub id: String,
    pub label: String,
    pub algorithm: String,
    pub fingerprint: String,
    pub source: String,
    pub openssh_pem: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeySummary {
    pub id: String,
    pub label: String,
    pub algorithm: String,
    pub fingerprint: String,
    pub source: String,
    pub created_at: i64,
}

impl From<&KeyRecord> for KeySummary {
    fn from(k: &KeyRecord) -> Self {
        Self {
            id: k.id.clone(),
            label: k.label.clone(),
            algorithm: k.algorithm.clone(),
            fingerprint: k.fingerprint.clone(),
            source: k.source.clone(),
            created_at: k.created_at,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultStatus {
    /// "absent" | "locked" | "unlocked"
    pub state: String,
    pub path: String,
    pub profile_count: usize,
    pub key_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeSnapshot {
    pub profile_id: String,
    /// "closed" | "opening" | "open" | "stale" | "closing" | "failed"
    pub phase: String,
    pub socket_path: Option<String>,
    pub agent_command: Option<String>,
    pub detail: Option<String>,
    pub opened_at: Option<i64>,
}

impl BridgeSnapshot {
    pub fn closed(profile_id: &str) -> Self {
        Self {
            profile_id: profile_id.to_string(),
            phase: "closed".into(),
            socket_path: None,
            agent_command: None,
            detail: None,
            opened_at: None,
        }
    }

    pub fn failed(profile_id: &str, detail: impl Into<String>) -> Self {
        Self {
            profile_id: profile_id.to_string(),
            phase: "failed".into(),
            socket_path: None,
            agent_command: None,
            detail: Some(detail.into()),
            opened_at: None,
        }
    }
}

/// Input for creating or updating a profile. A `None` id creates a new profile.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileInput {
    pub id: Option<String>,
    pub label: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthRef,
    pub password: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedKey {
    pub key: KeySummary,
    pub converted: bool,
    pub source_format: String,
}

pub fn now_millis() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
