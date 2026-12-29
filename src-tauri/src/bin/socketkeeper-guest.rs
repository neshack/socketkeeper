//! `socketkeeper-guest`: manual, portable watcher launched inside the
//! Windows guest. Publishes a relay registry and serves requests through the
//! already-open bridge via the local `socketkeeper-ssh` client. It never
//! reads the vault and never receives a secret.

use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const BRIDGE_CLOSED_ERROR: &str =
    "The bridge is closed in the guest. Ask the human to reopen it in Socketkeeper.";
const COMMAND_TIMED_OUT_ERROR: &str = "command timed out";
const MAX_OUTPUT_BYTES: usize = 100_000;
const HEARTBEAT: Duration = Duration::from_secs(2);
const MIN_TIMEOUT_SECONDS: u64 = 1;
const MAX_TIMEOUT_SECONDS: u64 = 120;
const MAX_REQUEST_ID_LEN: usize = 128;
const MAX_SEEN_IDS: usize = 1024;
const MIN_POLL_MS: u64 = 50;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

const USAGE: &str = concat!(
    "usage: socketkeeper-guest --relay-dir <dir> --registry <bridges.json> [--poll-ms <n>] [--client <socketkeeper-ssh>]\n",
    "\n",
    "  --relay-dir <dir>    shared relay directory (registry, requests/, results/)\n",
    "  --registry <path>    guest bridges.json published by Socketkeeper\n",
    "  --poll-ms <n>        poll interval in milliseconds (default 250)\n",
    "  --client <path>      socketkeeper-ssh binary (default: beside this exe)\n",
    "  --help               show this help\n",
);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Config {
    relay_dir: PathBuf,
    registry: PathBuf,
    poll_ms: u64,
    client: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuestEntry {
    profile_id: String,
    label: String,
    host: String,
    port: u16,
    user: String,
    socket_path: String,
    #[serde(default)]
    transport: Option<String>,
    opened_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuestRegistryFile {
    version: u32,
    bridges: Vec<GuestEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RelayEntry {
    profile_id: String,
    label: String,
    host: String,
    port: u16,
    user: String,
    socket_path: String,
    transport: String,
    opened_at: i64,
    relay_session_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RelayRegistry {
    version: u32,
    published_at_ms: i64,
    bridges: Vec<RelayEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayRequest {
    id: String,
    session_id: String,
    profile_id: String,
    command: String,
    timeout_seconds: u64,
    expires_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RelayResult {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stdout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stderr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Debug, Clone)]
struct ExecOutput {
    exit_code: i32,
    stdout: String,
    stderr: String,
    timed_out: bool,
}

fn clamp_timeout_seconds(timeout_seconds: u64) -> u64 {
    timeout_seconds.clamp(MIN_TIMEOUT_SECONDS, MAX_TIMEOUT_SECONDS)
}

trait Executor {
    fn execute(&self, endpoint: &str, command: &str, timeout_seconds: u64) -> ExecOutput;
}

struct ClientExecutor {
    client: PathBuf,
}

impl Executor for ClientExecutor {
    fn execute(&self, endpoint: &str, command: &str, timeout_seconds: u64) -> ExecOutput {
        let clamped_timeout = clamp_timeout_seconds(timeout_seconds);
        let mut child = match Command::new(&self.client)
            .arg("--endpoint")
            .arg(endpoint)
            .arg("--command")
            .arg(command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(_) => {
                return ExecOutput {
                    exit_code: -1,
                    stdout: String::new(),
                    stderr: "could not start the local client".to_string(),
                    timed_out: false,
                };
            }
        };

        // Reader threads drain both pipes concurrently so a chatty command
        // cannot deadlock against a full pipe buffer.
        let stdout_thread = child
            .stdout
            .take()
            .map(|mut pipe| std::thread::spawn(move || read_capped(&mut pipe)));
        let stderr_thread = child
            .stderr
            .take()
            .map(|mut pipe| std::thread::spawn(move || read_capped(&mut pipe)));

        let deadline = Instant::now() + Duration::from_secs(clamped_timeout);
        let mut timed_out = false;
        let exit_code = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.code().unwrap_or(-1),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        timed_out = true;
                        let _ = child.kill();
                        let status = child.wait();
                        break status.ok().and_then(|s| s.code()).unwrap_or(-1);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break -1;
                }
            }
        };

        let stdout = stdout_thread
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        let stderr = stderr_thread
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        ExecOutput {
            exit_code,
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            timed_out,
        }
    }
}

/// Drains a pipe, keeping at most `MAX_OUTPUT_BYTES` bytes while still
/// consuming the rest so the child never blocks on a full pipe.
fn read_capped<R: Read>(reader: &mut R) -> Vec<u8> {
    let mut kept: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                if kept.len() < MAX_OUTPUT_BYTES {
                    let room = MAX_OUTPUT_BYTES - kept.len();
                    kept.extend_from_slice(&buffer[..count.min(room)]);
                }
            }
        }
    }
    kept
}

