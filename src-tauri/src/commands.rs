use std::path::PathBuf;
use std::sync::Arc;

use tauri::State;
use zeroize::Zeroizing;

use crate::bridge::BridgeManager;
use crate::error::AppError;
use crate::keys;
use crate::model::{
    AuthRef, BridgeSnapshot, ImportedKey, KeySummary, McpInfo, Profile, ProfileInput, ProfileView,
    VaultCreated, VaultStatus, now_millis,
};
use crate::vault::{Store, Vault};

pub struct AppState {
    pub vault: Arc<Vault>,
    pub bridges: Arc<BridgeManager>,
}

#[tauri::command]
pub fn vault_status(state: State<'_, AppState>) -> VaultStatus {
    state.vault.status()
}

#[tauri::command]
pub fn vault_create(
    state: State<'_, AppState>,
    password: String,
) -> Result<VaultCreated, AppError> {
    state.vault.create(&password)
}

#[tauri::command]
pub fn vault_unlock(state: State<'_, AppState>, password: String) -> Result<VaultStatus, AppError> {
    state.vault.unlock(&password)
}

#[tauri::command]
pub fn vault_recover(
    state: State<'_, AppState>,
    recovery_key: String,
    new_password: String,
) -> Result<VaultStatus, AppError> {
    state.vault.recover(&recovery_key, &new_password)
}

#[tauri::command]
pub fn vault_change_password(
    state: State<'_, AppState>,
    current_password: String,
    new_password: String,
) -> Result<VaultStatus, AppError> {
    state
        .vault
        .change_password(&current_password, &new_password)
}

#[tauri::command]
pub fn vault_regenerate_recovery_key(
    state: State<'_, AppState>,
    current_password: String,
) -> Result<String, AppError> {
    state.vault.regenerate_recovery_key(&current_password)
}

#[tauri::command]
pub fn vault_lock(state: State<'_, AppState>) -> Result<VaultStatus, AppError> {
    state.bridges.close_all();
    state.vault.lock()
}

#[tauri::command]
pub fn list_profiles(state: State<'_, AppState>) -> Result<Vec<ProfileView>, AppError> {
    state.vault.with_store(|store| {
        Ok(store
            .profiles
            .iter()
            .map(|profile| ProfileView::new(profile, store.passwords.contains_key(&profile.id)))
            .collect())
    })
}

#[tauri::command]
pub fn list_keys(state: State<'_, AppState>) -> Result<Vec<KeySummary>, AppError> {
    state
        .vault
        .with_store(|store| Ok(store.keys.iter().map(KeySummary::from).collect()))
}

#[tauri::command]
pub fn save_profile(
    state: State<'_, AppState>,
    input: ProfileInput,
) -> Result<ProfileView, AppError> {
    state.vault.with_store_mut(|store| {
        let profile = apply_profile_input(store, input)?;
        Ok(ProfileView::new(
            &profile,
            store.passwords.contains_key(&profile.id),
        ))
    })
}

/// The whole save path as a pure store mutation, so its rules can be tested
/// without a Tauri runtime. Everything that can fail is checked before any
/// mutation: a rejected save must not leave a half-written profile behind.
pub(crate) fn apply_profile_input(
    store: &mut Store,
    input: ProfileInput,
) -> Result<Profile, AppError> {
    let host = input.host.trim().to_string();
    let user = input.user.trim().to_string();
    let label = input.label.trim().to_string();
    if host.is_empty() || user.is_empty() {
        return Err(AppError::Store("host and user are required".into()));
    }
    if input.port == 0 {
        return Err(AppError::Store("port must be between 1 and 65535".into()));
    }
    let label = if label.is_empty() {
        host.clone()
    } else {
        label
    };

    // The host and user are pasted into an agent command and into a directory
    // name, so they get a strict charset instead of shell quoting alone.
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
    {
        return Err(AppError::Store(
            "the host contains characters that are not valid in a hostname".into(),
        ));
    }
    if !user
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(AppError::Store(
            "the user contains characters that are not valid in a user name".into(),
        ));
    }

    {
        if let AuthRef::Key { key_id } = &input.auth {
            if !store.keys.iter().any(|k| &k.id == key_id) {
                return Err(AppError::KeyNotFound);
            }
        }

        let id = input
            .id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

        // The password belongs to the profile, not to one auth kind: a key
        // profile may carry one for servers that ask for it after publickey.
        // Three states, so the UI never sends a stored secret back: a value
        // stores it, an explicit clear removes it, an omitted field keeps it.
        let password_after = if input.clear_password || matches!(input.auth, AuthRef::Agent) {
            None
        } else if let Some(value) = input.password.as_deref().filter(|value| !value.is_empty()) {
            Some(value.to_string())
        } else {
            store.passwords.get(&id).cloned()
        };

        if matches!(input.auth, AuthRef::Password) && password_after.is_none() {
            return Err(AppError::Store(
                "this profile needs a password to connect".into(),
            ));
        }

        // Validation is over: from here on the store may be mutated.
        match password_after {
            Some(password) => {
                store.passwords.insert(id.clone(), password);
            }
            None => {
                store.passwords.remove(&id);
            }
        }

        let profile = Profile {
            id: id.clone(),
            label,
            host,
            port: input.port,
            user,
            auth: input.auth.clone(),
            created_at: now_millis(),
            last_opened_at: None,
        };

        match store.profiles.iter_mut().find(|p| p.id == id) {
            Some(existing) => {
                existing.label = profile.label;
                existing.host = profile.host;
                existing.port = profile.port;
                existing.user = profile.user;
                existing.auth = profile.auth;
                Ok(existing.clone())
            }
            None => {
                store.profiles.push(profile.clone());
                Ok(profile)
            }
        }
    }
}

