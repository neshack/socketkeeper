//! `socketkeeper-ssh`: the client for russh-transport bridges.
//!
//! Fixed argv contract (the MCP unit depends on this exactly):
//! `socketkeeper-ssh --endpoint <endpoint> [--ping | --command <string> |
//! --shell | [--] [command words...]]`
//!
//! On Windows `--endpoint` accepts the full display form
//! (`\\.\pipe\socketkeeper-<id>`) or the bare name after the prefix. On Unix
//! it is the filesystem path of the bridge's local socket
//! (`<root>/<id>.sock`). Exit codes: the remote exit code when an exit frame
//! arrives; 2 on connection/protocol error; 1 on usage error.

#[derive(Debug, Clone, PartialEq, Eq)]
enum Mode {
    Ping,
    Exec(String),
    Shell,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Config {
    /// Windows: bare pipe name after the `\\.\pipe\` prefix is stripped.
    /// Unix: the filesystem path of the bridge's local socket.
    endpoint: String,
    mode: Mode,
}

#[cfg(windows)]
const USAGE: &str = concat!(
    "usage: socketkeeper-ssh --endpoint <endpoint> [--ping | --command <string> | --shell | [--] [command words...]]\n",
    "\n",
    "  --endpoint <endpoint>  bridge endpoint: ",
    r"\\.\pipe\socketkeeper-<id>",
    " or the bare name after the prefix\n",
    "  --ping                 exit 0 when the bridge answers\n",
    "  --command <string>     run exactly this remote command\n",
    "  --shell                interactive shell session (the default)\n",
    "  [--] [words...]        run the words joined by single spaces\n",
);

#[cfg(unix)]
const USAGE: &str = concat!(
    "usage: socketkeeper-ssh --endpoint <endpoint> [--ping | --command <string> | --shell | [--] [command words...]]\n",
    "\n",
    "  --endpoint <endpoint>  bridge endpoint: an absolute path like ",
    "/path/socketkeeper/<id>.sock\n",
    "  --ping                 exit 0 when the bridge answers\n",
    "  --command <string>     run exactly this remote command\n",
    "  --shell                interactive shell session (the default)\n",
    "  [--] [words...]        run the words joined by single spaces\n",
);

/// Windows: strips the `\\.\pipe\` prefix, mirroring
/// `russh_bridge::pipe_name_for`: interprocess' `GenericNamespaced` prepends
/// the prefix itself, so the bare name is what gets connected to.
#[cfg(windows)]
fn normalize_endpoint(endpoint: &str) -> Result<String, String> {
    let endpoint = endpoint.strip_prefix(r"\\.\pipe\").unwrap_or(endpoint);
    if endpoint.is_empty() {
        return Err("missing --endpoint <endpoint>".to_string());
    }
    if !endpoint.starts_with("socketkeeper-") || endpoint.len() <= "socketkeeper-".len() {
        return Err("invalid --endpoint <endpoint>: expected socketkeeper-<id>".to_string());
    }
    Ok(endpoint.to_string())
}

/// Unix: the endpoint is an absolute path whose final component is
/// `<short-id>.sock`, the shape the app publishes for its per-bridge
/// filesystem socket. Anything else is refused instead of dialing an
/// arbitrary local socket.
#[cfg(unix)]
fn normalize_endpoint(endpoint: &str) -> Result<String, String> {
    let path = std::path::Path::new(endpoint);
    let valid_stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| {
            !stem.is_empty()
                && stem.chars().count() <= 16
                && stem.chars().all(|c| c.is_ascii_alphanumeric())
        });
    let valid_extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension == "sock");
    if !path.is_absolute() || !valid_stem || !valid_extension {
        return Err(
            "invalid --endpoint <endpoint>: expected an absolute path ending in <id>.sock"
                .to_string(),
        );
    }
    Ok(endpoint.to_string())
}

/// Maps a remote exit status onto a process exit code. Codes outside the
/// shell range (the server sends -1 when no exit status arrived) become
/// the protocol-error code 2 instead of leaking a nonsense status.
fn remote_exit_code(code: i64) -> i32 {
    if (0..=255).contains(&code) {
        code as i32
    } else {
        2
    }
}