fn parse_args(args: &[String]) -> Result<Config, String> {
    let mut relay_dir: Option<PathBuf> = None;
    let mut registry: Option<PathBuf> = None;
    let mut client: Option<PathBuf> = None;
    let mut poll_ms: Option<u64> = None;

    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let value_for = |flag: &str, index: usize| -> Result<String, String> {
            args.get(index + 1)
                .cloned()
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match arg.as_str() {
            "--relay-dir" => {
                if relay_dir.is_some() {
                    return Err("--relay-dir given more than once".to_string());
                }
                relay_dir = Some(PathBuf::from(value_for("--relay-dir", index)?));
                index += 2;
                continue;
            }
            "--registry" => {
                if registry.is_some() {
                    return Err("--registry given more than once".to_string());
                }
                registry = Some(PathBuf::from(value_for("--registry", index)?));
                index += 2;
                continue;
            }
            "--client" => {
                if client.is_some() {
                    return Err("--client given more than once".to_string());
                }
                client = Some(PathBuf::from(value_for("--client", index)?));
                index += 2;
                continue;
            }
            "--poll-ms" => {
                if poll_ms.is_some() {
                    return Err("--poll-ms given more than once".to_string());
                }
                let value = value_for("--poll-ms", index)?;
                let parsed: u64 = value
                    .parse()
                    .map_err(|_| "invalid value for --poll-ms".to_string())?;
                if parsed < MIN_POLL_MS {
                    return Err(format!("--poll-ms must be at least {MIN_POLL_MS}"));
                }
                poll_ms = Some(parsed);
                index += 2;
                continue;
            }
            _ => return Err(format!("unknown option: {arg}")),
        }
    }

    Ok(Config {
        relay_dir: relay_dir.ok_or_else(|| "missing --relay-dir <dir>".to_string())?,
        registry: registry.ok_or_else(|| "missing --registry <path>".to_string())?,
        poll_ms: poll_ms.unwrap_or(250),
        client,
    })
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn generate_session_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:x}-{:x}", std::process::id())
}

fn default_client() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("socketkeeper-guest"));
    let mut client = exe;
    client.set_file_name("socketkeeper-ssh");
    if cfg!(windows) {
        client.set_extension("exe");
    }
    client
}

/// Atomic write: temp file in the same directory, then rename over the target.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".to_string());
    let temp = path.with_file_name(format!(
        ".{file_name}.tmp-{}-{nanos}-{sequence}",
        std::process::id()
    ));
    let result = std::fs::write(&temp, bytes).and_then(|()| std::fs::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn is_relay_file(name: &str, prefix: &str) -> bool {
    name.starts_with(prefix) && name.ends_with(".json")
}

fn is_valid_request_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_REQUEST_ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn request_id_matches_filename(path: &Path, id: &str) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("req-"))
        .and_then(|rest| rest.strip_suffix(".json"))
        .is_some_and(|stem| stem == id)
}

#[derive(Debug)]
struct SeenIds {
    set: HashSet<String>,
    order: VecDeque<String>,
    cap: usize,
}

impl Default for SeenIds {
    fn default() -> Self {
        Self::new(MAX_SEEN_IDS)
    }
}

impl SeenIds {
    fn new(cap: usize) -> Self {
        Self {
            set: HashSet::new(),
            order: VecDeque::new(),
            cap,
        }
    }

    fn contains(&self, id: &str) -> bool {
        self.set.contains(id)
    }

    fn insert(&mut self, id: String) -> bool {
        if self.cap == 0 || !self.set.insert(id.clone()) {
            return false;
        }
        self.order.push_back(id);
        while self.order.len() > self.cap {
            if let Some(evicted) = self.order.pop_front() {
                self.set.remove(&evicted);
            }
        }
        true
    }

    fn remove(&mut self, id: &str) {
        if self.set.remove(id) {
            self.order.retain(|item| item != id);
        }
    }
}

