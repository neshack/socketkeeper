//! Regression probes handed over by the independent verifier of S12.
//!
//! They exist because the writer's own tests started from Rust values, not
//! from the payload the UI actually sends, and because a rule about secrets
//! is only worth what its probes can disprove.

use crate::commands::apply_profile_input;
use crate::model::{AuthRef, KeyRecord, ProfileInput, ProfileView};
use crate::vault::Store;

fn store_with_key() -> Store {
    let mut store = Store::default();
    store.keys.push(KeyRecord {
        id: "k1".into(),
        label: "fixture".into(),
        algorithm: "ssh-rsa".into(),
        fingerprint: "SHA256:fixture".into(),
        source: "ppk".into(),
        openssh_pem: "-----BEGIN OPENSSH PRIVATE KEY-----\nSECRET-KEY-MATERIAL\n-----END OPENSSH PRIVATE KEY-----\n".into(),
        created_at: 1,
    });
    store
}

fn key_profile(id: &str, password: Option<&str>, clear: bool) -> ProfileInput {
    ProfileInput {
        id: Some(id.into()),
        label: "Verifier".into(),
        host: "192.0.2.10".into(),
        port: 2222,
        user: "operator".into(),
        auth: AuthRef::Key {
            key_id: "k1".into(),
        },
        password: password.map(str::to_string),
        clear_password: clear,
    }
}

fn stored<'a>(store: &'a Store, id: &str) -> Option<&'a str> {
    store.passwords.get(id).map(String::as_str)
}

#[test]
fn password_three_states_set_keep_replace_clear() {
    let mut store = store_with_key();
    apply_profile_input(&mut store, key_profile("p1", Some("first"), false)).unwrap();
    assert_eq!(stored(&store, "p1"), Some("first"));
    apply_profile_input(&mut store, key_profile("p1", None, false)).unwrap();
    assert_eq!(stored(&store, "p1"), Some("first"));
    apply_profile_input(&mut store, key_profile("p1", Some(""), false)).unwrap();
    assert_eq!(
        stored(&store, "p1"),
        Some("first"),
        "empty must never clear"
    );
    apply_profile_input(&mut store, key_profile("p1", Some("second"), false)).unwrap();
    assert_eq!(stored(&store, "p1"), Some("second"));
    apply_profile_input(&mut store, key_profile("p1", None, true)).unwrap();
    assert_eq!(stored(&store, "p1"), None);
}

#[test]
fn empty_password_never_satisfies_or_clears_password_auth() {
    let mut store = store_with_key();
    apply_profile_input(&mut store, key_profile("p1", Some("first"), false)).unwrap();
    let mut as_password = key_profile("p1", Some(""), false);
    as_password.auth = AuthRef::Password;
    apply_profile_input(&mut store, as_password).unwrap();
    assert_eq!(stored(&store, "p1"), Some("first"));
    let mut cleared = key_profile("p1", None, true);
    cleared.auth = AuthRef::Password;
    assert!(apply_profile_input(&mut store, cleared).is_err());
    assert_eq!(stored(&store, "p1"), Some("first"));
}

#[test]
fn ui_payload_without_id_and_with_empty_password_deserializes() {
    let no_id = r#"{"label":"L","host":"h","port":22,"user":"u","auth":{"kind":"key","keyId":"k1"},"password":null,"clearPassword":false}"#;
    let input: ProfileInput = serde_json::from_str(no_id).expect("new-profile payload");
    assert_eq!(input.id, None);
    assert!(matches!(&input.auth, AuthRef::Key { key_id } if key_id == "k1"));
    assert_eq!(input.password, None);
    assert!(!input.clear_password);

    let empty = r#"{"id":"p1","label":"L","host":"h","port":22,"user":"u","auth":{"kind":"key","keyId":"k1"},"password":""}"#;
    assert_eq!(
        serde_json::from_str::<ProfileInput>(empty)
            .unwrap()
            .password
            .as_deref(),
        Some("")
    );

    // The field name a pre-fix build persisted. It must keep loading instead of
    // failing the whole vault, and it must resolve to the same key.
    let old = r#"{"id":"p1","label":"L","host":"h","port":22,"user":"u","auth":{"kind":"key","key_id":"k1"}}"#;
    let legacy: ProfileInput = serde_json::from_str(old).expect("older vault shape must load");
    assert!(matches!(&legacy.auth, AuthRef::Key { key_id } if key_id == "k1"));
}

#[test]
fn profile_view_carries_only_presence_never_the_secret() {
    let mut store = store_with_key();
    let profile = apply_profile_input(&mut store, key_profile("p1", Some("first"), false)).unwrap();
    let view = ProfileView::new(&profile, true);
    let json = serde_json::to_value(&view).unwrap();
    let object = json.as_object().unwrap();
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "auth",
            "createdAt",
            "hasPassword",
            "host",
            "id",
            "label",
            "lastOpenedAt",
            "port",
            "user"
        ]
    );
    assert_eq!(
        object.get("hasPassword"),
        Some(&serde_json::Value::Bool(true))
    );
    assert!(!object.contains_key("password"));
    assert!(!json.to_string().contains("first"));
    assert!(!json.to_string().contains("PRIVATE KEY"));
}

#[test]
fn switching_to_agent_removes_the_password_even_with_a_value() {
    let mut store = store_with_key();
    apply_profile_input(&mut store, key_profile("p1", Some("first"), false)).unwrap();
    let mut to_agent = key_profile("p1", Some("new"), false);
    to_agent.auth = AuthRef::Agent;
    apply_profile_input(&mut store, to_agent).unwrap();
    assert_eq!(stored(&store, "p1"), None);
}