/// Maps one crossterm key event to the bytes a terminal would send for it.
/// Pure so the mapping is unit-testable without a console. Keys with no
/// byte meaning here return `None` and are dropped by the pump.
#[allow(dead_code)]
fn key_bytes(event: crossterm::event::KeyEvent) -> Option<Vec<u8>> {
    use crossterm::event::{KeyCode, KeyModifiers};
    match event.code {
        KeyCode::Char(character)
            if event.modifiers.contains(KeyModifiers::CONTROL)
                && character.is_ascii_alphabetic() =>
        {
            Some(vec![(character as u8) & 0x1f])
        }
        KeyCode::Char(character) => {
            let mut buffer = [0u8; 4];
            Some(character.encode_utf8(&mut buffer).as_bytes().to_vec())
        }
        KeyCode::Enter => Some(b"\r".to_vec()),
        KeyCode::Backspace => Some(vec![0x7f]),
        KeyCode::Tab => Some(b"\t".to_vec()),
        KeyCode::Esc => Some(vec![0x1b]),
        KeyCode::Up => Some(b"\x1b[A".to_vec()),
        KeyCode::Down => Some(b"\x1b[B".to_vec()),
        KeyCode::Right => Some(b"\x1b[C".to_vec()),
        KeyCode::Left => Some(b"\x1b[D".to_vec()),
        KeyCode::Home => Some(b"\x1b[H".to_vec()),
        KeyCode::End => Some(b"\x1b[F".to_vec()),
        KeyCode::Delete => Some(b"\x1b[3~".to_vec()),
        KeyCode::F(1) => Some(b"\x1bOP".to_vec()),
        KeyCode::F(2) => Some(b"\x1bOQ".to_vec()),
        KeyCode::F(3) => Some(b"\x1bOR".to_vec()),
        KeyCode::F(4) => Some(b"\x1bOS".to_vec()),
        _ => None,
    }
}