#[tauri::command]
pub fn delete_profile(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    state.vault.with_store_mut(|store| {
        store.profiles.retain(|p| p.id != id);
        store.passwords.remove(&id);
        Ok(())
    })
}

#[tauri::command]
pub fn import_key_from_path(
    state: State<'_, AppState>,
    path: String,
    label: String,
    passphrase: Option<String>,
) -> Result<ImportedKey, AppError> {
    let bytes = std::fs::read(&path).map_err(|e| AppError::Io(e.to_string()))?;
    if bytes.len() > 1024 * 1024 {
        return Err(AppError::BadKey("the file is too large to be a key".into()));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| AppError::BadKey("the key file is not text".into()))?;
    let parsed = keys::parse_key_text(&label, &text, passphrase)?;
    let summary = KeySummary::from(&parsed.record);
    let converted = parsed.converted;
    let source_format = parsed.source_format;
    state.vault.with_store_mut(|store| {
        store.keys.push(parsed.record);
        Ok(())
    })?;
    Ok(ImportedKey {
        key: summary,
        converted,
        source_format,
    })
}

#[tauri::command]
pub fn delete_key(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    state.vault.with_store_mut(|store| {
        if store
            .profiles
            .iter()
            .any(|p| matches!(&p.auth, AuthRef::Key { key_id } if key_id == &id))
        {
            return Err(AppError::Store(
                "a profile still uses this key; change it first".into(),
            ));
        }
        store.keys.retain(|k| k.id != id);
        Ok(())
    })
}

