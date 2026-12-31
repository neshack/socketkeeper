//! Unix integration tests for the `socketkeeper-ssh` client over a real
//! filesystem local socket. Windows endpoints are named pipes and are covered
//! by the unit tests beside the client.

#![cfg(unix)]

use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use socketkeeper_lib::bridge_ipc::{
    KIND_EXIT, KIND_PONG, KIND_REQUEST, KIND_STDOUT, exit_payload, parse_request, read_frame,
    write_frame,
};

fn client_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_socketkeeper-ssh"))
}

fn listen(name: &str) -> (tempfile::TempDir, PathBuf, UnixListener) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join(format!("{name}.sock"));
    let listener = UnixListener::bind(&path).expect("bind test endpoint");
    (dir, path, listener)
}

fn accept_within(listener: &UnixListener) -> UnixStream {
    listener
        .set_nonblocking(true)
        .expect("nonblocking listener");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).expect("blocking stream");
                return stream;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    panic!("the client never connected to the test endpoint");
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("accept failed: {error}"),
        }
    }
}

#[test]
fn ping_answers_over_a_unix_socket_endpoint() {
    let (_dir, path, listener) = listen("abc123");
    let server = thread::spawn(move || {
        let mut stream = accept_within(&listener);
        let frame = read_frame(&mut stream)
            .expect("read request")
            .expect("a request frame");
        assert_eq!(frame.kind, KIND_REQUEST);
        let request = parse_request(&frame.payload).expect("request payload");
        assert_eq!(request.op, "ping");
        write_frame(&mut stream, KIND_PONG, b"").expect("pong");
    });

    let output = Command::new(client_bin())
        .arg("--endpoint")
        .arg(&path)
        .arg("--ping")
        .output()
        .expect("run socketkeeper-ssh");
    server.join().expect("server thread");
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn command_relays_stdout_and_the_remote_exit_code() {
    let (_dir, path, listener) = listen("def456");
    let server = thread::spawn(move || {
        let mut stream = accept_within(&listener);
        let frame = read_frame(&mut stream)
            .expect("read request")
            .expect("a request frame");
        let request = parse_request(&frame.payload).expect("request payload");
        assert_eq!(request.op, "exec");
        assert_eq!(request.command.as_deref(), Some("echo hi"));
        assert!(request.pty, "exec requests a pty on the wire");
        write_frame(&mut stream, KIND_STDOUT, b"hi\n").expect("stdout");
        write_frame(&mut stream, KIND_EXIT, &exit_payload(7)).expect("exit");
    });

    let output = Command::new(client_bin())
        .arg("--endpoint")
        .arg(&path)
        .arg("--command")
        .arg("echo hi")
        .output()
        .expect("run socketkeeper-ssh");
    server.join().expect("server thread");
    assert_eq!(
        output.status.code(),
        Some(7),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "hi\n");
}

#[test]
fn a_missing_endpoint_file_is_a_protocol_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = dir.path().join("gone789.sock");
    let output = Command::new(client_bin())
        .arg("--endpoint")
        .arg(&missing)
        .arg("--ping")
        .output()
        .expect("run socketkeeper-ssh");
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("could not connect"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
