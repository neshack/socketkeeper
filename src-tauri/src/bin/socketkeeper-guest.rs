//! `socketkeeper-guest`: manual, portable watcher launched inside the
//! Windows guest. Publishes a relay registry and serves requests through the
//! already-open bridge via the local `socketkeeper-ssh` client. It never
//! reads the vault and never receives a secret.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const BRIDGE_CLOSED_ERROR: &str =
    "The bridge is closed in the guest. Ask the human to reopen it in Socketkeeper.";
const MAX_OUTPUT_BYTES: usize = 100_000;
const HEARTBEAT: Duration = Duration::from_secs(2);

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
}

trait Executor {
    fn execute(&self, endpoint: &str, command: &str, timeout_seconds: u64) -> ExecOutput;
}

struct ClientExecutor {
    client: PathBuf,
}

impl Executor for ClientExecutor {
    fn execute(&self, endpoint: &str, command: &str, timeout_seconds: u64) -> ExecOutput {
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

        let deadline = Instant::now() + Duration::from_secs(timeout_seconds);
        let exit_code = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.code().unwrap_or(-1),
                Ok(None) => {
                    if Instant::now() >= deadline {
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
    let mut poll_ms: u64 = 250;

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
                let value = value_for("--poll-ms", index)?;
                poll_ms = value
                    .parse()
                    .map_err(|_| "invalid value for --poll-ms".to_string())?;
                index += 2;
                continue;
            }
            _ if arg.starts_with("--") => return Err(format!("unknown option: {arg}")),
            _ => return Err(format!("unknown option: {arg}")),
        }
    }

    Ok(Config {
        relay_dir: relay_dir.ok_or_else(|| "missing --relay-dir <dir>".to_string())?,
        registry: registry.ok_or_else(|| "missing --registry <path>".to_string())?,
        poll_ms,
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
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".to_string());
    let temp = path.with_file_name(format!(".{file_name}.tmp-{}-{nanos}", std::process::id()));
    let result = std::fs::write(&temp, bytes).and_then(|()| std::fs::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn is_relay_file(name: &str, prefix: &str) -> bool {
    name.starts_with(prefix) && name.ends_with(".json")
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

fn serve_requests(
    relay_dir: &Path,
    session_id: &str,
    now_ms: i64,
    bridges: &[GuestEntry],
    seen: &mut HashSet<String>,
    executor: &dyn Executor,
) -> usize {
    let requests_dir = relay_dir.join("requests");
    let results_dir = relay_dir.join("results");
    let mut handled = 0usize;

    for path in list_relay_files(&requests_dir, "req-") {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(_) => continue,
        };
        let request: RelayRequest = match serde_json::from_str(&text) {
            Ok(request) => request,
            Err(_) => {
                println!("socketkeeper-guest: skipping unreadable request file");
                continue;
            }
        };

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
        seen.insert(request.id.clone());

        let result = match bridges.iter().find(|b| b.profile_id == request.profile_id) {
            None => RelayResult {
                id: request.id.clone(),
                exit_code: None,
                stdout: None,
                stderr: None,
                error: Some(BRIDGE_CLOSED_ERROR.to_string()),
            },
            Some(bridge) => {
                let output = executor.execute(
                    &bridge.socket_path,
                    &request.command,
                    request.timeout_seconds,
                );
                RelayResult {
                    id: request.id.clone(),
                    exit_code: Some(output.exit_code),
                    stdout: Some(truncate_output(&output.stdout, MAX_OUTPUT_BYTES)),
                    stderr: Some(truncate_output(&output.stderr, MAX_OUTPUT_BYTES)),
                    error: None,
                }
            }
        };

        let result_path = results_dir.join(format!("res-{}.json", request.id));
        match serde_json::to_vec(&result)
            .ok()
            .and_then(|bytes| write_atomic(&result_path, &bytes).ok())
        {
            Some(()) => {
                let _ = std::fs::remove_file(&path);
                handled += 1;
                println!("socketkeeper-guest: served request {}", request.id);
            }
            None => {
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

    let mut guest_bridges: Vec<GuestEntry> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut last_signature: Option<String> = None;
    let mut last_published: Option<Instant> = None;

    loop {
        refresh_guest_bridges(&mut guest_bridges, &config.registry);

        let signature = serde_json::to_string(&guest_bridges).unwrap_or_default();
        let heartbeat_due = last_published
            .map(|published| published.elapsed() >= HEARTBEAT)
            .unwrap_or(true);
        if last_signature.as_deref() != Some(signature.as_str()) || heartbeat_due {
            let guest = GuestRegistryFile {
                version: 1,
                bridges: guest_bridges.clone(),
            };
            let relay = to_relay_registry(&guest, &session_id, now_millis());
            if let Some(bytes) = serde_json::to_vec_pretty(&relay).ok() {
                if write_atomic(&config.relay_dir.join("registry.json"), &bytes).is_ok() {
                    last_signature = Some(signature);
                    last_published = Some(Instant::now());
                }
            }
        }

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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct FakeExecutor {
        calls: AtomicUsize,
        output: ExecOutput,
    }

    impl FakeExecutor {
        fn new(output: ExecOutput) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                output,
            }
        }
        fn call_count(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl Executor for FakeExecutor {
        fn execute(&self, _endpoint: &str, _command: &str, _timeout_seconds: u64) -> ExecOutput {
            self.calls.fetch_add(1, Ordering::SeqCst);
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
        let request = RelayRequest {
            id: id.to_string(),
            session_id: session_id.to_string(),
            profile_id: profile_id.to_string(),
            command: "echo hello".to_string(),
            timeout_seconds: 10,
            expires_at_ms,
        };
        let text = serde_json::to_string(&request).expect("request json");
        fs::write(dir.join("requests").join(format!("req-{id}.json")), text)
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
        });
        let mut seen = HashSet::new();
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
        });
        let mut seen = HashSet::new();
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
        });
        let mut seen = HashSet::new();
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
        });
        let mut seen = HashSet::new();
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
        });
        let mut seen = HashSet::new();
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
        });
        let mut seen = HashSet::new();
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
}