#[tauri::command]
pub fn open_bridge(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<BridgeSnapshot, AppError> {
    let (profile, pem, password) = state.vault.with_store(|store| {
        let profile = store
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .cloned()
            .ok_or(AppError::ProfileNotFound)?;
        let stored_password = store
            .passwords
            .get(&profile_id)
            .map(|password| Zeroizing::new(password.clone()));
        let (pem, password) = match &profile.auth {
            AuthRef::Key { key_id } => {
                let key = store
                    .keys
                    .iter()
                    .find(|k| &k.id == key_id)
                    .ok_or(AppError::KeyNotFound)?;
                // The stored password travels with a key profile on purpose:
                // it only answers a prompt the server raises after publickey.
                (
                    Some(Zeroizing::new(key.openssh_pem.clone())),
                    stored_password,
                )
            }
            AuthRef::Password => (None, stored_password),
            AuthRef::Agent => (None, None),
        };
        Ok((profile, pem, password))
    })?;

    let result = state.bridges.open(
        &profile,
        pem.as_ref().map(|p| p.as_str()),
        password.as_ref().map(|p| p.as_str()),
    )?;
    if result.phase == "open" {
        let opened_at = result.opened_at;
        state.vault.with_store_mut(|store| {
            if let Some(stored) = store.profiles.iter_mut().find(|p| p.id == profile_id) {
                stored.last_opened_at = opened_at;
            }
            Ok(())
        })?;
    }
    Ok(result)
}

#[tauri::command]
pub fn close_bridge(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<BridgeSnapshot, AppError> {
    let profile = state.vault.with_store(|store| {
        store
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .cloned()
            .ok_or(AppError::ProfileNotFound)
    })?;
    state.bridges.close(&profile)
}

#[tauri::command]
pub fn bridge_states(state: State<'_, AppState>) -> Result<Vec<BridgeSnapshot>, AppError> {
    let profiles = state.vault.with_store(|store| Ok(store.profiles.clone()))?;
    Ok(profiles
        .iter()
        .map(|profile| state.bridges.snapshot(profile))
        .collect())
}

#[tauri::command]
pub fn close_all_bridges(state: State<'_, AppState>) -> Result<Vec<BridgeSnapshot>, AppError> {
    state.bridges.close_all();
    let profiles = state.vault.with_store(|store| Ok(store.profiles.clone()))?;
    Ok(profiles
        .iter()
        .map(|profile| state.bridges.snapshot(profile))
        .collect())
}

#[tauri::command]
pub fn mcp_config(state: State<'_, AppState>) -> McpInfo {
    let (binary_path, binary_exists) = resolve_mcp_binary();
    McpInfo {
        registry_path: state.bridges.registry_path().display().to_string(),
        binary_path,
        binary_exists,
        live_bridges: state.bridges.live_count(),
    }
}

fn resolve_mcp_binary() -> (String, bool) {
    let binary = format!("socketkeeper-mcp{}", std::env::consts::EXE_SUFFIX);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(&binary));
        }
    }
    if let Some(workspace_root) = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent() {
        candidates.push(
            workspace_root
                .join("mcp")
                .join("target")
                .join("release")
                .join(&binary),
        );
        candidates.push(
            workspace_root
                .join("mcp")
                .join("target")
                .join("debug")
                .join(&binary),
        );
    }
    for candidate in &candidates {
        if candidate.exists() {
            return (candidate.display().to_string(), true);
        }
    }
    let fallback = candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from(binary));
    (fallback.display().to_string(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::KeyRecord;

    fn store_with_key() -> Store {
        let mut store = Store::default();
        store.keys.push(KeyRecord {
            id: "k1".into(),
            label: "staging_key".into(),
            algorithm: "ssh-rsa".into(),
            fingerprint: "SHA256:fixture".into(),
            source: "ppk".into(),
            openssh_pem: "-----BEGIN OPENSSH PRIVATE KEY-----".into(),
            created_at: 1,
        });
        store
    }

    fn key_profile(password: Option<&str>) -> ProfileInput {
        ProfileInput {
            id: Some("p1".into()),
            label: "Staging".into(),
            host: "192.0.2.10".into(),
            port: 2222,
            user: "operator".into(),
            auth: AuthRef::Key {
                key_id: "k1".into(),
            },
            password: password.map(str::to_string),
            clear_password: false,
        }
    }

    fn stored(store: &Store) -> Option<&str> {
        store.passwords.get("p1").map(String::as_str)
    }

    #[test]
    fn a_key_profile_stores_the_password_it_was_given() {
        let mut store = store_with_key();
        apply_profile_input(&mut store, key_profile(Some("correct horse"))).unwrap();
        assert_eq!(stored(&store), Some("correct horse"));
    }

    #[test]
    fn saving_a_key_profile_again_keeps_the_stored_password() {
        let mut store = store_with_key();
        apply_profile_input(&mut store, key_profile(Some("correct horse"))).unwrap();
        apply_profile_input(&mut store, key_profile(None)).unwrap();
        assert_eq!(stored(&store), Some("correct horse"));
    }

    #[test]
    fn an_explicit_clear_removes_the_password() {
        let mut store = store_with_key();
        apply_profile_input(&mut store, key_profile(Some("correct horse"))).unwrap();
        let mut input = key_profile(None);
        input.clear_password = true;
        apply_profile_input(&mut store, input).unwrap();
        assert_eq!(stored(&store), None);
    }

    #[test]
    fn switching_to_agent_drops_the_password() {
        let mut store = store_with_key();
        apply_profile_input(&mut store, key_profile(Some("correct horse"))).unwrap();
        let mut input = key_profile(None);
        input.auth = AuthRef::Agent;
        apply_profile_input(&mut store, input).unwrap();
        assert_eq!(stored(&store), None);
    }

    #[test]
    fn a_password_profile_still_needs_one() {
        let mut store = store_with_key();
        let mut input = key_profile(None);
        input.auth = AuthRef::Password;
        assert!(apply_profile_input(&mut store, input).is_err());
        assert_eq!(store.profiles.len(), 0);
    }

    #[test]
    fn a_password_profile_reuses_the_stored_password() {
        let mut store = store_with_key();
        apply_profile_input(&mut store, key_profile(Some("correct horse"))).unwrap();
        let mut input = key_profile(None);
        input.auth = AuthRef::Password;
        apply_profile_input(&mut store, input).unwrap();
        assert_eq!(stored(&store), Some("correct horse"));
        assert!(matches!(store.profiles[0].auth, AuthRef::Password));
    }

    #[test]
    fn a_rejected_save_leaves_the_store_untouched() {
        let mut store = store_with_key();
        apply_profile_input(&mut store, key_profile(Some("correct horse"))).unwrap();
        let mut input = key_profile(Some("other"));
        input.auth = AuthRef::Key {
            key_id: "gone".into(),
        };
        assert!(apply_profile_input(&mut store, input).is_err());
        assert_eq!(store.profiles.len(), 1);
        assert_eq!(stored(&store), Some("correct horse"));
    }
}
