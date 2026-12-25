use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(not(windows))]
use std::time::Instant;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::command_log::{CommandAudit, FileCommandLog, LOG_FILE_NAME};
use crate::error::AppError;
use crate::model::{AuthRef, BridgeSnapshot, Profile, SecretRequestPayload, now_millis};

#[cfg(not(windows))]
const SOCKET_WAIT: Duration = Duration::from_secs(20);
#[cfg(not(windows))]
const POLL_INTERVAL: Duration = Duration::from_millis(150);
/// Upper bound for one readiness probe session. A probe that cannot complete
/// a session within this window is retried until `SOCKET_WAIT` expires.
#[cfg(not(windows))]
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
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
    /// Which transport serves this bridge. Absent on entries written by
    /// older builds (and on the Unix OpenSSH mux): the MCP server treats a
    /// missing transport as the mux path.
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

#[cfg_attr(windows, allow(dead_code))]
enum RunningInner {
    /// An OpenSSH ControlMaster child process (Unix, and the legacy
    /// Windows path replaced by the russh transport).
    Process(Child),
    #[cfg(windows)]
    Russh(crate::russh_bridge::ServerHandle),
}

struct RunningBridge {
    inner: RunningInner,
    workdir: PathBuf,
    socket: PathBuf,
    destination: String,
    port: u16,
    opened_at: i64,
    entry: RegistryEntry,
}

impl RunningBridge {
    fn is_process(&self) -> bool {
        matches!(self.inner, RunningInner::Process(_))
    }

    fn is_publishable(&self) -> bool {
        match &self.inner {
            RunningInner::Process(_) => self.socket.exists(),
            #[cfg(windows)]
            RunningInner::Russh(server) => !server.is_finished(),
        }
    }
}

/// Delivers a secret-approval request to the human. The production
/// implementation emits the `socketkeeper://secret-request` event; tests
/// pass a recorder. A bridge built without one has nobody to ask, so a
/// detected prompt is denied immediately and the session fails closed.
pub trait SecretRequests: Send + Sync {
    fn ask(&self, payload: &SecretRequestPayload);
}

/// Owns the OpenSSH master processes. One master per profile, each with its own
/// socket, and closing the master is what revokes the agent's access.
pub struct BridgeManager {
    /// `None` when the platform has no multiplexing-capable ssh installed;
    /// opening a bridge then reports that instead of spawning a broken one.
    ssh: Option<PathBuf>,
    root: PathBuf,
    registry_path: PathBuf,
    command_log_path: PathBuf,
    /// The audit recorder every russh session of this manager writes
    /// through. On the Unix mux path it is simply never handed to a session.
    #[allow(dead_code)]
    audit: Arc<dyn CommandAudit>,
    socket_root: PathBuf,
    running: Mutex<HashMap<String, RunningBridge>>,
    /// Prompts waiting for a human. Shared with every session task of the
    /// Windows transport so `answer_secret_request` can complete a request
    /// that a shell session raised.
    #[cfg(windows)]
    pending: Arc<Mutex<HashMap<String, crate::russh_bridge::PendingSecret>>>,
    /// Where a request goes to reach the window.
    #[cfg(windows)]
    requests: Option<Arc<dyn SecretRequests>>,
    /// Owns the russh sessions and IPC listeners on Windows. Tasks spawned
    /// on it outlive any single `block_on`, which is what keeps a bridge
    /// alive after `open` returns.
    #[cfg(windows)]
    runtime: Option<tokio::runtime::Runtime>,
}

