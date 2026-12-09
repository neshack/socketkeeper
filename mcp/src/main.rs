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
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

const PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_CAPTURE: u64 = 100_000;
const DEFAULT_TIMEOUT_SECS: u64 = 30;
const MAX_TIMEOUT_SECS: u64 = 120;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistryEntry {
    profile_id: String,
    label: String,
    host: String,
    port: u16,
    user: String,
    socket_path: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Registry {
    #[serde(default)]
    bridges: Vec<RegistryEntry>,
}

pub struct Context {
    registry_path: PathBuf,
    ssh: Option<PathBuf>,
}

impl Context {
    pub fn new(registry_path: PathBuf, ssh: PathBuf) -> Self {
        Self {
            registry_path,
            ssh: Some(ssh),
        }
    }

    fn from_env() -> Self {
        let registry = std::env::var("SOCKETKEEPER_REGISTRY")
            .map(PathBuf::from)
            .unwrap_or_else(|_| default_registry_path());
        let ssh = std::env::var_os("SOCKETKEEPER_SSH")
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .or_else(default_ssh);
        Self {
            registry_path: registry,
            ssh,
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

/// Matches Tauri's app data directory on each platform, so the MCP reads the
/// same registry the app publishes.
fn default_registry_path() -> PathBuf {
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

fn load_registry(context: &Context) -> Result<Registry, String> {
    let raw = fs::read(&context.registry_path).map_err(|_| {
        "No bridge is open. Open one in Socketkeeper first; this server cannot open bridges."
            .to_string()
    })?;
    serde_json::from_slice(&raw).map_err(|_| {
        "The bridge registry could not be read. Reopen the bridge in Socketkeeper.".to_string()
    })
}

fn list_bridges(context: &Context) -> String {
    let registry = match load_registry(context) {
        Ok(registry) => registry,
        Err(message) => return message,
    };

    let mut lines = Vec::new();
    for bridge in registry.bridges {
        if !Path::new(&bridge.socket_path).exists() {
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

    if !Path::new(&bridge.socket_path).exists() {
        return Err(format!(
            "The bridge \"{}\" is closed. Ask the human to reopen it in Socketkeeper.",
            bridge.label
        ));
    }

    let scratch = std::env::temp_dir().join(format!(
        "socketkeeper-mcp-{}-{}",
        std::process::id(),
        short_token(&bridge.profile_id)
    ));
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch)
        .map_err(|_| "Could not prepare a scratch directory.".to_string())?;
    restrict(&scratch, 0o700)?;

    let out_path = scratch.join("stdout");
    let err_path = scratch.join("stderr");
    let out = create_private(&out_path).map_err(|_| "Could not capture output.".to_string())?;
    let err = create_private(&err_path).map_err(|_| "Could not capture output.".to_string())?;

    let mut ssh_command = Command::new(context.ssh()?);
    ssh_command
        .arg("-S")
        .arg(&bridge.socket_path)
        .arg("-p")
        .arg(bridge.port.to_string())
        .arg("-o")
        .arg("BatchMode=yes")
        .arg(format!("{}@{}", bridge.user, bridge.host))
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err));
    hide_console(&mut ssh_command);
    let mut child = match ssh_command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = fs::remove_dir_all(&scratch);
            return Err(format!("Could not start ssh: {error}"));
        }
    };

    let deadline = Instant::now() + Duration::from_secs(timeout);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_dir_all(&scratch);
                    return Err(format!(
                        "The command did not finish within {timeout} seconds."
                    ));
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(error) => {
                let _ = fs::remove_dir_all(&scratch);
                return Err(format!("Could not wait for ssh: {error}"));
            }
        }
    };

    let stdout = read_capped(&out_path);
    let stderr = read_capped(&err_path);
    let _ = fs::remove_dir_all(&scratch);

    let code = status.code().unwrap_or(-1);
    let mut text = format!("exit code {code}\n");
    if !stdout.is_empty() {
        text.push_str("--- stdout ---\n");
        text.push_str(&stdout);
        if !stdout.ends_with('\n') {
            text.push('\n');
        }
    }
    if !stderr.is_empty() {
        text.push_str("--- stderr ---\n");
        text.push_str(&stderr);
        if !stderr.ends_with('\n') {
            text.push('\n');
        }
    }
    Ok(text)
}

/// Keeps a profile id from becoming a path fragment or a shard separator.
fn short_token(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect()
}

#[cfg(unix)]
fn restrict(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|_| "Could not secure the scratch directory.".to_string())
}

#[cfg(not(unix))]
fn restrict(_path: &Path, _mode: u32) -> Result<(), String> {
    Ok(())
}

#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::PermissionsExt;
    let file = fs::File::create(path)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> std::io::Result<fs::File> {
    fs::File::create(path)
}

fn read_capped(path: &Path) -> String {
    use std::io::Read;
    let Ok(file) = fs::File::open(path) else {
        return String::new();
    };
    let mut buffer = Vec::new();
    let _ = file.take(MAX_CAPTURE).read_to_end(&mut buffer);
    String::from_utf8_lossy(&buffer).to_string()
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
        (dir, Context::new(registry_path, ssh))
    }

    const REGISTRY: &str = r#"{"version":1,"bridges":[{"profileId":"p1","label":"Roadmap staging","host":"roadmap2.example.mx","port":2222,"user":"deploy","socketPath":"SOCKET","openedAt":0}]}"#;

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
}
