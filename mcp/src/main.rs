//! MCP server for Socketkeeper.
//!
//! This process is deliberately ignorant of the vault. It reads a small,
//! non-secret registry that the app publishes whenever a bridge opens or
//! closes, and it can only *use* a bridge the human already granted. It has no
//! tool that opens one, because granting access is the human's decision.

use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{json, Value};

const PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_CAPTURE: u64 = 100_000;
const DEFAULT_TIMEOUT_SECS: u64 = 30;
const MAX_TIMEOUT_SECS: u64 = 120;
/// Bounded wait for a russh bridge liveness ping (`--ping`). A bridge that
/// cannot answer its own endpoint within this window is reported closed.
const PING_TIMEOUT_SECS: u64 = 3;
/// A relay registry is live only when the guest watcher published it within
/// this window. The watcher heartbeats at most every 2s, so anything older
/// means the guest side is gone and its bridges must not be offered.
const RELAY_FRESHNESS_MS: i64 = 10_000;
/// Extra lifetime granted to a relay request beyond the command timeout, so
/// a slow shared folder does not expire a request the guest is running.
const RELAY_REQUEST_GRACE_SECS: u64 = 10;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistryEntry {
    profile_id: String,
    label: String,
    host: String,
    port: u16,
    user: String,
    socket_path: String,
    /// Which transport serves this bridge. Absent on entries written by
    /// older builds (and on the Unix OpenSSH mux): a missing transport is
    /// the mux path, exactly as the app's `RegistryEntry` documents.
    #[serde(default)]
    transport: Option<String>,
    /// Guest-relay only: the watcher session that published this bridge.
    /// Requests addressed to any other session are ignored by the watcher.
    #[serde(default)]
    relay_session_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Registry {
    /// When the relay watcher last published `registry.json` (epoch ms).
    /// Absent on the app's local registry; relay freshness is judged by it.
    #[serde(default)]
    published_at_ms: Option<i64>,
    #[serde(default)]
    bridges: Vec<RegistryEntry>,
}

pub struct Context {
    registry_path: PathBuf,
    ssh: Option<PathBuf>,
    client: Option<PathBuf>,
    relay_dir: Option<PathBuf>,
}

impl Context {
    pub fn new(registry_path: PathBuf, ssh: PathBuf, relay_dir: Option<PathBuf>) -> Self {
        Self {
            registry_path,
            ssh: Some(ssh),
            client: None,
            relay_dir,
        }
    }

    fn from_env() -> Self {
        let registry = default_registry_path();
        let ssh = std::env::var_os("SOCKETKEEPER_SSH")
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .or_else(default_ssh);
        let (client, _exists) = resolve_client_binary();
        let relay_dir = relay_dir_from_env(std::env::var("SOCKETKEEPER_RELAY_DIR").ok().as_deref());
        Self {
            registry_path: registry,
            ssh,
            client: Some(client),
            relay_dir,
        }
    }

    /// The `socketkeeper-ssh` client that speaks to a russh bridge endpoint.
    /// Returns the resolved path and whether it currently exists as a regular file.
    fn client_binary(&self) -> (PathBuf, bool) {
        match &self.client {
            Some(path) => (path.clone(), path.is_file()),
            None => resolve_client_binary(),
        }
    }

    /// The ssh that can use a control socket. On Windows that is the MSYS
    /// OpenSSH from Git for Windows; see `default_ssh`.
    fn ssh(&self) -> Result<&Path, String> {
        self.ssh.as_deref().ok_or_else(|| {
            "Git for Windows is required on Windows: only its ssh supports ControlMaster. \
             Install it from git-scm.com or set SOCKETKEEPER_SSH."
                .to_string()
        })
    }
}

/// Registry location precedence: an explicit `SOCKETKEEPER_REGISTRY` wins,
/// then a portable `SOCKETKEEPER_DATA_DIR`, then the platform default.
/// The data-dir value is used as-is (never trimmed) when it is non-empty
/// after trimming — exactly the app side's rule in
/// `src-tauri/src/lib.rs::data_dir_from_env`, so both processes agree on
/// where `bridges.json` lives.
fn resolve_registry_path(
    registry_override: Option<&str>,
    data_dir_override: Option<&str>,
    platform_default: &Path,
) -> PathBuf {
    if let Some(value) = registry_override {
        if !value.trim().is_empty() {
            return PathBuf::from(value);
        }
    }
    if let Some(value) = data_dir_override {
        if !value.trim().is_empty() {
            return PathBuf::from(value).join("bridges.json");
        }
    }
    platform_default.to_path_buf()
}

/// The shared relay directory from an env value: `Some` only when the value
/// is non-empty after trimming, and then used exactly as-is.
fn relay_dir_from_env(value: Option<&str>) -> Option<PathBuf> {
    match value {
        Some(value) if !value.trim().is_empty() => Some(PathBuf::from(value)),
        _ => None,
    }
}

/// A relay registry counts as live only when it was published within
/// `RELAY_FRESHNESS_MS` of `now_ms`.
fn is_relay_registry_fresh(published_at_ms: Option<i64>, now_ms: i64) -> bool {
    published_at_ms.is_some_and(|published| {
        published >= now_ms.saturating_sub(RELAY_FRESHNESS_MS)
            && published <= now_ms.saturating_add(RELAY_FRESHNESS_MS)
    })
}

fn default_registry_path() -> PathBuf {
    resolve_registry_path(
        std::env::var("SOCKETKEEPER_REGISTRY").ok().as_deref(),
        std::env::var("SOCKETKEEPER_DATA_DIR").ok().as_deref(),
        &platform_default_registry_path(),
    )
}

/// Matches Tauri's app data directory on each platform, so the MCP reads the
/// same registry the app publishes.
fn platform_default_registry_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("com.socketkeeper.app")
            .join("bridges.json")
    }
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_default();
        base.join("com.socketkeeper.app").join("bridges.json")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join(".local").join("share"))
            })
            .unwrap_or_default();
        base.join("com.socketkeeper.app").join("bridges.json")
    }
}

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
    ssh_candidates(find_on_path("git.exe"))
        .into_iter()
        .find(|path| path.is_file())
}

/// The MSYS ssh inside a Git for Windows install, most specific location
/// first. Kept in sync with the app's resolver in `src-tauri/src/bridge.rs`.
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

/// Finds the `socketkeeper-ssh` client binary: the `SOCKETKEEPER_CLIENT`
/// override first, then beside this executable, then the workspace build
/// outputs. The first candidate that exists wins. Mirrors the app's
/// `resolve_mcp_binary` in `src-tauri/src/commands.rs`.
fn resolve_client_binary() -> (PathBuf, bool) {
    let env_override = std::env::var_os("SOCKETKEEPER_CLIENT")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty());
    let current_exe = std::env::current_exe().ok();
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf);
    resolve_client_binary_from(env_override, current_exe, workspace_root)
}