impl BridgeManager {
    pub fn new(
        root: PathBuf,
        registry_path: PathBuf,
        requests: Option<Arc<dyn SecretRequests>>,
    ) -> Self {
        #[cfg(not(windows))]
        let _ = requests;
        let command_log_path = command_log_path_for(&root, &registry_path);
        let audit: Arc<dyn CommandAudit> = Arc::new(FileCommandLog::new(command_log_path.clone()));
        Self {
            ssh: default_ssh(),
            root,
            registry_path,
            command_log_path,
            audit,
            socket_root: short_socket_root(),
            running: Mutex::new(HashMap::new()),
            #[cfg(windows)]
            pending: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(windows)]
            requests,
            #[cfg(windows)]
            runtime: windows_runtime(),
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

    /// The ssh binary that can multiplex, or a clear error when the platform
    /// has none.
    fn ssh(&self) -> Result<&Path, AppError> {
        self.ssh.as_deref().ok_or_else(|| {
            AppError::Bridge(
                "Git for Windows is required on Windows: only its ssh supports ControlMaster. \
                 Install it from git-scm.com (or set SOCKETKEEPER_SSH) and reopen the bridge."
                    .into(),
            )
        })
    }

    /// Whether a running bridge is currently serving. For a mux master
    /// that is the control socket answering; for a russh session it is
    /// the session/IPC task still running.
    fn bridge_healthy(&self, rb: &RunningBridge) -> bool {
        match &rb.inner {
            RunningInner::Process(_) => rb.socket.exists() && self.check_master(rb),
            #[cfg(windows)]
            RunningInner::Russh(server) => !server.is_finished(),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(dir: &Path, ssh: PathBuf) -> Self {
        let root = dir.join("bridges");
        let registry_path = dir.join("bridges.json");
        let command_log_path = command_log_path_for(&root, &registry_path);
        Self {
            ssh: Some(ssh),
            root,
            registry_path,
            command_log_path: command_log_path.clone(),
            audit: Arc::new(FileCommandLog::new(command_log_path)),
            socket_root: dir.join("sockets"),
            running: Mutex::new(HashMap::new()),
            #[cfg(windows)]
            pending: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(windows)]
            requests: None,
            #[cfg(windows)]
            runtime: windows_runtime(),
        }
    }

    /// Completes one pending secret request. The lookup, the decision and the
    /// hand-off to the session task happen under one lock: a late answer can
    /// never resolve a request that already expired, and a decision that fails
    /// (a profile without a stored password, say) leaves the request open so
    /// the human can retry within the timeout.
    #[cfg(windows)]
    pub fn resolve_secret_request<F>(&self, id: &str, resolve: F) -> Result<(), AppError>
    where
        F: FnOnce(
            &crate::russh_bridge::PendingSecret,
        ) -> Result<Option<Zeroizing<String>>, AppError>,
    {
        crate::russh_bridge::resolve_secret(&self.pending, id, resolve)
    }

    #[cfg(all(test, windows))]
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
                    detail: (!healthy).then(|| match &rb.inner {
                        #[cfg(windows)]
                        RunningInner::Russh(_) => "the session stopped answering".to_string(),
                        _ => "the socket is gone or the master stopped answering".to_string(),
                    }),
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
                if self.bridge_healthy(existing) {
                    return Ok(self.snapshot_from(profile, Some(existing)));
                }
            }
            guard.remove(&profile.id)
        };

        if let Some(mut stale) = stale {
            #[cfg(windows)]
            crate::russh_bridge::deny_secrets_for_profile(&self.pending, &profile.id);
            self.stop_running(&mut stale);
            let _ = fs::remove_dir_all(&stale.workdir);
            if stale.is_process() {
                let _ = fs::remove_file(&stale.socket);
            }
        }

