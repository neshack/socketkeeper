use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Command;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::command_log::{CommandAudit, FileCommandLog, LOG_FILE_NAME};
use crate::error::AppError;
use crate::model::{AuthRef, BridgeSnapshot, Profile, SecretRequestPayload, now_millis};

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
    /// Which transport serves this bridge. Entries this build writes say
    /// `russh`; older builds wrote no transport for the OpenSSH mux path,
    /// which the MCP server keeps reading as the legacy mux.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    pub opened_at: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistryFile {
    version: u32,
    bridges: Vec<RegistryEntry>,
}

struct RunningBridge {
    server: crate::russh_bridge::ServerHandle,
    workdir: PathBuf,
    opened_at: i64,
    dead: bool,
    entry: RegistryEntry,
}

impl RunningBridge {
    fn is_publishable(&self) -> bool {
        !self.dead && !self.server.is_finished()
    }
}

/// Delivers a secret-approval request to the human. The production
/// implementation emits the `socketkeeper://secret-request` event; tests
/// pass a recorder. A bridge built without one has nobody to ask, so a
/// detected prompt is denied immediately and the session fails closed.
pub trait SecretRequests: Send + Sync {
    fn ask(&self, payload: &SecretRequestPayload);
}

struct OpeningGuard<'a> {
    opening: &'a Mutex<HashSet<String>>,
    profile_id: String,
}

impl Drop for OpeningGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut set) = self.opening.lock() {
            set.remove(&self.profile_id);
        }
    }
}

/// Owns the live bridges. One bridge per profile, each with its own
/// endpoint (a named pipe on Windows, a filesystem socket on Unix), and
/// closing it is what revokes the agent's access.
pub struct BridgeManager {
    root: PathBuf,
    registry_path: PathBuf,
    command_log_path: PathBuf,
    /// The audit recorder every russh session of this manager writes through.
    audit: Arc<dyn CommandAudit>,
    socket_root: PathBuf,
    running: Mutex<HashMap<String, RunningBridge>>,
    opening: Mutex<HashSet<String>>,
    close_all_epoch: AtomicU64,
    /// Prompts waiting for a human. Shared with every session task so
    /// `answer_secret_request` can complete a request that a shell session
    /// raised.
    pending: Arc<Mutex<HashMap<String, crate::russh_bridge::PendingSecret>>>,
    /// Where a request goes to reach the window.
    requests: Option<Arc<dyn SecretRequests>>,
    /// Owns the russh sessions and IPC listeners. Tasks spawned on it
    /// outlive any single `block_on`, which is what keeps a bridge alive
    /// after `open` returns.
    runtime: Option<tokio::runtime::Runtime>,
}