fn resolve_client_binary_from(
    env_override: Option<PathBuf>,
    current_exe: Option<PathBuf>,
    workspace_root: Option<PathBuf>,
) -> (PathBuf, bool) {
    let binary = format!("socketkeeper-ssh{}", std::env::consts::EXE_SUFFIX);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(path) = env_override {
        if !path.as_os_str().is_empty() {
            candidates.push(path);
        }
    }
    if let Some(exe) = current_exe {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(&binary));
        }
    }
    if let Some(workspace) = workspace_root {
        candidates.push(
            workspace
                .join("src-tauri")
                .join("target")
                .join("release")
                .join(&binary),
        );
        candidates.push(
            workspace
                .join("src-tauri")
                .join("target")
                .join("debug")
                .join(&binary),
        );
    }
    for candidate in &candidates {
        if candidate.is_file() {
            return (candidate.clone(), true);
        }
    }
    let fallback = candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from(&binary));
    (fallback, false)
}

/// A GUI-spawned console program must not flash a console window.
#[cfg(windows)]
fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_command: &mut Command) {}

fn main() {
    let context = Context::from_env();
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_line(&line, &context) {
            // stdout carries JSON-RPC and nothing else.
            let _ = writeln!(stdout, "{response}");
            let _ = stdout.flush();
        }
    }
}

/// Handles one JSON-RPC line. Returns `None` for notifications, which take no
/// response.
pub fn handle_line(line: &str, context: &Context) -> Option<Value> {
    let message: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => {
            return Some(error_response(Value::Null, -32700, "invalid JSON"));
        }
    };

    let id = message.get("id").cloned();
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    // A request without an id is a notification: act, never answer.
    let id = id?;

    let result = match method.as_str() {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "socketkeeper", "version": env!("CARGO_PKG_VERSION") }
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => call_tool(&message["params"], context),
        other => Err((-32601, format!("unknown method: {other}"))),
    };

    Some(match result {
        Ok(value) => json!({ "jsonrpc": "2.0", "id": id, "result": value }),
        Err((code, message)) => error_response(id, code, &message),
    })
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "list_bridges",
            "description": "List the bridges the human has opened in Socketkeeper and that are currently live. This server cannot open a bridge; only the human can.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "run_command",
            "description": "Run one command on a server, over a bridge the human already opened. Returns the exit code, stdout and stderr.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "profile": {
                        "type": "string",
                        "description": "Label or id of a bridge returned by list_bridges."
                    },
                    "command": {
                        "type": "string",
                        "description": "Command to run on the remote server."
                    },
                    "timeout_seconds": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_TIMEOUT_SECS,
                        "description": "How long to wait before giving up. Defaults to 30."
                    }
                },
                "required": ["profile", "command"],
                "additionalProperties": false
            }
        }
    ])
}

fn call_tool(params: &Value, context: &Context) -> Result<Value, (i64, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or((-32602, "missing tool name".to_string()))?;
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    match name {
        "list_bridges" => Ok(content_block(list_bridges(context), false)),
        "run_command" => {
            let result = run_command(&arguments, context);
            Ok(match result {
                Ok(text) => content_block(text, false),
                Err(message) => content_block(message, true),
            })
        }
        other => Ok(content_block(
            format!("Unknown tool: {other}. This server exposes list_bridges and run_command."),
            true,
        )),
    }
}

fn content_block(text: String, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error
    })
}

/// A bridge is served by the russh transport only when the registry says so
/// explicitly. A missing transport (older registries, Unix mux) is mux.
fn is_russh(entry: &RegistryEntry) -> bool {
    entry.transport.as_deref() == Some("russh")
}

/// OpenSSH argv for a mux bridge. Isolates OpenSSH from user config and
/// refuses any direct authentication fallback (`BatchMode=yes`,
/// `ControlMaster=no`, `PreferredAuthentications=none`) so a dead or revoked
/// control socket never falls back to keys or agent; `--` prevents a leading
/// `-` in `user` from being parsed as an option.
fn mux_argv(entry: &RegistryEntry, command: &str) -> Vec<String> {
    vec![
        "-F".to_string(),
        "/dev/null".to_string(),
        "-S".to_string(),
        entry.socket_path.clone(),
        "-p".to_string(),
        entry.port.to_string(),
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "ControlMaster=no".to_string(),
        "-o".to_string(),
        "PreferredAuthentications=none".to_string(),
        "--".to_string(),
        format!("{}@{}", entry.user, entry.host),
        command.to_string(),
    ]
}

/// The russh command argv: `socketkeeper-ssh --endpoint <pipe> --command <cmd>`.
fn russh_command_argv(entry: &RegistryEntry, command: &str) -> Vec<String> {
    vec![
        "--endpoint".to_string(),
        entry.socket_path.clone(),
        "--command".to_string(),
        command.to_string(),
    ]
}

/// The russh liveness argv: `socketkeeper-ssh --endpoint <pipe> --ping`.
fn russh_ping_argv(entry: &RegistryEntry) -> Vec<String> {
    vec![
        "--endpoint".to_string(),
        entry.socket_path.clone(),
        "--ping".to_string(),
    ]
}

/// Selects the spawn argv for a bridge by transport.
fn command_argv(entry: &RegistryEntry, command: &str) -> Vec<String> {
    if is_russh(entry) {
        russh_command_argv(entry, command)
    } else {
        mux_argv(entry, command)
    }
}

fn load_registry(context: &Context) -> Result<Registry, String> {
    let relay = context.relay_dir.as_deref().and_then(load_relay_registry);
    let now = now_millis();
    match load_local_registry(context) {
        Ok(local) => Ok(merge_relay_registry(local, relay, now)),
        Err(message) => {
            // A missing local registry can still be served by a fresh relay
            // registry; a present-but-unreadable local one keeps its error.
            if context.registry_path.exists() {
                return Err(message);
            }
            let merged = merge_relay_registry(Registry::default(), relay, now);
            if merged.bridges.is_empty() {
                Err(message)
            } else {
                Ok(merged)
            }
        }
    }
}

fn load_local_registry(context: &Context) -> Result<Registry, String> {
    let raw = fs::read(&context.registry_path).map_err(|_| {
        "No bridge is open. Open one in Socketkeeper first; this server cannot open bridges."
            .to_string()
    })?;
    serde_json::from_slice(&raw).map_err(|_| {
        "The bridge registry could not be read. Reopen the bridge in Socketkeeper.".to_string()
    })
}