        match self.build_transport(profile, key_pem, password) {
            Ok(mut rb) => {
                let mut guard = self
                    .running
                    .lock()
                    .map_err(|_| AppError::Bridge("bridge state is unavailable".into()))?;
                if let Some(existing) = guard.get(&profile.id) {
                    if self.bridge_healthy(existing) {
                        self.stop_running(&mut rb);
                        return Ok(self.snapshot_from(profile, Some(existing)));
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

    /// Builds a bridge on this platform's transport: the russh session on
    /// Windows, the OpenSSH ControlMaster everywhere else.
    #[cfg(windows)]
    fn build_transport(
        &self,
        profile: &Profile,
        key_pem: Option<&str>,
        password: Option<&str>,
    ) -> Result<RunningBridge, AppError> {
        self.build_russh_bridge(profile, key_pem, password)
    }

    #[cfg(not(windows))]
    fn build_transport(
        &self,
        profile: &Profile,
        key_pem: Option<&str>,
        password: Option<&str>,
    ) -> Result<RunningBridge, AppError> {
        let workdir = self.root.join(short_id(&profile.id));
        let _ = fs::remove_dir_all(&workdir);
        create_private_dir(&workdir)?;
        let socket = self.socket_path_for(&profile.id)?;
        match self.build_master(profile, key_pem, password, &workdir, &socket) {
            Ok(rb) => Ok(rb),
            Err(error) => {
                // A failed open must not leave a key or an askpass helper behind.
                let _ = fs::remove_dir_all(&workdir);
                let _ = fs::remove_file(&socket);
                Err(error)
            }
        }
    }

    /// Windows transport: authenticate a russh session in-process, bind
    /// the per-bridge IPC endpoint, and prove readiness with a ping
    /// before the bridge is reported open. No credential is written to
    /// disk on this path.
    #[cfg(windows)]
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
            .ok_or_else(|| AppError::Bridge("the Windows transport is unavailable".into()))?;
        let short = short_id(&profile.id);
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
            let server = crate::russh_bridge::start(session, &short, secrets, audit).await?;
            if let Err(error) = crate::russh_bridge::ping(server.endpoint()).await {
                let mut server = server;
                server.request_shutdown();
                server.abort();
                return Err(error);
            }
            Ok::<_, AppError>(server)
        })?;
        let endpoint = server.endpoint().to_string();
        let opened_at = now_millis();
        Ok(RunningBridge {
            inner: RunningInner::Russh(server),
            workdir: self.root.join(short_id(&profile.id)),
            socket: PathBuf::from(&endpoint),
            destination: format!("{}@{}", profile.user, profile.host),
            port: profile.port,
            opened_at,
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

    #[cfg(not(windows))]
    fn build_master(
        &self,
        profile: &Profile,
        key_pem: Option<&str>,
        password: Option<&str>,
        workdir: &Path,
        socket: &Path,
    ) -> Result<RunningBridge, AppError> {
        let destination = format!("{}@{}", profile.user, profile.host);

        let mut command = Command::new(self.ssh()?);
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
        crate::private_fs::restrict_path(&log_path)?;
        command.stderr(Stdio::from(log));
        command.arg("-N").arg(&destination);
        // A GUI process spawning a console program would flash (or keep) a
        // console window on Windows.
        hide_console(&mut command);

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
            transport: None,
            opened_at,
        };
        let mut rb = RunningBridge {
            inner: RunningInner::Process(child),
            workdir: workdir.to_path_buf(),
            socket: socket.to_path_buf(),
            destination,
            port: profile.port,
            opened_at,
            entry,
        };

        if let Err(error) = self.wait_until_ready(&mut rb, &log_path) {
            self.stop_running(&mut rb);
            return Err(error);
        }

        // The handshake secrets are only needed until a real session through
        // the master has succeeded (see `wait_until_ready`); remove them now
        // that the master is authenticated and serving sessions.
        for file in secret_files {
            let _ = fs::remove_file(file);
        }
        Ok(rb)
    }

    /// The control socket must fit in `sun_path` (104 bytes on macOS). The app
    /// data directory alone is ~59 bytes and a full UUID adds 37 more, so the
    /// socket lives in a short private directory under the system temp dir.
    #[cfg(not(windows))]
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
        // Closing is revocation: a prompt still waiting for a human can no
        // longer be answered, so it resolves as denied before the session goes.
        #[cfg(windows)]
        crate::russh_bridge::deny_secrets_for_profile(&self.pending, &profile.id);
        let mut guard = self
            .running
            .lock()
            .map_err(|_| AppError::Bridge("bridge state is unavailable".into()))?;
        if let Some(mut rb) = guard.remove(&profile.id) {
            self.ask_master_to_exit(&rb);
            self.stop_running(&mut rb);
            let _ = fs::remove_dir_all(&rb.workdir);
            if rb.is_process() {
                let _ = fs::remove_file(&rb.socket);
            }
        }
        self.publish(&guard);
        Ok(BridgeSnapshot::closed(&profile.id))
    }

    pub fn close_all(&self) {
        #[cfg(windows)]
        crate::russh_bridge::deny_all_secrets(&self.pending);
        if let Ok(mut guard) = self.running.lock() {
            for (_, mut rb) in guard.drain() {
                self.ask_master_to_exit(&rb);
                self.stop_running(&mut rb);
                let _ = fs::remove_dir_all(&rb.workdir);
                if rb.is_process() {
                    let _ = fs::remove_file(&rb.socket);
                }
            }
            self.publish(&guard);
        }
    }

    #[cfg(not(windows))]
    fn wait_until_ready(&self, rb: &mut RunningBridge, log_path: &Path) -> Result<(), AppError> {
        let deadline = Instant::now() + SOCKET_WAIT;
        loop {
            let exited = match &mut rb.inner {
                RunningInner::Process(child) => child.try_wait(),
                #[cfg(windows)]
                RunningInner::Russh(_) => Ok(None),
            };
            if let Ok(Some(status)) = exited {
                let log = fs::read_to_string(log_path).unwrap_or_default();
                let reason = log.trim();
                let detail = if reason.is_empty() {
                    format!("ssh exited with {status}")
                } else {
                    format!("ssh exited with {status}: {reason}")
                };
                return Err(AppError::Bridge(trim_detail(&detail)));
            }
            // `-O check` only proves the master process answers; it can pass
            // while the handshake is still in flight (or stuck waiting for a
            // credential). The bridge is ready only once a real session
            // through the socket succeeds, so the handshake secrets are not
            // removed from under a master that still needs them.
            if rb.socket.exists() && self.check_master(rb) && self.probe_master_session(rb) {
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

    /// Opens one throwaway session through the control socket and reports
    /// whether the master completed the handshake. The probe must never
    /// succeed by falling back to a direct connection, so it allows no
    /// authentication method at all: only a session served by the already
    /// authenticated master can pass. Bounded by `PROBE_TIMEOUT`.
    #[cfg(not(windows))]
    fn probe_master_session(&self, rb: &RunningBridge) -> bool {
        let mut command = match self.ssh() {
            Ok(ssh) => Command::new(ssh),
            Err(_) => return false,
        };
        command
            .arg("-S")
            .arg(&rb.socket)
            .arg("-p")
            .arg(rb.port.to_string())
            .arg("-o")
            .arg("BatchMode=yes")
            .arg("-o")
            .arg("PreferredAuthentications=none")
            .arg("-T")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_console(&mut command);
        command.arg(&rb.destination).arg("true");

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(_) => return false,
        };
        let deadline = Instant::now() + PROBE_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return false,
            }
        }
    }

    fn ask_master_to_exit(&self, rb: &RunningBridge) {
        if rb.is_process() {
            let _ = self.run_control(rb, "exit");
        }
    }

    /// Stops whichever transport a bridge is running on. For a russh
    /// bridge this asks the session task to disconnect and close its
    /// listener (revoking the endpoint), bounded so a stuck task cannot
    /// wedge the UI thread; the task is aborted as a fallback.
    fn stop_running(&self, rb: &mut RunningBridge) {
        match &mut rb.inner {
            RunningInner::Process(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            #[cfg(windows)]
            RunningInner::Russh(server) => self.shutdown_russh(server),
        }
    }

    #[cfg(windows)]
    fn shutdown_russh(&self, server: &mut crate::russh_bridge::ServerHandle) {
        server.request_shutdown();
        if let Some(runtime) = self.runtime.as_ref() {
            let _ = runtime.block_on(async {
                let _ = tokio::time::timeout(Duration::from_secs(2), server.wait_finish()).await;
            });
        }
        server.abort();
    }

    fn run_control(&self, rb: &RunningBridge, operation: &str) -> Result<(), AppError> {
        if !rb.is_process() {
            return Err(AppError::Bridge("the master is not answering".into()));
        }
        let mut command = Command::new(self.ssh()?);
        command
            .arg("-S")
            .arg(&rb.socket)
            .arg("-p")
            .arg(rb.port.to_string())
            .arg("-o")
            .arg("BatchMode=yes")
            .arg("-O")
            .arg(operation)
            .arg(&rb.destination)
            .stdin(Stdio::null());
        hide_console(&mut command);
        let output = command
            .output()
            .map_err(|e| AppError::Bridge(format!("could not query the master: {e}")))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(AppError::Bridge("the master is not answering".into()))
        }
    }

    fn agent_command(&self, rb: &RunningBridge) -> Option<String> {
        #[cfg(windows)]
        if let RunningInner::Russh(_) = &rb.inner {
            // No reusable `ssh -S` command exists for these bridges: the
            // command names the client binary and the pipe endpoint.
            let client = resolve_socketkeeper_ssh_client()?;
            return Some(windows_russh_agent_command(&client, &rb.entry.socket_path));
        }
        let ssh = self.ssh.as_deref()?;
        // Quote the destination: this string is pasted into an agent, and an
        // unquoted host with shell metacharacters would be executed there.
        #[cfg(windows)]
        {
            // `ssh` in PowerShell is the native Win32 one, which cannot use the
            // control socket, so the command names the MSYS binary explicitly.
            Some(windows_agent_command(
                ssh,
                &rb.socket,
                rb.port,
                &rb.destination,
            ))
        }
        #[cfg(not(windows))]
        {
            let _ = ssh;
            Some(format!(
                "ssh -S \"{}\" -p {} \"{}\"",
                rb.socket.display(),
                rb.port,
                rb.destination
            ))
        }
    }
}

impl Drop for BridgeManager {
    fn drop(&mut self) {
        self.close_all();
    }
}

#[cfg(not(windows))]
fn trim_detail(text: &str) -> String {
    let single_line = text.replace('\n', " ");
    truncate_chars(single_line.trim(), 240)
}

/// Truncates on a character boundary. Slicing a `String` by bytes panics when the
/// cut lands inside a multi-byte character, and server banners are not ASCII.
#[cfg(not(windows))]
fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(3)).collect();
    out.push_str("...");
    out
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
    let candidate = std::env::temp_dir().join("socketkeeper");
    let worst_case = candidate.as_os_str().len() + 1 + 16 + 5;
    if worst_case <= UNIX_SOCKET_LIMIT {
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

/// The ssh that can multiplex. On Windows only the MSYS OpenSSH from Git for
/// Windows implements ControlMaster; the native Win32 OpenSSH fails with
/// "getsockname failed: Not a socket". Elsewhere the system `ssh` is used.
fn default_ssh() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        resolve_windows_ssh()
    }
    #[cfg(not(windows))]
    {
        Some(PathBuf::from("ssh"))
    }
}