fn parse_args(args: &[String]) -> Result<Config, String> {
    let mut endpoint: Option<String> = None;
    let mut mode: Option<Mode> = None;
    let mut trailing: Vec<String> = Vec::new();

    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--" => {
                trailing.extend(args[index + 1..].iter().cloned());
                break;
            }
            "--endpoint" => {
                if endpoint.is_some() {
                    return Err("--endpoint given more than once".to_string());
                }
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "missing value for --endpoint".to_string())?;
                endpoint = Some(value.clone());
                index += 2;
                continue;
            }
            "--ping" | "--shell" => {
                if mode.is_some() {
                    return Err(
                        "only one of --ping, --command, and --shell may be given".to_string()
                    );
                }
                mode = Some(if arg == "--ping" {
                    Mode::Ping
                } else {
                    Mode::Shell
                });
            }
            "--command" => {
                if mode.is_some() {
                    return Err(
                        "only one of --ping, --command, and --shell may be given".to_string()
                    );
                }
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--command requires a value".to_string())?;
                mode = Some(Mode::Exec(value.clone()));
                index += 2;
                continue;
            }
            _ if arg.starts_with("--") => {
                return Err(format!("unknown option: {arg}"));
            }
            _ => {
                // First bare word: everything from here on is the command,
                // taken verbatim (including words starting with dashes).
                trailing.extend(args[index..].iter().cloned());
                break;
            }
        }
        index += 1;
    }

    let endpoint = endpoint.ok_or_else(|| "missing --endpoint <endpoint>".to_string())?;
    let endpoint = normalize_endpoint(&endpoint)?;

    if !trailing.is_empty() {
        if mode.is_some() {
            return Err(format!("unexpected arguments: {}", trailing.join(" ")));
        }
        mode = Some(Mode::Exec(trailing.join(" ")));
    }

    Ok(Config {
        endpoint,
        mode: mode.unwrap_or(Mode::Shell),
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let config = match parse_args(&args) {
        Ok(config) => config,
        Err(message) => {
            eprintln!("socketkeeper-ssh: {message}");
            eprint!("{USAGE}");
            std::process::exit(1);
        }
    };
    // Raw mode only for interactive input: a terminal stdin in exec/shell
    // mode. If enabling it fails, `raw_enabled` stays false and the client
    // falls back to the plain byte pump. It is restored below on every
    // path that reaches an exit code, before the process exits.
    use std::io::IsTerminal;
    let wants_raw = !matches!(config.mode, Mode::Ping) && std::io::stdin().is_terminal();
    let raw_enabled = wants_raw && crossterm::terminal::enable_raw_mode().is_ok();
    let code = client::run(&config, raw_enabled);
    if raw_enabled {
        let _ = crossterm::terminal::disable_raw_mode();
    }
    std::process::exit(code);
}

mod client {
    use std::io::{self, IsTerminal, Read, Write};
    use std::thread::{self, JoinHandle};

    use interprocess::TryClone;
    use interprocess::local_socket::Stream;
    use interprocess::local_socket::traits::Stream as _;
    #[cfg(unix)]
    use interprocess::local_socket::{GenericFilePath, ToFsName};
    #[cfg(windows)]
    use interprocess::local_socket::{GenericNamespaced, ToNsName};
    use socketkeeper_lib::bridge_ipc::{
        KIND_ERROR, KIND_EXIT, KIND_PONG, KIND_REQUEST, KIND_STDERR, KIND_STDIN, KIND_STDIN_EOF,
        KIND_STDOUT, KIND_WINDOW, Request, parse_error, parse_exit, read_frame, request_payload,
        window_payload, write_frame,
    };

    use super::{Config, Mode, key_bytes, remote_exit_code};

    const PROTOCOL_ERROR: i32 = 2;

    pub fn run(config: &Config, raw_mode: bool) -> i32 {
        let mut stream = match connect(&config.endpoint) {
            Ok(stream) => stream,
            Err(message) => {
                eprintln!("socketkeeper-ssh: {message}");
                return PROTOCOL_ERROR;
            }
        };
        let mut request = match &config.mode {
            Mode::Ping => Request::ping(),
            Mode::Exec(command) => Request::exec(command.clone()),
            Mode::Shell => Request::shell(),
        };
        if !matches!(config.mode, Mode::Ping) {
            // Uniform intent: always pty=true for exec/shell. Size comes
            // from the terminal when stdin is one; otherwise None and the
            // server falls back to its defaults.
            request.pty = true;
            if io::stdin().is_terminal() {
                if let Ok((cols, rows)) = crossterm::terminal::size() {
                    request.cols = Some(u32::from(cols));
                    request.rows = Some(u32::from(rows));
                }
            }
            request.term = std::env::var("TERM").ok().filter(|term| !term.is_empty());
        }
        if let Err(message) = send_request(&mut stream, &request) {
            eprintln!("socketkeeper-ssh: {message}");
            return PROTOCOL_ERROR;
        }
        match &config.mode {
            Mode::Ping => ping(&mut stream),
            // Exec and shell share the same interactive relay: forward
            // stdin (events under raw mode, raw bytes otherwise) while
            // relaying output. The pump handle is deliberately not joined.
            Mode::Exec(_) | Mode::Shell => interactive(&mut stream, raw_mode),
        }
    }

    fn connect(endpoint: &str) -> Result<Stream, String> {
        #[cfg(windows)]
        let name = endpoint
            .to_ns_name::<GenericNamespaced>()
            .map_err(|_| "could not resolve the bridge endpoint".to_string())?;
        #[cfg(unix)]
        let name = endpoint
            .to_fs_name::<GenericFilePath>()
            .map_err(|_| "could not resolve the bridge endpoint".to_string())?;
        Stream::connect(name)
            .map_err(|error| format!("could not connect to the bridge endpoint: {error}"))
    }

    fn send_request(stream: &mut Stream, request: &Request) -> Result<(), String> {
        let payload =
            request_payload(request).map_err(|_| "the request could not be encoded".to_string())?;
        write_frame(stream, KIND_REQUEST, &payload)
            .map_err(|error| format!("could not send the request to the bridge endpoint: {error}"))
    }

    fn ping(stream: &mut Stream) -> i32 {
        match read_frame(stream) {
            Ok(Some(frame)) if frame.kind == KIND_PONG => 0,
            Ok(Some(frame)) if frame.kind == KIND_ERROR => {
                report_error(&frame.payload);
                PROTOCOL_ERROR
            }
            Ok(Some(_)) => {
                eprintln!("socketkeeper-ssh: unexpected response from the bridge endpoint");
                PROTOCOL_ERROR
            }
            Ok(None) => {
                eprintln!("socketkeeper-ssh: the bridge endpoint closed the connection");
                PROTOCOL_ERROR
            }
            Err(error) => {
                eprintln!("socketkeeper-ssh: could not read from the bridge endpoint: {error}");
                PROTOCOL_ERROR
            }
        }
    }

    fn interactive(stream: &mut Stream, raw_mode: bool) -> i32 {
        let writer = match stream.try_clone() {
            Ok(writer) => writer,
            Err(error) => {
                eprintln!("socketkeeper-ssh: could not duplicate the bridge connection: {error}");
                return PROTOCOL_ERROR;
            }
        };
        // The pump handle is deliberately not joined: when the exit frame
        // arrives the process exits, and a still-open stdin must not keep
        // the client alive. Raw mode (terminal stdin) uses the crossterm
        // event pump so resizes reach the server; anything else keeps the
        // plain byte pump.
        let _pump = if raw_mode {
            spawn_event_pump(writer)
        } else {
            spawn_stdin_pump(writer)
        };
        relay(stream)
    }

    fn spawn_event_pump(mut writer: Stream) -> JoinHandle<()> {
        thread::spawn(move || {
            use crossterm::event::{Event, KeyEventKind};

            loop {
                match crossterm::event::read() {
                    Ok(Event::Key(key)) => {
                        if key.kind == KeyEventKind::Release {
                            continue;
                        }
                        if let Some(bytes) = key_bytes(key) {
                            if write_frame(&mut writer, KIND_STDIN, &bytes).is_err() {
                                break;
                            }
                        }
                    }
                    Ok(Event::Resize(cols, rows)) => {
                        let payload = window_payload(u32::from(cols), u32::from(rows));
                        if write_frame(&mut writer, KIND_WINDOW, &payload).is_err() {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        })
    }

    fn spawn_stdin_pump(mut writer: Stream) -> JoinHandle<()> {
        thread::spawn(move || {
            let mut stdin = io::stdin();
            let mut buffer = [0u8; 8192];
            loop {
                match stdin.read(&mut buffer) {
                    Ok(0) => {
                        let _ = write_frame(&mut writer, KIND_STDIN_EOF, b"");
                        break;
                    }
                    Ok(count) => {
                        if write_frame(&mut writer, KIND_STDIN, &buffer[..count]).is_err() {
                            break;
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            // Signal stdin EOF via `KIND_STDIN_EOF` while keeping the named
            // pipe open so relayed output and the exit frame continue to
            // arrive until the remote command finishes or the bridge closes.
        })
    }

    fn relay(stream: &mut Stream) -> i32 {
        loop {
            let frame = match read_frame(stream) {
                Ok(Some(frame)) => frame,
                Ok(None) => {
                    eprintln!("socketkeeper-ssh: the bridge endpoint closed the connection");
                    return PROTOCOL_ERROR;
                }
                Err(error) => {
                    eprintln!("socketkeeper-ssh: could not read from the bridge endpoint: {error}");
                    return PROTOCOL_ERROR;
                }
            };
            match frame.kind {
                KIND_STDOUT => {
                    let mut stdout = io::stdout().lock();
                    if let Err(error) = write_and_flush(&mut stdout, &frame.payload) {
                        drop(stdout);
                        eprintln!("socketkeeper-ssh: could not write to stdout: {error}");
                        return PROTOCOL_ERROR;
                    }
                }
                KIND_STDERR => {
                    let mut stderr = io::stderr().lock();
                    if let Err(error) = write_and_flush(&mut stderr, &frame.payload) {
                        drop(stderr);
                        eprintln!("socketkeeper-ssh: could not write to stderr: {error}");
                        return PROTOCOL_ERROR;
                    }
                }
                KIND_EXIT => {
                    return match parse_exit(&frame.payload) {
                        Ok(exit) => remote_exit_code(exit.code),
                        Err(_) => {
                            eprintln!(
                                "socketkeeper-ssh: invalid exit status from the bridge endpoint"
                            );
                            PROTOCOL_ERROR
                        }
                    };
                }
                KIND_ERROR => {
                    report_error(&frame.payload);
                    return PROTOCOL_ERROR;
                }
                _ => {
                    eprintln!("socketkeeper-ssh: unexpected frame from the bridge endpoint");
                    return PROTOCOL_ERROR;
                }
            }
        }
    }

    fn write_and_flush<W: Write>(writer: &mut W, payload: &[u8]) -> io::Result<()> {
        writer.write_all(payload)?;
        writer.flush()
    }

    fn report_error(payload: &[u8]) {
        match parse_error(payload) {
            Ok(error) => eprintln!("socketkeeper-ssh: {}", error.message),
            Err(_) => eprintln!("socketkeeper-ssh: the bridge endpoint reported an error"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    fn endpoint_for(id: &str) -> String {
        #[cfg(windows)]
        {
            format!("socketkeeper-{id}")
        }
        #[cfg(unix)]
        {
            format!("/var/folders/x/socketkeeper/{id}.sock")
        }
    }

    fn endpoint() -> String {
        endpoint_for("abc123")
    }

    #[test]
    fn missing_endpoint_is_a_usage_error() {
        assert!(parse_args(&args(&[])).is_err());
        assert!(parse_args(&args(&["--ping"])).is_err());
        assert!(parse_args(&args(&["--command", "ls"])).is_err());
    }

    #[test]
    fn endpoint_without_value_is_a_usage_error() {
        assert!(parse_args(&args(&["--endpoint"])).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn ping_with_full_display_endpoint_strips_pipe_prefix() {
        let config = parse_args(&args(&[
            "--endpoint",
            r"\\.\pipe\socketkeeper-abc123",
            "--ping",
        ]))
        .expect("ping config");
        assert_eq!(
            config,
            Config {
                endpoint: "socketkeeper-abc123".to_string(),
                mode: Mode::Ping,
            }
        );
    }

    #[cfg(windows)]
    #[test]
    fn ping_with_bare_endpoint_name() {
        let config =
            parse_args(&args(&["--endpoint", "socketkeeper-abc123", "--ping"])).expect("ping");
        assert_eq!(config.endpoint, "socketkeeper-abc123");
        assert_eq!(config.mode, Mode::Ping);
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_path_endpoint_is_accepted() {
        let config = parse_args(&args(&[
            "--endpoint",
            "/var/folders/x/socketkeeper/abc123.sock",
            "--ping",
        ]))
        .expect("unix endpoint config");
        assert_eq!(
            config,
            Config {
                endpoint: "/var/folders/x/socketkeeper/abc123.sock".to_string(),
                mode: Mode::Ping,
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_endpoint_must_be_an_absolute_socket_path_with_a_short_id_stem() {
        for bad in [
            "socketkeeper-abc123",
            "relative/abc123.sock",
            "/tmp/abc123",
            "/tmp/abc-123.sock",
            "/tmp/.sock",
            "/tmp/abcdefghijklmnopq.sock",
            "/tmp/abc 123.sock",
        ] {
            assert!(
                parse_args(&args(&["--endpoint", bad, "--ping"])).is_err(),
                "endpoint should be rejected: {bad}"
            );
        }
    }

    #[test]
    fn command_flag_keeps_the_exact_string() {
        let config = parse_args(&args(&[
            "--endpoint",
            &endpoint(),
            "--command",
            "echo  hi && ls -la",
        ]))
        .expect("command config");
        assert_eq!(config.mode, Mode::Exec("echo  hi && ls -la".to_string()));
    }

    #[test]
    fn trailing_words_after_double_dash_join_with_single_spaces() {
        let config = parse_args(&args(&[
            "--endpoint",
            &endpoint(),
            "--",
            "ls",
            "-la",
            "/tmp",
        ]))
        .expect("trailing config");
        assert_eq!(config.mode, Mode::Exec("ls -la /tmp".to_string()));
    }

    #[test]
    fn bare_trailing_words_become_the_exec_command() {
        let config = parse_args(&args(&["--endpoint", &endpoint(), "echo", "hello world"]))
            .expect("bare trailing config");
        assert_eq!(config.mode, Mode::Exec("echo hello world".to_string()));
    }

    #[test]
    fn shell_flag_selects_shell_mode() {
        let config = parse_args(&args(&["--endpoint", &endpoint(), "--shell"])).expect("shell");
        assert_eq!(config.mode, Mode::Shell);
    }

    #[test]
    fn no_mode_flag_defaults_to_shell() {
        let config = parse_args(&args(&["--endpoint", &endpoint()])).expect("default");
        assert_eq!(config.mode, Mode::Shell);
    }

    #[test]
    fn unknown_flag_is_a_usage_error() {
        let error = parse_args(&args(&["--endpoint", &endpoint(), "--bogus"]))
            .expect_err("unknown flag must fail");
        assert!(error.contains("--bogus"), "{error}");
    }

    #[test]
    fn command_flag_without_value_is_a_usage_error() {
        assert!(parse_args(&args(&["--endpoint", &endpoint(), "--command"])).is_err());
    }

    #[test]
    fn conflicting_mode_flags_are_a_usage_error() {
        assert!(parse_args(&args(&["--endpoint", &endpoint(), "--ping", "--shell"])).is_err());
    }

    #[test]
    fn trailing_words_after_ping_are_a_usage_error() {
        assert!(parse_args(&args(&["--endpoint", &endpoint(), "--ping", "--", "ls",])).is_err());
    }

    #[test]
    fn duplicate_endpoint_is_a_usage_error() {
        assert!(
            parse_args(&args(&[
                "--endpoint",
                &endpoint_for("a"),
                "--endpoint",
                &endpoint_for("b"),
                "--ping"
            ]))
            .is_err()
        );
    }

    #[cfg(windows)]
    #[test]
    fn arbitrary_pipe_endpoint_is_rejected() {
        assert!(
            parse_args(&args(&[
                "--endpoint",
                r"\\.\pipe\openssh-ssh-agent",
                "--ping"
            ]))
            .is_err()
        );
        assert!(parse_args(&args(&["--endpoint", "other-pipe", "--ping"])).is_err());
        assert!(parse_args(&args(&["--endpoint", "socketkeeper-", "--ping"])).is_err());
        assert!(parse_args(&args(&["--endpoint", r"\\.\pipe\socketkeeper-", "--ping"])).is_err());
    }

    #[test]
    fn duplicate_command_is_a_usage_error() {
        assert!(
            parse_args(&args(&[
                "--endpoint",
                &endpoint(),
                "--command",
                "ls",
                "--command",
                "pwd",
            ]))
            .is_err()
        );
    }

    #[test]
    fn key_bytes_maps_plain_and_modified_chars() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
            Some(b"a".to_vec())
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Char('é'), KeyModifiers::NONE)),
            Some("é".as_bytes().to_vec())
        );
        // SHIFT is just the shifted character, not a control byte.
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT)),
            Some(b"A".to_vec())
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(vec![3])
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::CONTROL)),
            Some(vec![13])
        );
    }

    #[test]
    fn key_bytes_maps_navigation_and_function_keys() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let none = KeyModifiers::NONE;
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Enter, none)),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Backspace, none)),
            Some(vec![0x7f])
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Tab, none)),
            Some(b"\t".to_vec())
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Esc, none)),
            Some(vec![0x1b])
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Up, none)),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Down, none)),
            Some(b"\x1b[B".to_vec())
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Right, none)),
            Some(b"\x1b[C".to_vec())
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Left, none)),
            Some(b"\x1b[D".to_vec())
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Home, none)),
            Some(b"\x1b[H".to_vec())
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::End, none)),
            Some(b"\x1b[F".to_vec())
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::Delete, none)),
            Some(b"\x1b[3~".to_vec())
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::F(1), none)),
            Some(b"\x1bOP".to_vec())
        );
        assert_eq!(
            key_bytes(KeyEvent::new(KeyCode::F(2), none)),
            Some(b"\x1bOQ".to_vec())
        );
        assert_eq!(key_bytes(KeyEvent::new(KeyCode::F(5), none)), None);
        assert_eq!(key_bytes(KeyEvent::new(KeyCode::PageUp, none)), None);
    }

    #[test]
    fn request_serialization_covers_pty_fields() {
        use socketkeeper_lib::bridge_ipc::{Request, request_payload};

        let ping = String::from_utf8(request_payload(&Request::ping()).unwrap()).unwrap();
        assert!(!ping.contains("pty"), "{ping}");
        assert!(!ping.contains("cols"), "{ping}");

        let mut request = Request::shell();
        request.pty = true;
        request.cols = Some(120);
        request.rows = Some(40);
        request.term = Some("xterm".to_string());
        let text = String::from_utf8(request_payload(&request).unwrap()).unwrap();
        assert!(text.contains("\"pty\":true"), "{text}");
        assert!(text.contains("\"cols\":120"), "{text}");
        assert!(text.contains("\"rows\":40"), "{text}");
        assert!(text.contains("\"term\":\"xterm\""), "{text}");
    }

    #[test]
    fn remote_exit_codes_map_onto_process_exit_codes() {
        assert_eq!(remote_exit_code(0), 0);
        assert_eq!(remote_exit_code(3), 3);
        assert_eq!(remote_exit_code(255), 255);
        assert_eq!(remote_exit_code(-1), 2);
        assert_eq!(remote_exit_code(256), 2);
    }
}