/// Loads `<relay_dir>/registry.json` when present and readable. A missing
/// or unreadable relay registry simply means no relay bridges, never an
/// error: the local registry keeps working exactly as before.
fn load_relay_registry(relay_dir: &Path) -> Option<Registry> {
    let raw = fs::read(relay_dir.join("registry.json")).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Merges a fresh relay registry's bridges into the local one. A stale or
/// absent relay registry contributes nothing (fail closed).
fn merge_relay_registry(mut local: Registry, relay: Option<Registry>, now_ms: i64) -> Registry {
    if let Some(relay) = relay {
        if is_relay_registry_fresh(relay.published_at_ms, now_ms) {
            local.published_at_ms = relay.published_at_ms;
            local.bridges.extend(relay.bridges);
        }
    }
    local
}

/// A bridge is served by the guest relay only when the relay registry says
/// so explicitly.
fn is_guest_relay(entry: &RegistryEntry) -> bool {
    entry.transport.as_deref() == Some("guest-relay")
}

const COMMAND_LOG_FILE: &str = "command-log.jsonl";
const MAX_COMMAND_CHARS: usize = 500;

/// The audit log beside the registry: the same `command-log.jsonl` the app
/// reads for its activity panel.
fn command_log_path(context: &Context) -> PathBuf {
    match context.registry_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(COMMAND_LOG_FILE),
        _ => PathBuf::from(COMMAND_LOG_FILE),
    }
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Best-effort audit append for one finished mux `run_command`. Russh
/// entries are recorded server-side by the app, so they never pass through
/// here (recording them again would duplicate the trail).
fn append_command_log(
    context: &Context,
    bridge: &RegistryEntry,
    command: &str,
    exit_code: i64,
    duration_ms: i64,
) {
    append_command_log_at(
        &command_log_path(context),
        &bridge.profile_id,
        &bridge.label,
        command,
        exit_code,
        duration_ms,
    );
}

fn append_command_log_at(
    path: &Path,
    profile_id: &str,
    label: &str,
    command: &str,
    exit_code: i64,
    duration_ms: i64,
) {
    let truncated: String = command.chars().take(MAX_COMMAND_CHARS).collect();
    let mut line = json!({
        "ts": now_millis(),
        "profileId": profile_id,
        "label": label,
        "kind": "exec",
        "command": truncated,
        "exitCode": exit_code,
        "durationMs": duration_ms,
    })
    .to_string();
    line.push('\n');
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    // Share the app's lock file so a scoped clear in the app never races an
    // append from this process.
    let lock_path = path.with_file_name(format!(
        "{}.lock",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(COMMAND_LOG_FILE)
    ));
    let mut lock_options = fs::OpenOptions::new();
    lock_options.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        lock_options.mode(0o600);
    }
    let lock_file = lock_options.open(&lock_path).ok();
    if let Some(lock) = &lock_file {
        let _ = lock.lock();
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = options.open(path).and_then(|mut file| {
        file.write_all(line.as_bytes())?;
        file.flush()
    });
    let _ = result;
    drop(lock_file);
}

fn list_bridges(context: &Context) -> String {
    let registry = match load_registry(context) {
        Ok(registry) => registry,
        Err(message) => return message,
    };

    let published_at_ms = registry.published_at_ms;
    let mut lines = Vec::new();
    for bridge in registry.bridges {
        // A relay bridge's socketPath is a guest-local pipe name, never a
        // host path to stat; freshness of the relay publication is its
        // liveness check. A russh endpoint is likewise a pipe: live only
        // when the client binary can ping it, and a missing client skips
        // the entry instead of failing the whole list. Mux bridges keep
        // the socket existence check.
        let live = if is_guest_relay(&bridge) {
            is_relay_registry_fresh(published_at_ms, now_millis())
        } else if is_russh(&bridge) {
            matches!(ping_russh_bridge(context, &bridge), PingOutcome::Ok)
        } else {
            Path::new(&bridge.socket_path).exists()
        };
        if !live {
            continue;
        }
        lines.push(format!(
            "- {} ({}) → {}@{}:{}",
            bridge.label, bridge.profile_id, bridge.user, bridge.host, bridge.port
        ));
    }

    if lines.is_empty() {
        "No bridge is open. Open one in Socketkeeper first; this server cannot open bridges."
            .to_string()
    } else {
        format!("Live bridges:\n{}", lines.join("\n"))
    }
}

fn run_command(arguments: &Value, context: &Context) -> Result<String, String> {
    let profile = arguments
        .get("profile")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    let command = arguments
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default();

    if profile.is_empty() {
        return Err("The `profile` argument is required.".to_string());
    }
    if command.trim().is_empty() {
        return Err("The `command` argument is required.".to_string());
    }

    let timeout = arguments
        .get("timeout_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_TIMEOUT_SECS)
        .clamp(1, MAX_TIMEOUT_SECS);

    let registry = load_registry(context)?;
    let matches: Vec<&RegistryEntry> = registry
        .bridges
        .iter()
        .filter(|bridge| bridge.profile_id == profile || bridge.label.eq_ignore_ascii_case(profile))
        .collect();

    let bridge = match matches.len() {
        0 => {
            return Err(format!(
                "No bridge matches \"{profile}\". Call list_bridges to see what the human has opened."
            ));
        }
        1 => matches[0],
        _ => {
            return Err(format!(
                "\"{profile}\" matches more than one bridge. Use the profile id instead."
            ));
        }
    };

    if is_guest_relay(bridge) {
        return run_relay_command(context, bridge, command, timeout);
    }

    if is_russh(bridge) {
        // Liveness first, through the client binary: the pipe name must
        // never be statted as a filesystem path. Both failures are
        // secret-free and name the way forward, never bridge internals.
        match ping_russh_bridge(context, bridge) {
            PingOutcome::Ok => {}
            PingOutcome::MissingClient => {
                return Err(format!(
                    "The bridge \"{}\" uses the russh transport, but the socketkeeper-ssh client was not found. Set SOCKETKEEPER_CLIENT to its path or rebuild Socketkeeper.",
                    bridge.label
                ));
            }
            PingOutcome::NotAnswering => {
                return Err(format!(
                    "The bridge \"{}\" is not answering. Ask the human to reopen it in Socketkeeper.",
                    bridge.label
                ));
            }
        }
        let (client, _exists) = context.client_binary();
        let captured = run_with_capture(
            &client,
            &command_argv(bridge, command),
            Duration::from_secs(timeout),
            "socketkeeper-ssh",
        )?;
        return Ok(format_captured(&captured));
    }

    if !Path::new(&bridge.socket_path).exists() {
        return Err(format!(
            "The bridge \"{}\" is closed. Ask the human to reopen it in Socketkeeper.",
            bridge.label
        ));
    }

    let started = Instant::now();
    let captured = run_with_capture(
        context.ssh()?,
        &command_argv(bridge, command),
        Duration::from_secs(timeout),
        "ssh",
    )?;
    append_command_log(
        context,
        bridge,
        command,
        i64::from(captured.code),
        i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX),
    );
    Ok(format_captured(&captured))
}

/// One relay result file, as written by the guest watcher. On execution it
/// carries `exitCode`/`stdout`/`stderr`; when the bridge is gone it carries
/// a fixed, secret-free `error` instead.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayResult {
    id: String,
    #[serde(default)]
    exit_code: Option<i32>,
    #[serde(default)]
    stdout: Option<String>,
    #[serde(default)]
    stderr: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// Monotonic component of relay request ids; combined with the clock and
/// the pid it needs no new dependency and cannot collide within a process.
static REQUEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn new_request_id() -> String {
    let sequence = REQUEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos:x}-{:x}-{sequence:x}", std::process::id())
}