#[cfg(windows)]
fn resolve_windows_ssh() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("SOCKETKEEPER_SSH") {
        if !explicit.is_empty() {
            return Some(PathBuf::from(explicit));
        }
    }
    ssh_candidates(find_on_path("git.exe"))
        .into_iter()
        .find(|path| path.is_file())
}

/// Every place a Git for Windows install keeps its MSYS ssh, most specific
/// first: the install that owns the `git.exe` on PATH, the standard locations,
/// and the per-user winget/scoop-style install.
#[cfg(windows)]
fn ssh_candidates(git_in_path: Option<PathBuf>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(root) = git_in_path
        .as_deref()
        .and_then(Path::parent)
        .and_then(Path::parent)
    {
        candidates.push(root.join("usr").join("bin").join("ssh.exe"));
    }
    for root in ["C:\\Program Files\\Git", "C:\\Program Files (x86)\\Git"] {
        candidates.push(PathBuf::from(root).join("usr").join("bin").join("ssh.exe"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("Programs")
                .join("Git")
                .join("usr")
                .join("bin")
                .join("ssh.exe"),
        );
    }
    candidates
}

#[cfg(windows)]
fn find_on_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

#[cfg(windows)]
fn windows_agent_command(ssh: &Path, socket: &Path, port: u16, destination: &str) -> String {
    // PowerShell: single-quoted paths are literal, and the destination is
    // charset-validated when the profile is saved.
    format!(
        "& '{}' -S '{}' -p {} \"{}\"",
        ssh.display(),
        socket.display(),
        port,
        destination
    )
}

/// The runtime that owns every Windows russh session. `None` only when
/// the OS refuses to build one; opening a bridge then fails cleanly.
#[cfg(windows)]
fn windows_runtime() -> Option<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .ok()
}

