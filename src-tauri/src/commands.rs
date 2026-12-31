use std::path::PathBuf;
use std::sync::Arc;

use tauri::State;
use zeroize::Zeroizing;

use crate::bridge::BridgeManager;
use crate::error::AppError;
use crate::keys;
use crate::model::{
    AuthRef, BridgeSnapshot, ImportedKey, KeySummary, McpInfo, Profile, ProfileInput, ProfileView,
    SecretRecord, SecretSummary, VaultCreated, VaultStatus, now_millis,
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
    let password = Zeroizing::new(password);
    state.vault.create(&password)
}

#[tauri::command]
pub fn vault_unlock(state: State<'_, AppState>, password: String) -> Result<VaultStatus, AppError> {
    let password = Zeroizing::new(password);
    state.vault.unlock(&password)
}

#[tauri::command]
pub fn vault_recover(
    state: State<'_, AppState>,
    recovery_key: String,
    new_password: String,
) -> Result<VaultStatus, AppError> {
    let recovery_key = Zeroizing::new(recovery_key);
    let new_password = Zeroizing::new(new_password);
    state.vault.recover(&recovery_key, &new_password)
}

#[tauri::command]
pub fn vault_change_password(
    state: State<'_, AppState>,
    current_password: String,
    new_password: String,
) -> Result<VaultStatus, AppError> {
    let current_password = Zeroizing::new(current_password);
    let new_password = Zeroizing::new(new_password);
    state
        .vault
        .change_password(&current_password, &new_password)
}

#[tauri::command]
pub fn vault_regenerate_recovery_key(
    state: State<'_, AppState>,
    current_password: String,
) -> Result<String, AppError> {
    let current_password = Zeroizing::new(current_password);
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
    save_profile_to(&state, input)
}

