use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::{self, KdfParams};
use crate::error::AppError;
use crate::model::{KeyRecord, Profile, VaultStatus};

const VAULT_VERSION: u32 = 1;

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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Store {
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub keys: Vec<KeyRecord>,
    #[serde(default)]
    pub passwords: BTreeMap<String, String>,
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
        self.profiles.clear();
        self.keys.clear();
        self.passwords.clear();
    }
}

pub struct Session {
    key: Zeroizing<[u8; crypto::KEY_LEN]>,
    salt: Vec<u8>,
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

    pub fn status(&self) -> VaultStatus {
        let guard = self.session.lock().ok();
        let unlocked = guard.as_ref().map(|g| g.is_some()).unwrap_or(false);
        let (profile_count, key_count) = match guard.as_ref().and_then(|g| g.as_ref()) {
            Some(s) => (s.store.profiles.len(), s.store.keys.len()),
            None => (0, 0),
        };
        let state = if !self.path.exists() {
            "absent"
        } else if unlocked {
            "unlocked"
        } else {
            "locked"
        };
        VaultStatus {
            state: state.into(),
            path: self.path.display().to_string(),
            profile_count,
            key_count,
        }
    }

    pub fn create(&self, password: &str) -> Result<VaultStatus, AppError> {
        self.create_with_params(password, KdfParams::default())
    }

    pub fn create_with_params(
        &self,
        password: &str,
        params: KdfParams,
    ) -> Result<VaultStatus, AppError> {
        if self.path.exists() {
            return Err(AppError::VaultExists);
        }
        if password.chars().count() < 8 {
            return Err(AppError::Store(
                "the master password needs at least 8 characters".into(),
            ));
        }
        let salt = crypto::random_bytes(crypto::SALT_LEN);
        let key = crypto::derive_key(password, &salt, &params)?;
        let session = Session {
            key,
            salt,
            kdf: params,
            store: Store::default(),
        };
        self.persist(&session)?;
        let mut guard = self
            .session
            .lock()
            .map_err(|_| AppError::Store("vault lock poisoned".into()))?;
        *guard = Some(session);
        drop(guard);
        Ok(self.status())
    }

    pub fn unlock(&self, password: &str) -> Result<VaultStatus, AppError> {
        if !self.path.exists() {
            return Err(AppError::VaultMissing);
        }
        let raw = fs::read(&self.path)?;
        let file: VaultFile = serde_json::from_slice(&raw)?;
        if file.version != VAULT_VERSION {
            return Err(AppError::Store(format!(
                "vault version {} is not supported by this build",
                file.version
            )));
        }
        let salt = STANDARD
            .decode(&file.salt_b64)
            .map_err(|_| AppError::Store("vault salt is damaged".into()))?;
        let nonce = STANDARD
            .decode(&file.nonce_b64)
            .map_err(|_| AppError::Store("vault nonce is damaged".into()))?;
        let ciphertext = STANDARD
            .decode(&file.ciphertext_b64)
            .map_err(|_| AppError::Store("vault ciphertext is damaged".into()))?;
        let params = KdfParams::from(&file.kdf);
        let key = crypto::derive_key(password, &salt, &params)?;
        let plaintext = Zeroizing::new(crypto::open(&key, &nonce, &ciphertext)?);
        let store: Store = serde_json::from_slice(&plaintext)?;
        let session = Session {
            key,
            salt,
            kdf: params,
            store,
        };
        let mut guard = self
            .session
            .lock()
            .map_err(|_| AppError::Store("vault lock poisoned".into()))?;
        *guard = Some(session);
        drop(guard);
        Ok(self.status())
    }

    pub fn lock(&self) -> Result<VaultStatus, AppError> {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| AppError::Store("vault lock poisoned".into()))?;
        if let Some(mut session) = guard.take() {
            session.store.wipe();
        }
        drop(guard);
        Ok(self.status())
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
        let out = f(&mut session.store)?;
        self.persist(session)?;
        Ok(out)
    }

    fn persist(&self, session: &Session) -> Result<(), AppError> {
        let plaintext = Zeroizing::new(serde_json::to_vec(&session.store)?);
        let (nonce, ciphertext) = crypto::seal(&session.key, &plaintext)?;
        let file = VaultFile {
            version: VAULT_VERSION,
            kdf: KdfRecord::from(session.kdf),
            salt_b64: STANDARD.encode(&session.salt),
            nonce_b64: STANDARD.encode(nonce),
            ciphertext_b64: STANDARD.encode(ciphertext),
        };
        let bytes = serde_json::to_vec_pretty(&file)?;
        write_private_atomic(&self.path, &bytes)
    }
}

fn ensure_private_dir(dir: &Path) -> Result<(), AppError> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    if let Some(dir) = path.parent() {
        ensure_private_dir(dir)?;
    }
    let tmp = path.with_extension("tmp");
    {
        use std::io::Write;
        let mut file = fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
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
            host: "staging.example.edu".into(),
            port: 3232,
            user: "deploy".into(),
            auth: AuthRef::Agent,
            created_at: 0,
            last_opened_at: None,
        }
    }

    #[test]
    fn create_then_unlock_roundtrip_persists_profiles() {
        let (_dir, vault) = temp_vault();
        vault.create_with_params("super-secret", fast()).unwrap();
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
    fn vault_file_never_contains_plaintext() {
        let (_dir, vault) = temp_vault();
        vault.create_with_params("super-secret", fast()).unwrap();
        vault
            .with_store_mut(|store| {
                store.profiles.push(sample_profile("MARKER-PROFILE-LABEL"));
                store
                    .passwords
                    .insert("p1".into(), "MARKER-PASSWORD-VALUE".into());
                Ok(())
            })
            .unwrap();
        let raw = fs::read(vault.path()).unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("MARKER-PROFILE-LABEL"));
        assert!(!text.contains("MARKER-PASSWORD-VALUE"));
        assert!(!text.contains("staging.example.edu"));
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
}