fn list_relay_files(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| is_relay_file(name, prefix))
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    paths.sort();
    paths
}

/// Creates `requests/` and `results/` and purges stale request/result files
/// from any previous session (S5).
fn prepare_relay_dir(relay_dir: &Path) {
    let _ = std::fs::create_dir_all(relay_dir.join("requests"));
    let _ = std::fs::create_dir_all(relay_dir.join("results"));
    for path in list_relay_files(&relay_dir.join("requests"), "req-") {
        let _ = std::fs::remove_file(path);
    }
    for path in list_relay_files(&relay_dir.join("results"), "res-") {
        let _ = std::fs::remove_file(path);
    }
}

fn read_guest_registry(path: &Path) -> Option<GuestRegistryFile> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Refreshes the retained guest bridge list from the registry file. Any
/// read/parse failure clears the list (fail closed): a missing registry
/// (e.g. `purge_stale()` deleted it at guest app start) means no bridge may
/// be published or executed through.
fn refresh_guest_bridges(current: &mut Vec<GuestEntry>, registry_path: &Path) {
    match read_guest_registry(registry_path) {
        Some(guest) => *current = guest.bridges,
        None => current.clear(),
    }
}

fn to_relay_registry(
    guest: &GuestRegistryFile,
    session_id: &str,
    published_at_ms: i64,
) -> RelayRegistry {
    RelayRegistry {
        version: 1,
        published_at_ms,
        bridges: guest
            .bridges
            .iter()
            .map(|bridge| RelayEntry {
                profile_id: bridge.profile_id.clone(),
                label: bridge.label.clone(),
                host: bridge.host.clone(),
                port: bridge.port,
                user: bridge.user.clone(),
                socket_path: bridge.socket_path.clone(),
                transport: "guest-relay".to_string(),
                opened_at: bridge.opened_at,
                relay_session_id: session_id.to_string(),
            })
            .collect(),
    }
}

fn truncate_output(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_string()
}

struct HeartbeatState {
    last_signature: Option<String>,
    last_published: Option<Instant>,
}

fn publish_registry_if_due(
    relay_dir: &Path,
    registry_path: &Path,
    session_id: &str,
    state: &mut HeartbeatState,
    heartbeat_interval: Duration,
) {
    let mut guest_bridges = Vec::new();
    refresh_guest_bridges(&mut guest_bridges, registry_path);
    let signature = serde_json::to_string(&guest_bridges).unwrap_or_default();
    let heartbeat_due = state
        .last_published
        .map(|published| published.elapsed() >= heartbeat_interval)
        .unwrap_or(true);
    if state.last_signature.as_deref() != Some(signature.as_str()) || heartbeat_due {
        let guest = GuestRegistryFile {
            version: 1,
            bridges: guest_bridges,
        };
        let relay = to_relay_registry(&guest, session_id, now_millis());
        if let Ok(bytes) = serde_json::to_vec_pretty(&relay) {
            if write_atomic(&relay_dir.join("registry.json"), &bytes).is_ok() {
                state.last_signature = Some(signature);
                state.last_published = Some(Instant::now());
            }
        }
    }
}

struct HeartbeatGuard {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for HeartbeatGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn spawn_heartbeat_thread(
    relay_dir: PathBuf,
    registry_path: PathBuf,
    session_id: String,
    heartbeat_interval: Duration,
    check_interval: Duration,
    stop: Arc<AtomicBool>,
) -> HeartbeatGuard {
    let mut state = HeartbeatState {
        last_signature: None,
        last_published: None,
    };
    publish_registry_if_due(
        &relay_dir,
        &registry_path,
        &session_id,
        &mut state,
        heartbeat_interval,
    );
    let thread_stop = Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        while !thread_stop.load(Ordering::Relaxed) {
            std::thread::sleep(check_interval);
            if thread_stop.load(Ordering::Relaxed) {
                break;
            }
            publish_registry_if_due(
                &relay_dir,
                &registry_path,
                &session_id,
                &mut state,
                heartbeat_interval,
            );
        }
    });
    HeartbeatGuard {
        stop,
        handle: Some(handle),
    }
}

