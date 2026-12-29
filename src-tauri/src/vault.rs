use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::{self, KdfParams};
use crate::error::AppError;
use crate::model::{KeyRecord, Profile, SecretRecord, VaultCreated, VaultStatus};

const VAULT_VERSION_V1: u32 = 1;
const VAULT_VERSION_V2: u32 = 2;

const MIN_KDF_M_COST_KIB: u32 = 8;
const MAX_KDF_M_COST_KIB: u32 = 524_288;
const MIN_KDF_T_COST: u32 = 1;
const MAX_KDF_T_COST: u32 = 20;
const MIN_KDF_P_COST: u32 = 1;
const MAX_KDF_P_COST: u32 = 16;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KdfRecord {
    pub algo: String,
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u32,
}

impl From<KdfParams> for KdfRecord {
    fn from(p: KdfParams) -> Self {
        Self {
            algo: "argon2id".into(),
            m_cost_kib: p.m_cost_kib,
            t_cost: p.t_cost,
            p_cost: p.p_cost,
        }
    }
}

impl From<&KdfRecord> for KdfParams {
    fn from(r: &KdfRecord) -> Self {
        Self {
            m_cost_kib: r.m_cost_kib,
            t_cost: r.t_cost,
            p_cost: r.p_cost,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultFile {
    pub version: u32,
    pub kdf: KdfRecord,
    pub salt_b64: String,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeySlot {
    pub kdf: KdfRecord,
    pub salt_b64: String,
    pub nonce_b64: String,
    pub wrapped_dek_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultFileV2 {
    pub version: u32,
    pub password_slot: KeySlot,
    #[serde(default)]
    pub recovery_slot: Option<KeySlot>,
    pub nonce_b64: String,
    pub ciphertext_b64: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Store {
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub keys: Vec<KeyRecord>,
    #[serde(default)]
    pub passwords: BTreeMap<String, String>,
    /// Reusable named secrets. `serde(default)` keeps a vault written before
    /// this field existed readable: it loads with an empty list and is
    /// re-saved with the field on the next mutation.
    #[serde(default)]
    pub secrets: Vec<SecretRecord>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Store")
            .field("profiles", &self.profiles)
            .field(
                "keys",
                &format_args!("<redacted: {} item(s)>", self.keys.len()),
            )
            .field(
                "passwords",
                &format_args!("<redacted: {} item(s)>", self.passwords.len()),
            )
            .field(
                "secrets",
                &format_args!("<redacted: {} item(s)>", self.secrets.len()),
            )
            .finish()
    }
}

impl Store {
    /// Best-effort zeroization of the secret material held in memory. Called
    /// when the vault locks, so a lingering allocation does not keep a private
    /// key readable.
    pub fn wipe(&mut self) {
        for password in self.passwords.values_mut() {
            password.zeroize();
        }
        for key in self.keys.iter_mut() {
            key.openssh_pem.zeroize();
        }
        for secret in self.secrets.iter_mut() {
            secret.value.zeroize();
        }
        self.profiles.clear();
        self.keys.clear();
        self.passwords.clear();
        self.secrets.clear();
    }
}

pub struct Session {
    dek: Zeroizing<[u8; crypto::KEY_LEN]>,
    password_slot: KeySlot,
    recovery_slot: Option<KeySlot>,
    kdf: KdfParams,
    store: Store,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Replacing an unlocked session (create over a live one, or a second
        // unlock) must not leave the previous store's secrets lingering.
        self.store.wipe();
    }
}

pub struct Vault {
    path: PathBuf,
    session: Mutex<Option<Session>>,
}

impl Vault {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            path: data_dir.join("vault.json"),
            session: Mutex::new(None),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn status_from_session(&self, session: Option<&Session>) -> VaultStatus {
        let (unlocked, profile_count, key_count, session_has_recovery) = match session {
            Some(s) => (
                true,
                s.store.profiles.len(),
                s.store.keys.len(),
                Some(s.recovery_slot.is_some()),
            ),
            None => (false, 0, 0, None),
        };

        let exists = self.path.exists();
        let state = if !exists {
            "absent"
        } else if unlocked {
            "unlocked"
        } else {
            "locked"
        };

        let has_recovery_key = if let Some(has) = session_has_recovery {
            has
        } else if exists {
            read_has_recovery_header(&self.path)
        } else {
            false
        };

        VaultStatus {
            state: state.into(),
            path: self.path.display().to_string(),
            profile_count,
            key_count,
            has_recovery_key,
        }
    }

    pub fn status(&self) -> VaultStatus {
        let guard = self.session.lock().ok();
        self.status_from_session(guard.as_ref().and_then(|g| g.as_ref()))
    }

    pub fn create(&self, password: &str) -> Result<VaultCreated, AppError> {
        self.create_with_params(password, KdfParams::default())
    }

    pub fn create_with_params(
        &self,
        password: &str,
        params: KdfParams,
    ) -> Result<VaultCreated, AppError> {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| AppError::Store("vault lock poisoned".into()))?;
        if self.path.exists() {
            return Err(AppError::VaultExists);
        }
        let params = validate_kdf_params(params)?;
        if password.chars().count() < 8 {
            return Err(AppError::Store(
                "the master password needs at least 8 characters".into(),
            ));
        }

        let dek = crypto::generate_dek();
        let password_slot = wrap_dek_slot(password, &dek, params, crypto::AAD_V2_SLOT_PASSWORD)?;
        let formatted_recovery = crypto::generate_recovery_key();
        let canonical_recovery = crypto::normalize_recovery_key(&formatted_recovery)?;
        let recovery_slot = wrap_dek_slot(
            &canonical_recovery,
            &dek,
            params,
            crypto::AAD_V2_SLOT_RECOVERY,
        )?;

        let session = Session {
            dek,
            password_slot,
            recovery_slot: Some(recovery_slot),
            kdf: params,
            store: Store::default(),
        };
        self.persist(&session)?;
        *guard = Some(session);
        let status = self.status_from_session(guard.as_ref());

        Ok(VaultCreated {
            status,
            recovery_key: formatted_recovery.to_string(),
        })
    }

    pub fn unlock(&self, password: &str) -> Result<VaultStatus, AppError> {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| AppError::Store("vault lock poisoned".into()))?;
        if !self.path.exists() {
            return Err(AppError::VaultMissing);
        }
        let raw = fs::read(&self.path)?;
        let probe: serde_json::Value = serde_json::from_slice(&raw)?;
        let raw_version = probe
            .get("version")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| AppError::Store("vault version is missing".into()))?;
        let version = u32::try_from(raw_version)
            .map_err(|_| AppError::Store("vault version is invalid".into()))?;

        let session = match version {
            VAULT_VERSION_V1 => {
                let file: VaultFile = serde_json::from_slice(&raw)?;
                let salt = decode_b64(&file.salt_b64, "vault salt is damaged")?;
                let nonce = decode_b64(&file.nonce_b64, "vault nonce is damaged")?;
                let ciphertext = decode_b64(&file.ciphertext_b64, "vault ciphertext is damaged")?;
                let params = validate_kdf_record(&file.kdf)?;
                let legacy_key = crypto::derive_key(password, &salt, &params)?;
                let plaintext = Zeroizing::new(crypto::open(&legacy_key, &nonce, &ciphertext)?);
                let store: Store = serde_json::from_slice(&plaintext)
                    .map_err(|_| AppError::Store("stored vault data is corrupted".into()))?;

                // Transparently upgrade v1 vaults to v2 envelope encryption.
                let dek = crypto::generate_dek();
                let password_slot =
                    wrap_dek_slot(password, &dek, params, crypto::AAD_V2_SLOT_PASSWORD)?;
                let upgraded = Session {
                    dek,
                    password_slot,
                    recovery_slot: None,
                    kdf: params,
                    store,
                };
                self.persist(&upgraded)?;
                upgraded
            }
            VAULT_VERSION_V2 => {
                let file: VaultFileV2 = serde_json::from_slice(&raw)?;
                let dek = unwrap_dek_slot(
                    password,
                    &file.password_slot,
                    crypto::AAD_V2_SLOT_PASSWORD,
                    AppError::BadPassword,
                )?;
                let nonce = decode_b64(&file.nonce_b64, "vault nonce is damaged")?;
                let ciphertext = decode_b64(&file.ciphertext_b64, "vault ciphertext is damaged")?;
                let plaintext = Zeroizing::new(crypto::open_with_aad(
                    &dek,
                    &nonce,
                    &ciphertext,
                    crypto::AAD_V2_PAYLOAD,
                )?);
                let store: Store = serde_json::from_slice(&plaintext)
                    .map_err(|_| AppError::Store("stored vault data is corrupted".into()))?;
                let kdf = validate_kdf_record(&file.password_slot.kdf)?;
                Session {
                    dek,
                    password_slot: file.password_slot,
                    recovery_slot: file.recovery_slot,
                    kdf,
                    store,
                }
            }
            other => {
                return Err(AppError::Store(format!(
                    "vault version {other} is not supported by this build"
                )));
            }
        };

        *guard = Some(session);
        Ok(self.status_from_session(guard.as_ref()))
    }

    pub fn recover(&self, recovery_key: &str, new_password: &str) -> Result<VaultStatus, AppError> {
        if new_password.chars().count() < 8 {
            return Err(AppError::Store(
                "the master password needs at least 8 characters".into(),
            ));
        }

        let canonical = crypto::normalize_recovery_key(recovery_key)?;
        let mut guard = self
            .session
            .lock()
            .map_err(|_| AppError::Store("vault lock poisoned".into()))?;
        if !self.path.exists() {
            return Err(AppError::VaultMissing);
        }

        let raw = fs::read(&self.path)?;
        let probe: serde_json::Value = serde_json::from_slice(&raw)?;
        let raw_version = probe
            .get("version")
            .and_then(|v| v.as_u64())
            .ok_or(AppError::BadRecoveryKey)?;
        let version = u32::try_from(raw_version).map_err(|_| AppError::BadRecoveryKey)?;
        if version != VAULT_VERSION_V2 {
            return Err(AppError::BadRecoveryKey);
        }

        let file: VaultFileV2 = serde_json::from_slice(&raw)?;
        let recovery_slot = file.recovery_slot.ok_or(AppError::BadRecoveryKey)?;
        let dek = unwrap_dek_slot(
            &canonical,
            &recovery_slot,
            crypto::AAD_V2_SLOT_RECOVERY,
            AppError::BadRecoveryKey,
        )?;
        let nonce = decode_b64(&file.nonce_b64, "vault nonce is damaged")?;
        let ciphertext = decode_b64(&file.ciphertext_b64, "vault ciphertext is damaged")?;
        let plaintext = Zeroizing::new(
            crypto::open_with_aad(&dek, &nonce, &ciphertext, crypto::AAD_V2_PAYLOAD)
                .map_err(|_| AppError::BadRecoveryKey)?,
        );
        let store: Store = serde_json::from_slice(&plaintext)
            .map_err(|_| AppError::Store("stored vault data is corrupted".into()))?;
        let kdf = validate_kdf_record(&file.password_slot.kdf)?;
        let new_password_slot =
            wrap_dek_slot(new_password, &dek, kdf, crypto::AAD_V2_SLOT_PASSWORD)?;

        let session = Session {
            dek,
            password_slot: new_password_slot,
            recovery_slot: Some(recovery_slot),
            kdf,
            store,
        };
        self.persist(&session)?;
        *guard = Some(session);
        Ok(self.status_from_session(guard.as_ref()))
    }

    pub fn change_password(
        &self,
        current_password: &str,
        new_password: &str,
    ) -> Result<VaultStatus, AppError> {
        if new_password.chars().count() < 8 {
            return Err(AppError::Store(
                "the master password needs at least 8 characters".into(),
            ));
        }

        let mut guard = self
            .session
            .lock()
            .map_err(|_| AppError::Store("vault lock poisoned".into()))?;
        let session = guard.as_mut().ok_or(AppError::Locked)?;

        let _verified_dek = unwrap_dek_slot(
            current_password,
            &session.password_slot,
            crypto::AAD_V2_SLOT_PASSWORD,
            AppError::BadPassword,
        )?;

        let next_slot = wrap_dek_slot(
            new_password,
            &session.dek,
            session.kdf,
            crypto::AAD_V2_SLOT_PASSWORD,
        )?;
        self.persist_parts(
            &session.dek,
            &next_slot,
            &session.recovery_slot,
            &session.store,
        )?;
        session.password_slot = next_slot;
        Ok(self.status_from_session(guard.as_ref()))
    }

    pub fn regenerate_recovery_key(&self, current_password: &str) -> Result<String, AppError> {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| AppError::Store("vault lock poisoned".into()))?;
        let session = guard.as_mut().ok_or(AppError::Locked)?;

        let _verified_dek = unwrap_dek_slot(
            current_password,
            &session.password_slot,
            crypto::AAD_V2_SLOT_PASSWORD,
            AppError::BadPassword,
        )?;

        let formatted_recovery = crypto::generate_recovery_key();
        let canonical = crypto::normalize_recovery_key(&formatted_recovery)?;
        let next_slot = Some(wrap_dek_slot(
            &canonical,
            &session.dek,
            session.kdf,
            crypto::AAD_V2_SLOT_RECOVERY,
        )?);
        self.persist_parts(
            &session.dek,
            &session.password_slot,
            &next_slot,
            &session.store,
        )?;
        session.recovery_slot = next_slot;
        Ok(formatted_recovery.to_string())
    }

    pub fn lock(&self) -> Result<VaultStatus, AppError> {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| AppError::Store("vault lock poisoned".into()))?;
        if let Some(mut session) = guard.take() {
            session.store.wipe();
        }
        Ok(self.status_from_session(guard.as_ref()))
    }