/// Finds the `socketkeeper-ssh` client binary: beside the running app
/// first (the installed layout), then the workspace build outputs, the
/// same search `resolve_mcp_binary` uses for the MCP server.
#[cfg(windows)]
fn resolve_socketkeeper_ssh_client() -> Option<PathBuf> {
    let binary = format!("socketkeeper-ssh{}", std::env::consts::EXE_SUFFIX);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(&binary));
        }
    }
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

#[cfg(windows)]
fn windows_russh_agent_command(client: &Path, endpoint: &str) -> String {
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

/// A GUI process must not open a console window for the ssh it spawns.
#[cfg(windows)]
fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_command: &mut Command) {}

#[cfg(not(windows))]
fn askpass_script(password: &str) -> Zeroizing<String> {
    // Shell single-quote escaping: close the quote, emit an escaped quote, reopen.
    let escaped = password.replace('\'', "'\\''");
    Zeroizing::new(format!("#!/bin/sh\nprintf '%s\\n' '{escaped}'\n"))
}

/// Writes the askpass helper for `password` and points ssh at it. `ssh` exec()s
/// this program, so it needs the execute bit; 0700 keeps it readable and
/// executable only by this user. The path is recorded so a failed open or a
/// close removes it along with the rest of the workdir.
#[cfg(not(windows))]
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
    crate::private_fs::ensure_private_dir(dir)?;
    Ok(())
}

