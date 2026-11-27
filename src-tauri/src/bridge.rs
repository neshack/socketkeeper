use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::AppError;
use crate::model::{AuthRef, BridgeSnapshot, Profile, now_millis};

const SOCKET_WAIT: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(150);
/// macOS `sun_path` is 104 bytes including the NUL terminator. Stay under it.
const UNIX_SOCKET_LIMIT: usize = 100;

/// Non-secret facts about a live bridge, published for the MCP server. It has no
/// key material and no credential reference, so a reader of this file can use a
/// door the human opened but can never open one itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryEntry {
    pub profile_id: String,
    pub label: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub socket_path: String,
    pub opened_at: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistryFile {
    version: u32,
    bridges: Vec<RegistryEntry>,
}

struct RunningBridge {
    child: Child,
    workdir: PathBuf,
    socket: PathBuf,
    destination: String,
    port: u16,
    opened_at: i64,
    entry: RegistryEntry,
}

/// Owns the OpenSSH master processes. One master per profile, each with its own
/// socket, and closing the master is what revokes the agent's access.
pub struct BridgeManager {
    ssh: PathBuf,
    root: PathBuf,
    registry_path: PathBuf,
    socket_root: PathBuf,
    running: Mutex<HashMap<String, RunningBridge>>,
}

impl BridgeManager {
    pub fn new(root: PathBuf, registry_path: PathBuf) -> Self {
        Self::with_ssh(root, registry_path, PathBuf::from("ssh"))
    }

    /// Removes anything left behind by a previous run: bridge directories hold
    /// key material and askpass helpers, and a crash must not leave those on
    /// disk. Called once at startup, before any bridge can exist.
    ///
    /// A second instance must not wipe the first one's live bridges, so the
    /// purge is skipped while another owner PID is alive.
    pub fn purge_stale(&self) -> std::io::Result<()> {
        let owner_path = self.root.with_file_name("bridges.owner");
        if let Ok(raw) = fs::read_to_string(&owner_path) {
            if let Ok(pid) = raw.trim().parse::<u32>() {
                if pid != std::process::id() && process_is_alive(pid) {
                    return Ok(());
                }
            }
        }

        if self.root.exists() {
            fs::remove_dir_all(&self.root)?;
        }
        create_private_dir(&self.root).map_err(std::io::Error::other)?;
        let _ = fs::remove_file(&self.registry_path);

        if self.socket_root.exists() {
            let _ = fs::remove_dir_all(&self.socket_root);
        }

        fs::write(&owner_path, std::process::id().to_string())?;
        Ok(())
    }

    pub fn registry_path(&self) -> &Path {
        &self.registry_path
    }

    pub fn live_count(&self) -> usize {
        self.running
            .lock()
            .map(|guard| {
                guard
                    .values()
                    .filter(|rb| rb.socket.exists() && self.check_master(rb))
                    .count()
            })
            .unwrap_or(0)
    }

    pub fn with_ssh(root: PathBuf, registry_path: PathBuf, ssh: PathBuf) -> Self {
        Self {
            ssh,
            root,
            registry_path,
            socket_root: short_socket_root(),
            running: Mutex::new(HashMap::new()),
        }
    }

    #[cfg(test)]
    fn for_test(dir: &Path, ssh: PathBuf) -> Self {
        Self {
            ssh,
            root: dir.join("bridges"),
            registry_path: dir.join("bridges.json"),
            socket_root: dir.join("sockets"),
            running: Mutex::new(HashMap::new()),
        }
    }

    /// Rewrites the non-secret bridge registry so the MCP server sees exactly the
    /// bridges that are live right now.
    fn publish(&self, map: &HashMap<String, RunningBridge>) {
        let mut entries: Vec<RegistryEntry> = map
            .values()
            .filter(|running| running.socket.exists())
            .map(|running| running.entry.clone())
            .collect();
        entries.sort_by(|a, b| a.label.cmp(&b.label));
        let file = RegistryFile {
            version: 1,
            bridges: entries,
        };
        if let Some(parent) = self.registry_path.parent() {
            let _ = create_private_dir(parent);
        }
        if serde_json::to_vec_pretty(&file)
            .ok()
            .and_then(|bytes| write_private_file(&self.registry_path, &bytes).ok())
            .is_none()
        {
            log::warn!("could not publish the bridge registry");
        }
    }