    pub fn with_store<T>(
        &self,
        f: impl FnOnce(&Store) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let guard = self
            .session
            .lock()
            .map_err(|_| AppError::Store("vault lock poisoned".into()))?;
        let session = guard.as_ref().ok_or(AppError::Locked)?;
        f(&session.store)
    }

    pub fn with_store_mut<T>(
        &self,
        f: impl FnOnce(&mut Store) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| AppError::Store("vault lock poisoned".into()))?;
        let session = guard.as_mut().ok_or(AppError::Locked)?;
        let mut next_store = session.store.clone();
        let out = match f(&mut next_store) {
            Ok(out) => out,
            Err(e) => {
                next_store.wipe();
                return Err(e);
            }
        };
        if let Err(e) = self.persist_parts(
            &session.dek,
            &session.password_slot,
            &session.recovery_slot,
            &next_store,
        ) {
            next_store.wipe();
            return Err(e);
        }
        let mut prev_store = std::mem::replace(&mut session.store, next_store);
        prev_store.wipe();
        Ok(out)
    }

    fn persist(&self, session: &Session) -> Result<(), AppError> {
        self.persist_parts(
            &session.dek,
            &session.password_slot,
            &session.recovery_slot,
            &session.store,
        )
    }

    fn persist_parts(
        &self,
        dek: &[u8; crypto::KEY_LEN],
        password_slot: &KeySlot,
        recovery_slot: &Option<KeySlot>,
        store: &Store,
    ) -> Result<(), AppError> {
        let plaintext = Zeroizing::new(
            serde_json::to_vec(store)
                .map_err(|_| AppError::Store("failed to serialize vault data".into()))?,
        );
        let (nonce, ciphertext) = crypto::seal_with_aad(dek, &plaintext, crypto::AAD_V2_PAYLOAD)?;
        let file = VaultFileV2 {
            version: VAULT_VERSION_V2,
            password_slot: password_slot.clone(),
            recovery_slot: recovery_slot.clone(),
            nonce_b64: STANDARD.encode(nonce),
            ciphertext_b64: STANDARD.encode(ciphertext),
        };
        let bytes = serde_json::to_vec_pretty(&file)?;
        crate::private_fs::write_private_atomic(&self.path, &bytes)
    }
}

