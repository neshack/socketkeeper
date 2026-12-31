//! App-held russh transport: one authenticated russh session per bridge,
//! reached by agents through a per-bridge local socket (a named pipe on
//! Windows, a filesystem Unix socket elsewhere).
//!
//! The app process holds the only copy of any credential. Nothing in this
//! module writes key material or a password to disk, and every error it
//! returns is written to be safe to display: no error interpolates a
//! password, a private key, or key material.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use hmac::{Hmac, KeyInit, Mac};
use interprocess::local_socket::ListenerOptions;
use interprocess::local_socket::tokio::{Stream, prelude::*};
#[cfg(unix)]
use interprocess::local_socket::{GenericFilePath, ToFsName};
#[cfg(windows)]
use interprocess::local_socket::{GenericNamespaced, ToNsName};
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, client};
use sha1::Sha1;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::bridge::SecretRequests;
use crate::bridge_ipc::{
    KIND_ERROR, KIND_EXIT, KIND_PONG, KIND_REQUEST, KIND_STDERR, KIND_STDIN, KIND_STDIN_EOF,
    KIND_STDOUT, KIND_WINDOW, Request, error_payload, parse_request, parse_window,
    read_frame_async, request_payload, write_frame_async,
};
use crate::command_log::{CommandAudit, CommandLogEntry};
use crate::error::AppError;
use crate::model::{SecretRequestPayload, now_millis};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const PING_TIMEOUT: Duration = Duration::from_secs(5);
/// After `Eof`/`Close` a channel may still deliver its `ExitStatus`; this
/// bounds that wait so a misbehaving server cannot hang a command forever.
const EXIT_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

const AUTH_FAILED: &str = "authentication failed";
const NO_ANSWER: &str = "the server did not answer in time";
const AGENT_UNSUPPORTED: &str = "agent authentication is not supported on this transport; \
     use a stored key or password for this profile";

/// Credentials for one russh connection, borrowed from the vault only for
/// the duration of the handshake. Nothing here is retained after auth.
pub enum Auth<'a> {
    Password(&'a str),
    Key {
        /// The stored OpenSSH PEM. It is already decrypted inside the
        /// vault, so no passphrase is needed (or accepted) here.
        pem: &'a str,
        /// An optional stored password, tried only if publickey auth is
        /// refused, matching the OpenSSH transport's profile semantics.
        password: Option<&'a str>,
    },
    Agent,
}

/// A live russh session shared by every IPC connection of one bridge.
pub type SessionHandle = Arc<client::Handle<KnownHostsHandler>>;

/// The audit context of one bridge: who the activity belongs to and where
/// it is recorded. Secret entries carry only the decision — never the
/// secret, typed input or prompt text.
#[derive(Clone)]
pub struct AuditContext {
    profile_id: String,
    label: String,
    recorder: Arc<dyn CommandAudit>,
}

impl AuditContext {
    pub fn new(profile_id: String, label: String, recorder: Arc<dyn CommandAudit>) -> Self {
        Self {
            profile_id,
            label,
            recorder,
        }
    }

    fn record(
        &self,
        kind: &str,
        command: Option<String>,
        exit_code: Option<i64>,
        duration_ms: Option<i64>,
    ) {
        self.recorder.record(&CommandLogEntry::new(
            &self.profile_id,
            &self.label,
            kind,
            command,
            exit_code,
            duration_ms,
        ));
    }

    pub fn exec(&self, command: &str, exit_code: i64, duration_ms: i64) {
        self.record(
            "exec",
            Some(command.to_string()),
            Some(exit_code),
            Some(duration_ms),
        );
    }

    pub fn shell(&self, exit_code: i64, duration_ms: i64) {
        self.record("shell", None, Some(exit_code), Some(duration_ms));
    }

    pub fn secret_approved(&self) {
        self.record("secret-approved", None, None, None);
    }

    pub fn secret_denied(&self) {
        self.record("secret-denied", None, None, None);
    }
}

fn elapsed_ms(started: Instant) -> i64 {
    i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
}

type HmacSha1 = Hmac<Sha1>;

fn bridge_error(message: impl Into<String>) -> AppError {
    AppError::Bridge(message.into())
}

// ---------------------------------------------------------------------------
// known_hosts (accept-new)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnownHostsDecision {
    Accept,
    Unknown,
    Revoked,
    Mismatch,
}

/// Decides accept-new for one presented host key against `known_hosts`
/// content. Pure string logic so it can be unit tested without touching
/// the real file.
///
/// Host matching follows OpenSSH: plain tokens, comma lists, `!pattern`
/// negation, and `*`/`?` globs for the host and `[host]:port` forms.
/// A plain `host` token matches a lookup for that host on any port:
/// OpenSSH learns plain hosts without a port, so lookups must not be
/// port-scoped for those entries (the choice is kept deliberately).
/// Hashed `|1|salt|hash` entries are verified with
/// HMAC-SHA1(salt, candidate) for the plain host and, on a non-22 port,
/// `[host]:port`. A hashed entry that cannot be decoded as a SHA-1
/// digest cannot be proven to belong to another host, so it fails
/// closed by counting as host-matching instead of being learned past.
/// `@cert-authority` lines are skipped.
///
/// Precedence fails closed: an exact `@revoked` match (`entry_algorithm
/// == algorithm && entry_blob == blob`) rejects regardless of other
/// lines; otherwise an exact match accepts (allowing multi-key rotation);
/// otherwise any non-revoked host-matching entry returns `Mismatch` (so
/// an attacker cannot switch algorithms on an already-known host); else
/// `Unknown` (learn).
pub fn evaluate_known_hosts(
    content: &str,
    host: &str,
    port: u16,
    algorithm: &str,
    blob: &str,
) -> KnownHostsDecision {
    let mut accepted = false;
    let mut host_known = false;
    let mut revoked = false;

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        let mut index = 0;
        let mut is_revoked = false;
        if let Some(first) = fields.first() {
            if *first == "@revoked" {
                is_revoked = true;
                index = 1;
            } else if *first == "@cert-authority" {
                continue;
            } else if first.starts_with('@') {
                continue;
            }
        }
        if fields.len() < index + 3 {
            continue;
        }
        let hosts = fields[index];
        let entry_algorithm = fields[index + 1];
        let entry_blob = fields[index + 2];
        if !hosts_match(hosts, host, port) {
            continue;
        }
        if is_revoked {
            if entry_algorithm == algorithm && entry_blob == blob {
                revoked = true;
            }
            continue;
        }
        host_known = true;
        if entry_algorithm == algorithm && entry_blob == blob {
            accepted = true;
        }
    }

    if revoked {
        KnownHostsDecision::Revoked
    } else if accepted {
        KnownHostsDecision::Accept
    } else if host_known {
        KnownHostsDecision::Mismatch
    } else {
        KnownHostsDecision::Unknown
    }
}

fn hosts_match(hosts: &str, host: &str, port: u16) -> bool {
    let mut matched = false;
    for token in hosts.split(',') {
        if let Some(negated) = token.strip_prefix('!') {
            if host_token_matches(negated, host, port) {
                return false;
            }
            continue;
        }
        if host_token_matches(token, host, port) {
            matched = true;
        }
    }
    matched
}

fn host_token_matches(token: &str, host: &str, port: u16) -> bool {
    if token.starts_with("|1|") {
        return hashed_hostname_matches(token, host, port);
    }
    // The plain `host` candidate is what keeps a plain entry matching on
    // any port (see `evaluate_known_hosts`); the port forms stay
    // port-specific. Globs apply to every candidate form.
    let candidates = [
        host.to_string(),
        format!("{host}:{port}"),
        format!("[{host}]:{port}"),
        format!("[{host}]"),
    ];
    candidates
        .iter()
        .any(|candidate| glob_matches(token, candidate))
}

/// Case-insensitive `*` (any run) / `?` (one char) glob match. Host
/// patterns and lookup strings are short, so a small DP table is fine.
fn glob_matches(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().map(|c| c.to_ascii_lowercase()).collect();
    let text: Vec<char> = text.chars().map(|c| c.to_ascii_lowercase()).collect();
    let mut dp = vec![vec![false; text.len() + 1]; pattern.len() + 1];
    dp[0][0] = true;
    for i in 1..=pattern.len() {
        if pattern[i - 1] == '*' {
            dp[i][0] = dp[i - 1][0];
        }
    }
    for i in 1..=pattern.len() {
        for j in 1..=text.len() {
            dp[i][j] = if pattern[i - 1] == '*' {
                dp[i - 1][j] || dp[i][j - 1]
            } else if pattern[i - 1] == '?' || pattern[i - 1] == text[j - 1] {
                dp[i - 1][j - 1]
            } else {
                false
            };
        }
    }
    dp[pattern.len()][text.len()]
}

/// Verifies a `|1|salt|hash` token against the OpenSSH lookup
/// candidates: the plain host, plus `[host]:port` on a non-22 port.
/// A token that does not decode to a 20-byte SHA-1 digest cannot be
/// proven to name a different host, so it counts as matching (fail
/// closed) rather than letting the presented key be learned past it.
fn hashed_hostname_matches(token: &str, host: &str, port: u16) -> bool {
    let Some((salt_b64, hash_b64)) = token
        .strip_prefix("|1|")
        .and_then(|rest| rest.split_once('|'))
    else {
        return true;
    };
    let (Ok(salt), Ok(expected)) = (BASE64.decode(salt_b64), BASE64.decode(hash_b64)) else {
        return true;
    };
    if salt.is_empty() || expected.len() != 20 {
        return true;
    }
    let bracket = format!("[{host}]:{port}");
    let mut candidates: Vec<&str> = vec![host];
    if port != 22 {
        candidates.push(&bracket);
    }
    candidates
        .iter()
        .any(|candidate| hmac_sha1_matches(&salt, candidate.as_bytes(), &expected))
}

fn hmac_sha1_matches(salt: &[u8], candidate: &[u8], expected: &[u8]) -> bool {
    let Ok(mut mac) = HmacSha1::new_from_slice(salt) else {
        return false;
    };
    mac.update(candidate);
    let computed = mac.finalize().into_bytes();
    computed.len() == expected.len()
        && computed
            .iter()
            .zip(expected)
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

fn home_dir() -> Option<PathBuf> {
    for variable in ["USERPROFILE", "HOME"] {
        if let Some(value) = std::env::var_os(variable) {
            if !value.is_empty() {
                return Some(PathBuf::from(value));
            }
        }
    }
    None
}

fn known_hosts_path() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".ssh").join("known_hosts"))
}

fn append_known_host(
    path: &std::path::Path,
    host: &str,
    port: u16,
    algorithm: &str,
    blob: &str,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .open(path)?;
    // Appending after a final line without a newline would corrupt it.
    let needs_newline = file.seek(SeekFrom::End(-1)).is_ok() && {
        let mut last = [0u8; 1];
        file.read_exact(&mut last).is_ok() && last[0] != b'\n'
    };
    if needs_newline {
        file.write_all(b"\n")?;
    }
    let entry_host = if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    };
    file.write_all(format!("{entry_host} {algorithm} {blob}\n").as_bytes())?;
    file.sync_all()
}

/// Client handler enforcing accept-new against `~/.ssh/known_hosts`.
/// The rejection reason is shared back to `connect` so the error shown to
/// the user distinguishes a changed or revoked key from a plain failure,
/// without ever interpolating key material.
pub struct KnownHostsHandler {
    host: String,
    port: u16,
    known_hosts_path: Option<PathBuf>,
    reason: Arc<Mutex<Option<String>>>,
}

impl KnownHostsHandler {
    fn reject(&self, message: &str) -> bool {
        if let Ok(mut guard) = self.reason.lock() {
            *guard = Some(message.to_string());
        }
        false
    }
}