    pub fn snapshot(&self, profile: &Profile) -> BridgeSnapshot {
        let guard = match self.running.lock() {
            Ok(g) => g,
            Err(_) => return BridgeSnapshot::failed(&profile.id, "bridge state is unavailable"),
        };
        let running = guard.get(&profile.id);
        self.snapshot_from(profile, running)
    }

    fn snapshot_from(&self, profile: &Profile, running: Option<&RunningBridge>) -> BridgeSnapshot {
        match running {
            None => BridgeSnapshot::closed(&profile.id),
            Some(rb) => {
                let healthy = rb.socket.exists() && self.check_master(&rb);
                BridgeSnapshot {
                    profile_id: profile.id.clone(),
                    phase: if healthy { "open" } else { "stale" }.into(),
                    socket_path: Some(rb.socket.display().to_string()),
                    agent_command: healthy.then(|| self.agent_command(rb)),
                    detail: (!healthy)
                        .then(|| "the socket is gone or the master stopped answering".to_string()),
                    opened_at: Some(rb.opened_at),
                }
            }
        }
    }

    pub fn open(
        &self,
        profile: &Profile,
        key_pem: Option<&str>,
        password: Option<&str>,
    ) -> Result<BridgeSnapshot, AppError> {
        let stale = {
            let mut guard = self
                .running
                .lock()
                .map_err(|_| AppError::Bridge("bridge state is unavailable".into()))?;
            if let Some(existing) = guard.get(&profile.id) {
                if existing.socket.exists() && self.check_master(existing) {
                    return Ok(self.snapshot_from(profile, Some(existing)));
                }
            }
            guard.remove(&profile.id)
        };

        if let Some(mut stale) = stale {
            stop_child(&mut stale);
            let _ = fs::remove_dir_all(&stale.workdir);
            let _ = fs::remove_file(&stale.socket);
        }

        let workdir = self.root.join(short_id(&profile.id));
        let _ = fs::remove_dir_all(&workdir);
        create_private_dir(&workdir)?;
        let socket = self.socket_path_for(&profile.id)?;

        match self.build_master(profile, key_pem, password, &workdir, &socket) {
            Ok(mut rb) => {
                let mut guard = self
                    .running
                    .lock()
                    .map_err(|_| AppError::Bridge("bridge state is unavailable".into()))?;
                if let Some(existing) = guard.get(&profile.id) {
                    if existing.socket.exists() && self.check_master(existing) {
                        stop_child(&mut rb);
                        return Ok(self.snapshot_from(profile, Some(existing)));
                    }
                }
                let snapshot = self.snapshot_from(profile, Some(&rb));
                guard.insert(profile.id.clone(), rb);
                self.publish(&guard);
                Ok(snapshot)
            }
            Err(error) => {
                // A failed open must not leave a key or an askpass helper behind.
                let _ = fs::remove_dir_all(&workdir);
                let _ = fs::remove_file(&socket);
                Err(error)
            }
        }
    }

