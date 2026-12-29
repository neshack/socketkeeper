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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AuthRef {
    Key {
        /// `key_id` is the name this field carried before the IPC contract
        /// was fixed; the alias keeps a vault written by an older build
        /// readable instead of failing the whole unlock.
        #[serde(alias = "key_id")]
        key_id: String,
    },
    Password,
    Agent,
}

/// What the UI receives about a profile. The password itself never crosses the
/// IPC boundary; only the fact that one is stored does.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileView {
    pub id: String,
    pub label: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthRef,
    pub created_at: i64,
    pub last_opened_at: Option<i64>,
    pub has_password: bool,
}

impl ProfileView {
    pub fn new(profile: &Profile, has_password: bool) -> Self {
        Self {
            id: profile.id.clone(),
            label: profile.label.clone(),
            host: profile.host.clone(),
            port: profile.port,
            user: profile.user.clone(),
            auth: profile.auth.clone(),
            created_at: profile.created_at,
            last_opened_at: profile.last_opened_at,
            has_password,
        }
    }
}

/// A key as persisted inside the encrypted vault. `openssh_pem` is secret and
/// must never cross the IPC boundary; commands return `KeySummary` instead.
#[derive(Clone, Serialize, Deserialize)]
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

impl std::fmt::Debug for KeyRecord {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("KeyRecord")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("algorithm", &self.algorithm)
            .field("fingerprint", &self.fingerprint)
            .field("source", &self.source)
            .field("openssh_pem", &"<redacted>")
            .field("created_at", &self.created_at)
            .finish()
    }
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

/// A reusable secret as persisted inside the encrypted vault. `value` is
/// secret and must never cross the IPC boundary; commands return
/// `SecretSummary` instead.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretRecord {
    pub id: String,
    pub label: String,
    pub value: String,
    pub created_at: i64,
}