fn set_private_mode(file: &fs::File, mode: u32) -> Result<(), AppError> {
    crate::private_fs::set_mode(file, mode)?;
    Ok(())
}

fn write_secret_file(path: &Path, bytes: &[u8], mode: u32) -> Result<(), AppError> {
    use std::io::Write;
    let mut file = fs::File::create(path)?;
    set_private_mode(&file, mode)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    // Windows has no modes: the DACL is the protection.
    crate::private_fs::restrict_path(path)?;
    Ok(())
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    write_secret_file(path, bytes, 0o600)
}

// The transport tests spawn POSIX shell stubs and inspect unix file modes.
// Windows coverage for the portable paths lives in cross_platform_tests below.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn stub_ssh(dir: &Path) -> PathBuf {
        let path = dir.join("ssh-stub");
        let script = r#"#!/bin/sh
sock=""
op=""
argv="$*"
while [ $# -gt 0 ]; do
  case "$1" in
    -S) sock="$2"; shift 2 ;;
    -O) op="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if [ "$op" = "exit" ]; then rm -f "$sock"; exit 0; fi
if [ "$op" = "check" ]; then if [ -e "$sock" ]; then exit 0; else exit 255; fi; fi
case "$argv" in *PreferredAuthentications=none*) exit 0 ;; esac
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
argv="$*"
while [ $# -gt 0 ]; do
  case "$1" in
    -S) sock="$2"; shift 2 ;;
    -O) op="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if [ "$op" = "exit" ]; then rm -f "$sock"; exit 0; fi
if [ "$op" = "check" ]; then [ -e "$sock" ] && exit 0 || exit 255; fi
case "$argv" in *PreferredAuthentications=none*) exit 0 ;; esac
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
    fn open_waits_for_a_real_session_before_removing_the_askpass_helper() {
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("ssh-probe-stub");
        let counter = dir.path().join("probe-count");
        let marker = dir.path().join("probe-ready");
        let script = format!(
            r#"#!/bin/sh
sock=""
op=""
argv="$*"
while [ $# -gt 0 ]; do
  case "$1" in
    -S) sock="$2"; shift 2 ;;
    -O) op="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if [ "$op" = "exit" ]; then rm -f "$sock"; exit 0; fi
if [ "$op" = "check" ]; then [ -e "$sock" ] && exit 0 || exit 255; fi
case "$argv" in
  *PreferredAuthentications=none*)
    n=0
    if [ -f "{counter}" ]; then n=$(cat "{counter}"); fi
    n=$((n + 1))
    echo "$n" > "{counter}"
    askpass="$(dirname "$0")/bridges/profile1/askpass.sh"
    if [ "$n" -ge 3 ] && [ -x "$askpass" ]; then : > "{marker}"; exit 0; fi
    exit 255 ;;
esac
[ -x "$SSH_ASKPASS" ] || exit 98
: > "$sock"
sleep 30
"#,
            counter = counter.display(),
            marker = marker.display()
        );
        fs::write(&stub, script).unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();

        let manager = BridgeManager::for_test(dir.path(), stub);
        let mut profile = sample_profile();
        profile.auth = AuthRef::Password;

        let snapshot = manager.open(&profile, None, Some("correct horse")).unwrap();
        assert_eq!(snapshot.phase, "open");
        assert!(
            marker.exists(),
            "open returned before a real session through the master succeeded"
        );
        let attempts: u32 = fs::read_to_string(&counter)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(attempts >= 3, "session probe attempts: {attempts}");
        let workdir = dir.path().join("bridges").join(short_id(&profile.id));
        assert!(
            !workdir.join("askpass.sh").exists(),
            "askpass helper should be removed once the session probe has succeeded"
        );
        manager.close(&profile).unwrap();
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
argv="$*"
while [ $# -gt 0 ]; do
  case "$1" in
    -S) sock="$2"; shift 2 ;;
    -O) op="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if [ "$op" = "exit" ]; then rm -f "$sock"; exit 0; fi