    fn build_master(
        &self,
        profile: &Profile,
        key_pem: Option<&str>,
        password: Option<&str>,
        workdir: &Path,
        socket: &Path,
    ) -> Result<RunningBridge, AppError> {
        let destination = format!("{}@{}", profile.user, profile.host);

        let mut command = Command::new(&self.ssh);
        command
            .arg("-M")
            .arg("-S")
            .arg(socket)
            .arg("-o")
            .arg("ControlPersist=no")
            .arg("-o")
            .arg("StrictHostKeyChecking=accept-new")
            .arg("-o")
            .arg("ConnectTimeout=15")
            .arg("-o")
            .arg("LogLevel=ERROR")
            .arg("-p")
            .arg(profile.port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null());

        let mut secret_files: Vec<PathBuf> = Vec::new();

        match &profile.auth {
            AuthRef::Key { .. } => {
                let pem = key_pem.ok_or_else(|| {
                    AppError::Bridge("this profile's key is missing from the vault".into())
                })?;
                let key_path = workdir.join("identity");
                write_secret_file(&key_path, pem.as_bytes(), 0o600)?;
                secret_files.push(key_path.clone());
                command
                    .arg("-i")
                    .arg(&key_path)
                    .arg("-o")
                    .arg("IdentitiesOnly=yes");
                // A stored password is only an answer for a prompt that really
                // comes: publickey stays the first attempt, and BatchMode would
                // suppress the prompt entirely.
                match password {
                    Some(password) => {
                        attach_askpass(&mut command, password, workdir, &mut secret_files)?
                    }
                    None => {
                        command.arg("-o").arg("BatchMode=yes");
                    }
                }
            }
            AuthRef::Agent => {
                command.arg("-o").arg("BatchMode=yes");
            }
            AuthRef::Password => {
                let password = password.ok_or_else(|| {
                    AppError::Bridge("this profile's password is missing from the vault".into())
                })?;
                attach_askpass(&mut command, password, workdir, &mut secret_files)?;
            }
        }

        let log_path = workdir.join("ssh.log");
        let log = fs::File::create(&log_path)?;
        set_private_mode(&log, 0o600)?;
        command.stderr(Stdio::from(log));
        command.arg("-N").arg(&destination);

        let child = command
            .spawn()
            .map_err(|e| AppError::Bridge(format!("could not start ssh: {e}")))?;
        let opened_at = now_millis();
        let entry = RegistryEntry {
            profile_id: profile.id.clone(),
            label: profile.label.clone(),
            host: profile.host.clone(),
            port: profile.port,
            user: profile.user.clone(),
            socket_path: socket.display().to_string(),
            opened_at,
        };
        let mut rb = RunningBridge {
            child,
            workdir: workdir.to_path_buf(),
            socket: socket.to_path_buf(),
            destination,
            port: profile.port,
            opened_at,
            entry,
        };

        if let Err(error) = self.wait_until_ready(&mut rb, &log_path) {
            stop_child(&mut rb);
            return Err(error);
        }

        // The key material is only needed for the initial handshake.
        for file in secret_files {
            let _ = fs::remove_file(file);
        }
        Ok(rb)
    }

    /// The control socket must fit in `sun_path` (104 bytes on macOS). The app
    /// data directory alone is ~59 bytes and a full UUID adds 37 more, so the
    /// socket lives in a short private directory under the system temp dir.
    fn socket_path_for(&self, profile_id: &str) -> Result<PathBuf, AppError> {
        create_private_dir(&self.socket_root)?;
        let path = self
            .socket_root
            .join(format!("{}.sock", short_id(profile_id)));
        if path.as_os_str().len() > UNIX_SOCKET_LIMIT {
            return Err(AppError::Bridge(
                "this system's socket path limit is too small for a bridge".into(),
            ));
        }
        Ok(path)
    }

    pub fn close(&self, profile: &Profile) -> Result<BridgeSnapshot, AppError> {
        let mut guard = self
            .running
            .lock()
            .map_err(|_| AppError::Bridge("bridge state is unavailable".into()))?;
        if let Some(mut rb) = guard.remove(&profile.id) {
            self.ask_master_to_exit(&rb);
            stop_child(&mut rb);
            let _ = fs::remove_dir_all(&rb.workdir);
            let _ = fs::remove_file(&rb.socket);
        }
        self.publish(&guard);
        Ok(BridgeSnapshot::closed(&profile.id))
    }

    pub fn close_all(&self) {
        if let Ok(mut guard) = self.running.lock() {
            for (_, mut rb) in guard.drain() {
                self.ask_master_to_exit(&rb);
                stop_child(&mut rb);
                let _ = fs::remove_dir_all(&rb.workdir);
                let _ = fs::remove_file(&rb.socket);
            }
            self.publish(&guard);
        }
    }