impl BridgeManager {
    pub fn new(
        root: PathBuf,
        registry_path: PathBuf,
        requests: Option<Arc<dyn SecretRequests>>,
    ) -> Self {
        let command_log_path = command_log_path_for(&root, &registry_path);
        let audit: Arc<dyn CommandAudit> = Arc::new(FileCommandLog::new(command_log_path.clone()));
        Self {
            root,
            registry_path,
            command_log_path,
            audit,
            socket_root: short_socket_root(),
            running: Mutex::new(HashMap::new()),
            opening: Mutex::new(HashSet::new()),
            close_all_epoch: AtomicU64::new(0),
            pending: Arc::new(Mutex::new(HashMap::new())),
            requests,
            runtime: russh_runtime(),
        }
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

    /// Beside the registry (the app data directory): the same file the MCP
    /// server appends its mux entries to.
    pub fn command_log_path(&self) -> &Path {
        &self.command_log_path
    }

    pub fn live_count(&self) -> usize {
        self.running
            .lock()
            .map(|guard| guard.values().filter(|rb| self.bridge_healthy(rb)).count())
            .unwrap_or(0)
    }

    /// Whether a running bridge is currently serving: the session/IPC task
    /// is still running.
    fn bridge_healthy(&self, rb: &RunningBridge) -> bool {
        !rb.dead && !rb.server.is_finished()
    }

    #[cfg(test)]
    pub(crate) fn for_test(dir: &Path) -> Self {
        let root = dir.join("bridges");
        let registry_path = dir.join("bridges.json");
        let command_log_path = command_log_path_for(&root, &registry_path);
        Self {
            root,
            registry_path,
            command_log_path: command_log_path.clone(),
            audit: Arc::new(FileCommandLog::new(command_log_path)),
            socket_root: dir.join("sockets"),
            running: Mutex::new(HashMap::new()),
            opening: Mutex::new(HashSet::new()),
            close_all_epoch: AtomicU64::new(0),
            pending: Arc::new(Mutex::new(HashMap::new())),
            requests: None,
            runtime: russh_runtime(),
        }
    }

    /// Completes one pending secret request. The lookup, the decision and the
    /// hand-off to the session task happen under one lock: a late answer can
    /// never resolve a request that already expired, and a decision that fails
    /// (a profile without a stored password, say) leaves the request open so
    /// the human can retry within the timeout.
    pub fn resolve_secret_request<F>(&self, id: &str, resolve: F) -> Result<(), AppError>
    where
        F: FnOnce(
            &crate::russh_bridge::PendingSecret,
        ) -> Result<Option<Zeroizing<String>>, AppError>,
    {
        crate::russh_bridge::resolve_secret(&self.pending, id, resolve)
    }

    #[cfg(test)]
    pub fn insert_pending_for_test(
        &self,
        profile_id: &str,
    ) -> (
        String,
        tokio::sync::oneshot::Receiver<Option<Zeroizing<String>>>,
    ) {
        crate::russh_bridge::register_secret(
            &self.pending,
            profile_id,
            "test profile",
            "password:",
            "ls",
            Duration::from_secs(60),
        )
        .map(|(payload, receiver)| (payload.id, receiver))
        .expect("registering a test secret request")
    }

    /// Inserts a bridge backed by a live listener handle without a network
    /// session, so command tests can observe revocation of an open bridge.
    #[cfg(test)]
    pub(crate) fn open_placeholder_for_test(&self, profile_id: &str) -> String {
        let endpoint = self.endpoint_for(profile_id).expect("placeholder endpoint");
        #[cfg(unix)]
        fs::write(&endpoint, b"placeholder").expect("placeholder endpoint file");
        let now = now_millis();
        let entry = RegistryEntry {
            profile_id: profile_id.to_string(),
            label: "placeholder".to_string(),
            host: "staging.example.edu".to_string(),
            port: 2222,
            user: "deploy".to_string(),
            socket_path: endpoint.clone(),
            transport: Some("russh".to_string()),
            opened_at: now,
        };
        let rb = RunningBridge {
            server: crate::russh_bridge::alive_server_for_test(&endpoint),
            workdir: self.root.join(short_id(profile_id)),
            opened_at: now,
            dead: false,
            entry,
        };
        if let Ok(mut guard) = self.running.lock() {
            guard.insert(profile_id.to_string(), rb);
            self.publish(&guard);
        }
        endpoint
    }

    /// Rewrites the non-secret bridge registry so the MCP server sees exactly the
    /// bridges that are live right now.
    fn publish(&self, map: &HashMap<String, RunningBridge>) {
        let mut entries: Vec<RegistryEntry> = map
            .values()
            .filter(|running| running.is_publishable())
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
            .and_then(|bytes| {
                crate::private_fs::write_private_atomic(&self.registry_path, &bytes).ok()
            })
            .is_none()
        {
            log::warn!("could not publish the bridge registry");
        }
    }

    pub fn snapshot(&self, profile: &Profile) -> BridgeSnapshot {
        let mut guard = match self.running.lock() {
            Ok(g) => g,
            Err(_) => return BridgeSnapshot::failed(&profile.id, "bridge state is unavailable"),
        };
        let mut transitioned = false;
        for rb in guard.values_mut() {
            if rb.dead {
                continue;
            }
            let exited = rb.server.is_finished();
            if exited {
                rb.dead = true;
                transitioned = true;
            }
        }
        let snapshot = self.snapshot_from(profile, guard.get(&profile.id));
        if snapshot.phase == "stale"
            && let Some(rb) = guard.get_mut(&profile.id)
            && !rb.dead
        {
            rb.dead = true;
            transitioned = true;
        }
        if transitioned {
            self.publish(&guard);
        }
        snapshot
    }

    fn snapshot_from(&self, profile: &Profile, running: Option<&RunningBridge>) -> BridgeSnapshot {
        match running {
            None => BridgeSnapshot::closed(&profile.id),
            Some(rb) => {
                let healthy = self.bridge_healthy(rb);
                BridgeSnapshot {
                    profile_id: profile.id.clone(),
                    phase: if healthy { "open" } else { "stale" }.into(),
                    socket_path: Some(rb.entry.socket_path.clone()),
                    agent_command: if healthy {
                        self.agent_command(rb)
                    } else {
                        None
                    },
                    detail: (!healthy).then(|| "the session stopped answering".to_string()),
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
        let epoch = self.close_all_epoch.load(Ordering::SeqCst);
        let _opening = {
            let mut set = self
                .opening
                .lock()
                .map_err(|_| AppError::Bridge("bridge state is unavailable".into()))?;
            if !set.insert(profile.id.clone()) {
                return Err(AppError::Bridge("this bridge is already opening".into()));
            }
            OpeningGuard {
                opening: &self.opening,
                profile_id: profile.id.clone(),
            }
        };

        let stale = {
            let mut guard = self
                .running
                .lock()
                .map_err(|_| AppError::Bridge("bridge state is unavailable".into()))?;
            if self.close_all_epoch.load(Ordering::SeqCst) != epoch {
                return Err(AppError::Bridge(
                    "bridge open was cancelled while closing bridges".into(),
                ));
            }
            if let Some(existing) = guard.get(&profile.id) {
                if self.bridge_healthy(existing) {
                    return Ok(self.snapshot_from(profile, Some(existing)));
                }
            }
            guard.remove(&profile.id)
        };

        if let Some(mut stale) = stale {
            crate::russh_bridge::deny_secrets_for_profile(&self.pending, &profile.id);
            self.teardown_running(&mut stale);
        }

        match self.build_russh_bridge(profile, key_pem, password) {
            Ok(mut rb) => {
                let mut guard = self
                    .running
                    .lock()
                    .map_err(|_| AppError::Bridge("bridge state is unavailable".into()))?;
                if self.close_all_epoch.load(Ordering::SeqCst) != epoch {
                    drop(guard);
                    self.teardown_running(&mut rb);
                    return Err(AppError::Bridge(
                        "bridge open was cancelled while closing bridges".into(),
                    ));
                }
                if let Some(existing) = guard.get(&profile.id) {
                    if self.bridge_healthy(existing) {
                        let existing_snapshot = self.snapshot_from(profile, Some(existing));
                        drop(guard);
                        self.stop_running(&mut rb);
                        return Ok(existing_snapshot);
                    }
                }
                let snapshot = self.snapshot_from(profile, Some(&rb));
                guard.insert(profile.id.clone(), rb);
                self.publish(&guard);
                Ok(snapshot)
            }
            Err(error) => Err(error),
        }
    }

    /// The agent-facing endpoint of one bridge: a named pipe on Windows, a
    /// filesystem Unix socket under the short private socket root elsewhere.
    fn endpoint_for(&self, profile_id: &str) -> Result<String, AppError> {
        #[cfg(windows)]
        {
            let _ = self;
            Ok(crate::russh_bridge::endpoint_for(&short_id(profile_id)))
        }
        #[cfg(unix)]
        {
            self.endpoint_path_for(profile_id)
                .map(|path| path.display().to_string())
        }
    }

    /// Authenticate a russh session in-process, bind the per-bridge IPC
    /// endpoint, and prove readiness with a ping. No credential is written
    /// to disk.
    fn build_russh_bridge(
        &self,
        profile: &Profile,
        key_pem: Option<&str>,
        password: Option<&str>,
    ) -> Result<RunningBridge, AppError> {
        let auth = match &profile.auth {
            AuthRef::Agent => crate::russh_bridge::Auth::Agent,
            AuthRef::Key { .. } => {
                let pem = key_pem.ok_or_else(|| {
                    AppError::Bridge("this profile's key is missing from the vault".into())
                })?;
                crate::russh_bridge::Auth::Key { pem, password }
            }
            AuthRef::Password => {
                let password = password.ok_or_else(|| {
                    AppError::Bridge("this profile's password is missing from the vault".into())
                })?;
                crate::russh_bridge::Auth::Password(password)
            }
        };
        let runtime = self
            .runtime
            .as_ref()
            .ok_or_else(|| AppError::Bridge("the bridge runtime is unavailable".into()))?;
        let endpoint = self.endpoint_for(&profile.id)?;
        let secrets = crate::russh_bridge::SecretChannel::new(
            profile.id.clone(),
            profile.label.clone(),
            Arc::clone(&self.pending),
            self.requests.clone(),
        );
        let audit = crate::russh_bridge::AuditContext::new(
            profile.id.clone(),
            profile.label.clone(),
            Arc::clone(&self.audit),
        );
        let server = runtime.block_on(async {
            let session =
                crate::russh_bridge::connect(&profile.host, profile.port, &profile.user, auth)
                    .await?;
            let server =
                crate::russh_bridge::start(session, endpoint.clone(), secrets, audit).await?;
            if let Err(error) = crate::russh_bridge::ping(server.endpoint()).await {
                let mut server = server;
                server.request_shutdown();
                server.abort();
                return Err(error);
            }
            Ok::<_, AppError>(server)
        })?;
        let opened_at = now_millis();
        Ok(RunningBridge {
            server,
            workdir: self.root.join(short_id(&profile.id)),
            opened_at,
            dead: false,
            entry: RegistryEntry {
                profile_id: profile.id.clone(),
                label: profile.label.clone(),
                host: profile.host.clone(),
                port: profile.port,
                user: profile.user.clone(),
                socket_path: endpoint,
                transport: Some("russh".to_string()),
                opened_at,
            },
        })
    }

    /// The endpoint socket must fit in `sun_path` (104 bytes on macOS). The
    /// app data directory alone is ~59 bytes and a full UUID adds 37 more, so
    /// the endpoint lives in a short private directory under the system temp
    /// dir.
    #[cfg(unix)]
    fn endpoint_path_for(&self, profile_id: &str) -> Result<PathBuf, AppError> {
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

    fn teardown_running(&self, rb: &mut RunningBridge) {
        self.stop_running(rb);
        let _ = fs::remove_dir_all(&rb.workdir);
        #[cfg(unix)]
        {
            // The listener reclaims its socket file on drop; remove any stale
            // path defensively so a closed bridge never leaves the door behind.
            let _ = fs::remove_file(&rb.entry.socket_path);
        }
    }

    pub fn close(&self, profile_id: &str) -> Result<BridgeSnapshot, AppError> {
        // Closing is revocation: a prompt still waiting for a human can no
        // longer be answered, so it resolves as denied before the session goes.
        crate::russh_bridge::deny_secrets_for_profile(&self.pending, profile_id);
        let mut guard = self
            .running
            .lock()
            .map_err(|_| AppError::Bridge("bridge state is unavailable".into()))?;
        if let Some(mut rb) = guard.remove(profile_id) {
            self.teardown_running(&mut rb);
        }
        self.publish(&guard);
        Ok(BridgeSnapshot::closed(profile_id))
    }

    pub fn close_all(&self) {
        self.close_all_epoch.fetch_add(1, Ordering::SeqCst);
        crate::russh_bridge::deny_all_secrets(&self.pending);
        if let Ok(mut guard) = self.running.lock() {
            for (_, mut rb) in guard.drain() {
                self.teardown_running(&mut rb);
            }
            self.publish(&guard);
        }
    }

    /// Stops the russh bridge: asks the session task to disconnect and close
    /// its listener (revoking the endpoint), bounded so a stuck task cannot
    /// wedge the UI thread; the task is aborted as a fallback.
    fn stop_running(&self, rb: &mut RunningBridge) {
        self.shutdown_russh(&mut rb.server);
    }

    fn shutdown_russh(&self, server: &mut crate::russh_bridge::ServerHandle) {
        server.request_shutdown();
        if let Some(runtime) = self.runtime.as_ref() {
            let _ = runtime.block_on(async {
                let _ = tokio::time::timeout(Duration::from_secs(2), server.wait_finish()).await;
            });
        }
        server.abort();
    }

    fn agent_command(&self, rb: &RunningBridge) -> Option<String> {
        // No reusable `ssh -S` command exists for these bridges: the command
        // names the client binary and the endpoint.
        let client = resolve_socketkeeper_ssh_client()?;
        Some(russh_agent_command(&client, &rb.entry.socket_path))
    }
}

impl Drop for BridgeManager {
    fn drop(&mut self) {
        self.close_all();
    }
}

/// The audit log lives beside the registry (the app data directory, the
/// parent of the bridges root), so the MCP server — which only knows the
/// registry path — appends to the same file.
fn command_log_path_for(root: &Path, registry_path: &Path) -> PathBuf {
    let dir = registry_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| root.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| root.to_path_buf());
    dir.join(LOG_FILE_NAME)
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
/// `temp_dir()` is per-user on macOS and Windows, so a directory inside it
/// belongs to this user alone once it is created private.
///
/// On Windows the socket is a Cygwin AF_UNIX emulation file, so the same short
/// path discipline applies; if the temp path is too long, `socket_path_for`
/// reports it instead of silently producing an unusable socket.
fn short_socket_root() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR")
            && !xdg.is_empty()
        {
            let xdg_path = PathBuf::from(xdg);
            if xdg_path.is_absolute() {
                let candidate = xdg_path.join("sk");
                if fits_unix_socket_limit(&candidate) {
                    return candidate;
                }
            }
        }
        let tag = linux_user_tag();
        let candidate = std::env::temp_dir().join(format!("sk-{tag}"));
        if fits_unix_socket_limit(&candidate) {
            return candidate;
        }
        let tmp_candidate = PathBuf::from(format!("/tmp/sk-{tag}"));
        if fits_unix_socket_limit(&tmp_candidate) {
            return tmp_candidate;
        }
        PathBuf::from(format!("/tmp/sk-p{}", std::process::id()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let candidate = std::env::temp_dir().join("socketkeeper");
        if fits_unix_socket_limit(&candidate) {
            candidate
        } else {
            #[cfg(unix)]
            {
                PathBuf::from(format!("/tmp/sk{}", std::process::id()))
            }
            #[cfg(not(unix))]
            {
                candidate
            }
        }
    }
}

fn fits_unix_socket_limit(root: &Path) -> bool {
    root.as_os_str().len() + 1 + 16 + 5 <= UNIX_SOCKET_LIMIT
}

#[cfg(target_os = "linux")]
fn linux_user_tag() -> String {
    if let Ok(status) = fs::read_to_string("/proc/self/status")
        && let Some(uid) = status
            .lines()
            .find_map(|line| line.strip_prefix("Uid:"))
            .and_then(|rest| rest.split_whitespace().next())
            .filter(|uid| !uid.is_empty() && uid.chars().all(|c| c.is_ascii_digit()))
    {
        return uid.to_string();
    }
    if let Ok(user) = std::env::var("USER") {
        let sanitized: String = user
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(16)
            .collect();
        if !sanitized.is_empty() {
            return sanitized;
        }
    }
    format!("p{}", std::process::id())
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

/// Windows has no `kill -0`. `tasklist` filtered to one PID answers the same
/// question without a new dependency, and its CSV output keeps the check
/// locale-independent: the PID is the second quoted field.
#[cfg(windows)]
fn process_is_alive(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    let Ok(output) = output else {
        return false;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let needle = format!("\"{pid}\"");
    text.lines().any(|line| {
        line.split(',')
            .nth(1)
            .is_some_and(|field| field.trim() == needle)
    })
}

#[cfg(not(any(unix, windows)))]
fn process_is_alive(_pid: u32) -> bool {
    false
}

/// The runtime that owns every russh session and IPC listener. `None` only
/// when the OS refuses to build one; opening a bridge then fails cleanly.
fn russh_runtime() -> Option<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .ok()
}

/// Finds the `socketkeeper-ssh` client binary: beside the running app
/// first (the installed layout), then the workspace build outputs, the
/// same search `resolve_mcp_binary` uses for the MCP server.
fn resolve_socketkeeper_ssh_client() -> Option<PathBuf> {
    let binary = format!("socketkeeper-ssh{}", std::env::consts::EXE_SUFFIX);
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
                .join("src-tauri")
                .join("target")
                .join("release")
                .join(&binary),
        );
        candidates.push(
            workspace_root
                .join("src-tauri")
                .join("target")
                .join("debug")
                .join(&binary),
        );
    }
    candidates.into_iter().find(|candidate| candidate.is_file())
}

/// The copyable agent command for one open bridge. Windows produces the
/// PowerShell form (`& '...' --endpoint '...'`); Unix produces a POSIX shell
/// line with both words single-quoted.
fn russh_agent_command(client: &Path, endpoint: &str) -> String {
    #[cfg(windows)]
    {
        // PowerShell single-quoted strings are literal; a doubled single
        // quote is the only escape. The endpoint is generated by the app,
        // but escape anyway: this string is pasted into an agent.
        let quote = |value: &str| value.replace('\'', "''");
        format!(
            "& '{}' --endpoint '{}'",
            quote(&client.display().to_string()),
            quote(endpoint)
        )
    }
    #[cfg(unix)]
    {
        format!(
            "{} --endpoint {}",
            shell_single_quote(&client.display().to_string()),
            shell_single_quote(endpoint)
        )
    }
}

#[cfg(unix)]
fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn create_private_dir(dir: &Path) -> Result<(), AppError> {
    crate::private_fs::ensure_private_dir(dir)?;
    Ok(())
}

/// Tests that run on every platform: no shell stubs, no unix file modes.
#[cfg(test)]
mod cross_platform_tests {
    use super::*;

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

    #[test]
    fn unknown_profile_reports_closed() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path());
        assert_eq!(manager.snapshot(&sample_profile()).phase, "closed");
    }

    #[test]
    fn a_bridge_without_its_key_fails_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path());
        let error = manager.open(&sample_profile(), None, None).unwrap_err();
        assert!(error.to_string().contains("key is missing"));
    }