fn serve_requests(
    relay_dir: &Path,
    session_id: &str,
    now_ms: i64,
    bridges: &[GuestEntry],
    seen: &mut SeenIds,
    executor: &dyn Executor,
) -> usize {
    let requests_dir = relay_dir.join("requests");
    let results_dir = relay_dir.join("results");
    let mut handled = 0usize;

    for path in list_relay_files(&requests_dir, "req-") {
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                if std::fs::remove_file(&path).is_ok() {
                    println!(
                        "socketkeeper-guest: removed unreadable request file {}",
                        path.display()
                    );
                }
                continue;
            }
        };
        let request: RelayRequest = match serde_json::from_slice(&bytes) {
            Ok(request) => request,
            Err(_) => {
                if std::fs::remove_file(&path).is_ok() {
                    println!(
                        "socketkeeper-guest: removed malformed request file {}",
                        path.display()
                    );
                }
                continue;
            }
        };

        if !is_valid_request_id(&request.id) || !request_id_matches_filename(&path, &request.id) {
            println!(
                "socketkeeper-guest: rejecting invalid request file {}",
                path.display()
            );
            let _ = std::fs::remove_file(&path);
            continue;
        }

        if request.expires_at_ms <= now_ms {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        if request.session_id != session_id {
            continue;
        }
        if seen.contains(&request.id) {
            continue;
        }

        let result = match bridges.iter().find(|b| b.profile_id == request.profile_id) {
            None => RelayResult {
                id: request.id.clone(),
                exit_code: None,
                stdout: None,
                stderr: None,
                error: Some(BRIDGE_CLOSED_ERROR.to_string()),
            },
            Some(bridge) => {
                let timeout_seconds = clamp_timeout_seconds(request.timeout_seconds);
                let output =
                    executor.execute(&bridge.socket_path, &request.command, timeout_seconds);
                if output.timed_out {
                    RelayResult {
                        id: request.id.clone(),
                        exit_code: None,
                        stdout: None,
                        stderr: None,
                        error: Some(COMMAND_TIMED_OUT_ERROR.to_string()),
                    }
                } else {
                    RelayResult {
                        id: request.id.clone(),
                        exit_code: Some(output.exit_code),
                        stdout: Some(truncate_output(&output.stdout, MAX_OUTPUT_BYTES)),
                        stderr: Some(truncate_output(&output.stderr, MAX_OUTPUT_BYTES)),
                        error: None,
                    }
                }
            }
        };

        let result_path = results_dir.join(format!("res-{}.json", request.id));
        match serde_json::to_vec(&result)
            .ok()
            .and_then(|bytes| write_atomic(&result_path, &bytes).ok())
        {
            Some(()) => {
                seen.insert(request.id.clone());
                let _ = std::fs::remove_file(&path);
                handled += 1;
                println!("socketkeeper-guest: served request {}", request.id);
            }
            None => {
                seen.remove(&request.id);
                let _ = std::fs::remove_file(&path);
                println!(
                    "socketkeeper-guest: could not write result for request {}",
                    request.id
                );
            }
        }
    }
    handled
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{USAGE}");
        return;
    }
    let config = match parse_args(&args) {
        Ok(config) => config,
        Err(message) => {
            eprintln!("socketkeeper-guest: {message}");
            eprint!("{USAGE}");
            std::process::exit(1);
        }
    };

    prepare_relay_dir(&config.relay_dir);
    let session_id = generate_session_id();
    let executor = ClientExecutor {
        client: config.client.clone().unwrap_or_else(default_client),
    };
    println!(
        "socketkeeper-guest: session {session_id} watching {} (poll {} ms)",
        config.relay_dir.display(),
        config.poll_ms
    );

    let stop_heartbeat = Arc::new(AtomicBool::new(false));
    let _heartbeat = spawn_heartbeat_thread(
        config.relay_dir.clone(),
        config.registry.clone(),
        session_id.clone(),
        HEARTBEAT,
        Duration::from_millis(config.poll_ms.min(500)),
        stop_heartbeat,
    );

    let mut guest_bridges: Vec<GuestEntry> = Vec::new();
    let mut seen = SeenIds::new(MAX_SEEN_IDS);

    loop {
        refresh_guest_bridges(&mut guest_bridges, &config.registry);
        serve_requests(
            &config.relay_dir,
            &session_id,
            now_millis(),
            &guest_bridges,
            &mut seen,
            &executor,
        );
        std::thread::sleep(Duration::from_millis(config.poll_ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct FakeExecutor {
        calls: AtomicUsize,
        last_timeout: AtomicU64,
        output: ExecOutput,
    }

    impl FakeExecutor {
        fn new(output: ExecOutput) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                last_timeout: AtomicU64::new(0),
                output,
            }
        }
        fn call_count(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
        fn last_timeout_seconds(&self) -> u64 {
            self.last_timeout.load(Ordering::SeqCst)
        }
    }

    impl Executor for FakeExecutor {
        fn execute(&self, _endpoint: &str, _command: &str, timeout_seconds: u64) -> ExecOutput {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.last_timeout.store(timeout_seconds, Ordering::SeqCst);
            self.output.clone()
        }
    }

    fn temp_relay_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "socketkeeper-guest-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(dir.join("requests")).expect("requests dir");
        fs::create_dir_all(dir.join("results")).expect("results dir");
        dir
    }

    fn guest_entry(profile_id: &str) -> GuestEntry {
        GuestEntry {
            profile_id: profile_id.to_string(),
            label: "Example".to_string(),
            host: "example.test".to_string(),
            port: 22,
            user: "deploy".to_string(),
            socket_path: r"\\.\pipe\socketkeeper-abc".to_string(),
            transport: Some("russh".to_string()),
            opened_at: 42,
        }
    }

    fn write_request(dir: &Path, id: &str, session_id: &str, profile_id: &str, expires_at_ms: i64) {
        write_request_with_timeout(dir, id, id, session_id, profile_id, 10, expires_at_ms);
    }

    fn write_request_with_timeout(
        dir: &Path,
        file_id: &str,
        request_id: &str,
        session_id: &str,
        profile_id: &str,
        timeout_seconds: u64,
        expires_at_ms: i64,
    ) {
        let request = RelayRequest {
            id: request_id.to_string(),
            session_id: session_id.to_string(),
            profile_id: profile_id.to_string(),
            command: "echo hello".to_string(),
            timeout_seconds,
            expires_at_ms,
        };
        let text = serde_json::to_string(&request).expect("request json");
        fs::write(
            dir.join("requests").join(format!("req-{file_id}.json")),
            text,
        )
        .expect("write request");
    }

    fn read_result(dir: &Path, id: &str) -> serde_json::Value {
        let text = fs::read_to_string(dir.join("results").join(format!("res-{id}.json")))
            .expect("result file");
        serde_json::from_str(&text).expect("result json")
    }

    #[test]
    fn registry_mapping_adds_transport_and_session() {
        let guest = GuestRegistryFile {
            version: 1,
            bridges: vec![guest_entry("p1")],
        };
        let relay = to_relay_registry(&guest, "sess-1", 999);
        assert_eq!(relay.version, 1);
        assert_eq!(relay.published_at_ms, 999);
        assert_eq!(relay.bridges.len(), 1);
        let bridge = &relay.bridges[0];
        assert_eq!(bridge.profile_id, "p1");
        assert_eq!(bridge.transport, "guest-relay");
        assert_eq!(bridge.relay_session_id, "sess-1");
        assert_eq!(bridge.socket_path, guest.bridges[0].socket_path);
        assert_eq!(bridge.opened_at, 42);
    }

    #[test]
    fn expired_request_deleted_unexecuted() {
        let dir = temp_relay_dir("expired");
        write_request(&dir, "r1", "sess-1", "p1", 1_000);
        let fake = FakeExecutor::new(ExecOutput {
            exit_code: 0,
            stdout: "out".to_string(),
            stderr: String::new(),
            timed_out: false,
        });
        let mut seen = SeenIds::default();
        serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );
        assert!(!dir.join("requests/req-r1.json").exists());
        assert!(!dir.join("results/res-r1.json").exists());
        assert_eq!(fake.call_count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_session_request_left_untouched() {
        let dir = temp_relay_dir("wrong-session");
        write_request(&dir, "r2", "other-session", "p1", 9_999_999);
        let fake = FakeExecutor::new(ExecOutput {
            exit_code: 0,
            stdout: "out".to_string(),
            stderr: String::new(),
            timed_out: false,
        });
        let mut seen = SeenIds::default();
        serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );
        assert!(dir.join("requests/req-r2.json").exists());
        assert!(!dir.join("results/res-r2.json").exists());
        assert_eq!(fake.call_count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_id_executed_once() {
        let dir = temp_relay_dir("duplicate");
        let fake = FakeExecutor::new(ExecOutput {
            exit_code: 0,
            stdout: "out".to_string(),
            stderr: String::new(),
            timed_out: false,
        });
        let mut seen = SeenIds::default();
        write_request(&dir, "r3", "sess-1", "p1", 9_999_999);
        serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );
        write_request(&dir, "r3", "sess-1", "p1", 9_999_999);
        serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );
        assert_eq!(fake.call_count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn happy_path_writes_result_and_deletes_request() {
        let dir = temp_relay_dir("happy");
        write_request(&dir, "r4", "sess-1", "p1", 9_999_999);
        let fake = FakeExecutor::new(ExecOutput {
            exit_code: 3,
            stdout: "out".to_string(),
            stderr: "err".to_string(),
            timed_out: false,
        });
        let mut seen = SeenIds::default();
        serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );
        let result = read_result(&dir, "r4");
        assert_eq!(result["id"], "r4");
        assert_eq!(result["exitCode"], 3);
        assert_eq!(result["stdout"], "out");
        assert_eq!(result["stderr"], "err");
        assert!(result.get("error").is_none());
        assert!(!dir.join("requests/req-r4.json").exists());
        assert_eq!(fake.call_count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bridge_absent_yields_fixed_error_result() {
        let dir = temp_relay_dir("absent");
        write_request(&dir, "r5", "sess-1", "missing", 9_999_999);
        let fake = FakeExecutor::new(ExecOutput {
            exit_code: 0,
            stdout: "out".to_string(),
            stderr: String::new(),
            timed_out: false,
        });
        let mut seen = SeenIds::default();
        serve_requests(&dir, "sess-1", 2_000, &[], &mut seen, &fake);
        let result = read_result(&dir, "r5");
        assert_eq!(result["id"], "r5");
        assert_eq!(
            result["error"],
            "The bridge is closed in the guest. Ask the human to reopen it in Socketkeeper."
        );
        assert!(result.get("exitCode").is_none());
        assert!(!dir.join("requests/req-r5.json").exists());
        assert_eq!(fake.call_count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn disappearing_guest_registry_fails_closed() {
        let dir = temp_relay_dir("revocation");
        let registry_path = dir.join("bridges.json");
        let guest = GuestRegistryFile {
            version: 1,
            bridges: vec![guest_entry("p1")],
        };
        fs::write(
            &registry_path,
            serde_json::to_string(&guest).expect("guest registry json"),
        )
        .expect("write guest registry");

        let fake = FakeExecutor::new(ExecOutput {
            exit_code: 0,
            stdout: "out".to_string(),
            stderr: String::new(),
            timed_out: false,
        });
        let mut seen = SeenIds::default();
        let mut bridges: Vec<GuestEntry> = Vec::new();

        // Successful read populates the list and a request executes.
        refresh_guest_bridges(&mut bridges, &registry_path);
        assert_eq!(bridges.len(), 1);
        write_request(&dir, "r6", "sess-1", "p1", 9_999_999);
        serve_requests(&dir, "sess-1", 2_000, &bridges, &mut seen, &fake);
        assert_eq!(fake.call_count(), 1);
        assert_eq!(read_result(&dir, "r6")["exitCode"], 0);

        // The guest registry disappears (e.g. purged at guest app start):
        // the retained list must clear immediately, no grace window.
        fs::remove_file(&registry_path).expect("remove guest registry");
        refresh_guest_bridges(&mut bridges, &registry_path);
        assert!(
            bridges.is_empty(),
            "missing guest registry must fail closed with no bridges"
        );

        write_request(&dir, "r7", "sess-1", "p1", 9_999_999);
        serve_requests(&dir, "sess-1", 2_000, &bridges, &mut seen, &fake);
        assert_eq!(
            fake.call_count(),
            1,
            "no client call once the registry is gone"
        );
        let result = read_result(&dir, "r7");
        assert_eq!(
            result["error"],
            "The bridge is closed in the guest. Ask the human to reopen it in Socketkeeper."
        );
        assert!(result.get("exitCode").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncate_output_respects_byte_bound_at_char_boundary() {
        // 'é' is two bytes; 3 copies = 6 bytes, bound 5 must cut to 4 bytes.
        let truncated = truncate_output("ééé", 5);
        assert!(truncated.len() <= 5);
        assert_eq!(truncated, "éé");
        assert_eq!(truncate_output("abc", 3), "abc");
    }

    #[test]
    fn invalid_and_traversal_request_ids_rejected() {
        let dir = temp_relay_dir("traversal");
        let long_id = "a".repeat(129);
        let bad_ids = [
            ("", "empty"),
            (long_id.as_str(), "toolong"),
            ("../escape", "dotdot"),
            ("sub/dir", "slash"),
            ("sub\\dir", "backslash"),
            ("dot.id", "dot"),
            ("space id", "space"),
        ];

        for (bad_id, file_tag) in bad_ids {
            write_request_with_timeout(&dir, file_tag, bad_id, "sess-1", "p1", 10, 9_999_999);
        }

        let fake = FakeExecutor::new(ExecOutput {
            exit_code: 0,
            stdout: "out".to_string(),
            stderr: String::new(),
            timed_out: false,
        });
        let mut seen = SeenIds::default();
        let handled = serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );

        assert_eq!(handled, 0);
        assert_eq!(fake.call_count(), 0);
        assert_eq!(
            fs::read_dir(dir.join("requests")).unwrap().count(),
            0,
            "invalid request files must be deleted"
        );
        assert_eq!(
            fs::read_dir(dir.join("results")).unwrap().count(),
            0,
            "no result files may be written for invalid request ids"
        );
        assert!(!dir.join("res-escape.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mismatched_filename_vs_request_id_rejected() {
        let dir = temp_relay_dir("mismatch");
        write_request_with_timeout(
            &dir,
            "actual_file",
            "different_id",
            "sess-1",
            "p1",
            10,
            9_999_999,
        );
        let fake = FakeExecutor::new(ExecOutput {
            exit_code: 0,
            stdout: "out".to_string(),
            stderr: String::new(),
            timed_out: false,
        });
        let mut seen = SeenIds::default();
        let handled = serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );

        assert_eq!(handled, 0);
        assert_eq!(fake.call_count(), 0);
        assert!(!dir.join("requests/req-actual_file.json").exists());
        assert!(!dir.join("results/res-actual_file.json").exists());
        assert!(!dir.join("results/res-different_id.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn timeout_seconds_u64_max_and_zero_clamped_without_panic() {
        let dir = temp_relay_dir("timeout-clamp");
        let fake = FakeExecutor::new(ExecOutput {
            exit_code: 0,
            stdout: "ok".to_string(),
            stderr: String::new(),
            timed_out: false,
        });
        let mut seen = SeenIds::default();

        write_request_with_timeout(&dir, "tmax", "tmax", "sess-1", "p1", u64::MAX, 9_999_999);
        serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );
        assert_eq!(fake.last_timeout_seconds(), MAX_TIMEOUT_SECONDS);

        write_request_with_timeout(&dir, "tzero", "tzero", "sess-1", "p1", 0, 9_999_999);
        serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );
        assert_eq!(fake.last_timeout_seconds(), MIN_TIMEOUT_SECONDS);

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn client_executor_clamps_u64_max_timeout_without_panic() {
        let executor = ClientExecutor {
            client: PathBuf::from("true"),
        };
        let output = executor.execute(r"\\.\pipe\ignored", "echo ok", u64::MAX);
        assert_eq!(output.exit_code, 0);
        assert!(!output.timed_out);
    }

    #[test]
    fn parse_args_rejects_poll_ms_below_minimum_and_duplicates() {
        let base = |poll: &str| -> Vec<String> {
            vec![
                "--relay-dir".into(),
                "/tmp/relay".into(),
                "--registry".into(),
                "/tmp/bridges.json".into(),
                "--poll-ms".into(),
                poll.into(),
            ]
        };

        assert!(parse_args(&base("0")).is_err());
        assert!(parse_args(&base("49")).is_err());
        let ok = parse_args(&base("50")).expect("50ms should be accepted");
        assert_eq!(ok.poll_ms, 50);

        let mut dup = base("100");
        dup.push("--poll-ms".into());
        dup.push("200".into());
        assert!(parse_args(&dup).is_err());

        let mut unknown = base("100");
        unknown.push("--bogus".into());
        assert!(parse_args(&unknown).is_err());
    }

    #[test]
    fn timeout_reported_as_error_not_exit_code_one() {
        let dir = temp_relay_dir("timeout-error");
        write_request(&dir, "r_timeout", "sess-1", "p1", 9_999_999);
        let fake = FakeExecutor::new(ExecOutput {
            exit_code: 1,
            stdout: String::new(),
            stderr: String::new(),
            timed_out: true,
        });
        let mut seen = SeenIds::default();
        let handled = serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );

        assert_eq!(handled, 1);
        let result = read_result(&dir, "r_timeout");
        assert_eq!(result["id"], "r_timeout");
        assert_eq!(result["error"], COMMAND_TIMED_OUT_ERROR);
        assert!(result.get("exitCode").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn client_executor_marks_timed_out_child() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_relay_dir("exec-timeout");
        let script = dir.join("slow-client.sh");
        fs::write(&script, "#!/bin/sh\nsleep 5\n").expect("write script");
        let mut perms = fs::metadata(&script).expect("metadata").permissions();
        perms.set_mode(0o700);
        fs::set_permissions(&script, perms).expect("chmod");

        let executor = ClientExecutor { client: script };
        let output = executor.execute("pipe", "sleep", 1);
        assert!(output.timed_out);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn seen_ids_bounded_and_evicts_oldest() {
        let mut seen = SeenIds::new(3);
        assert!(seen.insert("a".to_string()));
        assert!(seen.insert("b".to_string()));
        assert!(seen.insert("c".to_string()));
        assert!(seen.contains("a"));

        // Inserting a 4th id must evict "a".
        assert!(seen.insert("d".to_string()));
        assert!(!seen.contains("a"));
        assert!(seen.contains("b"));
        assert!(seen.contains("c"));
        assert!(seen.contains("d"));
        assert_eq!(seen.set.len(), 3);
        assert_eq!(seen.order.len(), 3);
        assert_eq!(MAX_SEEN_IDS, 1024);
    }

    #[test]
    fn malformed_request_file_is_removed() {
        let dir = temp_relay_dir("malformed");
        let bad_path = dir.join("requests/req-bad.json");
        fs::write(&bad_path, "{not valid json").expect("write malformed");

        let fake = FakeExecutor::new(ExecOutput {
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
            timed_out: false,
        });
        let mut seen = SeenIds::default();
        let handled = serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );

        assert_eq!(handled, 0);
        assert_eq!(fake.call_count(), 0);
        assert!(!bad_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_failure_does_not_poison_seen_and_cleans_up_request() {
        let dir = temp_relay_dir("write-fail");
        // Replace results/ directory with a regular file so write_atomic fails.
        fs::remove_dir_all(dir.join("results")).expect("remove results dir");
        fs::write(dir.join("results"), b"not a directory").expect("write blocking file");

        write_request(&dir, "r_fail", "sess-1", "p1", 9_999_999);
        let fake = FakeExecutor::new(ExecOutput {
            exit_code: 0,
            stdout: "ok".to_string(),
            stderr: String::new(),
            timed_out: false,
        });
        let mut seen = SeenIds::default();
        let handled = serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );

        assert_eq!(handled, 0);
        assert!(!seen.contains("r_fail"));
        assert!(!dir.join("requests/req-r_fail.json").exists());

        // Restore results/ and confirm the same id is accepted rather than poisoned.
        fs::remove_file(dir.join("results")).expect("remove blocking file");
        fs::create_dir_all(dir.join("results")).expect("restore results dir");
        write_request(&dir, "r_fail", "sess-1", "p1", 9_999_999);
        let handled_retry = serve_requests(
            &dir,
            "sess-1",
            2_000,
            &[guest_entry("p1")],
            &mut seen,
            &fake,
        );
        assert_eq!(handled_retry, 1);
        assert_eq!(read_result(&dir, "r_fail")["exitCode"], 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn heartbeat_keeps_publishing_independently() {
        let dir = temp_relay_dir("heartbeat");
        let registry_path = dir.join("bridges.json");
        let guest = GuestRegistryFile {
            version: 1,
            bridges: vec![guest_entry("p1")],
        };
        fs::write(
            &registry_path,
            serde_json::to_string(&guest).expect("guest registry json"),
        )
        .expect("write guest registry");

        let stop = Arc::new(AtomicBool::new(false));
        let guard = spawn_heartbeat_thread(
            dir.clone(),
            registry_path.clone(),
            "sess-hb".to_string(),
            Duration::from_millis(60),
            Duration::from_millis(20),
            stop,
        );

        let read_published_at = || -> i64 {
            let text = fs::read_to_string(dir.join("registry.json")).expect("relay registry");
            let value: serde_json::Value = serde_json::from_str(&text).expect("json");
            value["publishedAtMs"].as_i64().expect("publishedAtMs")
        };

        let first = read_published_at();
        std::thread::sleep(Duration::from_millis(180));
        let second = read_published_at();
        assert!(
            second > first,
            "expected heartbeat to refresh publishedAtMs ({first} -> {second})"
        );

        drop(guard);
        let _ = fs::remove_dir_all(&dir);
    }
}