    fn wait_until_ready(&self, rb: &mut RunningBridge, log_path: &Path) -> Result<(), AppError> {
        let deadline = Instant::now() + SOCKET_WAIT;
        loop {
            if let Ok(Some(status)) = rb.child.try_wait() {
                let log = fs::read_to_string(log_path).unwrap_or_default();
                let reason = log.trim();
                let detail = if reason.is_empty() {
                    format!("ssh exited with {status}")
                } else {
                    format!("ssh exited with {status}: {reason}")
                };
                return Err(AppError::Bridge(trim_detail(&detail)));
            }
            if rb.socket.exists() && self.check_master(rb) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(AppError::Bridge("the server did not answer in time".into()));
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    fn check_master(&self, rb: &RunningBridge) -> bool {
        self.run_control(rb, "check").is_ok()
    }

    fn ask_master_to_exit(&self, rb: &RunningBridge) {
        let _ = self.run_control(rb, "exit");
    }

    fn run_control(&self, rb: &RunningBridge, operation: &str) -> Result<(), AppError> {
        let output = Command::new(&self.ssh)
            .arg("-S")
            .arg(&rb.socket)
            .arg("-p")
            .arg(rb.port.to_string())
            .arg("-o")
            .arg("BatchMode=yes")
            .arg("-O")
            .arg(operation)
            .arg(&rb.destination)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| AppError::Bridge(format!("could not query the master: {e}")))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(AppError::Bridge("the master is not answering".into()))
        }
    }

    fn agent_command(&self, rb: &RunningBridge) -> String {
        // Quote the destination: this string is pasted into an agent, and an
        // unquoted host with shell metacharacters would be executed there.
        format!(
            "ssh -S \"{}\" -p {} \"{}\"",
            rb.socket.display(),
            rb.port,
            rb.destination
        )
    }
}

impl Drop for BridgeManager {
    fn drop(&mut self) {
        self.close_all();
    }
}

fn stop_child(rb: &mut RunningBridge) {
    let _ = rb.child.kill();
    let _ = rb.child.wait();
}

fn trim_detail(text: &str) -> String {
    let single_line = text.replace('\n', " ");
    truncate_chars(single_line.trim(), 240)
}

/// Truncates on a character boundary. Slicing a `String` by bytes panics when the
/// cut lands inside a multi-byte character, and server banners are not ASCII.
fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

/// A short, stable directory name. A full UUID in the path pushes the control
/// socket past the AF_UNIX limit, so the bridge directory uses a truncated,
/// alphanumeric form of the same id.
fn short_id(profile_id: &str) -> String {
    profile_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect()
}

/// The control socket needs a short path; the app data directory does not fit.
/// `temp_dir()` is per-user on macOS, so a directory inside it belongs to this
/// user alone once it is created with 0700.
fn short_socket_root() -> PathBuf {
    let candidate = std::env::temp_dir().join("socketkeeper");
    let worst_case = candidate.as_os_str().len() + 1 + 16 + 5;
    if worst_case <= UNIX_SOCKET_LIMIT {
        candidate
    } else {
        PathBuf::from(format!("/tmp/sk{}", std::process::id()))
    }
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn process_is_alive(_pid: u32) -> bool {
    false
}

fn askpass_script(password: &str) -> Zeroizing<String> {
    // Shell single-quote escaping: close the quote, emit an escaped quote, reopen.
    let escaped = password.replace('\'', "'\\''");
    Zeroizing::new(format!("#!/bin/sh\nprintf '%s\\n' '{escaped}'\n"))
}

/// Writes the askpass helper for `password` and points ssh at it. `ssh` exec()s
/// this program, so it needs the execute bit; 0700 keeps it readable and
/// executable only by this user. The path is recorded so a failed open or a
/// close removes it along with the rest of the workdir.
fn attach_askpass(
    command: &mut Command,
    password: &str,
    workdir: &Path,
    secret_files: &mut Vec<PathBuf>,
) -> Result<(), AppError> {
    let askpass = workdir.join("askpass.sh");
    write_secret_file(&askpass, askpass_script(password).as_bytes(), 0o700)?;
    secret_files.push(askpass.clone());
    command
        .env("SSH_ASKPASS", &askpass)
        .env("SSH_ASKPASS_REQUIRE", "force");
    Ok(())
}

fn create_private_dir(dir: &Path) -> Result<(), AppError> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg_attr(not(unix), allow(unused_variables))]
fn set_private_mode(file: &fs::File, mode: u32) -> Result<(), AppError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