/// Redacted on purpose: a derived `Debug` would print the secret into any
/// future log or panic message that formats the record.
impl std::fmt::Debug for SecretRecord {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SecretRecord")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("value", &"<redacted>")
            .field("created_at", &self.created_at)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretSummary {
    pub id: String,
    pub label: String,
    pub created_at: i64,
}

impl From<&SecretRecord> for SecretSummary {
    fn from(secret: &SecretRecord) -> Self {
        Self {
            id: secret.id.clone(),
            label: secret.label.clone(),
            created_at: secret.created_at,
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
    pub has_recovery_key: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultCreated {
    pub status: VaultStatus,
    pub recovery_key: String,
}

/// One human approval request, as the UI receives it over the
/// `socketkeeper://secret-request` event. It carries no secret: the value
/// the human chooses travels only through `answer_secret_request` and from
/// there straight into the SSH channel.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretRequestPayload {
    pub id: String,
    pub profile_id: String,
    pub label: String,
    pub prompt: String,
    pub preview: String,
    /// Epoch milliseconds after which the request resolves as denied.
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpInfo {
    pub registry_path: String,
    pub binary_path: String,
    pub binary_exists: bool,
    pub live_bridges: usize,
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
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileInput {
    pub id: Option<String>,
    pub label: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthRef,
    /// Three states: a value stores it, an explicit `clear_password` removes
    /// it, and an omitted field keeps whatever the vault already holds.
    pub password: Option<String>,
    #[serde(default)]
    pub clear_password: bool,
}

impl std::fmt::Debug for ProfileInput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProfileInput")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("auth", &self.auth)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("clear_password", &self.clear_password)
            .finish()
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The exact shape the UI sends over IPC. This is the one place the two
    /// sides of the boundary are checked against each other: the Rust suites
    /// build `ProfileInput` values directly, so nothing else would catch a
    /// field name serde renames on one side only.
    #[test]
    fn profile_input_accepts_the_camel_case_key_reference() {
        let payload = r#"{
            "id": null,
            "label": "Staging server",
            "host": "192.0.2.10",
            "port": 2222,
            "user": "operator",
            "auth": { "kind": "key", "keyId": "6f1c" },
            "password": null
        }"#;
        let input: ProfileInput =
            serde_json::from_str(payload).expect("the UI payload must deserialize");
        match input.auth {
            AuthRef::Key { key_id } => assert_eq!(key_id, "6f1c"),
            other => panic!("expected a key reference, got {other:?}"),
        }
    }

    #[test]
    fn profile_input_reads_an_explicit_clear_password() {
        let payload = r#"{
            "id": "p1",
            "label": "Staging server",
            "host": "192.0.2.10",
            "port": 2222,
            "user": "operator",
            "auth": { "kind": "key", "keyId": "6f1c" },
            "password": null,
            "clearPassword": true
        }"#;
        let input: ProfileInput =
            serde_json::from_str(payload).expect("the clear payload must deserialize");
        assert!(
            input.clear_password,
            "an explicit clear must survive the boundary"
        );
        assert_eq!(input.password, None, "a clear never carries a value");
    }

    #[test]
    fn secret_summary_reaches_the_ui_without_the_value() {
        // The UI unit builds its list against this shape; the value must never
        // be part of it, so both facts are pinned where the edge is crossed.
        let summary = SecretSummary {
            id: "s1".into(),
            label: "deploy".into(),
            created_at: 42,
        };
        let wire = serde_json::to_value(&summary).unwrap();
        assert_eq!(wire["id"], "s1");
        assert_eq!(wire["label"], "deploy");
        assert_eq!(wire["createdAt"], 42);
        assert!(wire.get("value").is_none(), "the value never crosses IPC");
    }

    #[test]
    fn secret_request_payload_serializes_the_wire_contract() {
        // The UI unit builds the dialog against this event payload; the field
        // names are the contract, so pin them here where the edge is crossed.
        let payload = SecretRequestPayload {
            id: "s1".into(),
            profile_id: "p1".into(),
            label: "Contabo 2".into(),
            prompt: "password:".into(),
            preview: "sudo apt upgrade".into(),
            expires_at: 1_700_000_000_000,
        };
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value["id"], "s1");
        assert_eq!(value["profileId"], "p1");
        assert_eq!(value["label"], "Contabo 2");
        assert_eq!(value["prompt"], "password:");
        assert_eq!(value["preview"], "sudo apt upgrade");
        assert_eq!(value["expiresAt"], 1_700_000_000_000i64);
    }

    #[test]
    fn profile_input_accepts_the_payload_of_every_auth_kind() {
        for (auth, expected) in [
            (r#"{"kind":"password"}"#, "password"),
            (r#"{"kind":"agent"}"#, "agent"),
        ] {
            let payload = format!(
                r#"{{"id":"p1","label":"L","host":"h","port":22,"user":"u","auth":{auth}}}"#
            );
            let input: ProfileInput =
                serde_json::from_str(&payload).expect("the UI payload must deserialize");
            let actual = match input.auth {
                AuthRef::Key { .. } => "key",
                AuthRef::Password => "password",
                AuthRef::Agent => "agent",
            };
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn debug_formats_redact_secrets() {
        let key = KeyRecord {
            id: "k1".into(),
            label: "prod".into(),
            algorithm: "ssh-ed25519".into(),
            fingerprint: "SHA256:abc".into(),
            source: "openssh".into(),
            openssh_pem: "SUPER-SECRET-PEM-MATERIAL".into(),
            created_at: 1,
        };
        let key_dbg = format!("{key:?}");
        assert!(!key_dbg.contains("SUPER-SECRET-PEM-MATERIAL"));
        assert!(key_dbg.contains("<redacted>"));

        let input = ProfileInput {
            id: Some("p1".into()),
            label: "Staging".into(),
            host: "192.0.2.10".into(),
            port: 22,
            user: "op".into(),
            auth: AuthRef::Password,
            password: Some("SUPER-SECRET-PASSWORD".into()),
            clear_password: false,
        };
        let input_dbg = format!("{input:?}");
        assert!(!input_dbg.contains("SUPER-SECRET-PASSWORD"));
        assert!(input_dbg.contains("<redacted>"));
    }
}