/// Atomic write: unique temp file in the same directory, then rename over
/// the target, so the watcher never observes a partial request.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let sequence = REQUEST_COUNTER.fetch_add(1, Ordering::SeqCst);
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
    let result = fs::write(&temp, bytes).and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn relay_config_error(label: &str) -> String {
    format!(
        "The bridge \"{label}\" uses the guest-relay transport, but the relay configuration is incomplete. Set SOCKETKEEPER_RELAY_DIR to the shared relay directory and ask the human to check that socketkeeper-guest is running in the guest."
    )
}

/// Runs one command over the guest relay: writes an atomic request into the
/// shared folder, polls for the watcher's result until the clamped timeout,
/// then cleans both files up. Every error here is fixed and secret-free.
fn run_relay_command(
    context: &Context,
    bridge: &RegistryEntry,
    command: &str,
    timeout: u64,
) -> Result<String, String> {
    let relay_dir = match context.relay_dir.as_deref() {
        Some(dir) => dir,
        None => return Err(relay_config_error(&bridge.label)),
    };
    let session_id = match bridge
        .relay_session_id
        .as_deref()
        .filter(|session| !session.is_empty())
    {
        Some(session) => session,
        None => return Err(relay_config_error(&bridge.label)),
    };

    let started = Instant::now();
    let id = new_request_id();
    let expires_at_ms = now_millis().saturating_add(
        i64::try_from(timeout + RELAY_REQUEST_GRACE_SECS)
            .unwrap_or(i64::MAX)
            .saturating_mul(1000),
    );
    let request = json!({
        "id": id,
        "sessionId": session_id,
        "profileId": bridge.profile_id,
        "command": command,
        "timeoutSeconds": timeout,
        "expiresAtMs": expires_at_ms,
    });
    let requests_dir = relay_dir.join("requests");
    let results_dir = relay_dir.join("results");
    let request_path = requests_dir.join(format!("req-{id}.json"));
    let result_path = results_dir.join(format!("res-{id}.json"));
    let prepare_error = || {
        format!(
            "Could not write the relay request for bridge \"{}\". Ask the human to check the shared relay folder and that socketkeeper-guest is running in the guest.",
            bridge.label
        )
    };
    fs::create_dir_all(&requests_dir).map_err(|_| prepare_error())?;
    let bytes = serde_json::to_vec(&request).map_err(|_| prepare_error())?;
    write_atomic(&request_path, &bytes).map_err(|_| prepare_error())?;

    let deadline = Instant::now() + Duration::from_secs(timeout);
    let result = loop {
        if let Ok(raw) = fs::read(&result_path) {
            if let Ok(parsed) = serde_json::from_slice::<RelayResult>(&raw) {
                if parsed.id == id {
                    break Some(parsed);
                }
            }
        }
        if Instant::now() >= deadline {
            break None;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(Duration::from_millis(100).min(remaining));
    };

    let Some(result) = result else {
        let _ = fs::remove_file(&request_path);
        return Err(format!(
            "The guest-relay command for bridge \"{}\" timed out after {timeout} seconds. Ask the human to check that socketkeeper-guest is running in the guest.",
            bridge.label
        ));
    };
    let duration_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    let _ = fs::remove_file(&request_path);
    let _ = fs::remove_file(&result_path);

    if let Some(error) = result.error {
        return Err(error);
    }
    let captured = CapturedOutput {
        code: result.exit_code.unwrap_or(-1),
        stdout: result.stdout.unwrap_or_default(),
        stderr: result.stderr.unwrap_or_default(),
    };
    append_command_log(
        context,
        bridge,
        command,
        i64::from(captured.code),
        duration_ms,
    );
    Ok(format_captured(&captured))
}

/// The outcome of a russh liveness ping, kept distinct so `run_command` can
/// tell the human *why* a bridge did not answer without leaking internals.
#[derive(Debug, PartialEq, Eq)]
enum PingOutcome {
    Ok,
    MissingClient,
    NotAnswering,
}

/// Pings a russh endpoint through the client binary with a short bounded
/// spawn that reuses the shared capture/poll/kill helper.
fn ping_russh_bridge(context: &Context, entry: &RegistryEntry) -> PingOutcome {
    let (client, exists) = context.client_binary();
    if !exists {
        return PingOutcome::MissingClient;
    }
    match run_with_capture(
        &client,
        &russh_ping_argv(entry),
        Duration::from_secs(PING_TIMEOUT_SECS),
        "socketkeeper-ssh",
    ) {
        Ok(captured) if captured.code == 0 => PingOutcome::Ok,
        _ => PingOutcome::NotAnswering,
    }
}

/// One finished child: its exit code and capped, lossy stdout/stderr.
struct CapturedOutput {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Spawns `program` with `args`, draining stdout and stderr concurrently over
/// bounded pipes (`MAX_CAPTURE` bytes retained per stream, excess discarded so
/// the child never blocks on a full pipe), and polls `try_wait` until
/// `timeout`, killing and reaping the child at the deadline or on wait error.
fn run_with_capture(
    program: &Path,
    args: &[String],
    timeout: Duration,
    label: &str,
) -> Result<CapturedOutput, String> {
    let mut child_command = Command::new(program);
    child_command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console(&mut child_command);
    let mut child = child_command
        .spawn()
        .map_err(|error| format!("Could not start {label}: {error}"))?;

    let stdout_thread = child
        .stdout
        .take()
        .map(|pipe| std::thread::spawn(move || drain_capped(pipe)));
    let stderr_thread = child
        .stderr
        .take()
        .map(|pipe| std::thread::spawn(move || drain_capped(pipe)));

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "The command did not finish within {} seconds.",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(20).min(remaining));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Could not wait for {label}: {error}"));
            }
        }
    };

    let stdout = stdout_thread
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let stderr = stderr_thread
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();

    Ok(CapturedOutput {
        code: status.code().unwrap_or(-1),
        stdout,
        stderr,
    })
}