fn write_secret_file(path: &Path, bytes: &[u8], mode: u32) -> Result<(), AppError> {
    use std::io::Write;
    let mut file = fs::File::create(path)?;
    set_private_mode(&file, mode)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    write_secret_file(path, bytes, 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn stub_ssh(dir: &Path) -> PathBuf {
        let path = dir.join("ssh-stub");
        let script = r#"#!/bin/sh
sock=""
op=""
while [ $# -gt 0 ]; do
  case "$1" in
    -S) sock="$2"; shift 2 ;;
    -O) op="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if [ "$op" = "exit" ]; then rm -f "$sock"; exit 0; fi
if [ "$op" = "check" ]; then if [ -e "$sock" ]; then exit 0; else exit 255; fi; fi
if [ -n "$sock" ]; then : > "$sock"; sleep 30; fi
exit 0
"#;
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn sample_profile() -> Profile {
        Profile {
            id: "profile-1".into(),
            label: "roadmap".into(),
            host: "staging.example.edu".into(),
            port: 2222,
            user: "deploy".into(),
            auth: AuthRef::Key {
                key_id: "key-1".into(),
            },
            created_at: 0,
            last_opened_at: None,
        }
    }

    const PEM: &str =
        "-----BEGIN OPENSSH PRIVATE KEY-----\nfake-material\n-----END OPENSSH PRIVATE KEY-----\n";

    #[test]
    fn open_creates_a_socket_and_an_agent_command() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), stub_ssh(dir.path()));
        let snapshot = manager.open(&sample_profile(), Some(PEM), None).unwrap();
        assert_eq!(snapshot.phase, "open");
        let socket = snapshot.socket_path.unwrap();
        assert!(Path::new(&socket).exists());
        let command = snapshot.agent_command.unwrap();
        assert!(command.contains("-S"));
        assert!(command.contains("-p 2222"));
        assert!(command.contains("\"deploy@staging.example.edu\""));
    }

    #[test]
    fn closing_removes_the_socket_and_the_workdir() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), stub_ssh(dir.path()));
        let profile = sample_profile();
        let snapshot = manager.open(&profile, Some(PEM), None).unwrap();
        let socket = snapshot.socket_path.unwrap();
        let closed = manager.close(&profile).unwrap();
        assert_eq!(closed.phase, "closed");
        assert!(!Path::new(&socket).exists());
        assert!(
            !dir.path()
                .join("bridges")
                .join(short_id(&profile.id))
                .exists()
        );
    }

    #[test]
    fn opening_twice_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), stub_ssh(dir.path()));
        let profile = sample_profile();
        let first = manager.open(&profile, Some(PEM), None).unwrap();
        let second = manager.open(&profile, Some(PEM), None).unwrap();
        assert_eq!(first.socket_path, second.socket_path);
    }

    #[test]
    fn the_private_key_does_not_survive_a_successful_open() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), stub_ssh(dir.path()));
        let profile = sample_profile();
        manager.open(&profile, Some(PEM), None).unwrap();
        let identity = dir
            .path()
            .join("bridges")
            .join(short_id("profile-1"))
            .join("identity");
        assert!(
            !identity.exists(),
            "identity file should be removed after handshake"
        );
    }

    #[test]
    fn a_bridge_without_its_key_fails_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), stub_ssh(dir.path()));
        let error = manager.open(&sample_profile(), None, None).unwrap_err();
        assert!(error.to_string().contains("key is missing"));
    }

    #[test]
    fn unknown_profile_reports_closed() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), stub_ssh(dir.path()));
        assert_eq!(manager.snapshot(&sample_profile()).phase, "closed");
    }

    #[test]
    fn the_registry_publishes_live_bridges_and_no_secret() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), stub_ssh(dir.path()));
        let profile = sample_profile();

        manager.open(&profile, Some(PEM), None).unwrap();
        let registry = fs::read_to_string(dir.path().join("bridges.json")).unwrap();
        assert!(registry.contains("staging.example.edu"));
        assert!(registry.contains("deploy"));
        // The published file must never carry key material.
        assert!(!registry.contains("fake-material"));
        assert!(!registry.contains("identity"));

        manager.close(&profile).unwrap();
        let registry = fs::read_to_string(dir.path().join("bridges.json")).unwrap();
        assert!(!registry.contains("staging.example.edu"));
    }

    #[test]
    fn the_production_socket_root_fits_a_uuid_profile() {
        // Regression: the app data directory plus a full UUID produced a 117-byte
        // control socket, and macOS rejects AF_UNIX paths of 104 bytes or more.
        let root = short_socket_root();
        let path = root.join(format!(
            "{}.sock",
            short_id("550e8400-e29b-41d4-a716-446655440000")
        ));
        assert!(
            path.as_os_str().len() <= UNIX_SOCKET_LIMIT,
            "control socket path is {} bytes: {}",
            path.as_os_str().len(),
            path.display()
        );
    }

    #[test]
    fn password_auth_uses_an_executable_askpass_helper() {
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("ssh-askpass-stub");
        let script = r#"#!/bin/sh
sock=""
op=""
while [ $# -gt 0 ]; do
  case "$1" in
    -S) sock="$2"; shift 2 ;;
    -O) op="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if [ "$op" = "exit" ]; then rm -f "$sock"; exit 0; fi