fn validate_kdf_params(params: KdfParams) -> Result<KdfParams, AppError> {
    if !(MIN_KDF_M_COST_KIB..=MAX_KDF_M_COST_KIB).contains(&params.m_cost_kib)
        || !(MIN_KDF_T_COST..=MAX_KDF_T_COST).contains(&params.t_cost)
        || !(MIN_KDF_P_COST..=MAX_KDF_P_COST).contains(&params.p_cost)
        || params.m_cost_kib < 8 * params.p_cost
    {
        return Err(AppError::Store(
            "vault KDF parameters are out of range".into(),
        ));
    }
    Ok(params)
}

fn validate_kdf_record(record: &KdfRecord) -> Result<KdfParams, AppError> {
    if record.algo != "argon2id" {
        return Err(AppError::Store("unsupported vault KDF algorithm".into()));
    }
    validate_kdf_params(KdfParams::from(record))
}

fn read_has_recovery_header(path: &Path) -> bool {
    let Ok(raw) = fs::read(path) else {
        return false;
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        return false;
    };
    val.get("version").and_then(|v| v.as_u64()) == Some(u64::from(VAULT_VERSION_V2))
        && val.get("recoverySlot").is_some_and(|slot| slot.is_object())
}

fn decode_b64(encoded: &str, msg: &str) -> Result<Vec<u8>, AppError> {
    STANDARD
        .decode(encoded)
        .map_err(|_| AppError::Store(msg.into()))
}

