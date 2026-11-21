use std::sync::Arc;

use tauri::State;
use zeroize::Zeroizing;

use crate::bridge::BridgeManager;
use crate::error::AppError;
use crate::keys;
use crate::model::{
    now_millis, AuthRef, BridgeSnapshot, ImportedKey, KeySummary, Profile, ProfileInput, VaultStatus,
};
use crate::vault::Vault;

pub struct AppState {
    pub vault: Arc<Vault>,
    pub bridges: Arc<BridgeManager>,
}

#[tauri::command]
pub fn vault_status(state: State<'_, AppState>) -> VaultStatus {
    state.vault.status()
}

#[tauri::command]
pub fn vault_create(state: State<'_, AppState>, password: String) -> Result<VaultStatus, AppError> {
    state.vault.create(&password)
}

#[tauri::command]
pub fn vault_unlock(state: State<'_, AppState>, password: String) -> Result<VaultStatus, AppError> {
    state.vault.unlock(&password)
}

#[tauri::command]
pub fn vault_lock(state: State<'_, AppState>) -> Result<VaultStatus, AppError> {
    state.bridges.close_all();
    state.vault.lock()
}

#[tauri::command]
pub fn list_profiles(state: State<'_, AppState>) -> Result<Vec<Profile>, AppError> {
    state.vault.with_store(|store| Ok(store.profiles.clone()))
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
    let label = if label.is_empty() { host.clone() } else { label };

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

    state.vault.with_store_mut(|store| {
        if let AuthRef::Key { key_id } = &input.auth {
            if !store.keys.iter().any(|k| &k.id == key_id) {
                return Err(AppError::KeyNotFound);
            }
        }

        let id = input
            .id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

        // Validate everything that can fail before touching the store, so a
        // rejected save never leaves a half-written profile in memory.
        if matches!(input.auth, AuthRef::Password) {
            let provided = input
                .password
                .as_deref()
                .map(|value| !value.is_empty())
                .unwrap_or(false);
            let already_stored = store.passwords.contains_key(&id);
            if !provided && !already_stored {
                return Err(AppError::Store(
                    "this profile needs a password to connect".into(),
                ));
            }
        }

        if let Some(password) = input.password.as_deref() {
            if matches!(input.auth, AuthRef::Password) && !password.is_empty() {
                store.passwords.insert(id.clone(), password.to_string());
            }
        } else if !matches!(input.auth, AuthRef::Password) {
            store.passwords.remove(&id);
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
    })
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
        let (pem, password) = match &profile.auth {
            AuthRef::Key { key_id } => {
                let key = store
                    .keys
                    .iter()
                    .find(|k| &k.id == key_id)
                    .ok_or(AppError::KeyNotFound)?;
                (Some(Zeroizing::new(key.openssh_pem.clone())), None)
            }
            AuthRef::Password => (
                None,
                store.passwords.get(&profile_id).map(|p| Zeroizing::new(p.clone())),
            ),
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