if [ "$op" = "check" ]; then [ -e "$sock" ] && exit 0 || exit 255; fi
[ -x "$SSH_ASKPASS" ] || exit 98
[ "$("$SSH_ASKPASS")" = "correct horse" ] || exit 99
: > "$sock"
sleep 30
"#;
        fs::write(&stub, script).unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();

        let manager = BridgeManager::for_test(dir.path(), stub);
        let mut profile = sample_profile();
        profile.auth = AuthRef::Password;

        let snapshot = manager.open(&profile, None, Some("correct horse")).unwrap();
        assert_eq!(snapshot.phase, "open");
    }

    #[test]
    fn key_auth_with_a_stored_password_uses_askpass_and_stays_interactive() {
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("ssh-key-askpass-stub");
        let argv_log = dir.path().join("ssh-argv.txt");
        let script = format!(
            r#"#!/bin/sh
echo "$@" >> "{log}"
sock=""
op=""
while [ $# -gt 0 ]; do
  case "$1" in
    -S) sock="$2"; shift 2 ;;
    -O) op="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if [ "$op" = "exit" ]; then rm -f "$sock"; exit 0; fi
if [ "$op" = "check" ]; then [ -e "$sock" ] && exit 0 || exit 255; fi
[ -x "$SSH_ASKPASS" ] || exit 98
[ "$("$SSH_ASKPASS")" = "correct horse" ] || exit 99
: > "$sock"
sleep 30
"#,
            log = argv_log.display()
        );
        fs::write(&stub, script).unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();

        let manager = BridgeManager::for_test(dir.path(), stub);
        let snapshot = manager
            .open(&sample_profile(), Some(PEM), Some("correct horse"))
            .unwrap();
        assert_eq!(snapshot.phase, "open");

        let argv = fs::read_to_string(&argv_log).unwrap();
        let master = argv
            .lines()
            .find(|line| line.contains(" -N "))
            .expect("the master spawn must be recorded");
        assert!(
            master.contains("-i "),
            "the key must still be offered first: {master}"
        );
        assert!(
            !master.contains("BatchMode=yes"),
            "BatchMode disables the stored password: {master}"
        );
    }

    #[test]
    fn a_spawn_failure_leaves_no_secret_in_the_workdir() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), dir.path().join("no-such-ssh"));
        assert!(manager.open(&sample_profile(), Some(PEM), None).is_err());

        let workdir = dir.path().join("bridges").join(short_id("profile-1"));
        assert!(
            !workdir.join("identity").exists(),
            "private key left on disk"
        );
        assert!(!workdir.join("askpass.sh").exists(), "askpass left on disk");
    }

    /// Records what the stub was asked to do, so the tests can check the real
    /// argv and the helper mode instead of trusting the implementation.
    fn recording_stub(dir: &Path, log: &Path) -> PathBuf {
        let path = dir.join("ssh-recording-stub");
        // `ls -ld | cut -c1-10` keeps the mode check portable across BSD and
        // GNU userlands; `stat -f` is macOS-only.
        let script = format!(
            r#"#!/bin/sh
argv="$*"
echo "ARGV $argv" >> "{log}"
sock=""
op=""
identity=""
while [ $# -gt 0 ]; do
  case "$1" in
    -S) sock="$2"; shift 2 ;;
    -O) op="$2"; shift 2 ;;
    -i) identity="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if [ "$op" = "exit" ]; then rm -f "$sock"; exit 0; fi