if [ "$op" = "check" ]; then [ -e "$sock" ] && exit 0 || exit 255; fi
case "$argv" in *PreferredAuthentications=none*) exit 0 ;; esac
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
case "$argv" in *PreferredAuthentications=none*) echo "PROBE=session" >> "{log}"; exit 0 ;; esac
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
        let manager = BridgeManager::for_test(dir.path(), PathBuf::from("ssh"));
        assert_eq!(manager.snapshot(&sample_profile()).phase, "closed");
    }

    #[test]
    fn a_bridge_without_its_key_fails_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), PathBuf::from("ssh"));
        let error = manager.open(&sample_profile(), None, None).unwrap_err();
        assert!(error.to_string().contains("key is missing"));
    }

    #[test]
    fn a_spawn_failure_leaves_no_secret_in_the_workdir() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), dir.path().join("no-such-ssh"));
        let pem = "-----BEGIN OPENSSH PRIVATE KEY-----\nfake-material\n-----END OPENSSH PRIVATE KEY-----\n";
        assert!(manager.open(&sample_profile(), Some(pem), None).is_err());

        let workdir = dir.path().join("bridges").join(short_id("profile-1"));
        assert!(
            !workdir.join("identity").exists(),
            "private key left on disk"
        );
        assert!(!workdir.join("askpass.sh").exists(), "askpass left on disk");
    }

    #[test]
    fn snapshot_does_not_block_and_purge_respects_socket_root() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), PathBuf::from("ssh"));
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
        let manager = BridgeManager::for_test(dir.path(), PathBuf::from("ssh"));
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
        let manager = BridgeManager::for_test(dir.path(), PathBuf::from("ssh"));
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

    #[cfg(windows)]
    #[test]
    fn a_git_install_yields_its_msys_ssh() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join("Git").join("cmd").join("git.exe");
        fs::create_dir_all(git.parent().unwrap()).unwrap();
        fs::write(&git, b"").unwrap();
        let ssh = dir
            .path()
            .join("Git")
            .join("usr")
            .join("bin")
            .join("ssh.exe");
        fs::create_dir_all(ssh.parent().unwrap()).unwrap();
        fs::write(&ssh, b"").unwrap();

        let candidates = ssh_candidates(Some(git));
        assert_eq!(candidates.first(), Some(&ssh));
    }

    #[cfg(windows)]
    #[test]
    fn the_windows_agent_command_quotes_the_ssh_path() {
        let command = windows_agent_command(
            Path::new("C:\\Program Files\\Git\\usr\\bin\\ssh.exe"),
            Path::new("C:\\Temp\\socketkeeper\\a.sock"),
            2222,
            "deploy@staging.example.edu",
        );
        assert!(command.starts_with("& '"), "{command}");
        assert!(
            command.contains("'C:\\Program Files\\Git\\usr\\bin\\ssh.exe'"),
            "{command}"
        );
        assert!(command.contains("-p 2222"), "{command}");
        assert!(
            command.contains("\"deploy@staging.example.edu\""),
            "{command}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn closing_one_bridge_denies_only_its_pending_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), PathBuf::from("ssh"));
        let (_closed_id, mut closed_rx) = manager.insert_pending_for_test("profile-1");
        let (_kept_id, mut kept_rx) = manager.insert_pending_for_test("profile-2");

        manager.close(&sample_profile()).unwrap();

        assert!(
            matches!(closed_rx.try_recv(), Ok(None)),
            "closing the bridge must resolve its prompt as denied"
        );
        assert!(
            kept_rx.try_recv().is_err(),
            "another profile's prompt must stay open"
        );
    }

    #[cfg(windows)]
    #[test]
    fn closing_every_bridge_denies_every_pending_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let manager = BridgeManager::for_test(dir.path(), PathBuf::from("ssh"));
        let (_id, mut rx) = manager.insert_pending_for_test("profile-1");

        manager.close_all();

        assert!(matches!(rx.try_recv(), Ok(None)));
    }

    #[cfg(windows)]
    #[test]
    fn the_windows_russh_agent_command_names_client_and_endpoint() {
        let command = windows_russh_agent_command(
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
}