impl client::Handler for KnownHostsHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = server_public_key.public_key();
        let encoded = match key.to_openssh() {
            Ok(encoded) => encoded,
            Err(_) => return Ok(self.reject("the server's host key could not be verified")),
        };
        let mut fields = encoded.split_whitespace();
        let (Some(algorithm), Some(blob)) = (fields.next(), fields.next()) else {
            return Ok(self.reject("the server's host key could not be verified"));
        };
        let (Some(path),) = (&self.known_hosts_path,) else {
            return Ok(self.reject("the user's home directory could not be found"));
        };
        let content = match std::fs::read_to_string(path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return Ok(self.reject("known_hosts could not be read")),
        };
        match evaluate_known_hosts(&content, &self.host, self.port, algorithm, blob) {
            KnownHostsDecision::Accept => Ok(true),
            KnownHostsDecision::Revoked => {
                Ok(self.reject("the server's host key has been revoked"))
            }
            KnownHostsDecision::Mismatch => {
                Ok(self
                    .reject("the server's host key does not match the key stored in known_hosts"))
            }
            KnownHostsDecision::Unknown => {
                match append_known_host(path, &self.host, self.port, algorithm, blob) {
                    Ok(()) => Ok(true),
                    Err(_) => Ok(self.reject("the server's host key could not be learned")),
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Connection
// ---------------------------------------------------------------------------

/// Connects and authenticates one russh session. The stored key is decoded
/// before any network traffic so a corrupt vault entry fails immediately
/// and locally. Authentication failures are reported generically.
pub async fn connect(
    host: &str,
    port: u16,
    user: &str,
    auth: Auth<'_>,
) -> Result<SessionHandle, AppError> {
    connect_with_known_hosts(host, port, user, auth, known_hosts_path()).await
}

/// The same connect path with an explicit `known_hosts` file. Tests point it
/// at a scratch file so they never read or learn keys in the real
/// `~/.ssh/known_hosts`.
async fn connect_with_known_hosts(
    host: &str,
    port: u16,
    user: &str,
    auth: Auth<'_>,
    known_hosts_path: Option<PathBuf>,
) -> Result<SessionHandle, AppError> {
    let (key, password) = match auth {
        Auth::Agent => return Err(bridge_error(AGENT_UNSUPPORTED)),
        Auth::Password(password) => (None, Some(password)),
        Auth::Key { pem, password } => {
            let decoded = russh::keys::decode_secret_key(pem, None)
                .map_err(|_| bridge_error("the stored key could not be read"))?;
            (Some(Arc::new(decoded)), password)
        }
    };

    let reason: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let handler = KnownHostsHandler {
        host: host.to_string(),
        port,
        known_hosts_path,
        reason: Arc::clone(&reason),
    };
    let config = Arc::new(client::Config {
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        ..client::Config::default()
    });
    // One deadline covers the TCP/banner handshake, host-key check, and
    // every authenticate step: timing out only the connect would let a
    // stuck auth hang the open far past CONNECT_TIMEOUT. The timeout
    // error is the fixed, secret-free NO_ANSWER message.
    match tokio::time::timeout(
        CONNECT_TIMEOUT,
        connect_and_authenticate(config, host, port, user, handler, reason, key, password),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => Err(bridge_error(NO_ANSWER)),
    }
}

async fn connect_and_authenticate(
    config: Arc<client::Config>,
    host: &str,
    port: u16,
    user: &str,
    handler: KnownHostsHandler,
    reason: Arc<Mutex<Option<String>>>,
    key: Option<Arc<russh::keys::PrivateKey>>,
    password: Option<&str>,
) -> Result<SessionHandle, AppError> {
    let mut session = match client::connect(config, (host, port), handler).await {
        Ok(session) => session,
        Err(_) => {
            if let Ok(guard) = reason.lock() {
                if let Some(message) = guard.as_deref() {
                    return Err(bridge_error(message.to_string()));
                }
            }
            return Err(bridge_error("could not connect to the server"));
        }
    };

    if let Some(key) = key {
        let hash = match session.best_supported_rsa_hash().await {
            Ok(inner) => inner.flatten(),
            Err(_) => None,
        };
        let result = session
            .authenticate_publickey(user, PrivateKeyWithHashAlg::new(key, hash))
            .await;
        let authenticated = matches!(result, Ok(res) if res.success());
        if authenticated {
            return Ok(Arc::new(session));
        }
        if password.is_none() {
            return Err(bridge_error(AUTH_FAILED));
        }
    }

    if let Some(password) = password {
        let result = session.authenticate_password(user, password).await;
        if matches!(result, Ok(res) if res.success()) {
            return Ok(Arc::new(session));
        }
        return Err(bridge_error(AUTH_FAILED));
    }

    Err(bridge_error(AUTH_FAILED))
}

// ---------------------------------------------------------------------------
// IPC server
// ---------------------------------------------------------------------------

/// Windows endpoints are named pipes in this display form: what the
/// registry publishes as `socketPath` and what the client binary receives
/// via `--endpoint`. Unix endpoints are filesystem paths built by the
/// bridge manager under its short private socket root.
#[cfg(windows)]
pub fn endpoint_for(short_id: &str) -> String {
    format!(r"\\.\pipe\socketkeeper-{short_id}")
}

/// Strips the `\\.\pipe\` prefix so the remainder can be passed to
/// interprocess (`GenericNamespaced` prepends the prefix itself).
#[cfg(windows)]
fn pipe_name_for(endpoint: &str) -> &str {
    endpoint.strip_prefix(r"\\.\pipe\").unwrap_or(endpoint)
}

/// Converts a published endpoint string into an interprocess socket name.
#[cfg(windows)]
fn socket_name(endpoint: &str) -> std::io::Result<interprocess::local_socket::Name<'_>> {
    pipe_name_for(endpoint).to_ns_name::<GenericNamespaced>()
}

/// On Unix the endpoint is the filesystem path of a local socket.
#[cfg(unix)]
fn socket_name(endpoint: &str) -> std::io::Result<interprocess::local_socket::Name<'_>> {
    endpoint.to_fs_name::<GenericFilePath>()
}

pub struct ServerHandle {
    endpoint: String,
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

/// A handle whose session task never finishes, for tests that need a bridge
/// that looks open without a network session (for example command-level
/// revocation tests). Holds a process-wide runtime so the task stays alive
/// for the whole test binary.
#[cfg(test)]
pub(crate) fn alive_server_for_test(endpoint: &str) -> ServerHandle {
    use std::sync::OnceLock;

    static TEST_RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    let runtime = TEST_RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test runtime")
    });
    let task = runtime.spawn(std::future::pending::<()>());
    ServerHandle {
        endpoint: endpoint.to_string(),
        shutdown: None,
        task: Some(task),
    }
}

impl ServerHandle {
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn is_finished(&self) -> bool {
        self.task
            .as_ref()
            .map(|task| task.is_finished())
            .unwrap_or(true)
    }

    /// Asks the accept loop to disconnect the session and close the
    /// listener. Pair with `wait_finish`/`abort` to reap the task.
    pub fn request_shutdown(&mut self) {
        if let Some(sender) = self.shutdown.take() {
            let _ = sender.send(());
        }
    }

    /// Drops the accept-loop task without waiting for the graceful
    /// disconnect. Dropping the task drops the listener, so the endpoint
    /// stops accepting immediately.
    pub fn abort(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }

    pub async fn wait_finish(&mut self) {
        // Await by reference without taking the handle: if a caller
        // bounds this wait with a timeout and then calls `abort()`, the
        // retained handle is what makes the fallback abort work. The
        // slot is cleared only once the task has actually finished.
        {
            if let Some(task) = self.task.as_mut() {
                let _ = task.await;
            }
        }
        self.task = None;
    }
}

/// Binds the per-bridge local socket (a named pipe on Windows, a filesystem
/// socket on Unix) and spawns the accept loop. Each connection is served by
/// its own task over a clone of the session handle; dropping or aborting the
/// returned handle closes the listener (and reclaims the Unix socket file),
/// and requesting shutdown disconnects the russh session.
pub async fn start(
    session: SessionHandle,
    endpoint: String,
    secrets: SecretChannel,
    audit: AuditContext,
) -> Result<ServerHandle, AppError> {
    let name =
        socket_name(&endpoint).map_err(|_| bridge_error("could not create the bridge endpoint"))?;
    let listener = ListenerOptions::new()
        .name(name)
        .try_overwrite(true)
        .create_tokio()
        .map_err(|_| bridge_error("could not open the bridge endpoint"))?;
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    let _ = session
                        .disconnect(russh::Disconnect::ByApplication, "bridge closed", "")
                        .await;
                    break;
                }
                accepted = listener.accept() => {
                    match accepted {
                        Ok(stream) => {
                            let session = Arc::clone(&session);
                            let secrets = secrets.clone();
                            let audit = audit.clone();
                            tokio::spawn(handle_connection(stream, session, secrets, audit));
                        }
                        Err(_) => {
                            log::warn!("bridge endpoint stopped accepting connections");
                            let _ = session
                                .disconnect(russh::Disconnect::ByApplication, "bridge closed", "")
                                .await;
                            break;
                        }
                    }
                }
            }
        }
    });
    Ok(ServerHandle {
        endpoint,
        shutdown: Some(shutdown_tx),
        task: Some(task),
    })
}

/// Readiness probe: connects to the endpoint and expects a pong. Used
/// before a bridge is reported open (S7).
pub async fn ping(endpoint: &str) -> Result<(), AppError> {
    let probe = async {
        let name = socket_name(endpoint).map_err(|_| bridge_error(NO_ANSWER))?;
        let mut stream = Stream::connect(name)
            .await
            .map_err(|_| bridge_error(NO_ANSWER))?;
        let payload = request_payload(&Request::ping()).map_err(|_| bridge_error(NO_ANSWER))?;
        write_frame_async(&mut stream, KIND_REQUEST, &payload)
            .await
            .map_err(|_| bridge_error(NO_ANSWER))?;
        let frame = read_frame_async(&mut stream)
            .await
            .map_err(|_| bridge_error(NO_ANSWER))?
            .ok_or_else(|| bridge_error(NO_ANSWER))?;
        if frame.kind == KIND_PONG {
            Ok(())
        } else {
            Err(bridge_error(NO_ANSWER))
        }
    };
    match tokio::time::timeout(PING_TIMEOUT, probe).await {
        Ok(result) => result,
        Err(_) => Err(bridge_error(NO_ANSWER)),
    }
}

async fn send_error<W>(writer: &mut W, message: &str)
where
    W: AsyncWrite + Unpin,
{
    let _ = write_frame_async(writer, KIND_ERROR, &error_payload(message)).await;
}

/// PTY parameters for a session: term and size come from the request, with
/// the historical shell defaults (xterm, 120x40) and a sane clamp so a
/// bogus size from a client cannot reach the remote terminal.
fn pty_params(request: &Request) -> (String, u32, u32) {
    let term = request
        .term
        .as_deref()
        .filter(|term| !term.is_empty())
        .unwrap_or("xterm")
        .to_string();
    (
        term,
        clamp_dimension(request.cols, 120, 20),
        clamp_dimension(request.rows, 40, 1),
    )
}

fn clamp_dimension(value: Option<u32>, default: u32, min: u32) -> u32 {
    value.unwrap_or(default).clamp(min, 1000)
}

async fn handle_connection(
    stream: Stream,
    session: SessionHandle,
    secrets: SecretChannel,
    audit: AuditContext,
) {
    let (mut reader, mut writer) = tokio::io::split(stream);
    let frame = match read_frame_async(&mut reader).await {
        Ok(Some(frame)) => frame,
        _ => return,
    };
    if frame.kind != KIND_REQUEST {
        send_error(&mut writer, "expected a request").await;
        return;
    }
    let request = match parse_request(&frame.payload) {
        Ok(request) => request,
        Err(_) => {
            send_error(&mut writer, "invalid request").await;
            return;
        }
    };
    match request.op.as_str() {
        "ping" => {
            if session.is_closed() {
                send_error(&mut writer, "the bridge session is closed").await;
            } else {
                let _ = write_frame_async(&mut writer, KIND_PONG, b"").await;
            }
        }
        "exec" => {
            let Some(command) = &request.command else {
                send_error(&mut writer, "exec requires a command").await;
                return;
            };
            run_exec(
                reader,
                &mut writer,
                &session,
                &command,
                &request,
                secrets,
                &audit,
            )
            .await;
        }
        "shell" => {
            run_shell(reader, &mut writer, &session, &request, secrets, audit).await;
        }
        _ => {
            send_error(&mut writer, "unknown operation").await;
        }
    }
}

enum StdinInput {
    Data(Vec<u8>),
    Eof,
}