if [ "$op" = "check" ]; then [ -e "$sock" ] && exit 0 || exit 255; fi
if [ -n "$SSH_ASKPASS" ]; then
  echo "ASKPASS_ENV=set" >> "{log}"
  echo "ASKPASS_MODE=$(ls -ld "$SSH_ASKPASS" | cut -c1-10)" >> "{log}"
  got=$("$SSH_ASKPASS")
  if [ "$got" = "correct horse" ]; then echo "ASKPASS_OUT=ok" >> "{log}"; else echo "ASKPASS_OUT=bad" >> "{log}"; fi
else
  echo "ASKPASS_ENV=unset" >> "{log}"
fi
if [ -n "$identity" ]; then echo "IDENTITY_MODE=$(ls -ld "$identity" | cut -c1-10)" >> "{log}"; fi
case "$argv" in
  *BatchMode=yes*) echo "BATCHMODE=yes" >> "{log}" ;;
  *) echo "BATCHMODE=no" >> "{log}" ;;
esac
: > "$sock"
sleep 30
"#,
            log = log.display()
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn key_password_askpass_modes_and_no_secret_in_argv_or_registry() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("argv.txt");
        let stub = recording_stub(dir.path(), &log);
        let manager = BridgeManager::for_test(dir.path(), stub);
        let profile = sample_profile();
        let snapshot = manager
            .open(&profile, Some(PEM), Some("correct horse"))
            .unwrap();
        assert_eq!(snapshot.phase, "open");
        let command = snapshot.agent_command.clone().expect("open bridge command");
        assert!(!command.contains("correct horse"), "{command}");
        assert!(!command.to_lowercase().contains("askpass"), "{command}");

        let recorded = fs::read_to_string(&log).unwrap();
        assert!(recorded.contains("ASKPASS_ENV=set"), "{recorded}");
        assert!(recorded.contains("ASKPASS_MODE=-rwx------"), "{recorded}");
        assert!(recorded.contains("ASKPASS_OUT=ok"), "{recorded}");
        assert!(recorded.contains("IDENTITY_MODE=-rw-------"), "{recorded}");
        assert!(recorded.contains("BATCHMODE=no"), "{recorded}");
        let master = recorded
            .lines()
            .find(|line| line.starts_with("ARGV ") && line.contains(" -N "))
            .expect("master argv");
        assert!(master.contains(" -i "), "{master}");
        assert!(!master.contains("BatchMode=yes"), "{master}");
        assert!(!master.contains("correct horse"), "{master}");
        let check = recorded
            .lines()
            .find(|line| line.contains(" -O check "))
            .expect("check argv");
        assert!(check.contains("BatchMode=yes"), "{check}");
        assert!(!check.contains(" -N "), "{check}");

        let workdir = dir.path().join("bridges").join(short_id(&profile.id));
        assert!(!workdir.join("askpass.sh").exists());
        assert!(!workdir.join("identity").exists());
        let registry = fs::read_to_string(dir.path().join("bridges.json")).unwrap();
        assert!(!registry.contains("correct horse"), "{registry}");
        assert!(!registry.contains("PRIVATE KEY"), "{registry}");
        assert!(!registry.contains("askpass"), "{registry}");
        manager.close(&profile).unwrap();
    }

    #[test]
    fn key_without_password_keeps_batchmode_and_writes_no_askpass() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("argv.txt");
        let stub = recording_stub(dir.path(), &log);
        let manager = BridgeManager::for_test(dir.path(), stub);
        let profile = sample_profile();
        manager.open(&profile, Some(PEM), None).unwrap();
        let recorded = fs::read_to_string(&log).unwrap();
        assert!(recorded.contains("ASKPASS_ENV=unset"), "{recorded}");
        assert!(recorded.contains("BATCHMODE=yes"), "{recorded}");
        let master = recorded
            .lines()
            .find(|line| line.starts_with("ARGV ") && line.contains(" -N "))
            .expect("master argv");
        assert!(master.contains(" -i "), "{master}");
        assert!(master.contains("BatchMode=yes"), "{master}");
        let workdir = dir.path().join("bridges").join(short_id(&profile.id));
        assert!(!workdir.join("askpass.sh").exists());
        manager.close(&profile).unwrap();
    }

    #[test]
    fn agent_auth_writes_no_askpass_even_with_a_supplied_password() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("argv.txt");
        let stub = recording_stub(dir.path(), &log);
        let manager = BridgeManager::for_test(dir.path(), stub);
        let mut profile = sample_profile();
        profile.auth = AuthRef::Agent;
        manager.open(&profile, None, Some("correct horse")).unwrap();
        let recorded = fs::read_to_string(&log).unwrap();
        assert!(recorded.contains("ASKPASS_ENV=unset"), "{recorded}");
        assert!(recorded.contains("BATCHMODE=yes"), "{recorded}");
        let master = recorded
            .lines()
            .find(|line| line.starts_with("ARGV ") && line.contains(" -N "))
            .expect("master argv");
        assert!(!master.contains(" -i "), "{master}");
        assert!(master.contains("BatchMode=yes"), "{master}");
        let workdir = dir.path().join("bridges").join(short_id(&profile.id));
        assert!(!workdir.join("askpass.sh").exists());
        manager.close(&profile).unwrap();
    }

    #[test]
    fn key_plus_password_failures_remove_the_workdir_and_echo_no_secret() {
        let spawn_dir = tempfile::tempdir().unwrap();
        let spawn_manager =
            BridgeManager::for_test(spawn_dir.path(), spawn_dir.path().join("no-such-ssh"));
        let error = spawn_manager
            .open(&sample_profile(), Some(PEM), Some("correct horse"))
            .unwrap_err();
        assert!(error.to_string().contains("could not start ssh"), "{error}");
        assert!(
            !spawn_dir
                .path()
                .join("bridges")
                .join(short_id("profile-1"))
                .exists()
        );

        let exit_dir = tempfile::tempdir().unwrap();
        let stub = exit_dir.path().join("ssh-failing-stub");
        fs::write(
            &stub,
            "#!/bin/sh\necho 'Permission denied (publickey).' >&2\nexit 255\n",
        )
        .unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        let exit_manager = BridgeManager::for_test(exit_dir.path(), stub);
        let error = exit_manager
            .open(&sample_profile(), Some(PEM), Some("correct horse"))
            .unwrap_err();
        let text = error.to_string();
        assert!(text.contains("Permission denied"), "{text}");
        assert!(!text.contains("correct horse"), "{text}");
        assert!(
            !exit_dir
                .path()
                .join("bridges")
                .join(short_id("profile-1"))
                .exists()
        );
    }

    #[test]
    fn snapshot_does_not_block_and_purge_respects_socket_root() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), stub_ssh(dir.path()));
        let profile = sample_profile();

        fs::create_dir_all(&manager.socket_root).unwrap();
        let leftover = manager.socket_root.join("leftover.sock");
        fs::write(&leftover, b"").unwrap();
        manager.purge_stale().unwrap();
        assert!(
            !leftover.exists(),
            "purge_stale should clear self.socket_root"
        );

        let snap = manager.snapshot(&profile);
        assert_eq!(snap.phase, "closed");
        assert_eq!(manager.live_count(), 0);
    }
}