fn wrap_dek_slot(
    secret: &str,
    dek: &[u8; crypto::KEY_LEN],
    params: KdfParams,
    aad: &[u8],
) -> Result<KeySlot, AppError> {
    let salt = crypto::random_bytes(crypto::SALT_LEN);
    let kek = crypto::derive_key(secret, &salt, &params)?;
    let (nonce, wrapped) = crypto::seal_with_aad(&kek, dek, aad)?;
    Ok(KeySlot {
        kdf: KdfRecord::from(params),
        salt_b64: STANDARD.encode(salt),
        nonce_b64: STANDARD.encode(nonce),
        wrapped_dek_b64: STANDARD.encode(wrapped),
    })
}

fn unwrap_dek_slot(
    secret: &str,
    slot: &KeySlot,
    aad: &[u8],
    bad_secret_err: AppError,
) -> Result<Zeroizing<[u8; crypto::KEY_LEN]>, AppError> {
    let salt = decode_b64(&slot.salt_b64, "vault salt is damaged")?;
    let nonce = decode_b64(&slot.nonce_b64, "vault nonce is damaged")?;
    let wrapped = decode_b64(&slot.wrapped_dek_b64, "vault key slot is damaged")?;
    let params = validate_kdf_record(&slot.kdf)?;
    let kek = crypto::derive_key(secret, &salt, &params)?;
    let raw_dek = Zeroizing::new(
        crypto::open_with_aad(&kek, &nonce, &wrapped, aad).map_err(|_| bad_secret_err)?,
    );
    if raw_dek.len() != crypto::KEY_LEN {
        return Err(AppError::Store("vault key length is invalid".into()));
    }
    let mut dek = Zeroizing::new([0u8; crypto::KEY_LEN]);
    dek.copy_from_slice(&raw_dek);
    Ok(dek)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AuthRef;

    fn fast() -> KdfParams {
        KdfParams {
            m_cost_kib: 8 * 1024,
            t_cost: 1,
            p_cost: 1,
        }
    }

    fn temp_vault() -> (tempfile::TempDir, Vault) {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::new(dir.path().to_path_buf());
        (dir, vault)
    }

    fn sample_profile(label: &str) -> Profile {
        Profile {
            id: uuid::Uuid::new_v4().to_string(),
            label: label.into(),
            host: "192.0.2.10".into(),
            port: 2222,
            user: "operator".into(),
            auth: AuthRef::Agent,
            created_at: 0,
            last_opened_at: None,
        }
    }

    #[test]
    fn create_then_unlock_roundtrip_persists_profiles() {
        let (_dir, vault) = temp_vault();
        let created = vault.create_with_params("super-secret", fast()).unwrap();
        assert!(created.status.has_recovery_key);
        assert!(created.recovery_key.starts_with("SK-"));

        let id = vault
            .with_store_mut(|store| {
                let profile = sample_profile("roadmap");
                let id = profile.id.clone();
                store.profiles.push(profile);
                Ok(id)
            })
            .unwrap();
        vault.lock().unwrap();
        assert_eq!(vault.status().state, "locked");
        assert!(vault.status().has_recovery_key);
        vault.unlock("super-secret").unwrap();
        vault
            .with_store(|store| {
                assert_eq!(store.profiles.len(), 1);
                assert_eq!(store.profiles[0].id, id);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn wrong_password_fails_closed() {
        let (_dir, vault) = temp_vault();
        vault.create_with_params("super-secret", fast()).unwrap();
        vault.lock().unwrap();
        assert!(vault.unlock("not-the-password").is_err());
        assert_eq!(vault.status().state, "locked");
    }

    #[test]
    fn a_saved_secret_survives_lock_and_unlock() {
        let (_dir, vault) = temp_vault();
        vault.create_with_params("super-secret", fast()).unwrap();
        let id = vault
            .with_store_mut(|store| {
                let record = SecretRecord {
                    id: uuid::Uuid::new_v4().to_string(),
                    label: "deploy".into(),
                    value: "reusable-value".into(),
                    created_at: 7,
                };
                let id = record.id.clone();
                store.secrets.push(record);
                Ok(id)
            })
            .unwrap();

        vault.lock().unwrap();
        vault.unlock("super-secret").unwrap();
        vault
            .with_store(|store| {
                assert_eq!(store.secrets.len(), 1);
                assert_eq!(store.secrets[0].id, id);
                assert_eq!(store.secrets[0].value, "reusable-value");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn a_store_written_before_secrets_loads_with_an_empty_list() {
        let mut disk = serde_json::to_value(Store::default()).unwrap();
        disk.as_object_mut().unwrap().remove("secrets");
        assert!(
            disk.get("secrets").is_none(),
            "the fixture must really lack the field"
        );
        let loaded: Store = serde_json::from_value(disk).unwrap();
        assert!(loaded.secrets.is_empty());
    }

    #[test]
    fn vault_file_never_contains_plaintext() {
        let (_dir, vault) = temp_vault();
        vault.create_with_params("super-secret", fast()).unwrap();
        vault
            .with_store_mut(|store| {
                store.profiles.push(sample_profile("MARKER-PROFILE-LABEL"));
                store
                    .passwords
                    .insert("p1".into(), "MARKER-PASSWORD-VALUE".into());
                store.secrets.push(SecretRecord {
                    id: "s1".into(),
                    label: "deploy".into(),
                    value: "MARKER-SECRET-VALUE".into(),
                    created_at: 0,
                });
                Ok(())
            })
            .unwrap();
        let raw = fs::read(vault.path()).unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("MARKER-PROFILE-LABEL"));
        assert!(!text.contains("MARKER-PASSWORD-VALUE"));
        assert!(!text.contains("MARKER-SECRET-VALUE"));
        assert!(!text.contains("192.0.2.10"));
    }

    #[test]
    fn locked_vault_refuses_reads() {
        let (_dir, vault) = temp_vault();
        vault.create_with_params("super-secret", fast()).unwrap();
        vault.lock().unwrap();
        assert!(matches!(
            vault.with_store(|_| Ok(())),
            Err(AppError::Locked)
        ));
    }

    #[test]
    fn creating_over_an_existing_vault_is_refused() {
        let (_dir, vault) = temp_vault();
        vault.create_with_params("super-secret", fast()).unwrap();
        assert!(matches!(
            vault.create_with_params("another", fast()),
            Err(AppError::VaultExists)
        ));
    }

    #[test]
    fn short_master_password_is_refused() {
        let (_dir, vault) = temp_vault();
        assert!(vault.create_with_params("short", fast()).is_err());
    }

    #[test]
    fn recovery_key_resets_master_password_and_preserves_data() {
        let (_dir, vault) = temp_vault();
        let created = vault.create_with_params("first-master", fast()).unwrap();
        vault
            .with_store_mut(|store| {
                store.profiles.push(sample_profile("prod-host"));
                store.passwords.insert("p1".into(), "ssh-secret".into());
                Ok(())
            })
            .unwrap();
        vault.lock().unwrap();

        let status = vault
            .recover(&created.recovery_key, "second-master")
            .unwrap();
        assert_eq!(status.state, "unlocked");
        assert_eq!(status.profile_count, 1);

        vault.lock().unwrap();
        assert!(vault.unlock("first-master").is_err());
        vault.unlock("second-master").unwrap();
        vault
            .with_store(|store| {
                assert_eq!(store.profiles[0].label, "prod-host");
                assert_eq!(
                    store.passwords.get("p1").map(String::as_str),
                    Some("ssh-secret")
                );
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn wrong_recovery_key_is_rejected() {
        let (_dir, vault) = temp_vault();
        vault.create_with_params("first-master", fast()).unwrap();
        vault.lock().unwrap();
        assert!(matches!(
            vault.recover(
                "SK-2222-2222-2222-2222-2222-2222-2222-2222",
                "new-password-123"
            ),
            Err(AppError::BadRecoveryKey)
        ));
        assert_eq!(vault.status().state, "locked");
    }

    #[test]
    fn legacy_v1_vault_unlocks_and_upgrades_to_v2() {
        let (_dir, vault) = temp_vault();
        let params = fast();
        let salt = crypto::random_bytes(crypto::SALT_LEN);
        let key = crypto::derive_key("legacy-pw", &salt, &params).unwrap();
        let mut store = Store::default();
        store.profiles.push(sample_profile("legacy-srv"));
        let plaintext = serde_json::to_vec(&store).unwrap();
        let (nonce, ciphertext) = crypto::seal(&key, &plaintext).unwrap();
        let v1_file = VaultFile {
            version: VAULT_VERSION_V1,
            kdf: KdfRecord::from(params),
            salt_b64: STANDARD.encode(&salt),
            nonce_b64: STANDARD.encode(&nonce),
            ciphertext_b64: STANDARD.encode(&ciphertext),
        };
        crate::private_fs::write_private_atomic(
            vault.path(),
            &serde_json::to_vec_pretty(&v1_file).unwrap(),
        )
        .unwrap();

        assert!(!vault.status().has_recovery_key);
        let status = vault.unlock("legacy-pw").unwrap();
        assert_eq!(status.state, "unlocked");
        assert_eq!(status.profile_count, 1);
        assert!(!status.has_recovery_key);

        let disk: serde_json::Value =
            serde_json::from_slice(&fs::read(vault.path()).unwrap()).unwrap();
        assert_eq!(disk.get("version").and_then(|v| v.as_u64()), Some(2));

        // Can now generate a recovery key after upgrade.
        let rec = vault.regenerate_recovery_key("legacy-pw").unwrap();
        assert!(rec.starts_with("SK-"));
        assert!(vault.status().has_recovery_key);
    }

    #[test]
    fn change_password_and_regenerate_recovery_key() {
        let (_dir, vault) = temp_vault();
        let created = vault.create_with_params("initial-pass", fast()).unwrap();
        assert!(vault.change_password("wrong-pass", "updated-pass").is_err());

        vault
            .change_password("initial-pass", "updated-pass")
            .unwrap();
        let new_rec = vault.regenerate_recovery_key("updated-pass").unwrap();
        assert_ne!(new_rec, created.recovery_key);

        vault.lock().unwrap();
        assert!(vault.unlock("initial-pass").is_err());
        assert!(
            vault
                .recover(&created.recovery_key, "another-pass")
                .is_err()
        );
        vault.unlock("updated-pass").unwrap();
        vault.lock().unwrap();
        vault.recover(&new_rec, "recovered-pass").unwrap();
    }

    #[test]
    fn rejects_invalid_kdf_algorithm() {
        let (_dir, vault) = temp_vault();
        vault.create_with_params("super-secret", fast()).unwrap();
        vault.lock().unwrap();

        let mut disk: VaultFileV2 =
            serde_json::from_slice(&fs::read(vault.path()).unwrap()).unwrap();
        disk.password_slot.kdf.algo = "pbkdf2".into();
        crate::private_fs::write_private_atomic(
            vault.path(),
            &serde_json::to_vec_pretty(&disk).unwrap(),
        )
        .unwrap();

        let err = vault.unlock("super-secret").unwrap_err();
        assert!(matches!(err, AppError::Store(_)));
    }

    #[test]
    fn rejects_extreme_kdf_params() {
        let (_dir, vault) = temp_vault();
        let bad_cases = [
            KdfParams {
                m_cost_kib: 4,
                t_cost: 1,
                p_cost: 1,
            },
            KdfParams {
                m_cost_kib: 524_289,
                t_cost: 1,
                p_cost: 1,
            },
            KdfParams {
                m_cost_kib: 8 * 1024,
                t_cost: 0,
                p_cost: 1,
            },
            KdfParams {
                m_cost_kib: 8 * 1024,
                t_cost: 21,
                p_cost: 1,
            },
            KdfParams {
                m_cost_kib: 8 * 1024,
                t_cost: 1,
                p_cost: 0,
            },
            KdfParams {
                m_cost_kib: 8 * 1024,
                t_cost: 1,
                p_cost: 17,
            },
        ];
        for bad in bad_cases {
            assert!(matches!(
                vault.create_with_params("super-secret", bad),
                Err(AppError::Store(_))
            ));
        }

        let (_dir2, vault2) = temp_vault();
        vault2.create_with_params("super-secret", fast()).unwrap();
        vault2.lock().unwrap();
        let mut disk: VaultFileV2 =
            serde_json::from_slice(&fs::read(vault2.path()).unwrap()).unwrap();
        disk.password_slot.kdf.m_cost_kib = 1_000_000;
        crate::private_fs::write_private_atomic(
            vault2.path(),
            &serde_json::to_vec_pretty(&disk).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            vault2.unlock("super-secret"),
            Err(AppError::Store(_))
        ));
    }

    #[test]
    fn rejects_non_u32_vault_version_without_truncation() {
        let (_dir, vault) = temp_vault();
        vault.create_with_params("super-secret", fast()).unwrap();
        vault.lock().unwrap();

        let mut disk: serde_json::Value =
            serde_json::from_slice(&fs::read(vault.path()).unwrap()).unwrap();
        disk["version"] = serde_json::json!((1u64 << 32) | 2u64);
        crate::private_fs::write_private_atomic(
            vault.path(),
            &serde_json::to_vec_pretty(&disk).unwrap(),
        )
        .unwrap();

        assert!(matches!(
            vault.unlock("super-secret"),
            Err(AppError::Store(_))
        ));
    }

    #[test]
    fn corrupted_store_json_does_not_leak_plaintext() {
        let (_dir, vault) = temp_vault();
        let params = fast();
        let dek = crypto::generate_dek();
        let slot =
            wrap_dek_slot("super-secret", &dek, params, crypto::AAD_V2_SLOT_PASSWORD).unwrap();
        let (nonce, ciphertext) = crypto::seal_with_aad(
            &dek,
            br#"{"profiles":"LEAKED-PLAINTEXT-MARKER"}"#,
            crypto::AAD_V2_PAYLOAD,
        )
        .unwrap();
        let file = VaultFileV2 {
            version: VAULT_VERSION_V2,
            password_slot: slot,
            recovery_slot: None,
            nonce_b64: STANDARD.encode(nonce),
            ciphertext_b64: STANDARD.encode(ciphertext),
        };
        crate::private_fs::write_private_atomic(
            vault.path(),
            &serde_json::to_vec_pretty(&file).unwrap(),
        )
        .unwrap();

        let err = vault.unlock("super-secret").unwrap_err();
        assert!(matches!(err, AppError::Store(_)));
        let msg = err.to_string();
        assert!(!msg.contains("LEAKED-PLAINTEXT-MARKER"));
        assert!(msg.contains("stored vault data is corrupted"));
    }

    #[test]
    fn persist_failure_leaves_in_memory_store_and_slots_unchanged() {
        let (_dir, vault) = temp_vault();
        let created = vault.create_with_params("initial-pass", fast()).unwrap();
        vault
            .with_store_mut(|store| {
                store.profiles.push(sample_profile("kept"));
                Ok(())
            })
            .unwrap();

        let original_bytes = fs::read(vault.path()).unwrap();

        // Replace vault.json with a directory so atomic rename in persist() fails.
        fs::remove_file(vault.path()).unwrap();
        fs::create_dir(vault.path()).unwrap();

        let mut_err = vault
            .with_store_mut(|store| {
                store.profiles.push(sample_profile("discarded"));
                Ok(())
            })
            .unwrap_err();
        assert!(matches!(mut_err, AppError::Io(_)));

        vault
            .with_store(|store| {
                assert_eq!(store.profiles.len(), 1);
                assert_eq!(store.profiles[0].label, "kept");
                Ok(())
            })
            .unwrap();

        let pw_err = vault
            .change_password("initial-pass", "new-password-1")
            .unwrap_err();
        assert!(matches!(pw_err, AppError::Io(_)));

        let rec_err = vault.regenerate_recovery_key("initial-pass").unwrap_err();
        assert!(matches!(rec_err, AppError::Io(_)));

        // Restore the original file and verify old password + recovery key still work.
        fs::remove_dir(vault.path()).unwrap();
        crate::private_fs::write_private_atomic(vault.path(), &original_bytes).unwrap();

        vault
            .change_password("initial-pass", "new-password-2")
            .unwrap();
        vault.lock().unwrap();
        vault
            .recover(&created.recovery_key, "recovered-pass")
            .unwrap();
    }

    #[test]
    fn store_debug_redacts_secrets() {
        let mut store = Store::default();
        store.profiles.push(sample_profile("prod"));
        store.keys.push(KeyRecord {
            id: "k1".into(),
            label: "k".into(),
            algorithm: "ssh-ed25519".into(),
            fingerprint: "SHA256:x".into(),
            source: "openssh".into(),
            openssh_pem: "SECRET-PEM-DATA".into(),
            created_at: 0,
        });
        store
            .passwords
            .insert("p1".into(), "SECRET-PASS-DATA".into());
        store.secrets.push(SecretRecord {
            id: "s1".into(),
            label: "sudo".into(),
            value: "SECRET-VALUE-DATA".into(),
            created_at: 0,
        });
        let dbg = format!("{store:?}");
        assert!(!dbg.contains("SECRET-PEM-DATA"));
        assert!(!dbg.contains("SECRET-PASS-DATA"));
        assert!(!dbg.contains("SECRET-VALUE-DATA"));
        assert!(dbg.contains("<redacted:"));
    }
}