pub(crate) fn save_profile_to(
    state: &AppState,
    input: ProfileInput,
) -> Result<ProfileView, AppError> {
    let (view, should_close) = state.vault.with_store_mut(|store| {
        let prev_snapshot = input.id.as_deref().and_then(|id| {
            store.profiles.iter().find(|p| p.id == id).map(|p| {
                (
                    p.clone(),
                    store.passwords.get(id).map(|pw| Zeroizing::new(pw.clone())),
                )
            })
        });
        let incoming_password = input.password.clone().map(Zeroizing::new);
        let clear_password = input.clear_password;
        let profile = apply_profile_input(store, input)?;
        let has_password = store.passwords.contains_key(&profile.id);
        let should_close = match prev_snapshot {
            Some((prev, prev_pw)) => {
                let pw_changed = clear_password
                    || incoming_password
                        .as_deref()
                        .filter(|v| !v.is_empty())
                        .is_some_and(|v| prev_pw.as_deref().map(String::as_str) != Some(v))
                    || store.passwords.get(&profile.id).map(String::as_str)
                        != prev_pw.as_deref().map(String::as_str);
                prev.host != profile.host
                    || prev.port != profile.port
                    || prev.user != profile.user
                    || prev.auth != profile.auth
                    || pw_changed
            }
            None => false,
        };
        Ok((ProfileView::new(&profile, has_password), should_close))
    })?;
    if should_close {
        let _ = state.bridges.close(&view.id);
    }
    Ok(view)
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
    if host.starts_with('-') {
        return Err(AppError::Store("the host cannot start with '-'".into()));
    }
    if user.starts_with('-') {
        return Err(AppError::Store("the user cannot start with '-'".into()));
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

        let id = match &input.id {
            Some(raw_id) => {
                if raw_id.is_empty()
                    || raw_id.len() > 128
                    || !raw_id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                    || !raw_id.chars().any(|c| c.is_ascii_alphanumeric())
                {
                    return Err(AppError::Store("the profile id is invalid".into()));
                }
                raw_id.clone()
            }
            None => uuid::Uuid::new_v4().to_string(),
        };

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
    delete_profile_from(&state, &id)
}

pub(crate) fn delete_profile_from(state: &AppState, id: &str) -> Result<(), AppError> {
    state.vault.with_store_mut(|store| {
        store.profiles.retain(|p| p.id != id);
        store.passwords.remove(id);
        Ok(())
    })?;
    let _ = state.bridges.close(id);
    Ok(())
}

#[tauri::command]
pub fn import_key_from_path(
    state: State<'_, AppState>,
    path: String,
    label: String,
    passphrase: Option<String>,
) -> Result<ImportedKey, AppError> {
    const MAX_KEY_BYTES: u64 = 1024 * 1024;
    let passphrase = passphrase.map(Zeroizing::new);
    state.vault.with_store(|_| Ok(()))?;
    let label = label.trim();
    if label.is_empty() {
        return Err(AppError::Store("the key label is required".into()));
    }
    let metadata = std::fs::metadata(&path).map_err(|e| AppError::Io(e.to_string()))?;
    if metadata.len() > MAX_KEY_BYTES {
        return Err(AppError::BadKey("the file is too large to be a key".into()));
    }
    let mut bytes = Zeroizing::new(std::fs::read(&path).map_err(|e| AppError::Io(e.to_string()))?);
    if bytes.len() > MAX_KEY_BYTES as usize {
        return Err(AppError::BadKey("the file is too large to be a key".into()));
    }
    let text = Zeroizing::new(
        String::from_utf8(std::mem::take(&mut *bytes))
            .map_err(|_| AppError::BadKey("the key file is not text".into()))?,
    );
    let parsed = keys::parse_key_text(
        label,
        &text,
        passphrase.as_ref().map(|p| p.as_str().to_string()),
    )?;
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
pub fn list_secrets(state: State<'_, AppState>) -> Result<Vec<SecretSummary>, AppError> {
    list_secrets_of(&state.vault)
}

#[tauri::command]
pub fn save_secret(
    state: State<'_, AppState>,
    label: String,
    value: String,
) -> Result<SecretSummary, AppError> {
    // The value is zeroized on drop; it only ever lives in the vault and in
    // the SSH channel it is injected into.
    let value = Zeroizing::new(value);
    save_secret_to(&state.vault, &label, &value)
}

#[tauri::command]
pub fn delete_secret(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    delete_secret_from(&state.vault, &id)
}

pub(crate) fn list_secrets_of(vault: &Vault) -> Result<Vec<SecretSummary>, AppError> {
    vault.with_store(|store| Ok(store.secrets.iter().map(SecretSummary::from).collect()))
}

/// The save path against a vault, so the validation and persistence rules can
/// be tested without a Tauri runtime. Validation runs inside the store guard:
/// a locked vault answers "locked" before anything else.
pub(crate) fn save_secret_to(
    vault: &Vault,
    label: &str,
    value: &str,
) -> Result<SecretSummary, AppError> {
    vault.with_store_mut(|store| {
        let label = label.trim();
        if label.is_empty() {
            return Err(AppError::Store("the secret label is required".into()));
        }
        // Whitespace-only is refused like the UI and the mock do, but a
        // value that merely contains spaces is stored exactly as given:
        // trimming a real passphrase would corrupt it.
        if value.trim().is_empty() {
            return Err(AppError::Store("the secret value is required".into()));
        }
        let record = SecretRecord {
            id: uuid::Uuid::new_v4().to_string(),
            label: label.to_string(),
            value: value.to_string(),
            created_at: now_millis(),
        };
        let summary = SecretSummary::from(&record);
        store.secrets.push(record);
        Ok(summary)
    })
}

pub(crate) fn delete_secret_from(vault: &Vault, id: &str) -> Result<(), AppError> {
    vault.with_store_mut(|store| {
        if !store.secrets.iter().any(|secret| secret.id == id) {
            return Err(AppError::Store("the secret is no longer stored".into()));
        }
        store.secrets.retain(|secret| secret.id != id);
        Ok(())
    })
}

/// Reads one stored secret by id. The value is zeroized on drop and the error
/// never interpolates it.
pub(crate) fn stored_secret_value(store: &Store, id: &str) -> Result<Zeroizing<String>, AppError> {
    store
        .secrets
        .iter()
        .find(|secret| secret.id == id)
        .map(|secret| Zeroizing::new(secret.value.clone()))
        .ok_or_else(|| AppError::Store("the secret is no longer stored".into()))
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
        if let Err(error) = state.vault.with_store_mut(|store| {
            if let Some(stored) = store.profiles.iter_mut().find(|p| p.id == profile_id) {
                stored.last_opened_at = opened_at;
            }
            Ok(())
        }) {
            let _ = state.bridges.close(&profile_id);
            return Err(error);
        }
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
    state.bridges.close(&profile.id)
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

/// Answers one secret-approval request raised by a shell session. The secret
/// is resolved here because this is where the vault lives; it is handed
/// straight to the waiting session and never returned to the caller.
#[tauri::command]
pub fn answer_secret_request(
    state: State<'_, AppState>,
    id: String,
    action: String,
    source: String,
    value: Option<String>,
) -> Result<(), AppError> {
    // The typed value is a plain `String` only for the instant it takes to
    // move it into a zeroizing answer; every exit path drops it zeroized.
    let value = value.map(Zeroizing::new);
    answer_secret_request_with(
        &state,
        &id,
        &action,
        &source,
        value.as_ref().map(|typed| typed.as_str()),
    )
}

pub(crate) fn answer_secret_request_with(
    state: &AppState,
    id: &str,
    action: &str,
    source: &str,
    value: Option<&str>,
) -> Result<(), AppError> {
    {
        state.bridges.resolve_secret_request(id, |pending| {
            // Only an approval from stored material needs the vault; a deny
            // must work even while the vault is locked. A lookup that fails
            // returns before the request is resolved, so it stays pending for
            // a retry within the timeout.
            let stored: Option<Zeroizing<String>> = if action == "approve" {
                match source {
                    "profile-password" => state.vault.with_store(|store| {
                        Ok(store
                            .passwords
                            .get(&pending.profile_id)
                            .map(|password| Zeroizing::new(password.clone())))
                    })?,
                    "stored-secret" => Some(state.vault.with_store(|store| {
                        stored_secret_value(store, value.unwrap_or_default())
                    })?),
                    _ => None,
                }
            } else {
                None
            };
            secret_for_answer(
                stored.as_ref().map(|secret| secret.as_str()),
                action,
                source,
                value,
            )
        })
    }
}

/// The human's answer resolved into the secret (if any) the session types.
/// Pure policy so the rules are testable without a live shell: a deny is
/// always `None`, an approval needs a non-empty typed value or a stored
/// secret, and every error is written to stay free of the value itself.
/// `stored_secret` is whatever the caller read from the vault for the chosen
/// source: the profile password or the reusable secret behind the given id.
pub(crate) fn secret_for_answer(
    stored_secret: Option<&str>,
    action: &str,
    source: &str,
    value: Option<&str>,
) -> Result<Option<Zeroizing<String>>, AppError> {
    match action {
        "deny" => Ok(None),
        "approve" => match source {
            "profile-password" => stored_secret
                .map(|password| Zeroizing::new(password.to_string()))
                .map(Some)
                .ok_or_else(|| {
                    AppError::Store(
                        "this profile has no stored password to use; type one instead".into(),
                    )
                }),
            "stored-secret" => stored_secret
                .map(|secret| Zeroizing::new(secret.to_string()))
                .map(Some)
                .ok_or_else(|| AppError::Store("the secret is no longer stored".into())),
            "typed" => value
                .filter(|typed| !typed.trim().is_empty())
                .map(|typed| Zeroizing::new(typed.to_string()))
                .map(Some)
                .ok_or_else(|| AppError::Store("a value is required to approve".into())),
            _ => Err(AppError::Store("unknown secret source".into())),
        },
        _ => Err(AppError::Store("unknown approval action".into())),
    }
}

#[tauri::command]
pub fn list_command_log(
    state: State<'_, AppState>,
    profile_id: Option<String>,
) -> Result<Vec<crate::command_log::CommandLogEntry>, AppError> {
    crate::command_log::list_for(state.bridges.command_log_path(), profile_id.as_deref())
}

#[tauri::command]
pub fn clear_command_log(
    state: State<'_, AppState>,
    profile_id: Option<String>,
) -> Result<(), AppError> {
    crate::command_log::clear_for(state.bridges.command_log_path(), profile_id.as_deref())
}

#[tauri::command]
pub fn export_command_report(
    state: State<'_, AppState>,
    profile_id: Option<String>,
    path: String,
) -> Result<(), AppError> {
    crate::command_log::export_report(
        state.bridges.command_log_path(),
        std::path::Path::new(&path),
        profile_id.as_deref(),
        crate::model::now_millis(),
    )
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
    #[cfg(debug_assertions)]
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

    // -----------------------------------------------------------------------
    // Secret approval answers
    // -----------------------------------------------------------------------

    #[test]
    fn a_deny_never_produces_a_secret() {
        let answer = secret_for_answer(Some("stored"), "deny", "profile-password", None).unwrap();
        assert!(answer.is_none());
        let answer = secret_for_answer(None, "deny", "typed", Some("typed-value")).unwrap();
        assert!(answer.is_none());
    }

    #[test]
    fn a_typed_approval_carries_the_typed_value() {
        let answer = secret_for_answer(None, "approve", "typed", Some("one-time-secret")).unwrap();
        assert_eq!(
            answer.expect("an approved value").as_str(),
            "one-time-secret"
        );
    }

    #[test]
    fn an_empty_typed_approval_is_refused_without_echoing_it() {
        for value in [None, Some(""), Some("   ")] {
            let error = secret_for_answer(None, "approve", "typed", value).unwrap_err();
            assert_eq!(
                error.to_string(),
                "vault error: a value is required to approve",
                "the error must never interpolate the blank value"
            );
        }
    }

    #[test]
    fn a_profile_password_approval_uses_the_stored_secret() {
        let answer =
            secret_for_answer(Some("stored-secret"), "approve", "profile-password", None).unwrap();
        assert_eq!(
            answer.expect("the stored password").as_str(),
            "stored-secret"
        );
    }

    #[test]
    fn a_profile_password_approval_without_a_stored_secret_is_refused() {
        let error = secret_for_answer(None, "approve", "profile-password", None).unwrap_err();
        assert!(error.to_string().contains("no stored password"), "{error}");
    }

    #[test]
    fn unknown_actions_and_sources_are_refused() {
        assert!(secret_for_answer(Some("s"), "approve", "clipboard", None).is_err());
        assert!(secret_for_answer(Some("s"), "maybe", "typed", Some("v")).is_err());
    }

    #[test]
    fn a_stored_secret_approval_uses_the_resolved_secret() {
        let answer = secret_for_answer(
            Some("reusable-value"),
            "approve",
            "stored-secret",
            Some("s1"),
        )
        .unwrap();
        assert_eq!(
            answer.expect("the stored secret").as_str(),
            "reusable-value"
        );
    }

    #[test]
    fn an_unresolved_stored_secret_approval_is_refused_secret_free() {
        let error = secret_for_answer(None, "approve", "stored-secret", Some("s1")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "vault error: the secret is no longer stored"
        );
    }

    // -----------------------------------------------------------------------
    // Reusable secrets
    // -----------------------------------------------------------------------

    fn unlocked_vault() -> (tempfile::TempDir, Vault) {
        use crate::crypto::KdfParams;

        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::new(dir.path().to_path_buf());
        vault
            .create_with_params(
                "master-password",
                KdfParams {
                    m_cost_kib: 8 * 1024,
                    t_cost: 1,
                    p_cost: 1,
                },
            )
            .unwrap();
        (dir, vault)
    }

    #[test]
    fn a_secret_roundtrips_through_save_list_and_delete() {
        let (_dir, vault) = unlocked_vault();
        let summary = save_secret_to(&vault, "  deploy key  ", "s3cr3t-value").unwrap();
        assert_eq!(summary.label, "deploy key", "the label is stored trimmed");
        assert_eq!(summary.id.len(), 36, "the id is a UUID v4 string");
        assert!(summary.created_at > 0);

        let listed = list_secrets_of(&vault).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, summary.id);
        assert_eq!(listed[0].label, "deploy key");

        delete_secret_from(&vault, &summary.id).unwrap();
        assert!(list_secrets_of(&vault).unwrap().is_empty());
    }

    #[test]
    fn a_blank_secret_label_is_refused() {
        let (_dir, vault) = unlocked_vault();
        for label in ["", "   ", "\t"] {
            let error = save_secret_to(&vault, label, "value").unwrap_err();
            assert_eq!(
                error.to_string(),
                "vault error: the secret label is required"
            );
        }
        assert!(list_secrets_of(&vault).unwrap().is_empty());
    }

    #[test]
    fn a_secret_value_is_required_but_never_trimmed() {
        let (_dir, vault) = unlocked_vault();
        let error = save_secret_to(&vault, "deploy", "").unwrap_err();
        assert_eq!(
            error.to_string(),
            "vault error: the secret value is required"
        );
        // Whitespace-only is refused, but a value with spaces inside or at
        // its edges is stored verbatim: it may be a real passphrase.
        assert!(save_secret_to(&vault, "deploy", "  ").is_err());
        let summary = save_secret_to(&vault, "deploy", " pass phrase ").unwrap();
        let stored = vault
            .with_store(|store| stored_secret_value(store, &summary.id))
            .unwrap();
        assert_eq!(stored.as_str(), " pass phrase ");
    }

    #[test]
    fn deleting_an_unknown_secret_is_refused() {
        let (_dir, vault) = unlocked_vault();
        let error = delete_secret_from(&vault, "not-a-real-id").unwrap_err();
        assert_eq!(
            error.to_string(),
            "vault error: the secret is no longer stored"
        );
    }

    #[test]
    fn a_locked_vault_refuses_every_secret_command() {
        let (_dir, vault) = unlocked_vault();
        vault.lock().unwrap();
        assert!(matches!(list_secrets_of(&vault), Err(AppError::Locked)));
        assert!(matches!(
            save_secret_to(&vault, "deploy", "value"),
            Err(AppError::Locked)
        ));
        assert!(matches!(
            delete_secret_from(&vault, "any-id"),
            Err(AppError::Locked)
        ));
    }

    fn test_state(dir: &std::path::Path) -> (AppState, Arc<BridgeManager>) {
        use crate::crypto::KdfParams;

        let vault = Arc::new(Vault::new(dir.to_path_buf()));
        vault
            .create_with_params(
                "master-password",
                KdfParams {
                    m_cost_kib: 8 * 1024,
                    t_cost: 1,
                    p_cost: 1,
                },
            )
            .unwrap();
        vault
            .with_store_mut(|store| {
                store.passwords.insert("p1".into(), "stored-secret".into());
                Ok(())
            })
            .unwrap();
        let bridges = Arc::new(BridgeManager::for_test(dir));
        let state = AppState {
            vault,
            bridges: Arc::clone(&bridges),
        };
        (state, bridges)
    }

    #[test]
    fn an_approval_from_the_stored_password_never_leaves_the_backend() {
        let dir = tempfile::tempdir().unwrap();
        let (state, bridges) = test_state(dir.path());
        let (id, mut receiver) = bridges.insert_pending_for_test("p1");

        answer_secret_request_with(&state, &id, "approve", "profile-password", None).unwrap();

        let secret = receiver.try_recv().unwrap().expect("approved");
        assert_eq!(secret.as_str(), "stored-secret");
    }

    #[test]
    fn an_approval_typed_in_the_dialog_reaches_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let (state, bridges) = test_state(dir.path());
        let (id, mut receiver) = bridges.insert_pending_for_test("p1");

        answer_secret_request_with(&state, &id, "approve", "typed", Some("typed-value")).unwrap();

        let secret = receiver.try_recv().unwrap().expect("approved");
        assert_eq!(secret.as_str(), "typed-value");
    }

    #[test]
    fn a_deny_works_even_while_the_vault_is_locked() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Arc::new(Vault::new(dir.path().to_path_buf()));
        let bridges = Arc::new(BridgeManager::for_test(dir.path()));
        let state = AppState {
            vault,
            bridges: Arc::clone(&bridges),
        };
        let (id, mut receiver) = bridges.insert_pending_for_test("p1");

        answer_secret_request_with(&state, &id, "deny", "typed", None).unwrap();

        assert!(matches!(receiver.try_recv(), Ok(None)));
    }

    #[test]
    fn an_approval_from_a_stored_secret_reaches_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let (state, bridges) = test_state(dir.path());
        let secret_id = save_secret_to(&state.vault, "deploy", "reusable-value")
            .unwrap()
            .id;
        let (id, mut receiver) = bridges.insert_pending_for_test("p1");

        answer_secret_request_with(&state, &id, "approve", "stored-secret", Some(&secret_id))
            .unwrap();

        let secret = receiver.try_recv().unwrap().expect("approved");
        assert_eq!(secret.as_str(), "reusable-value");
    }

    #[test]
    fn a_stale_stored_secret_answer_leaves_the_request_pending_for_a_retry() {
        let dir = tempfile::tempdir().unwrap();
        let (state, bridges) = test_state(dir.path());
        let (id, mut receiver) = bridges.insert_pending_for_test("p1");

        let error =
            answer_secret_request_with(&state, &id, "approve", "stored-secret", Some("gone"))
                .unwrap_err();
        assert_eq!(
            error.to_string(),
            "vault error: the secret is no longer stored"
        );
        assert!(
            matches!(
                receiver.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ),
            "a failed lookup must not resolve or drop the pending request"
        );

        answer_secret_request_with(&state, &id, "approve", "typed", Some("retry-value")).unwrap();
        let secret = receiver.try_recv().unwrap().expect("approved after retry");
        assert_eq!(secret.as_str(), "retry-value");
    }

    #[test]
    fn secret_approval_answers_are_not_refused_by_platform() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Arc::new(Vault::new(dir.path().to_path_buf()));
        let bridges = Arc::new(BridgeManager::for_test(dir.path()));
        let state = AppState { vault, bridges };
        let error = answer_secret_request_with(&state, "missing-request", "deny", "typed", None)
            .unwrap_err();
        assert!(
            error.to_string().contains("no longer pending"),
            "an unknown request must fail on its own state, not on the platform: {error}"
        );
    }

    #[test]
    fn apply_profile_input_rejects_leading_dash_in_user_or_host() {
        let mut store = store_with_key();

        let mut bad_host = key_profile(None);
        bad_host.host = "-oProxyCommand=id".into();
        let err = apply_profile_input(&mut store, bad_host).unwrap_err();
        assert!(err.to_string().contains("host"), "{err}");

        let mut bad_user = key_profile(None);
        bad_user.user = "-oPermitLocalCommand=yes".into();
        let err = apply_profile_input(&mut store, bad_user).unwrap_err();
        assert!(err.to_string().contains("user"), "{err}");

        assert!(store.profiles.is_empty());
    }

    #[test]
    fn apply_profile_input_rejects_invalid_ids() {
        let mut store = store_with_key();
        let too_long = "a".repeat(129);
        for bad_id in ["", "---", "___", "../etc", "a/b", "a b", too_long.as_str()] {
            let mut input = key_profile(None);
            input.id = Some(bad_id.into());
            let err = apply_profile_input(&mut store, input).unwrap_err();
            assert!(err.to_string().contains("profile id"), "{bad_id}: {err}");
        }
        assert!(store.profiles.is_empty());
    }

    fn state_with_profile(dir: &std::path::Path) -> (AppState, String) {
        use crate::crypto::KdfParams;

        let vault = Arc::new(Vault::new(dir.to_path_buf()));
        vault
            .create_with_params(
                "master-password",
                KdfParams {
                    m_cost_kib: 8 * 1024,
                    t_cost: 1,
                    p_cost: 1,
                },
            )
            .unwrap();
        vault
            .with_store_mut(|store| {
                *store = store_with_key();
                Ok(())
            })
            .unwrap();
        let bridges = Arc::new(BridgeManager::for_test(dir));
        let state = AppState { vault, bridges };
        let saved = save_profile_to(&state, key_profile(None)).unwrap();
        (state, saved.id)
    }

    #[test]
    fn delete_profile_closes_any_open_bridge() {
        let dir = tempfile::tempdir().unwrap();
        let (state, id) = state_with_profile(dir.path());
        let endpoint = state.bridges.open_placeholder_for_test(&id);
        let profile = state
            .vault
            .with_store(|store| Ok(store.profiles[0].clone()))
            .unwrap();
        assert_eq!(state.bridges.snapshot(&profile).phase, "open");

        delete_profile_from(&state, &id).unwrap();

        #[cfg(unix)]
        assert!(
            !PathBuf::from(&endpoint).exists(),
            "endpoint must be revoked on delete_profile"
        );
        assert_eq!(state.bridges.snapshot(&profile).phase, "closed");
        let registry = std::fs::read_to_string(dir.path().join("bridges.json")).unwrap();
        assert!(!registry.contains(&id));
    }

    #[test]
    fn save_profile_closes_open_bridge_when_connection_params_change() {
        let dir = tempfile::tempdir().unwrap();
        let (state, id) = state_with_profile(dir.path());
        let endpoint = state.bridges.open_placeholder_for_test(&id);
        let profile = state
            .vault
            .with_store(|store| Ok(store.profiles[0].clone()))
            .unwrap();
        assert_eq!(state.bridges.snapshot(&profile).phase, "open");

        let mut updated = key_profile(None);
        updated.id = Some(id);
        updated.host = "192.0.2.99".into();
        save_profile_to(&state, updated).unwrap();

        #[cfg(unix)]
        assert!(
            !PathBuf::from(&endpoint).exists(),
            "endpoint must be revoked when the connection params change"
        );
        assert_eq!(state.bridges.snapshot(&profile).phase, "closed");
    }
}