/// Drains a pipe to EOF, keeping at most `MAX_CAPTURE` bytes in memory while
/// discarding the rest so a chatty child never blocks on a full pipe buffer.
fn drain_capped<R: std::io::Read>(mut reader: R) -> String {
    let cap = MAX_CAPTURE as usize;
    let mut kept = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                if kept.len() < cap {
                    let room = cap - kept.len();
                    kept.extend_from_slice(&buffer[..count.min(room)]);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

/// The tool text for a finished command, unchanged since the mux-only
/// server: `exit code N` plus whichever of stdout/stderr were captured.
fn format_captured(captured: &CapturedOutput) -> String {
    let mut text = format!("exit code {}\n", captured.code);
    if !captured.stdout.is_empty() {
        text.push_str("--- stdout ---\n");
        text.push_str(&captured.stdout);
        if !captured.stdout.ends_with('\n') {
            text.push('\n');
        }
    }
    if !captured.stderr.is_empty() {
        text.push_str("--- stderr ---\n");
        text.push_str(&captured.stderr);
        if !captured.stderr.ends_with('\n') {
            text.push('\n');
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(registry: Option<&str>, live_socket: bool) -> (tempfile::TempDir, Context) {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("control.sock");
        if live_socket {
            fs::write(&socket, b"").unwrap();
        }
        let registry_path = dir.path().join("bridges.json");
        if let Some(body) = registry {
            // JSON-escape the path: a Windows path is full of backslashes and
            // would otherwise produce an invalid JSON document.
            let socket_json = serde_json::to_string(&socket.display().to_string()).unwrap();
            fs::write(&registry_path, body.replace("\"SOCKET\"", &socket_json)).unwrap();
        }
        let ssh = dir.path().join("ssh-stub");
        fs::write(&ssh, "#!/bin/sh\necho \"ran: $*\"\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        }
        (dir, Context::new(registry_path, ssh, None))
    }

    const REGISTRY: &str = r#"{"version":1,"bridges":[{"profileId":"p1","label":"Roadmap staging","host":"roadmap2.example.mx","port":2222,"user":"deploy","socketPath":"SOCKET","openedAt":0}]}"#;

    const REGISTRY_RUSSH: &str = r#"{"version":1,"bridges":[{"profileId":"p1","label":"Roadmap staging","host":"roadmap2.example.mx","port":2222,"user":"deploy","socketPath":"SOCKET","transport":"russh","openedAt":0}]}"#;

    fn test_entry(transport: Option<&str>, socket_path: &str) -> RegistryEntry {
        RegistryEntry {
            profile_id: "p1".into(),
            label: "Staging".into(),
            host: "roadmap2.example.mx".into(),
            port: 2222,
            user: "deploy".into(),
            socket_path: socket_path.into(),
            transport: transport.map(str::to_string),
            relay_session_id: None,
        }
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"").unwrap();
    }

    fn client_binary_name() -> String {
        format!("socketkeeper-ssh{}", std::env::consts::EXE_SUFFIX)
    }

    fn request(context: &Context, body: Value) -> Value {
        handle_line(&body.to_string(), context).expect("expected a response")
    }

    #[test]
    fn initialize_announces_tools_capability() {
        let (_dir, context) = fixture(None, false);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        );
        assert_eq!(response["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert!(response["result"]["capabilities"]["tools"].is_object());
    }

    #[test]
    fn tools_list_exposes_only_reading_and_running() {
        let (_dir, context) = fixture(None, false);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        );
        let names: Vec<String> = response["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, vec!["list_bridges", "run_command"]);
        // The security model depends on there being no tool that grants access.
        assert!(!names.iter().any(|name| name.contains("open")));
    }

    #[test]
    fn notifications_get_no_response() {
        let (_dir, context) = fixture(None, false);
        let response = handle_line(
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string(),
            &context,
        );
        assert!(response.is_none());
    }

    #[test]
    fn unknown_method_is_reported() {
        let (_dir, context) = fixture(None, false);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":3,"method":"resources/list"}),
        );
        assert_eq!(response["error"]["code"], -32601);
    }

    #[test]
    fn list_reports_when_nothing_is_open() {
        let (_dir, context) = fixture(None, false);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"list_bridges","arguments":{}}}),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("No bridge is open"));
    }

    #[test]
    fn list_skips_a_bridge_whose_socket_is_gone() {
        let (_dir, context) = fixture(Some(REGISTRY), false);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"list_bridges","arguments":{}}}),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("No bridge is open"));
    }

    #[test]
    fn list_shows_a_live_bridge() {
        let (_dir, context) = fixture(Some(REGISTRY), true);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"list_bridges","arguments":{}}}),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Roadmap staging"));
        assert!(text.contains("deploy@roadmap2.example.mx:2222"));
    }

    #[test]
    fn run_refuses_an_unknown_profile() {
        let (_dir, context) = fixture(Some(REGISTRY), true);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"run_command","arguments":{"profile":"nope","command":"id"}}}),
        );
        assert_eq!(response["result"]["isError"], true);
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("No bridge matches"));
    }

    #[test]
    fn run_refuses_a_closed_bridge() {
        let (_dir, context) = fixture(Some(REGISTRY), false);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"run_command","arguments":{"profile":"Roadmap staging","command":"id"}}}),
        );
        assert_eq!(response["result"]["isError"], true);
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("is closed"));
    }

    // Spawning the sh stub needs a unix shell.
    #[cfg(unix)]
    #[test]
    fn run_executes_over_the_given_socket() {
        let (_dir, context) = fixture(Some(REGISTRY), true);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"run_command","arguments":{"profile":"Roadmap staging","command":"uptime"}}}),
        );
        assert_eq!(response["result"]["isError"], false);
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("exit code 0"));
        assert!(text.contains("-S"));
        assert!(text.contains("deploy@roadmap2.example.mx"));
        assert!(text.contains("uptime"));
    }

    #[test]
    fn an_empty_command_is_refused() {
        let (_dir, context) = fixture(Some(REGISTRY), true);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"run_command","arguments":{"profile":"Roadmap staging","command":"   "}}}),
        );
        assert_eq!(response["result"]["isError"], true);
    }

    #[test]
    fn invalid_json_is_a_parse_error() {
        let (_dir, context) = fixture(None, false);
        let response = handle_line("{nope", &context).unwrap();
        assert_eq!(response["error"]["code"], -32700);
    }

    #[test]
    fn registry_without_transport_is_mux() {
        let body = r#"{"version":1,"bridges":[{"profileId":"p1","label":"Staging","host":"h","port":22,"user":"u","socketPath":"/tmp/s","openedAt":0}]}"#;
        let registry: Registry = serde_json::from_str(body).unwrap();
        assert_eq!(registry.bridges[0].transport, None);
        assert!(!is_russh(&registry.bridges[0]));
    }

    #[test]
    fn registry_with_russh_transport_is_russh() {
        let body = r#"{"version":1,"bridges":[{"profileId":"p1","label":"Staging","host":"h","port":22,"user":"u","socketPath":"\\\\.\\pipe\\socketkeeper-abcd1234","transport":"russh","openedAt":0}]}"#;
        let registry: Registry = serde_json::from_str(body).unwrap();
        assert_eq!(registry.bridges[0].transport.as_deref(), Some("russh"));
        assert!(is_russh(&registry.bridges[0]));
    }

    #[test]
    fn command_argv_keeps_mux_ssh_argv_unchanged() {
        let expected: Vec<String> = [
            "-F",
            "/dev/null",
            "-S",
            "/tmp/control.sock",
            "-p",
            "2222",
            "-o",
            "BatchMode=yes",
            "-o",
            "ControlMaster=no",
            "-o",
            "PreferredAuthentications=none",
            "--",
            "deploy@roadmap2.example.mx",
            "uptime",
        ]
        .iter()
        .map(|arg| arg.to_string())
        .collect();
        let entry = test_entry(None, "/tmp/control.sock");
        assert_eq!(command_argv(&entry, "uptime"), expected);
        // Any transport other than "russh" stays on the mux path.
        let entry = test_entry(Some("mux"), "/tmp/control.sock");
        assert!(!is_russh(&entry));
        assert_eq!(command_argv(&entry, "uptime"), expected);
    }

    #[test]
    fn mux_argv_prevents_direct_auth_fallback_and_option_injection() {
        let mut entry = test_entry(None, "/tmp/control.sock");
        entry.user = "-oProxyCommand=evil".into();
        let argv = mux_argv(&entry, "id");
        assert!(
            argv.windows(2).any(|w| w == ["-F", "/dev/null"]),
            "{argv:?}"
        );
        assert!(
            argv.windows(2).any(|w| w == ["-o", "ControlMaster=no"]),
            "{argv:?}"
        );
        assert!(
            argv.windows(2)
                .any(|w| w == ["-o", "PreferredAuthentications=none"]),
            "{argv:?}"
        );
        assert!(
            argv.windows(2).any(|w| w == ["-o", "BatchMode=yes"]),
            "{argv:?}"
        );
        let dash_dash = argv
            .iter()
            .position(|arg| arg == "--")
            .expect("-- separator");
        assert_eq!(
            argv[dash_dash + 1],
            "-oProxyCommand=evil@roadmap2.example.mx"
        );
        assert_eq!(argv[dash_dash + 2], "id");
    }

    #[test]
    fn command_argv_selects_the_client_for_russh_entries() {
        let pipe = r"\\.\pipe\socketkeeper-abcd1234";
        let entry = test_entry(Some("russh"), pipe);
        assert!(is_russh(&entry));
        let expected_command: Vec<String> = ["--endpoint", pipe, "--command", "uptime"]
            .iter()
            .map(|arg| arg.to_string())
            .collect();
        assert_eq!(command_argv(&entry, "uptime"), expected_command);
        let expected_ping: Vec<String> = ["--endpoint", pipe, "--ping"]
            .iter()
            .map(|arg| arg.to_string())
            .collect();
        assert_eq!(russh_ping_argv(&entry), expected_ping);
    }

    #[test]
    fn client_resolution_prefers_the_env_override() {
        let dir = tempfile::tempdir().unwrap();
        let binary = client_binary_name();
        let env_client = dir.path().join("env-client").join(&binary);
        let sibling = dir.path().join("sibling").join(&binary);
        let release = dir
            .path()
            .join("ws")
            .join("src-tauri")
            .join("target")
            .join("release")
            .join(&binary);
        touch(&env_client);
        touch(&sibling);
        touch(&release);
        let (path, exists) = resolve_client_binary_from(
            Some(env_client.clone()),
            Some(dir.path().join("sibling").join("socketkeeper-mcp")),
            Some(dir.path().join("ws")),
        );
        assert!(exists);
        assert_eq!(path, env_client);
    }

    #[test]
    fn client_resolution_prefers_sibling_over_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let binary = client_binary_name();
        let sibling = dir.path().join("sibling").join(&binary);
        let release = dir
            .path()
            .join("ws")
            .join("src-tauri")
            .join("target")
            .join("release")
            .join(&binary);
        let debug = dir
            .path()
            .join("ws")
            .join("src-tauri")
            .join("target")
            .join("debug")
            .join(&binary);
        touch(&sibling);
        touch(&release);
        touch(&debug);
        let (path, exists) = resolve_client_binary_from(
            None,
            Some(dir.path().join("sibling").join("socketkeeper-mcp")),
            Some(dir.path().join("ws")),
        );
        assert!(exists);
        assert_eq!(path, sibling);
    }

    #[test]
    fn client_resolution_uses_workspace_release_before_debug() {
        let dir = tempfile::tempdir().unwrap();
        let binary = client_binary_name();
        let release = dir
            .path()
            .join("ws")
            .join("src-tauri")
            .join("target")
            .join("release")
            .join(&binary);
        let debug = dir
            .path()
            .join("ws")
            .join("src-tauri")
            .join("target")
            .join("debug")
            .join(&binary);
        touch(&release);
        touch(&debug);
        let current_exe = Some(dir.path().join("bin").join("socketkeeper-mcp"));
        let workspace = Some(dir.path().join("ws"));
        let (path, exists) =
            resolve_client_binary_from(None, current_exe.clone(), workspace.clone());
        assert!(exists);
        assert_eq!(path, release);
        fs::remove_file(&release).unwrap();
        let (path, exists) = resolve_client_binary_from(None, current_exe, workspace);
        assert!(exists);
        assert_eq!(path, debug);
    }

    #[test]
    fn client_resolution_reports_missing_when_nothing_exists() {
        let dir = tempfile::tempdir().unwrap();
        let env_client = dir.path().join("missing").join(client_binary_name());
        let (path, exists) =
            resolve_client_binary_from(Some(env_client.clone()), None, Some(dir.path().join("ws")));
        assert!(!exists);
        assert_eq!(path, env_client);
    }

    #[test]
    fn client_resolution_ignores_directories() {
        let dir = tempfile::tempdir().unwrap();
        let env_dir = dir.path().join("client-dir");
        fs::create_dir_all(&env_dir).unwrap();
        let (path, exists) =
            resolve_client_binary_from(Some(env_dir.clone()), None, Some(dir.path().join("ws")));
        assert!(!exists);
        assert_eq!(path, env_dir);

        let context = Context {
            registry_path: dir.path().join("bridges.json"),
            ssh: None,
            client: Some(env_dir),
            relay_dir: None,
        };
        assert!(!context.client_binary().1);
    }

    #[test]
    fn list_skips_a_russh_bridge_when_the_client_is_missing() {
        let (dir, mut context) = fixture(Some(REGISTRY_RUSSH), true);
        context.client = Some(dir.path().join("no-such-client"));
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"list_bridges","arguments":{}}}),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("No bridge is open"), "{text}");
    }

    #[test]
    fn run_refuses_a_russh_bridge_when_the_client_is_missing() {
        let (dir, mut context) = fixture(Some(REGISTRY_RUSSH), true);
        context.client = Some(dir.path().join("no-such-client"));
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":21,"method":"tools/call","params":{"name":"run_command","arguments":{"profile":"Roadmap staging","command":"uptime"}}}),
        );
        assert_eq!(response["result"]["isError"], true);
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("SOCKETKEEPER_CLIENT"), "{text}");
    }

    #[test]
    fn list_skips_a_russh_bridge_that_does_not_answer_ping() {
        let (dir, mut context) = fixture(Some(REGISTRY_RUSSH), true);
        let client = dir.path().join("broken-client");
        fs::write(&client, b"not a program").unwrap();
        context.client = Some(client);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":22,"method":"tools/call","params":{"name":"list_bridges","arguments":{}}}),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("No bridge is open"), "{text}");
    }

    #[test]
    fn run_refuses_a_russh_bridge_that_does_not_answer_ping() {
        let (dir, mut context) = fixture(Some(REGISTRY_RUSSH), true);
        let client = dir.path().join("broken-client");
        fs::write(&client, b"not a program").unwrap();
        context.client = Some(client);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":23,"method":"tools/call","params":{"name":"run_command","arguments":{"profile":"Roadmap staging","command":"uptime"}}}),
        );
        assert_eq!(response["result"]["isError"], true);
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("not answering"), "{text}");
    }

    #[cfg(windows)]
    #[test]
    fn the_default_registry_lives_where_the_app_publishes_it() {
        let path = default_registry_path();
        assert!(
            path.ends_with(Path::new("com.socketkeeper.app").join("bridges.json")),
            "{}",
            path.display()
        );
        if let Some(appdata) = std::env::var_os("APPDATA") {
            assert!(
                path.starts_with(PathBuf::from(appdata)),
                "{}",
                path.display()
            );
        }
    }

    #[test]
    fn append_command_log_at_writes_the_audit_line_beside_the_registry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("command-log.jsonl");
        append_command_log_at(&path, "p1", "Roadmap staging", "uptime", -1, 123);
        append_command_log_at(&path, "p1", "Roadmap staging", "id", 0, 45);
        let content = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
        let first: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["kind"], "exec");
        assert_eq!(first["profileId"], "p1");
        assert_eq!(first["label"], "Roadmap staging");
        assert_eq!(first["command"], "uptime");
        assert_eq!(first["exitCode"], -1, "a signaled run records -1");
        assert_eq!(first["durationMs"], 123);
        assert!(first["ts"].as_i64().is_some_and(|ts| ts > 0));
        let second: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(second["command"], "id");
        assert_eq!(second["exitCode"], 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[cfg(unix)]
    #[test]
    fn run_with_capture_caps_output_and_drains_excess_without_blocking() {
        let args = vec![
            "-c".to_string(),
            "dd if=/dev/zero bs=1024 count=200 2>/dev/null | tr '\\0' 'a'; \
             dd if=/dev/zero bs=1024 count=200 2>/dev/null | tr '\\0' 'b' >&2"
                .to_string(),
        ];
        let captured =
            run_with_capture(Path::new("/bin/sh"), &args, Duration::from_secs(5), "sh").unwrap();
        assert_eq!(captured.code, 0);
        assert_eq!(captured.stdout.len(), MAX_CAPTURE as usize);
        assert_eq!(captured.stderr.len(), MAX_CAPTURE as usize);
        assert!(captured.stdout.bytes().all(|b| b == b'a'));
        assert!(captured.stderr.bytes().all(|b| b == b'b'));
    }

    #[cfg(unix)]
    #[test]
    fn run_with_capture_enforces_timeout() {
        let args = vec!["-c".to_string(), "sleep 10".to_string()];
        let err = run_with_capture(
            Path::new("/bin/sh"),
            &args,
            Duration::from_millis(100),
            "sh",
        )
        .err()
        .expect("timed-out process should error");
        assert!(err.contains("did not finish within"), "{err}");
    }

    #[test]
    fn command_log_path_sits_beside_the_registry() {
        let context = Context::new(
            PathBuf::from("/data/bridges.json"),
            PathBuf::from("ssh"),
            None,
        );
        assert_eq!(
            command_log_path(&context),
            PathBuf::from("/data").join("command-log.jsonl")
        );
    }

    #[test]
    fn registry_path_prefers_registry_override_over_data_dir() {
        let platform = PathBuf::from("/platform").join("bridges.json");
        let resolved =
            resolve_registry_path(Some("/override/bridges.json"), Some("/data"), &platform);
        assert_eq!(resolved, PathBuf::from("/override/bridges.json"));
    }

    #[test]
    fn registry_path_uses_data_dir_when_no_registry_override() {
        let platform = PathBuf::from("/platform").join("bridges.json");
        let resolved = resolve_registry_path(None, Some("/data"), &platform);
        assert_eq!(resolved, PathBuf::from("/data").join("bridges.json"));
    }

    #[test]
    fn registry_path_uses_padded_data_dir_as_is() {
        let platform = PathBuf::from("/platform").join("bridges.json");
        let resolved = resolve_registry_path(None, Some("  /data  "), &platform);
        assert_eq!(resolved, PathBuf::from("  /data  ").join("bridges.json"));
    }

    #[test]
    fn registry_path_falls_back_for_empty_or_unset_data_dir() {
        let platform = PathBuf::from("/platform").join("bridges.json");
        assert_eq!(resolve_registry_path(None, None, &platform), platform);
        assert_eq!(resolve_registry_path(None, Some(""), &platform), platform);
        assert_eq!(
            resolve_registry_path(None, Some("   "), &platform),
            platform
        );
    }

    #[test]
    fn registry_path_treats_empty_registry_override_as_unset() {
        let platform = PathBuf::from("/platform").join("bridges.json");
        assert_eq!(
            resolve_registry_path(Some(""), Some("/data"), &platform),
            PathBuf::from("/data").join("bridges.json")
        );
        assert_eq!(
            resolve_registry_path(Some("   "), None, &platform),
            platform
        );
    }

    #[test]
    fn relay_dir_from_env_uses_non_empty_value_as_is_and_rejects_blank() {
        assert_eq!(
            relay_dir_from_env(Some("  /relay  ")),
            Some(PathBuf::from("  /relay  "))
        );
        assert_eq!(relay_dir_from_env(Some("")), None);
        assert_eq!(relay_dir_from_env(Some("   ")), None);
        assert_eq!(relay_dir_from_env(None), None);
    }

    #[test]
    fn relay_freshness_is_within_ten_seconds_of_now() {
        let now = 100_000;
        assert!(is_relay_registry_fresh(Some(now), now));
        assert!(is_relay_registry_fresh(Some(now - 10_000), now));
        assert!(is_relay_registry_fresh(Some(now + 10_000), now));
        assert!(!is_relay_registry_fresh(Some(now - 10_001), now));
        assert!(!is_relay_registry_fresh(None, now));
    }

    fn relay_registry_body(published_at_ms: i64) -> String {
        json!({
            "version": 1,
            "publishedAtMs": published_at_ms,
            "bridges": [{
                "profileId": "p-guest",
                "label": "Guest staging",
                "host": "guest.example.test",
                "port": 22,
                "user": "deploy",
                "socketPath": "\\\\.\\pipe\\socketkeeper-guest1",
                "transport": "guest-relay",
                "openedAt": 0,
                "relaySessionId": "sess-1"
            }]
        })
        .to_string()
    }

    fn relay_context(
        published_at_ms: i64,
        write_local: bool,
    ) -> (tempfile::TempDir, Context, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let registry_path = dir.path().join("bridges.json");
        if write_local {
            fs::write(&registry_path, r#"{"version":1,"bridges":[]}"#).unwrap();
        }
        let relay_dir = dir.path().join("relay");
        fs::create_dir_all(&relay_dir).unwrap();
        fs::write(
            relay_dir.join("registry.json"),
            relay_registry_body(published_at_ms),
        )
        .unwrap();
        let ssh = dir.path().join("ssh-stub");
        fs::write(&ssh, "#!/bin/sh\nexit 0\n").unwrap();
        let context = Context::new(registry_path, ssh, Some(relay_dir.clone()));
        (dir, context, relay_dir)
    }

    #[test]
    fn fresh_relay_bridge_is_listed_without_a_local_socket() {
        let (_dir, context, _relay) = relay_context(now_millis(), true);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":30,"method":"tools/call","params":{"name":"list_bridges","arguments":{}}}),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Guest staging"), "{text}");
        assert!(text.contains("deploy@guest.example.test:22"), "{text}");
    }

    #[test]
    fn fresh_relay_bridge_is_listed_when_the_local_registry_is_missing() {
        let (_dir, context, _relay) = relay_context(now_millis(), false);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":31,"method":"tools/call","params":{"name":"list_bridges","arguments":{}}}),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Guest staging"), "{text}");
    }

    #[test]
    fn stale_relay_bridge_is_not_listed() {
        let (_dir, context, _relay) = relay_context(now_millis() - 20_000, true);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":32,"method":"tools/call","params":{"name":"list_bridges","arguments":{}}}),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("No bridge is open"), "{text}");
        assert!(!text.contains("Guest staging"), "{text}");
    }

    #[test]
    fn registry_with_guest_relay_transport_carries_the_session_id() {
        let published_at_ms = now_millis();
        let body = relay_registry_body(published_at_ms);
        let registry: Registry = serde_json::from_str(&body).unwrap();
        assert_eq!(registry.published_at_ms, Some(published_at_ms));
        assert_eq!(
            registry.bridges[0].transport.as_deref(),
            Some("guest-relay")
        );
        assert!(is_guest_relay(&registry.bridges[0]));
        assert_eq!(
            registry.bridges[0].relay_session_id.as_deref(),
            Some("sess-1")
        );
    }

    #[test]
    fn relay_run_command_round_trips_through_the_shared_folder() {
        let (_dir, context, relay_dir) = relay_context(now_millis(), true);
        let requests_dir = relay_dir.join("requests");
        let results_dir = relay_dir.join("results");
        fs::create_dir_all(&results_dir).unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let watcher_requests = requests_dir.clone();
        let watcher_results = results_dir.clone();
        let watcher = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Ok(entries) = fs::read_dir(&watcher_requests) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        let name = path.file_name().unwrap().to_string_lossy().into_owned();
                        if name.starts_with("req-") && name.ends_with(".json") {
                            let text = fs::read_to_string(&path).unwrap();
                            let req: Value = serde_json::from_str(&text).unwrap();
                            let _ = sender.send((name.clone(), req.clone()));
                            let id = req["id"].as_str().unwrap().to_string();
                            let result = json!({
                                "id": id,
                                "exitCode": 7,
                                "stdout": "hello from guest\n",
                                "stderr": "warn\n"
                            });
                            fs::write(
                                watcher_results.join(format!("res-{id}.json")),
                                result.to_string(),
                            )
                            .unwrap();
                            return;
                        }
                    }
                }
                if Instant::now() >= deadline {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let before_ms = now_millis();
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":33,"method":"tools/call","params":{"name":"run_command","arguments":{"profile":"Guest staging","command":"echo hello","timeout_seconds":5}}}),
        );
        let after_ms = now_millis();
        watcher.join().unwrap();
        assert_eq!(response["result"]["isError"], false, "{response}");
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("exit code 7"), "{text}");
        assert!(text.contains("hello from guest"), "{text}");
        assert!(text.contains("warn"), "{text}");
        let (file_name, req) = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("watcher saw the request");
        let id = req["id"].as_str().unwrap();
        assert_eq!(file_name, format!("req-{id}.json"));
        assert!(!id.is_empty());
        assert_eq!(req["sessionId"], "sess-1");
        assert_eq!(req["profileId"], "p-guest");
        assert_eq!(req["command"], "echo hello");
        assert_eq!(req["timeoutSeconds"], 5);
        let expires = req["expiresAtMs"].as_i64().unwrap();
        assert!(
            expires >= before_ms + 14_000 && expires <= after_ms + 16_000,
            "{expires}"
        );
        assert!(
            !requests_dir.join(&file_name).exists(),
            "request file cleaned up"
        );
        assert!(
            !results_dir.join(format!("res-{id}.json")).exists(),
            "result file cleaned up"
        );
        let log = fs::read_to_string(
            context
                .registry_path
                .parent()
                .unwrap()
                .join(COMMAND_LOG_FILE),
        )
        .expect("command log appended for the relay run");
        assert!(log.contains("\"exitCode\":7"), "{log}");
        assert!(log.contains("echo hello"), "{log}");
    }

    #[test]
    fn relay_run_command_times_out_with_a_secret_free_error_and_no_request_left() {
        let (_dir, context, relay_dir) = relay_context(now_millis(), true);
        let response = request(
            &context,
            json!({"jsonrpc":"2.0","id":34,"method":"tools/call","params":{"name":"run_command","arguments":{"profile":"Guest staging","command":"echo hello","timeout_seconds":1}}}),
        );
        assert_eq!(response["result"]["isError"], true, "{response}");
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Guest staging"), "{text}");
        assert!(text.contains("socketkeeper-guest"), "{text}");
        let requests_dir = relay_dir.join("requests");
        let leftovers: usize = fs::read_dir(&requests_dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        name.starts_with("req-") && name.ends_with(".json")
                    })
                    .count()
            })
            .unwrap_or(0);
        assert_eq!(leftovers, 0, "timed-out request file removed");
    }
}