/// Pumps client stdin/window frames into channels so session select loops
/// never have to cancel a partially-read frame, and signals `disconnect_rx`
/// when the client pipe closes.
fn spawn_input_pump<R>(
    mut reader: R,
) -> (
    mpsc::Receiver<StdinInput>,
    mpsc::Receiver<(u32, u32)>,
    watch::Receiver<bool>,
    JoinHandle<()>,
)
where
    R: AsyncRead + Unpin + Send + 'static,
{
    let (stdin_tx, stdin_rx) = mpsc::channel::<StdinInput>(32);
    let (window_tx, window_rx) = mpsc::channel::<(u32, u32)>(32);
    let (disconnect_tx, disconnect_rx) = watch::channel(false);
    let pump = tokio::spawn(async move {
        loop {
            match read_frame_async(&mut reader).await {
                Ok(Some(frame)) if frame.kind == KIND_STDIN => {
                    if stdin_tx
                        .send(StdinInput::Data(frame.payload))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(Some(frame)) if frame.kind == KIND_STDIN_EOF => {
                    if stdin_tx.send(StdinInput::Eof).await.is_err() {
                        break;
                    }
                }
                Ok(Some(frame)) if frame.kind == KIND_WINDOW => {
                    if let Ok(size) = parse_window(&frame.payload) {
                        if window_tx.send(size).await.is_err() {
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
        let _ = disconnect_tx.send(true);
    });
    (stdin_rx, window_rx, disconnect_rx, pump)
}

fn exec_secret_preview(command: &str, output_preview: &str) -> String {
    let cmd = sanitize_text(command.as_bytes(), 100);
    let combined = if output_preview.is_empty() {
        format!("$ {cmd}")
    } else {
        format!("$ {cmd} | {output_preview}")
    };
    sanitize_text(combined.as_bytes(), SECRET_TEXT_MAX)
}

#[allow(clippy::too_many_arguments)]
async fn run_exec<R, W>(
    reader: R,
    writer: &mut W,
    session: &SessionHandle,
    command: &str,
    request: &Request,
    secrets: SecretChannel,
    audit: &AuditContext,
) where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin,
{
    let started = Instant::now();
    let mut channel = match session.channel_open_session().await {
        Ok(channel) => channel,
        Err(_) => {
            send_error(writer, "the remote command could not be run").await;
            return;
        }
    };
    // A PTY is requested before exec even when the client did not ask for
    // one: without it, sudo writes its prompt to /dev/tty and the secret
    // gate could never see it. Under a PTY stdout and stderr merge into the
    // Data stream (accepted tradeoff; the MCP capture format is unchanged).
    // The Request pty flag only documents client intent and size.
    let (term, cols, rows) = pty_params(request);
    if channel
        .request_pty(false, &term, cols, rows, 0, 0, &[])
        .await
        .is_err()
    {
        send_error(writer, "the remote command could not be run").await;
        return;
    }
    if channel.exec(true, command.to_string()).await.is_err() {
        send_error(writer, "the remote command could not be run").await;
        return;
    }

    let (mut stdin_rx, mut window_rx, mut disconnect_rx, pump) = spawn_input_pump(reader);

    let mut exit_code: i64 = -1;
    // `Eof` and `Close` can arrive before `ExitStatus` (a command that
    // writes to stderr did exactly that against a real OpenSSH server), so
    // neither ends the read loop: they only start a bounded drain that
    // keeps waiting for the status without risking a hang on a server that
    // never sends one.
    let drain_sleep = tokio::time::sleep(EXIT_DRAIN_TIMEOUT);
    tokio::pin!(drain_sleep);
    let mut draining = false;
    let mut stdin_open = true;
    let mut window_open = true;
    let mut gate = SecretGate::new();
    let mut out_redactor = StreamRedactor::default();
    let mut err_redactor = StreamRedactor::default();
    'exec_loop: loop {
        tokio::select! {
            incoming = stdin_rx.recv(), if stdin_open => {
                match incoming {
                    Some(StdinInput::Data(data)) => {
                        if channel.data(data.as_slice()).await.is_err() {
                            break 'exec_loop;
                        }
                    }
                    Some(StdinInput::Eof) => {
                        let _ = channel.eof().await;
                    }
                    None => {
                        stdin_open = false;
                    }
                }
            }
            size = window_rx.recv(), if window_open => {
                match size {
                    Some((cols, rows)) => {
                        let _ = channel
                            .window_change(
                                clamp_dimension(Some(cols), 120, 20),
                                clamp_dimension(Some(rows), 40, 1),
                                0,
                                0,
                            )
                            .await;
                    }
                    None => window_open = false,
                }
            }
            _ = &mut drain_sleep, if draining => {
                break 'exec_loop;
            }
            message = channel.wait() => {
                match message {
                    Some(ChannelMsg::Data { data }) => {
                        match gate.inspect(&data) {
                            Inspection::Forward(bytes) => {
                                let safe = out_redactor.apply(&bytes);
                                if !safe.is_empty()
                                    && write_frame_async(writer, KIND_STDOUT, &safe).await.is_err()
                                {
                                    break 'exec_loop;
                                }
                            }
                            Inspection::Pending { forward, prompt } => {
                                let forward = out_redactor.apply(&forward);
                                if !forward.is_empty()
                                    && write_frame_async(writer, KIND_STDOUT, &forward)
                                        .await
                                        .is_err()
                                {
                                    break 'exec_loop;
                                }
                                let Some(prompt) = prompt else {
                                    audit.secret_denied();
                                    let buffered = out_redactor.apply(&gate.resolve_denied());
                                    if !buffered.is_empty()
                                        && write_frame_async(writer, KIND_STDOUT, &buffered)
                                            .await
                                            .is_err()
                                    {
                                        break 'exec_loop;
                                    }
                                    continue 'exec_loop;
                                };
                                let preview = exec_secret_preview(command, &gate.preview());
                                let Some((id, mut receiver)) =
                                    secrets.register(&prompt, &preview)
                                else {
                                    audit.secret_denied();
                                    let buffered = out_redactor.apply(&gate.resolve_denied());
                                    if !buffered.is_empty()
                                        && write_frame_async(writer, KIND_STDOUT, &buffered)
                                            .await
                                            .is_err()
                                    {
                                        break 'exec_loop;
                                    }
                                    continue 'exec_loop;
                                };
                                let decision = drain_for_decision(
                                    &mut channel,
                                    writer,
                                    &mut gate,
                                    &mut err_redactor,
                                    &mut receiver,
                                    &mut disconnect_rx,
                                )
                                .await;
                                secrets.discard(&id);
                                match decision {
                                    SecretDecision::Approved(secret) => {
                                        audit.secret_approved();
                                        let mut line = Zeroizing::new(Vec::with_capacity(
                                            secret.len() + 1,
                                        ));
                                        line.extend_from_slice(secret.as_bytes());
                                        line.push(b'\n');
                                        if channel.data(line.as_slice()).await.is_err() {
                                            break 'exec_loop;
                                        }
                                        let flushed_out = out_redactor.set_secret(secret.as_bytes().to_vec());
                                        let flushed_err = err_redactor.set_secret(secret.as_bytes().to_vec());
                                        if !flushed_out.is_empty() {
                                            let _ = write_frame_async(writer, KIND_STDOUT, &flushed_out).await;
                                        }
                                        if !flushed_err.is_empty() {
                                            let _ = write_frame_async(writer, KIND_STDERR, &flushed_err).await;
                                        }
                                        let remainder = out_redactor.apply(&gate.resolve_approved());
                                        if !remainder.is_empty()
                                            && write_frame_async(writer, KIND_STDOUT, &remainder)
                                                .await
                                                .is_err()
                                        {
                                            break 'exec_loop;
                                        }
                                    }
                                    SecretDecision::Denied => {
                                        audit.secret_denied();
                                        let buffered = out_redactor.apply(&gate.resolve_denied());
                                        if !buffered.is_empty()
                                            && write_frame_async(writer, KIND_STDOUT, &buffered)
                                                .await
                                                .is_err()
                                        {
                                            break 'exec_loop;
                                        }
                                        // Keep draining to ExitStatus.
                                    }
                                    SecretDecision::Ended(status) => {
                                        audit.secret_denied();
                                        if let Some(status) = status {
                                            exit_code = status;
                                        }
                                        let buffered = out_redactor.apply(&gate.resolve_denied());
                                        if !buffered.is_empty() {
                                            let _ =
                                                write_frame_async(writer, KIND_STDOUT, &buffered)
                                                    .await;
                                        }
                                        break 'exec_loop;
                                    }
                                }
                            }
                        }
                    }
                    Some(ChannelMsg::ExtendedData { data, ext }) => {
                        if ext == 1 {
                            let data = err_redactor.apply(&data);
                            if write_frame_async(writer, KIND_STDERR, &data).await.is_err() {
                                break 'exec_loop;
                            }
                        }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        exit_code = i64::from(exit_status);
                        break 'exec_loop;
                    }
                    Some(ChannelMsg::Eof | ChannelMsg::Close) => {
                        if !draining {
                            draining = true;
                            drain_sleep
                                .as_mut()
                                .reset(tokio::time::Instant::now() + EXIT_DRAIN_TIMEOUT);
                        }
                    }
                    Some(_) => {}
                    None => break 'exec_loop,
                }
            }
        }
    }
    let out_tail = out_redactor.flush();
    if !out_tail.is_empty() {
        let _ = write_frame_async(writer, KIND_STDOUT, &out_tail).await;
    }
    let err_tail = err_redactor.flush();
    if !err_tail.is_empty() {
        let _ = write_frame_async(writer, KIND_STDERR, &err_tail).await;
    }
    pump.abort();
    audit.exec(command, exit_code, elapsed_ms(started));
    let _ = write_frame_async(
        writer,
        KIND_EXIT,
        &crate::bridge_ipc::exit_payload(exit_code),
    )
    .await;
}

// ---------------------------------------------------------------------------
// Secret approval gate
// ---------------------------------------------------------------------------

/// How long the human has to answer a prompt. Deny, expiry and bridge close
/// all resolve the same way: no secret is written and the withheld output is
/// forwarded so the agent sees the prompt and the failure that follows.
pub const SECRET_TIMEOUT: Duration = Duration::from_secs(60);

/// Prompt shapes recognized case-insensitively on the output tail. This is
/// best-effort on purpose: a prompt is only withheld when it ends a chunk
/// without a following newline, and a line split across chunks is withheld
/// from the chunk boundary (bytes already forwarded cannot be recalled).
/// Only stdout is inspected; stderr keeps flowing as the agent's error
/// channel, matching the scope of the MVP gate.
const SECRET_PATTERNS: [&[u8]; 3] = [b"[sudo] password for", b"password:", b"passphrase:"];
/// Preceding output kept so a pattern split over two chunks still matches.
const SECRET_TAIL: usize = 64;
/// Output held while a prompt waits for the human; oldest bytes drop first.
const SECRET_BUFFER_CAP: usize = 4096;
/// Already-forwarded output that travels with the request so the human can
/// recognize what the agent was doing.
const SECRET_PREVIEW: usize = 200;
/// Prompt and preview length limit, in characters.
const SECRET_TEXT_MAX: usize = 200;

/// What one output chunk means to the gate.
#[derive(Debug, PartialEq, Eq)]
pub enum Inspection {
    /// Bytes safe to forward to the agent unchanged.
    Forward(Vec<u8>),
    /// A prompt was found. `forward` is the part of the chunk before the
    /// prompt line; `prompt` is `Some` only on the transition into a pending
    /// cycle, so the session asks the human exactly once per cycle.
    Pending {
        forward: Vec<u8>,
        prompt: Option<String>,
    },
}

/// Withholds a remote password prompt from the agent until a human decides
/// what to type. It holds output bytes only, never the secret.
pub struct SecretGate {
    pending: bool,
    /// Bytes withheld since the prompt was detected.
    buffer: Vec<u8>,
    /// The prompt line, for the dialog only.
    prompt: String,
    /// Offset of the pattern end inside `buffer`, so an approval can drop the
    /// whole prompt line and forward what the remote printed after it.
    prompt_end_offset: usize,
    /// Tail of the processed output, for boundary matches.
    tail: Vec<u8>,
    /// Tail of the output already forwarded, for the preview.
    recent: Vec<u8>,
}

impl SecretGate {
    pub fn new() -> Self {
        Self {
            pending: false,
            buffer: Vec::new(),
            prompt: String::new(),
            prompt_end_offset: 0,
            tail: Vec::new(),
            recent: Vec::new(),
        }
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// The last forwarded output, sanitized to a single line.
    pub fn preview(&self) -> String {
        sanitize_text(&self.recent, SECRET_TEXT_MAX)
    }

    /// Classifies one stdout chunk. While a prompt is pending every chunk is
    /// buffered (drop-oldest at `SECRET_BUFFER_CAP`) and nothing is forwarded.
    pub fn inspect(&mut self, chunk: &[u8]) -> Inspection {
        if self.pending {
            self.push_buffered(chunk);
            self.extend_tail(chunk);
            return Inspection::Pending {
                forward: Vec::new(),
                prompt: None,
            };
        }
        if chunk.is_empty() {
            return Inspection::Forward(Vec::new());
        }

        let mut haystack = Vec::with_capacity(self.tail.len() + chunk.len());
        haystack.extend_from_slice(&self.tail);
        haystack.extend_from_slice(chunk);
        let tail_len = self.tail.len();

        // A match that ended in the tail was already judged when its bytes
        // arrived, so only matches that complete in this chunk can open a
        // pending cycle.
        let detection = find_prompt(&haystack, tail_len + 1).map(|(match_start, match_end)| {
            let line_start = haystack[..match_start]
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map(|position| position + 1)
                .unwrap_or(0);
            (line_start, match_end)
        });

        if let Some((line_start, match_end)) = detection {
            let prefix_in_chunk = line_start.saturating_sub(tail_len).min(chunk.len());
            let forward = chunk[..prefix_in_chunk].to_vec();
            self.record_forwarded(&forward);
            self.prompt = sanitize_text(&haystack[line_start..], SECRET_TEXT_MAX);
            self.buffer.clear();
            self.buffer.extend_from_slice(&chunk[prefix_in_chunk..]);
            self.prompt_end_offset = match_end.saturating_sub(tail_len + prefix_in_chunk);
            self.trim_buffer();
            self.pending = true;
            self.set_tail(&haystack);
            return Inspection::Pending {
                forward,
                prompt: Some(self.prompt.clone()),
            };
        }

        self.record_forwarded(chunk);
        self.set_tail(&haystack);
        Inspection::Forward(chunk.to_vec())
    }

    /// The human approved: returns what may be forwarded now. The prompt line
    /// (up to and including the first newline after the pattern) is dropped;
    /// anything the remote printed after it is delivered.
    pub fn resolve_approved(&mut self) -> Vec<u8> {
        let start = self.prompt_end_offset.min(self.buffer.len());
        let newline = self.buffer[start..].iter().position(|byte| *byte == b'\n');
        let remainder = match newline {
            Some(position) => self.buffer[start + position + 1..].to_vec(),
            None => Vec::new(),
        };
        self.finish();
        self.record_forwarded(&remainder);
        remainder
    }

    /// Denied, expired or closed: the withheld bytes go to the agent
    /// unmodified. The secret was never part of them.
    pub fn resolve_denied(&mut self) -> Vec<u8> {
        let buffered = std::mem::take(&mut self.buffer);
        self.finish();
        self.record_forwarded(&buffered);
        buffered
    }

    fn finish(&mut self) {
        self.pending = false;
        self.buffer.clear();
        self.prompt.clear();
        self.prompt_end_offset = 0;
    }

    fn push_buffered(&mut self, chunk: &[u8]) {
        self.buffer.extend_from_slice(chunk);
        self.trim_buffer();
    }

    fn trim_buffer(&mut self) {
        if self.buffer.len() > SECRET_BUFFER_CAP {
            let excess = self.buffer.len() - SECRET_BUFFER_CAP;
            self.buffer.drain(..excess);
            self.prompt_end_offset = self.prompt_end_offset.saturating_sub(excess);
        }
    }

    fn extend_tail(&mut self, chunk: &[u8]) {
        let mut haystack = std::mem::take(&mut self.tail);
        haystack.extend_from_slice(chunk);
        self.set_tail(&haystack);
    }

    fn set_tail(&mut self, haystack: &[u8]) {
        let start = haystack.len().saturating_sub(SECRET_TAIL);
        self.tail.clear();
        self.tail.extend_from_slice(&haystack[start..]);
    }

    fn record_forwarded(&mut self, bytes: &[u8]) {
        self.recent.extend_from_slice(bytes);
        if self.recent.len() > SECRET_PREVIEW {
            let excess = self.recent.len() - SECRET_PREVIEW;
            self.recent.drain(..excess);
        }
    }
}

impl Default for SecretGate {
    fn default() -> Self {
        Self::new()
    }
}

/// Earliest pattern occurrence in the final line of `haystack`, as
/// `(start, end)` byte offsets, ignoring matches that ended before
/// `min_end` (bytes already judged when they arrived). A pattern followed by
/// a newline is on a completed line and does not count: only output that
/// ends while the prompt is still open can be a live prompt.
fn longest_secret_at<'a>(slice: &[u8], secrets: &'a [Zeroizing<Vec<u8>>]) -> Option<&'a [u8]> {
    secrets
        .iter()
        .filter(|secret| !secret.is_empty() && slice.starts_with(secret.as_slice()))
        .max_by_key(|secret| secret.len())
        .map(|secret| secret.as_slice())
}

/// Replaces every occurrence of any approved secret in remote output with a
/// fixed mask, so an echo cannot hand the value back to the agent.
fn redact_bytes(data: &[u8], secrets: &[Zeroizing<Vec<u8>>]) -> Vec<u8> {
    let has_match = secrets.iter().any(|secret| {
        !secret.is_empty()
            && secret.len() <= data.len()
            && data.windows(secret.len()).any(|w| w == secret.as_slice())
    });
    if !has_match {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len());
    let mut index = 0;
    while index < data.len() {
        if let Some(secret) = longest_secret_at(&data[index..], secrets) {
            out.extend_from_slice(b"********");
            index += secret.len();
        } else {
            out.push(data[index]);
            index += 1;
        }
    }
    out
}

/// Stateful version of [`redact_bytes`] for streamed output: an echo of
/// any approved secret split across two chunks would slip past a per-chunk
/// mask, so the last `max_secret_len - 1` bytes are withheld until the next
/// chunk (or [`StreamRedactor::flush`] at session end) shows whether they
/// complete a secret.
#[derive(Default)]
struct StreamRedactor {
    secrets: Vec<Zeroizing<Vec<u8>>>,
    tail: Vec<u8>,
}

impl StreamRedactor {
    fn set_secret(&mut self, secret: Vec<u8>) -> Vec<u8> {
        // The withheld tail belongs to the prior secret set: flush it
        // (masked under all secrets approved so far) before adding the
        // new secret so previously-approved secrets stay redacted.
        let flushed = self.flush();
        if !secret.is_empty()
            && !self
                .secrets
                .iter()
                .any(|existing| existing.as_slice() == secret.as_slice())
        {
            self.secrets.push(Zeroizing::new(secret));
        }
        flushed
    }

    fn apply(&mut self, data: &[u8]) -> Vec<u8> {
        let max_len = self.secrets.iter().map(|s| s.len()).max().unwrap_or(0);
        if max_len == 0 {
            return data.to_vec();
        }
        let mut buf = std::mem::take(&mut self.tail);
        buf.extend_from_slice(data);
        let safe_end = buf.len().saturating_sub(max_len - 1);
        let mut out = Vec::with_capacity(buf.len());
        let mut index = 0;
        while index < safe_end {
            if let Some(secret) = longest_secret_at(&buf[index..], &self.secrets) {
                out.extend_from_slice(b"********");
                index += secret.len();
            } else {
                out.push(buf[index]);
                index += 1;
            }
        }
        self.tail = buf[index.min(buf.len())..].to_vec();
        out
    }

    /// Forwards whatever is still withheld at session end: any complete
    /// approved secret is masked, while an incomplete prefix goes out as-is.
    fn flush(&mut self) -> Vec<u8> {
        let tail = std::mem::take(&mut self.tail);
        if self.secrets.is_empty() {
            tail
        } else {
            redact_bytes(&tail, &self.secrets)
        }
    }
}

fn find_prompt(haystack: &[u8], min_end: usize) -> Option<(usize, usize)> {
    let line_start = haystack
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map(|position| position + 1)
        .unwrap_or(0);
    let line = &haystack[line_start..];
    let mut earliest: Option<(usize, usize)> = None;
    for pattern in SECRET_PATTERNS {
        let mut offset = 0;
        while let Some(position) = line[offset..]
            .windows(pattern.len())
            .position(|window| window.eq_ignore_ascii_case(pattern))
        {
            let start = line_start + offset + position;
            let end = start + pattern.len();
            if end >= min_end && earliest.is_none_or(|(current, _)| start < current) {
                earliest = Some((start, end));
            }
            offset += position + 1;
        }
    }
    earliest
}

/// Collapses control characters and whitespace runs so prompt and preview are
/// a single readable line, then truncates on a character boundary.
fn sanitize_text(bytes: &[u8], max_chars: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::new();
    let mut written = 0;
    let mut last_space = false;
    for character in text.chars() {
        if written >= max_chars {
            break;
        }
        let character = if character.is_control() || character == ' ' {
            ' '
        } else {
            character
        };
        if character == ' ' {
            if last_space {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        out.push(character);
        written += 1;
    }
    out.trim().to_string()
}

// ---------------------------------------------------------------------------
// Pending requests
// ---------------------------------------------------------------------------

/// One prompt waiting for a human. It carries no secret: the responder
/// receives whatever the human decided at resolution time and nothing else.
pub struct PendingSecret {
    pub profile_id: String,
    pub payload: SecretRequestPayload,
    pub responder: oneshot::Sender<Option<Zeroizing<String>>>,
}

/// The registry shared by a bridge's session tasks and the IPC command that
/// answers for them.
pub type PendingSecrets = Mutex<HashMap<String, PendingSecret>>;

/// Registers a request and returns the payload to announce plus the receiver
/// the session awaits. `None` when the registry is poisoned: a bridge that
/// cannot record a request must fail closed instead of waiting forever.
pub fn register_secret(
    pending: &PendingSecrets,
    profile_id: &str,
    profile_label: &str,
    prompt: &str,
    preview: &str,
    timeout: Duration,
) -> Option<(
    SecretRequestPayload,
    oneshot::Receiver<Option<Zeroizing<String>>>,
)> {
    let (responder, receiver) = oneshot::channel();
    let created_at = now_millis();
    let payload = SecretRequestPayload {
        id: uuid::Uuid::new_v4().to_string(),
        profile_id: profile_id.to_string(),
        label: profile_label.to_string(),
        prompt: sanitize_text(prompt.as_bytes(), SECRET_TEXT_MAX),
        preview: preview.to_string(),
        expires_at: created_at + i64::try_from(timeout.as_millis()).unwrap_or(i64::MAX / 2),
    };
    {
        let mut guard = pending.lock().ok()?;
        guard.insert(
            payload.id.clone(),
            PendingSecret {
                profile_id: profile_id.to_string(),
                payload: payload.clone(),
                responder,
            },
        );
    }
    Some((payload, receiver))
}

/// Looks a request up, applies the human's decision and hands the result to
/// the session task, all under one lock. A decision that fails leaves the
/// request open so the human can retry within the timeout; a late answer can
/// never resolve a request that already expired.
pub fn resolve_secret<F>(pending: &PendingSecrets, id: &str, resolve: F) -> Result<(), AppError>
where
    F: FnOnce(&PendingSecret) -> Result<Option<Zeroizing<String>>, AppError>,
{
    let mut guard = pending
        .lock()
        .map_err(|_| bridge_error("the secret request state is unavailable"))?;
    let Some(entry) = guard.get(id) else {
        return Err(bridge_error("the secret request is no longer pending"));
    };
    // The session task usually discards an expired request itself, but a
    // late answer must never win a race against that cleanup.
    if entry.payload.expires_at <= now_millis() {
        guard.remove(id);
        return Err(bridge_error("the secret request expired"));
    }
    let outcome = {
        let entry = guard.get(id).expect("presence checked above");
        resolve(entry)?
    };
    let entry = guard.remove(id).expect("presence checked above");
    drop(guard);
    let _ = entry.responder.send(outcome);
    Ok(())
}

/// Forgets a request that expired or whose session went away. Dropping the
/// sender means a late answer finds nothing to complete.
pub fn discard_secret(pending: &PendingSecrets, id: &str) {
    if let Ok(mut guard) = pending.lock() {
        guard.remove(id);
    }
}

/// Resolves every request of one profile as denied. Closing a bridge is
/// revocation, and a prompt waiting for a human closes with it.
pub fn deny_secrets_for_profile(pending: &PendingSecrets, profile_id: &str) -> usize {
    deny_where(pending, |entry| entry.profile_id == profile_id)
}

/// Resolves every pending request as denied. Used when the whole app closes
/// its bridges or locks the vault.
pub fn deny_all_secrets(pending: &PendingSecrets) -> usize {
    deny_where(pending, |_| true)
}

fn deny_where(pending: &PendingSecrets, predicate: impl Fn(&PendingSecret) -> bool) -> usize {
    let Ok(mut guard) = pending.lock() else {
        return 0;
    };
    let ids: Vec<String> = guard
        .iter()
        .filter(|(_, entry)| predicate(entry))
        .map(|(id, _)| id.clone())
        .collect();
    let mut denied = 0;
    for id in ids {
        if let Some(entry) = guard.remove(&id) {
            let _ = entry.responder.send(None);
            denied += 1;
        }
    }
    denied
}

/// The per-bridge seam between a shell session and the human. It shares the
/// pending registry with the manager and knows how to announce a request, so
/// `run_shell` never has to know whether it runs under Tauri or a test.
#[derive(Clone)]
pub struct SecretChannel {
    profile_id: String,
    profile_label: String,
    pending: Arc<PendingSecrets>,
    requests: Option<Arc<dyn SecretRequests>>,
}

impl SecretChannel {
    pub fn new(
        profile_id: String,
        profile_label: String,
        pending: Arc<PendingSecrets>,
        requests: Option<Arc<dyn SecretRequests>>,
    ) -> Self {
        Self {
            profile_id,
            profile_label,
            pending,
            requests,
        }
    }

    /// Announces a prompt and returns the id plus the receiver to await.
    /// `None` when nobody can be asked: the session then fails closed and
    /// forwards the withheld prompt instead of waiting for a human.
    pub fn register(
        &self,
        prompt: &str,
        preview: &str,
    ) -> Option<(String, oneshot::Receiver<Option<Zeroizing<String>>>)> {
        let requests = self.requests.as_ref()?;
        let (payload, receiver) = register_secret(
            &self.pending,
            &self.profile_id,
            &self.profile_label,
            prompt,
            preview,
            SECRET_TIMEOUT,
        )?;
        requests.ask(&payload);
        Some((payload.id, receiver))
    }

    pub fn discard(&self, id: &str) {
        discard_secret(&self.pending, id);
    }
}

enum SecretDecision {
    Approved(Zeroizing<String>),
    Denied,
    /// The remote session ended while the request was open.
    Ended(Option<i64>),
}

/// Waits for the human, bounded by `deadline`. `None` is a deny: an expiry, an
/// explicit deny, or a responder that went away with its bridge.
async fn await_secret_decision(
    receiver: &mut oneshot::Receiver<Option<Zeroizing<String>>>,
    deadline: tokio::time::Instant,
) -> Option<Zeroizing<String>> {
    match tokio::time::timeout_at(deadline, receiver).await {
        Ok(Ok(secret)) => secret,
        _ => None,
    }
}

/// Holds the shell while the human decides, still buffering whatever the
/// remote prints so the session does not stall on a full window. Agent stdin
/// is deliberately not drained here: nothing the agent types may race the
/// secret the human is about to approve. If the IPC client disconnects while
/// waiting, the request is cancelled immediately so no secret is injected
/// unsupervised.
async fn drain_for_decision<W>(
    channel: &mut russh::Channel<client::Msg>,
    writer: &mut W,
    gate: &mut SecretGate,
    redactor: &mut StreamRedactor,
    receiver: &mut oneshot::Receiver<Option<Zeroizing<String>>>,
    disconnect_rx: &mut watch::Receiver<bool>,
) -> SecretDecision
where
    W: AsyncWrite + Unpin,
{
    let deadline = tokio::time::Instant::now() + SECRET_TIMEOUT;
    loop {
        if *disconnect_rx.borrow() {
            return SecretDecision::Ended(None);
        }
        tokio::select! {
            message = channel.wait() => {
                match message {
                    Some(ChannelMsg::Data { data }) => {
                        // Buffered, never forwarded: the gate is pending.
                        let _ = gate.inspect(&data);
                    }
                    Some(ChannelMsg::ExtendedData { data, ext }) => {
                        if ext == 1 {
                            let data = redactor.apply(&data);
                            if write_frame_async(writer, KIND_STDERR, &data).await.is_err() {
                                return SecretDecision::Ended(None);
                            }
                        }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        return SecretDecision::Ended(Some(i64::from(exit_status)));
                    }
                    Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) => {}
                    None => return SecretDecision::Ended(None),
                    Some(_) => {}
                }
            }
            decision = await_secret_decision(receiver, deadline) => {
                return match decision {
                    Some(secret) => SecretDecision::Approved(secret),
                    None => SecretDecision::Denied,
                };
            }
            _ = disconnect_rx.changed() => {
                return SecretDecision::Ended(None);
            }
        }
    }
}

async fn run_shell<R, W>(
    reader: R,
    writer: &mut W,
    session: &SessionHandle,
    request: &Request,
    secrets: SecretChannel,
    audit: AuditContext,
) where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin,
{
    let started = Instant::now();
    let mut channel = match session.channel_open_session().await {
        Ok(channel) => channel,
        Err(_) => {
            send_error(writer, "the remote shell could not be opened").await;
            return;
        }
    };
    // A PTY is required, not cosmetic: without one, sudo and passwd write
    // their password prompt to /dev/tty instead of stdout, so the secret
    // gate could never see the prompt it exists to answer. With a PTY the
    // prompt flows through the channel and the app can withhold it.
    let (term, cols, rows) = pty_params(request);
    if channel
        .request_pty(false, &term, cols, rows, 0, 0, &[])
        .await
        .is_err()
    {
        send_error(writer, "the remote shell could not be opened").await;
        return;
    }
    if channel.request_shell(false).await.is_err() {
        send_error(writer, "the remote shell could not be opened").await;
        return;
    }

    let (mut stdin_rx, mut window_rx, mut disconnect_rx, pump) = spawn_input_pump(reader);

    let mut exit_code: i64 = -1;
    let drain_sleep = tokio::time::sleep(EXIT_DRAIN_TIMEOUT);
    tokio::pin!(drain_sleep);
    let mut draining = false;
    let mut stdin_open = true;
    let mut window_open = true;
    let mut gate = SecretGate::new();
    // Once a secret has been approved, any echo of it in later output is
    // masked before it reaches the agent. A prompt that does not disable
    // echo (an agent-run `read -p 'Password: '`) can otherwise bounce the
    // secret back through the channel.
    let mut out_redactor = StreamRedactor::default();
    let mut err_redactor = StreamRedactor::default();
    loop {
        tokio::select! {
            incoming = stdin_rx.recv(), if stdin_open => {
                match incoming {
                    Some(StdinInput::Data(data)) => {
                        if channel.data(data.as_slice()).await.is_err() {
                            break;
                        }
                    }
                    Some(StdinInput::Eof) => {
                        let _ = channel.eof().await;
                    }
                    None => {
                        stdin_open = false;
                        let _ = channel.eof().await;
                    }
                }
            }
            size = window_rx.recv(), if window_open => {
                match size {
                    Some((cols, rows)) => {
                        let _ = channel
                            .window_change(
                                clamp_dimension(Some(cols), 120, 20),
                                clamp_dimension(Some(rows), 40, 1),
                                0,
                                0,
                            )
                            .await;
                    }
                    None => window_open = false,
                }
            }
            _ = &mut drain_sleep, if draining => {
                break;
            }
            message = channel.wait() => {
                match message {
                    Some(ChannelMsg::Data { data }) => {
                        match gate.inspect(&data) {
                            Inspection::Forward(bytes) => {
                                let safe = out_redactor.apply(&bytes);
                                if !safe.is_empty()
                                    && write_frame_async(writer, KIND_STDOUT, &safe).await.is_err()
                                {
                                    break;
                                }
                            }
                            Inspection::Pending { forward, prompt } => {
                                let forward = out_redactor.apply(&forward);
                                if !forward.is_empty()
                                    && write_frame_async(writer, KIND_STDOUT, &forward)
                                        .await
                                        .is_err()
                                {
                                    break;
                                }
                                let Some(prompt) = prompt else {
                                    // Unreachable: the outer loop only reads
                                    // output while no cycle is open. Fail open
                                    // rather than stalling the session if it
                                    // ever happens.
                                    audit.secret_denied();
                                    let buffered = out_redactor.apply(&gate.resolve_denied());
                                    if !buffered.is_empty()
                                        && write_frame_async(writer, KIND_STDOUT, &buffered)
                                            .await
                                            .is_err()
                                    {
                                        break;
                                    }
                                    continue;
                                };
                                let Some((id, mut receiver)) =
                                    secrets.register(&prompt, &gate.preview())
                                else {
                                    // No human to ask: fail closed by letting
                                    // the agent see the prompt and whatever
                                    // the remote does next.
                                    audit.secret_denied();
                                    let buffered = out_redactor.apply(&gate.resolve_denied());
                                    if !buffered.is_empty()
                                        && write_frame_async(writer, KIND_STDOUT, &buffered)
                                            .await
                                            .is_err()
                                    {
                                        break;
                                    }
                                    continue;
                                };
                                let decision = drain_for_decision(
                                    &mut channel,
                                    writer,
                                    &mut gate,
                                    &mut err_redactor,
                                    &mut receiver,
                                    &mut disconnect_rx,
                                )
                                .await;
                                secrets.discard(&id);
                                match decision {
                                    SecretDecision::Approved(secret) => {
                                        audit.secret_approved();
                                        // The approved secret goes straight into
                                        // the SSH channel and nowhere else: not
                                        // the agent, not a log, not an error.
                                        let mut line = Zeroizing::new(Vec::with_capacity(
                                            secret.len() + 1,
                                        ));
                                        line.extend_from_slice(secret.as_bytes());
                                        line.push(b'\n');
                                        if channel.data(line.as_slice()).await.is_err() {
                                            break;
                                        }
                                        let flushed_out = out_redactor.set_secret(secret.as_bytes().to_vec());
                                        let flushed_err = err_redactor.set_secret(secret.as_bytes().to_vec());
                                        if !flushed_out.is_empty() {
                                            let _ = write_frame_async(writer, KIND_STDOUT, &flushed_out).await;
                                        }
                                        if !flushed_err.is_empty() {
                                            let _ = write_frame_async(writer, KIND_STDERR, &flushed_err).await;
                                        }
                                        let remainder = out_redactor.apply(&gate.resolve_approved());
                                        if !remainder.is_empty()
                                            && write_frame_async(writer, KIND_STDOUT, &remainder)
                                                .await
                                                .is_err()
                                        {
                                            break;
                                        }
                                    }
                                    SecretDecision::Denied => {
                                        audit.secret_denied();
                                        let buffered = out_redactor.apply(&gate.resolve_denied());
                                        if !buffered.is_empty()
                                            && write_frame_async(writer, KIND_STDOUT, &buffered)
                                                .await
                                                .is_err()
                                        {
                                            break;
                                        }
                                    }
                                    SecretDecision::Ended(status) => {
                                        audit.secret_denied();
                                        if let Some(status) = status {
                                            exit_code = status;
                                        }
                                        let buffered = out_redactor.apply(&gate.resolve_denied());
                                        if !buffered.is_empty() {
                                            let _ =
                                                write_frame_async(writer, KIND_STDOUT, &buffered)
                                                    .await;
                                        }
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    Some(ChannelMsg::ExtendedData { data, ext }) => {
                        if ext == 1 {
                            let data = err_redactor.apply(&data);
                            if write_frame_async(writer, KIND_STDERR, &data).await.is_err() {
                                break;
                            }
                        }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        exit_code = i64::from(exit_status);
                        break;
                    }
                    // Same ordering as exec: eof/close may precede the exit
                    // status, so keep reading under a bounded drain until the
                    // channel reports one or the timeout fires.
                    Some(ChannelMsg::Eof | ChannelMsg::Close) => {
                        if !draining {
                            draining = true;
                            drain_sleep
                                .as_mut()
                                .reset(tokio::time::Instant::now() + EXIT_DRAIN_TIMEOUT);
                        }
                    }
                    None => break,
                    Some(_) => {}
                }
            }
        }
    }
    let out_tail = out_redactor.flush();
    if !out_tail.is_empty() {
        let _ = write_frame_async(writer, KIND_STDOUT, &out_tail).await;
    }
    let err_tail = err_redactor.flush();
    if !err_tail.is_empty() {
        let _ = write_frame_async(writer, KIND_STDERR, &err_tail).await;
    }
    pump.abort();
    audit.shell(exit_code, elapsed_ms(started));
    let _ = write_frame_async(
        writer,
        KIND_EXIT,
        &crate::bridge_ipc::exit_payload(exit_code),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::server::Server as _;

    const ALGO: &str = "ssh-ed25519";
    const BLOB: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIExample";

    #[test]
    fn plain_host_entry_matches() {
        let content = format!("example.com {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&content, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Accept
        );
        assert_eq!(
            evaluate_known_hosts(&content, "other.com", 22, ALGO, BLOB),
            KnownHostsDecision::Unknown
        );
    }

    #[test]
    fn bracket_and_colon_port_entries_match() {
        let bracket = format!("[example.com]:2222 {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&bracket, "example.com", 2222, ALGO, BLOB),
            KnownHostsDecision::Accept
        );
        assert_eq!(
            evaluate_known_hosts(&bracket, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Unknown
        );
        let colon = format!("example.com:2222 {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&colon, "example.com", 2222, ALGO, BLOB),
            KnownHostsDecision::Accept
        );
    }

    #[test]
    fn comma_list_matches_and_negation_excludes() {
        let content = format!("alias.example.com,example.com {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&content, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Accept
        );
        let negated = format!("!example.com,example.com {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&negated, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Unknown
        );
    }

    #[test]
    fn revoked_key_is_rejected_even_with_an_accepting_line() {
        let content = format!("example.com {ALGO} {BLOB}\n@revoked example.com {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&content, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Revoked
        );
    }

    #[test]
    fn same_algorithm_different_blob_is_a_mismatch() {
        let content = format!("example.com {ALGO} AAAAdifferentblob\n");
        assert_eq!(
            evaluate_known_hosts(&content, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Mismatch
        );
    }

    #[test]
    fn algorithm_switching_mitm_is_rejected_as_mismatch() {
        let content = "example.com ssh-rsa AAAArsablob\n".to_string();
        assert_eq!(
            evaluate_known_hosts(&content, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Mismatch
        );
    }

    #[tokio::test]
    async fn abort_after_timed_out_wait_finish_still_kills_the_task() {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let _done_tx = done_tx;
            let _ = rx.await;
        });
        let mut handle = ServerHandle {
            endpoint: "x".into(),
            shutdown: None,
            task: Some(task),
        };
        let _ = tokio::time::timeout(Duration::from_millis(50), handle.wait_finish()).await;
        handle.abort();
        assert!(handle.is_finished());
        // The retained handle must really have been aborted, not merely
        // detached by the timed-out wait: the task's sender is dropped
        // only when the task is cancelled.
        let _ = tokio::time::timeout(Duration::from_secs(1), done_rx)
            .await
            .expect("aborted task should drop its sender");
        drop(tx);
    }

    #[test]
    fn hashed_entry_with_changed_key_fails_closed() {
        let content = "|1|c2FsdA==|aGFzaA== ssh-ed25519 AAAAdifferent\n";
        assert_eq!(
            evaluate_known_hosts(content, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Mismatch
        );
    }

    #[test]
    fn correct_hashed_entry_accepts_and_changed_key_mismatches() {
        // Precomputed vector: salt b"0123456789abcdefghij", HMAC-SHA1 of
        // "example.com" (see hashed_entry_for_nondefault_port_...).
        let salt = "MDEyMzQ1Njc4OWFiY2RlZmdoaWo=";
        let hash = "jaHXoMQTU/+rEgquOJTQzPGCF4I=";
        let content = format!("|1|{salt}|{hash} {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&content, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Accept
        );
        let changed = format!("|1|{salt}|{hash} {ALGO} AAAAdifferent\n");
        assert_eq!(
            evaluate_known_hosts(&changed, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Mismatch
        );
        // A valid hashed entry for a different host proves a non-match.
        assert_eq!(
            evaluate_known_hosts(&content, "other.example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Unknown
        );
    }

    #[test]
    fn hashed_entry_for_nondefault_port_matches_bracket_candidate() {
        // Precomputed vector: HMAC-SHA1 of "[example.com]:2222" under the
        // same salt as above.
        let content =
            format!("|1|MDEyMzQ1Njc4OWFiY2RlZmdoaWo=|B4JlprCduyj/8/3b1qnq1ugMSoY= {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&content, "example.com", 2222, ALGO, BLOB),
            KnownHostsDecision::Accept
        );
        assert_eq!(
            evaluate_known_hosts(&content, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Unknown
        );
    }

    #[test]
    fn wildcard_patterns_match_host_and_bracket_port_forms() {
        let content = format!("*.example.com {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&content, "sub.example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Accept
        );
        let bracket = format!("[*.example.com]:2222 {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&bracket, "sub.example.com", 2222, ALGO, BLOB),
            KnownHostsDecision::Accept
        );
        assert_eq!(
            evaluate_known_hosts(&bracket, "sub.example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Unknown
        );
        let question = format!("exampl?.com {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&question, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Accept
        );
    }

    #[test]
    fn revoked_with_non_matching_key_still_accepts_and_matching_revokes() {
        let non_matching =
            format!("*.example.com {ALGO} {BLOB}\n@revoked * {ALGO} AAAAdifferent\n");
        assert_eq!(
            evaluate_known_hosts(&non_matching, "sub.example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Accept
        );

        let revoked_other_algo =
            format!("*.example.com {ALGO} {BLOB}\n@revoked * ssh-rsa AAAArsablob\n");
        assert_eq!(
            evaluate_known_hosts(&revoked_other_algo, "sub.example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Accept
        );

        let matching = format!("*.example.com {ALGO} {BLOB}\n@revoked * {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&matching, "sub.example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Revoked
        );
    }

    #[test]
    fn multi_key_rotation_accepts_when_any_entry_matches() {
        let same_algo = format!("example.com {ALGO} {BLOB}\nexample.com {ALGO} AAAAdifferent\n");
        assert_eq!(
            evaluate_known_hosts(&same_algo, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Accept
        );

        let rotated_algo = format!("example.com ssh-rsa AAAArsablob\nexample.com {ALGO} {BLOB}\n");
        assert_eq!(
            evaluate_known_hosts(&rotated_algo, "example.com", 22, ALGO, BLOB),
            KnownHostsDecision::Accept
        );
    }

    #[test]
    fn pty_params_default_and_clamp() {
        assert_eq!(
            pty_params(&Request::shell()),
            ("xterm".to_string(), 120, 40)
        );
        assert_eq!(
            pty_params(&Request::exec("ls")),
            ("xterm".to_string(), 120, 40)
        );
        let mut req = Request::shell();
        req.term = Some("screen-256color".to_string());
        req.cols = Some(0);
        req.rows = Some(5000);
        assert_eq!(pty_params(&req), ("screen-256color".to_string(), 20, 1000));
        req.cols = Some(1);
        req.rows = Some(0);
        assert_eq!(pty_params(&req), ("screen-256color".to_string(), 20, 1));
        req.term = Some(String::new());
        req.cols = Some(80);
        req.rows = Some(24);
        assert_eq!(pty_params(&req), ("xterm".to_string(), 80, 24));
    }

    #[cfg(windows)]
    #[test]
    fn endpoint_round_trips_through_pipe_name() {
        let endpoint = endpoint_for("abc123");
        assert_eq!(endpoint, r"\\.\pipe\socketkeeper-abc123");
        assert_eq!(pipe_name_for(&endpoint), "socketkeeper-abc123");
        assert_eq!(pipe_name_for("socketkeeper-abc123"), "socketkeeper-abc123");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_endpoint_overwrites_a_stale_file_and_answers_a_ping() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = dir.path().join("abc123.sock");
        // A crashed process can leave a dead socket file behind; the
        // listener must replace it instead of refusing to open.
        std::fs::write(&endpoint, b"stale").unwrap();
        let name = socket_name(endpoint.to_str().unwrap()).unwrap();
        let listener = ListenerOptions::new()
            .name(name)
            .try_overwrite(true)
            .create_tokio()
            .expect("bind unix endpoint over the stale file");
        let server = tokio::spawn(async move {
            let stream = listener.accept().await.expect("accept");
            let (mut reader, mut writer) = tokio::io::split(stream);
            let frame = read_frame_async(&mut reader).await.unwrap().unwrap();
            assert_eq!(frame.kind, KIND_REQUEST);
            assert_eq!(parse_request(&frame.payload).unwrap().op, "ping");
            write_frame_async(&mut writer, KIND_PONG, b"")
                .await
                .unwrap();
        });
        ping(endpoint.to_str().unwrap())
            .await
            .expect("ping answers");
        server.await.expect("server task");
        assert!(
            !endpoint.exists(),
            "dropping the listener reclaims the socket file"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ping_of_a_missing_unix_endpoint_fails_without_answering() {
        let dir = tempfile::tempdir().unwrap();
        let endpoint = dir.path().join("abc123.sock");
        let error = ping(endpoint.to_str().unwrap()).await.unwrap_err();
        assert!(error.to_string().contains("did not answer"), "{error}");
    }

    // -----------------------------------------------------------------------
    // Secret approval gate
    // -----------------------------------------------------------------------

    fn pending_of(inspection: Inspection) -> (Vec<u8>, String) {
        match inspection {
            Inspection::Pending {
                forward,
                prompt: Some(prompt),
            } => (forward, prompt),
            other => panic!("expected a new pending prompt, got {other:?}"),
        }
    }

    #[test]
    fn ordinary_output_is_forwarded_byte_for_byte() {
        // The gate must not alter the agent-visible stream unless a prompt is
        // live: this is the pre-existing behavior, pinned.
        let mut gate = SecretGate::new();
        for chunk in [
            b"hello\n".as_slice(),
            b"\x00\x01binary",
            b"tab\tand\r\n",
            b"no newline at the end",
        ] {
            assert_eq!(gate.inspect(chunk), Inspection::Forward(chunk.to_vec()));
            assert!(!gate.is_pending());
        }
    }

    #[test]
    fn a_sudo_prompt_is_detected_and_withheld() {
        let mut gate = SecretGate::new();
        let (forward, prompt) = pending_of(gate.inspect(b"total 0\n[sudo] password for deploy: "));
        assert_eq!(forward, b"total 0\n".to_vec());
        assert_eq!(prompt, "[sudo] password for deploy:");
        assert!(gate.is_pending());
        assert!(
            !forward.windows(6).any(|window| window == b"sudo"),
            "the prompt must not reach the agent"
        );
    }

    #[test]
    fn password_and_passphrase_are_recognized_case_insensitively() {
        for (chunk, expected) in [
            (b"PASSWORD:".as_slice(), "PASSWORD:"),
            (b"Enter passphrase: ".as_slice(), "Enter passphrase:"),
            (
                b"[sudo] PASSWORD FOR root: ".as_slice(),
                "[sudo] PASSWORD FOR root:",
            ),
        ] {
            let mut gate = SecretGate::new();
            let (_, prompt) = pending_of(gate.inspect(chunk));
            assert_eq!(prompt, expected, "chunk {}", String::from_utf8_lossy(chunk));
        }
    }

    #[test]
    fn a_completed_prompt_line_is_not_withheld() {
        let mut gate = SecretGate::new();
        let inspection = gate.inspect(b"Password: \n");
        assert_eq!(
            inspection,
            Inspection::Forward(b"Password: \n".to_vec()),
            "a newline after the pattern completes the line"
        );
        assert!(!gate.is_pending());
        assert_eq!(
            gate.inspect(b"all good\n"),
            Inspection::Forward(b"all good\n".to_vec())
        );
    }

    #[test]
    fn a_prompt_split_across_chunks_is_recognized() {
        let mut gate = SecretGate::new();
        assert_eq!(
            gate.inspect(b"Enter pass"),
            Inspection::Forward(b"Enter pass".to_vec())
        );
        let (forward, prompt) = pending_of(gate.inspect(b"word: "));
        assert!(forward.is_empty());
        assert_eq!(prompt, "Enter password:");
        assert!(gate.is_pending());
    }

    #[test]
    fn a_completed_earlier_line_does_not_hide_a_live_prompt() {
        let mut gate = SecretGate::new();
        let (forward, prompt) = pending_of(gate.inspect(b"echo password:\nPassword: "));
        assert_eq!(forward, b"echo password:\n".to_vec());
        assert_eq!(prompt, "Password:");
    }

    #[test]
    fn a_new_prompt_after_a_denied_one_is_recognized_again() {
        let mut gate = SecretGate::new();
        pending_of(gate.inspect(b"Password: "));
        assert_eq!(gate.resolve_denied(), b"Password: ".to_vec());
        let (_, prompt) = pending_of(gate.inspect(b"password: "));
        assert_eq!(prompt, "Password: password:");
    }

    #[test]
    fn an_echoed_secret_is_masked_before_reaching_the_agent() {
        let secret = b"correct horse";
        let echoed = b"Password: correct horse\r\nwelcome\r\n";
        let masked = redact_bytes(echoed, &[Zeroizing::new(secret.to_vec())]);
        assert!(!masked.windows(secret.len()).any(|w| w == secret));
        assert_eq!(masked, b"Password: ********\r\nwelcome\r\n".to_vec());
        assert_eq!(redact_bytes(echoed, &[]), echoed.to_vec());
    }

    #[test]
    fn an_echo_split_across_chunks_is_still_redacted() {
        let mut redactor = StreamRedactor::default();
        redactor.set_secret(b"correct horse".to_vec());
        let mut joined = redactor.apply(b"Password: correct");
        joined.extend_from_slice(&redactor.apply(b" horse\r\n"));
        joined.extend_from_slice(&redactor.flush());
        assert!(!joined.windows(13).any(|w| w == b"correct horse"));
        assert_eq!(joined, b"Password: ********\r\n".to_vec());
        // An incomplete prefix at session end is not the secret: flushed raw.
        let mut prefix_only = StreamRedactor::default();
        prefix_only.set_secret(b"correct horse".to_vec());
        assert!(prefix_only.apply(b"correct hor").is_empty());
        assert_eq!(prefix_only.flush(), b"correct hor".to_vec());
    }

    #[test]
    fn a_following_prompt_reaches_the_gate_unredacted() {
        // After an approval the redactor withholds a tail that can hide the
        // *next* prompt if the gate ever sees redacted bytes. The loops
        // therefore inspect the raw chunk and redact only what they forward.
        let mut redactor = StreamRedactor::default();
        redactor.set_secret(b"correct horse".to_vec());
        let mut gate = SecretGate::new();
        let raw = b"$ sudo ls\nPassword: ";
        let _ = gate.inspect(raw);
        assert!(
            gate.is_pending(),
            "the following prompt must reach the gate"
        );
        assert_ne!(redactor.apply(raw), raw.to_vec());
    }

    #[test]
    fn rotating_the_secret_flushes_the_withheld_tail() {
        let mut redactor = StreamRedactor::default();
        redactor.set_secret(b"first secret".to_vec());
        assert_eq!(redactor.apply(b"tail data ABC"), b"ta".to_vec());
        let flushed = redactor.set_secret(b"second secret".to_vec());
        assert_eq!(flushed, b"il data ABC".to_vec());
    }

    fn run_split(echo: &[u8], secret: &[u8], splits: &[usize]) -> Vec<u8> {
        let mut redactor = StreamRedactor::default();
        redactor.set_secret(secret.to_vec());
        let mut out = Vec::new();
        let mut start = 0;
        for &split in splits {
            out.extend(redactor.apply(&echo[start..split]));
            start = split;
        }
        out.extend(redactor.apply(&echo[start..]));
        out.extend(redactor.flush());
        out
    }

    #[test]
    fn every_complete_echo_split_is_masked_exactly() {
        let secret = b"correct horse";
        let echo = b"0123456789 correct horse abc correct horse xyz";
        let expected = b"0123456789 ******** abc ******** xyz".to_vec();
        for split in 0..=echo.len() {
            assert_eq!(run_split(echo, secret, &[split]), expected, "split {split}");
        }
        for first in 0..=echo.len() {
            for second in first..=echo.len() {
                assert_eq!(
                    run_split(echo, secret, &[first, second]),
                    expected,
                    "splits {first},{second}"
                );
            }
        }
    }

    #[test]
    fn no_secret_is_byte_for_byte() {
        let mut redactor = StreamRedactor::default();
        for chunk in [
            b"hello".as_slice(),
            b"",
            b"\x00\xff\r\n binary",
            b"tail no newline",
        ] {
            assert_eq!(redactor.apply(chunk), chunk.to_vec());
        }
        assert!(redactor.flush().is_empty());
    }

    #[test]
    fn two_approved_secrets_are_both_redacted() {
        let mut redactor = StreamRedactor::default();
        redactor.set_secret(b"first-secret".to_vec());
        redactor.set_secret(b"second-secret-longer".to_vec());

        let mut out = redactor.apply(b"one=first-");
        out.extend(redactor.apply(b"secret two=second-secret-"));
        out.extend(redactor.apply(b"longer end"));
        out.extend(redactor.flush());

        assert!(!out.windows(12).any(|w| w == b"first-secret"));
        assert!(!out.windows(20).any(|w| w == b"second-secret-longer"));
        assert_eq!(out, b"one=******** two=******** end".to_vec());
    }

    #[test]
    fn trim_buffer_adjusts_prompt_end_offset() {
        let mut gate = SecretGate::new();
        // Prompt length 16 ("Enter password: "), prompt_end_offset = 15.
        gate.inspect(b"Enter password: ");
        // Add "\nAFTER\n" followed by enough padding to trigger an 8-byte trim.
        // Without adjusting prompt_end_offset by `excess`, offset 15 would skip
        // past the first '\n' and drop "AFTER\n".
        let mut mid = b"\nAFTER\n".to_vec();
        mid.extend(std::iter::repeat_n(b'x', SECRET_BUFFER_CAP - 15));
        gate.inspect(&mid);
        let remainder = gate.resolve_approved();
        assert!(
            remainder.starts_with(b"AFTER\n"),
            "got {:?}",
            &remainder[..remainder.len().min(32)]
        );
        assert_eq!(remainder.len(), 6 + (SECRET_BUFFER_CAP - 15));
    }

    #[test]
    fn exec_secret_preview_prepends_command_and_truncates_safely() {
        assert_eq!(exec_secret_preview("sudo id", ""), "$ sudo id");
        assert_eq!(
            exec_secret_preview("sudo\napt\tupdate", "checking packages"),
            "$ sudo apt update | checking packages"
        );
        let long_cmd = "x".repeat(300);
        let preview = exec_secret_preview(&long_cmd, "output");
        assert!(preview.starts_with("$ "));
        assert!(preview.contains("| output"));
        assert!(preview.chars().count() <= SECRET_TEXT_MAX);
    }

    #[test]
    fn one_request_per_pending_cycle() {
        let mut gate = SecretGate::new();
        let (_, first) = pending_of(gate.inspect(b"Password: "));
        assert_eq!(first, "Password:");
        let second = gate.inspect(b"password: ");
        assert_eq!(
            second,
            Inspection::Pending {
                forward: Vec::new(),
                prompt: None,
            },
            "a second prompt while pending must not raise a second request"
        );
    }

    #[test]
    fn following_output_is_buffered_and_capped() {
        let mut gate = SecretGate::new();
        gate.inspect(b"Password: ");
        let flood = vec![b'x'; 5000];
        assert_eq!(
            gate.inspect(&flood),
            Inspection::Pending {
                forward: Vec::new(),
                prompt: None,
            }
        );
        let buffered = gate.resolve_denied();
        assert_eq!(
            buffered.len(),
            SECRET_BUFFER_CAP,
            "the buffer drops oldest bytes at the cap"
        );
        assert!(
            buffered.iter().all(|byte| *byte == b'x'),
            "drop-oldest keeps the newest output"
        );
    }

    #[test]
    fn approval_discards_the_prompt_line_and_forwards_the_rest() {
        let mut gate = SecretGate::new();
        gate.inspect(b"Password: ");
        gate.inspect(b"\nready\n");
        assert_eq!(gate.resolve_approved(), b"ready\n".to_vec());
        assert!(!gate.is_pending());
    }

    #[test]
    fn approval_without_a_trailing_newline_forwards_nothing() {
        let mut gate = SecretGate::new();
        gate.inspect(b"Password: ");
        assert!(gate.resolve_approved().is_empty());
    }

    #[test]
    fn denial_forwards_the_buffer_unmodified() {
        let mut gate = SecretGate::new();
        gate.inspect(b"Password: ");
        gate.inspect(b"typed-but-never-sent\n");
        assert_eq!(
            gate.resolve_denied(),
            b"Password: typed-but-never-sent\n".to_vec()
        );
        assert!(!gate.is_pending());
    }

    #[test]
    fn the_preview_keeps_the_last_forwarded_bytes_on_one_line() {
        let mut gate = SecretGate::new();
        gate.inspect(b"line one\r\nline two\tvalue");
        assert_eq!(gate.preview(), "line one line two value");

        let mut gate = SecretGate::new();
        let mut chunk = vec![b'a'; 300];
        chunk.extend_from_slice(b" THE-END");
        gate.inspect(&chunk);
        let preview = gate.preview();
        assert!(preview.chars().count() <= 200, "{preview}");
        assert!(preview.ends_with("THE-END"), "{preview}");
        assert!(!preview.contains('\n'), "{preview}");
    }

    #[test]
    fn the_prompt_line_stays_out_of_the_preview() {
        let mut gate = SecretGate::new();
        let (_, prompt) = pending_of(gate.inspect(b"secret-dir\nPassword: "));
        assert_eq!(prompt, "Password:");
        assert_eq!(gate.preview(), "secret-dir");
    }

    // -----------------------------------------------------------------------
    // Pending registry
    // -----------------------------------------------------------------------

    #[derive(Default)]
    struct RecordingRequests {
        seen: Mutex<Vec<SecretRequestPayload>>,
    }

    impl SecretRequests for RecordingRequests {
        fn ask(&self, payload: &SecretRequestPayload) {
            self.seen
                .lock()
                .expect("recorder lock")
                .push(payload.clone());
        }
    }

    fn test_channel(
        profile_id: &str,
        requests: Option<Arc<RecordingRequests>>,
    ) -> (
        SecretChannel,
        Arc<PendingSecrets>,
        Option<Arc<RecordingRequests>>,
    ) {
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let channel = SecretChannel::new(
            profile_id.to_string(),
            "Contabo 2".to_string(),
            Arc::clone(&pending),
            requests
                .clone()
                .map(|recorder| recorder as Arc<dyn SecretRequests>),
        );
        (channel, pending, requests)
    }

    #[test]
    fn a_request_reaches_the_human_once_and_resolves_with_the_secret() {
        let recorder = Arc::new(RecordingRequests::default());
        let (channel, pending, recorder) = test_channel("p1", Some(recorder));
        let (id, mut receiver) = channel
            .register("password:", "sudo apt upgrade")
            .expect("a request with a UI");

        {
            let recorder = recorder.expect("recorder");
            let seen = recorder.seen.lock().unwrap();
            assert_eq!(seen.len(), 1);
            assert_eq!(seen[0].id, id);
            assert_eq!(seen[0].profile_id, "p1");
            assert_eq!(seen[0].label, "Contabo 2");
            assert_eq!(seen[0].prompt, "password:");
            assert_eq!(seen[0].preview, "sudo apt upgrade");
            assert!(seen[0].expires_at > 0);
        }

        resolve_secret(&pending, &id, |_| Ok(Some(Zeroizing::new("s3cret".into()))))
            .expect("resolving a live request");
        let secret = receiver.try_recv().expect("a decision").expect("approved");
        assert_eq!(secret.as_str(), "s3cret");
        assert!(
            pending.lock().unwrap().is_empty(),
            "resolved requests clear"
        );
    }

    #[test]
    fn a_bridge_without_a_ui_does_not_register_a_request() {
        let (channel, pending, _) = test_channel("p1", None);
        assert!(channel.register("password:", "ls").is_none());
        assert!(
            pending.lock().unwrap().is_empty(),
            "nothing can answer, so nothing may linger"
        );
    }

    #[test]
    fn a_failed_decision_leaves_the_request_open_for_a_retry() {
        let recorder = Arc::new(RecordingRequests::default());
        let (channel, pending, _) = test_channel("p1", Some(recorder));
        let (id, mut receiver) = channel.register("password:", "ls").expect("request");

        let error = resolve_secret(&pending, &id, |_| Err(AppError::Store("no value".into())))
            .expect_err("the decision itself failed");
        assert!(error.to_string().contains("no value"));
        assert_eq!(pending.lock().unwrap().len(), 1);
        assert!(receiver.try_recv().is_err(), "nothing was decided yet");

        resolve_secret(&pending, &id, |_| Ok(Some(Zeroizing::new("typed".into())))).unwrap();
        assert_eq!(receiver.try_recv().unwrap().unwrap().as_str(), "typed");
    }

    #[test]
    fn an_unknown_request_id_is_refused() {
        let (_channel, pending, _) =
            test_channel("p1", Some(Arc::new(RecordingRequests::default())));
        let error = resolve_secret(&pending, "missing", |_| Ok(None)).unwrap_err();
        // The UI translates this exact message; a late answer after expiry
        // must land on the same string.
        assert!(
            error
                .to_string()
                .contains("the secret request is no longer pending"),
            "{error}"
        );
    }

    #[test]
    fn a_late_answer_cannot_resolve_an_expired_request() {
        let pending: PendingSecrets = Mutex::new(HashMap::new());
        let (payload, _receiver) = register_secret(
            &pending,
            "p1",
            "label",
            "password:",
            "",
            Duration::from_millis(1),
        )
        .expect("request");
        std::thread::sleep(Duration::from_millis(20));
        let error = resolve_secret(&pending, &payload.id, |_| {
            Ok(Some(Zeroizing::new("late".into())))
        })
        .expect_err("an expired request must refuse the answer");
        assert!(
            error.to_string().contains("the secret request expired"),
            "{error}"
        );
        assert!(pending.lock().unwrap().is_empty());
    }

    #[test]
    fn closing_a_bridge_denies_only_its_requests() {
        let recorder = Arc::new(RecordingRequests::default());
        let (first, pending, recorder) = test_channel("p1", Some(recorder));
        let second = SecretChannel::new(
            "p2".to_string(),
            "other".to_string(),
            Arc::clone(&pending),
            Some(recorder.expect("recorder") as Arc<dyn SecretRequests>),
        );
        let (_first_id, mut first_rx) = first.register("password:", "ls").expect("first");
        let (_second_id, mut second_rx) = second.register("password:", "ls").expect("second");

        assert_eq!(deny_secrets_for_profile(&pending, "p1"), 1);
        assert!(matches!(first_rx.try_recv(), Ok(None)));
        assert!(second_rx.try_recv().is_err(), "p2 must stay open");
        assert_eq!(deny_all_secrets(&pending), 1);
        assert!(matches!(second_rx.try_recv(), Ok(None)));
        assert!(pending.lock().unwrap().is_empty());
    }

    #[test]
    fn discarding_a_request_completes_nothing() {
        let recorder = Arc::new(RecordingRequests::default());
        let (channel, pending, _) = test_channel("p1", Some(recorder));
        let (id, mut receiver) = channel.register("password:", "ls").expect("request");
        discard_secret(&pending, &id);
        assert!(pending.lock().unwrap().is_empty());
        assert!(
            receiver.try_recv().is_err(),
            "a dropped responder resolves as deny at the session, not with a value"
        );
    }

    #[tokio::test]
    async fn an_approval_reaches_the_session_task() {
        let (sender, mut receiver) = oneshot::channel();
        sender
            .send(Some(Zeroizing::new("s3cret".into())))
            .expect("send");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let secret = await_secret_decision(&mut receiver, deadline)
            .await
            .expect("approved");
        assert_eq!(secret.as_str(), "s3cret");
    }

    // -----------------------------------------------------------------------
    // Loopback end-to-end: a real russh server on 127.0.0.1
    // -----------------------------------------------------------------------

    #[derive(Clone)]
    struct LoopbackServer {
        received: Arc<Mutex<Vec<u8>>>,
    }

    impl russh::server::Server for LoopbackServer {
        type Handler = LoopbackHandler;
        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> LoopbackHandler {
            LoopbackHandler {
                received: Arc::clone(&self.received),
            }
        }
    }

    #[derive(Clone)]
    struct LoopbackHandler {
        received: Arc<Mutex<Vec<u8>>>,
    }

    impl russh::server::Handler for LoopbackHandler {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            user: &str,
            password: &str,
        ) -> Result<russh::server::Auth, Self::Error> {
            if user == "deploy" && password == "stored-password" {
                Ok(russh::server::Auth::Accept)
            } else {
                Ok(russh::server::Auth::reject())
            }
        }

        async fn channel_open_session(
            &mut self,
            _channel: russh::Channel<russh::server::Msg>,
            reply: russh::server::ChannelOpenHandle,
            _session: &mut russh::server::Session,
        ) -> Result<(), Self::Error> {
            reply.accept().await;
            Ok(())
        }

        async fn pty_request(
            &mut self,
            channel: russh::ChannelId,
            _term: &str,
            _col_width: u32,
            _row_height: u32,
            _pix_width: u32,
            _pix_height: u32,
            _modes: &[(russh::Pty, u32)],
            session: &mut russh::server::Session,
        ) -> Result<(), Self::Error> {
            session.channel_success(channel)?;
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: russh::ChannelId,
            data: &[u8],
            session: &mut russh::server::Session,
        ) -> Result<(), Self::Error> {
            session.channel_success(channel)?;
            match data {
                b"echo hi" => {
                    session.data(channel, &b"hi\n"[..])?;
                    session.exit_status_request(channel, 0)?;
                    session.eof(channel)?;
                    session.close(channel)?;
                }
                b"sudo id" => {
                    session.data(channel, &b"[sudo] password for deploy: "[..])?;
                }
                _ => {
                    session.exit_status_request(channel, 127)?;
                    session.eof(channel)?;
                    session.close(channel)?;
                }
            }
            Ok(())
        }

        async fn data(
            &mut self,
            channel: russh::ChannelId,
            data: &[u8],
            session: &mut russh::server::Session,
        ) -> Result<(), Self::Error> {
            self.received
                .lock()
                .expect("received lock")
                .extend_from_slice(data);
            session.data(channel, &b"uid=0(root)\n"[..])?;
            session.exit_status_request(channel, 0)?;
            session.eof(channel)?;
            session.close(channel)?;
            Ok(())
        }
    }

    fn loopback_host_key() -> russh::keys::PrivateKey {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("id_ed25519");
        let pem = std::fs::read_to_string(path).expect("read fixture key");
        russh::keys::decode_secret_key(&pem, None).expect("decode fixture key")
    }

    async fn start_loopback_server() -> (u16, Arc<Mutex<Vec<u8>>>) {
        let config = Arc::new(russh::server::Config {
            keys: vec![loopback_host_key()],
            auth_rejection_time: Duration::from_millis(10),
            auth_rejection_time_initial: Some(Duration::from_millis(0)),
            ..Default::default()
        });
        let received = Arc::new(Mutex::new(Vec::new()));
        let mut server = LoopbackServer {
            received: Arc::clone(&received),
        };
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind loopback server");
        let port = listener.local_addr().expect("local addr").port();
        tokio::spawn(async move {
            let _ = server.run_on_socket(config, &listener).await;
        });
        (port, received)
    }

    async fn loopback_session(port: u16) -> SessionHandle {
        let home = tempfile::tempdir().expect("known_hosts dir");
        let known_hosts = home.path().join("known_hosts");
        // Keep the temp dir alive for the whole connection: the handler
        // reads and learns into this file.
        let session = connect_with_known_hosts(
            "127.0.0.1",
            port,
            "deploy",
            Auth::Password("stored-password"),
            Some(known_hosts.clone()),
        )
        .await
        .expect("authenticate against the loopback server");
        assert!(
            std::fs::read_to_string(&known_hosts)
                .expect("host key learned")
                .contains("ssh-ed25519")
        );
        std::mem::forget(home);
        session
    }

    fn loopback_endpoint() -> (String, Option<tempfile::TempDir>) {
        #[cfg(unix)]
        {
            let dir = tempfile::tempdir().expect("endpoint dir");
            let path = dir.path().join("abc123.sock");
            (path.display().to_string(), Some(dir))
        }
        #[cfg(windows)]
        {
            (endpoint_for("abc123"), None)
        }
    }

    fn loopback_audit() -> AuditContext {
        AuditContext::new(
            "profile-1".to_string(),
            "loopback".to_string(),
            Arc::new(crate::command_log::NoOpCommandAudit),
        )
    }

    #[tokio::test]
    async fn an_app_held_session_serves_exec_over_its_endpoint_and_closing_revokes_it() {
        use crate::bridge_ipc::parse_exit;

        let (port, _received) = start_loopback_server().await;
        let session = loopback_session(port).await;
        let (endpoint, _dir) = loopback_endpoint();
        let (secrets, _pending, _) = test_channel("profile-1", None);
        let mut server = start(session, endpoint.clone(), secrets, loopback_audit())
            .await
            .expect("start the bridge endpoint");
        ping(&endpoint).await.expect("endpoint answers ping");

        let name = socket_name(&endpoint).expect("endpoint name");
        let stream = Stream::connect(name).await.expect("connect endpoint");
        let (mut reader, mut writer) = tokio::io::split(stream);
        let mut request = Request::exec("echo hi");
        request.pty = true;
        let payload = request_payload(&request).expect("request payload");
        write_frame_async(&mut writer, KIND_REQUEST, &payload)
            .await
            .expect("send request");

        let mut stdout = Vec::new();
        let exit_code = loop {
            let frame = read_frame_async(&mut reader)
                .await
                .expect("read frame")
                .expect("a frame");
            match frame.kind {
                KIND_STDOUT => stdout.extend_from_slice(&frame.payload),
                KIND_EXIT => break parse_exit(&frame.payload).expect("exit payload").code,
                other => panic!("unexpected frame kind {other}"),
            }
        };
        assert_eq!(stdout, b"hi\n");
        assert_eq!(exit_code, 0);

        server.request_shutdown();
        let _ = tokio::time::timeout(Duration::from_secs(2), server.wait_finish()).await;
        server.abort();
        assert!(
            ping(&endpoint).await.is_err(),
            "a closed bridge must not answer"
        );
        #[cfg(unix)]
        assert!(
            !std::path::Path::new(&endpoint).exists(),
            "the socket file is removed when the bridge closes"
        );
    }

    #[tokio::test]
    async fn a_sudo_prompt_waits_for_approval_and_the_secret_never_reaches_the_agent() {
        use crate::bridge_ipc::parse_exit;

        let (port, received) = start_loopback_server().await;
        let session = loopback_session(port).await;
        let (endpoint, _dir) = loopback_endpoint();
        let recorder = Arc::new(RecordingRequests::default());
        let (secrets, pending, _) = test_channel("profile-1", Some(Arc::clone(&recorder)));
        let server = start(session, endpoint.clone(), secrets, loopback_audit())
            .await
            .expect("start the bridge endpoint");

        let name = socket_name(&endpoint).expect("endpoint name");
        let stream = Stream::connect(name).await.expect("connect endpoint");
        let (mut reader, mut writer) = tokio::io::split(stream);
        let mut request = Request::exec("sudo id");
        request.pty = true;
        let payload = request_payload(&request).expect("request payload");
        write_frame_async(&mut writer, KIND_REQUEST, &payload)
            .await
            .expect("send request");

        // The prompt is withheld; the human gets one request to answer.
        let mut payload = None;
        for _ in 0..500 {
            let seen = recorder.seen.lock().expect("recorder lock").clone();
            if let Some(first) = seen.first() {
                payload = Some(first.clone());
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let payload = payload.expect("secret request raised");
        assert!(payload.prompt.contains("password"), "{}", payload.prompt);
        resolve_secret(&pending, &payload.id, |_| {
            Ok(Some(Zeroizing::new("sudo-secret".to_string())))
        })
        .expect("approve the request");

        let mut stdout = Vec::new();
        let exit_code = loop {
            let frame = read_frame_async(&mut reader)
                .await
                .expect("read frame")
                .expect("a frame");
            match frame.kind {
                KIND_STDOUT => stdout.extend_from_slice(&frame.payload),
                KIND_EXIT => break parse_exit(&frame.payload).expect("exit payload").code,
                other => panic!("unexpected frame kind {other}"),
            }
        };
        let text = String::from_utf8_lossy(&stdout);
        assert_eq!(text, "uid=0(root)\n");
        assert!(!text.contains("password"), "{text}");
        assert!(!text.contains("sudo-secret"), "{text}");
        assert_eq!(exit_code, 0);
        assert_eq!(
            received.lock().expect("received lock").as_slice(),
            b"sudo-secret\n",
            "the approved secret is typed into the SSH channel, not sent to the agent"
        );
        drop(server);
    }

    #[tokio::test]
    async fn an_expired_request_resolves_as_deny() {
        let (_sender, mut receiver) = oneshot::channel::<Option<Zeroizing<String>>>();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(20);
        assert!(
            await_secret_decision(&mut receiver, deadline)
                .await
                .is_none(),
            "expiry must never produce a secret"
        );
    }

    #[tokio::test]
    async fn a_denied_request_resolves_as_deny() {
        let (sender, mut receiver) = oneshot::channel();
        sender.send(None).expect("send");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        assert!(
            await_secret_decision(&mut receiver, deadline)
                .await
                .is_none()
        );
    }
}