    #[test]
    fn agent_auth_profiles_are_refused_on_the_russh_transport() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path());
        let mut profile = sample_profile();
        profile.auth = AuthRef::Agent;
        let error = manager.open(&profile, None, None).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("agent authentication is not supported"),
            "{error}"
        );
        assert!(
            !manager
                .socket_root
                .join(format!("{}.sock", short_id(&profile.id)))
                .exists(),
            "a refused open must not leave an endpoint behind"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_endpoint_path_for_a_profile_lives_in_the_private_socket_root() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path());
        let path = manager.endpoint_path_for("profile-1").unwrap();
        assert_eq!(path, manager.socket_root.join("profile1.sock"));
        assert!(path.as_os_str().len() <= UNIX_SOCKET_LIMIT);
        let mode = fs::metadata(&manager.socket_root)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn snapshot_does_not_block_and_purge_respects_socket_root() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path());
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

    #[test]
    fn the_socket_root_stays_short_enough_for_a_uuid_profile() {
        // Regression: the app data directory plus a full UUID produced a 117-byte
        // control socket, and macOS rejects AF_UNIX paths of 104 bytes or more.
        // Cygwin's AF_UNIX emulation has a comparable limit, so the bound holds
        // on Windows too.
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
    fn purge_stale_runs_when_the_owner_is_this_process() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path());
        manager.purge_stale().unwrap();
        let owner = dir.path().join("bridges.owner");
        fs::write(&owner, std::process::id().to_string()).unwrap();
        manager.purge_stale().unwrap();
        // The owner file is rewritten, not left from the previous run.
        let raw = fs::read_to_string(&owner).unwrap();
        assert_eq!(raw.trim(), std::process::id().to_string());
    }

    #[test]
    fn process_is_alive_sees_this_process() {
        assert!(process_is_alive(std::process::id()));
        assert!(!process_is_alive(u32::MAX));
    }

    #[test]
    fn purge_stale_keeps_a_live_owners_bridges() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path());
        manager.purge_stale().unwrap();
        let marker = manager.root.join("marker");
        fs::write(&marker, b"x").unwrap();

        let mut child = long_lived_child();
        fs::write(dir.path().join("bridges.owner"), child.id().to_string()).unwrap();
        manager.purge_stale().unwrap();
        assert!(
            marker.exists(),
            "purge must not wipe a live owner's bridges"
        );

        let _ = child.kill();
        let _ = child.wait();
    }

    fn long_lived_child() -> std::process::Child {
        #[cfg(windows)]
        {
            std::process::Command::new("cmd")
                .args(["/C", "ping -n 30 127.0.0.1 > NUL"])
                .spawn()
                .unwrap()
        }
        #[cfg(unix)]
        {
            std::process::Command::new("sleep")
                .arg("30")
                .spawn()
                .unwrap()
        }
    }

    #[test]
    fn closing_one_bridge_denies_only_its_pending_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path());
        let (_closed_id, mut closed_rx) = manager.insert_pending_for_test("profile-1");
        let (_kept_id, mut kept_rx) = manager.insert_pending_for_test("profile-2");

        manager.close(&sample_profile().id).unwrap();

        assert!(
            matches!(closed_rx.try_recv(), Ok(None)),
            "closing the bridge must resolve its prompt as denied"
        );
        assert!(
            kept_rx.try_recv().is_err(),
            "another profile's prompt must stay open"
        );
    }

    #[test]
    fn closing_every_bridge_denies_every_pending_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path());
        let (_id, mut rx) = manager.insert_pending_for_test("profile-1");

        manager.close_all();

        assert!(matches!(rx.try_recv(), Ok(None)));
    }

    #[cfg(windows)]
    #[test]
    fn the_russh_agent_command_names_client_and_pipe_endpoint_on_windows() {
        let command = russh_agent_command(
            Path::new("C:\\Program Files\\Socketkeeper\\socketkeeper-ssh.exe"),
            r"\\.\pipe\socketkeeper-abc123",
        );
        assert_eq!(
            command,
            "& 'C:\\Program Files\\Socketkeeper\\socketkeeper-ssh.exe' \
             --endpoint '\\\\.\\pipe\\socketkeeper-abc123'"
        );
        assert!(!command.contains("-S"), "{command}");
    }

    #[cfg(unix)]
    #[test]
    fn the_russh_agent_command_names_client_and_socket_endpoint_on_unix() {
        let command = russh_agent_command(
            Path::new("/Applications/Socketkeeper.app/Contents/MacOS/socketkeeper-ssh"),
            "/var/folders/x/socketkeeper/abc123.sock",
        );
        assert_eq!(
            command,
            "'/Applications/Socketkeeper.app/Contents/MacOS/socketkeeper-ssh' \
             --endpoint '/var/folders/x/socketkeeper/abc123.sock'"
        );
        assert!(!command.contains("-S"), "{command}");
    }
}
