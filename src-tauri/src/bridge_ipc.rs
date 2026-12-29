//! Framed IPC protocol shared by the app, the `socketkeeper-ssh` client,
//! and the MCP server.
//!
//! Wire format: `u32 LE payload length + 1 kind byte + payload`.
//! The length counts payload bytes only (not the length prefix or kind byte)
//! and is capped at [`MAX_PAYLOAD_SIZE`].

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

pub const MAX_PAYLOAD_SIZE: usize = 1024 * 1024;

pub const KIND_REQUEST: u8 = b'q';
pub const KIND_STDIN: u8 = b'i';
pub const KIND_STDOUT: u8 = b'o';
pub const KIND_STDERR: u8 = b'e';
pub const KIND_EXIT: u8 = b'x';
pub const KIND_ERROR: u8 = b'r';
pub const KIND_PONG: u8 = b'p';
pub const KIND_WINDOW: u8 = b'w';
pub const KIND_STDIN_EOF: u8 = b'd';

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: u8,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn new(kind: u8, payload: Vec<u8>) -> Self {
        Self { kind, payload }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Client intent: a terminal is attached. Defaults to `false` so JSON
    /// from older clients (which never sent the field) still parses.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pty: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cols: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl Request {
    pub fn ping() -> Self {
        Self {
            op: "ping".into(),
            command: None,
            pty: false,
            cols: None,
            rows: None,
            term: None,
        }
    }
    pub fn exec(command: impl Into<String>) -> Self {
        Self {
            op: "exec".into(),
            command: Some(command.into()),
            pty: false,
            cols: None,
            rows: None,
            term: None,
        }
    }
    pub fn shell() -> Self {
        Self {
            op: "shell".into(),
            command: None,
            pty: false,
            cols: None,
            rows: None,
            term: None,
        }
    }
}

/// Terminal size in a `KIND_WINDOW` frame, mirroring [`Exit`]'s helpers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSize {
    pub cols: u32,
    pub rows: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exit {
    pub code: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorMessage {
    pub message: String,
}

pub fn request_payload(request: &Request) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(request)
}

pub fn parse_request(payload: &[u8]) -> Result<Request, serde_json::Error> {
    serde_json::from_slice(payload)
}

pub fn exit_payload(code: i64) -> Vec<u8> {
    serde_json::to_vec(&Exit { code }).unwrap_or_else(|_| br#"{"code":-1}"#.to_vec())
}

pub fn parse_exit(payload: &[u8]) -> Result<Exit, serde_json::Error> {
    serde_json::from_slice(payload)
}

pub fn error_payload(message: &str) -> Vec<u8> {
    serde_json::to_vec(&ErrorMessage {
        message: message.to_string(),
    })
    .unwrap_or_else(|_| br#"{"message":"error"}"#.to_vec())
}

pub fn parse_error(payload: &[u8]) -> Result<ErrorMessage, serde_json::Error> {
    serde_json::from_slice(payload)
}

pub fn window_payload(cols: u32, rows: u32) -> Vec<u8> {
    serde_json::to_vec(&WindowSize { cols, rows })
        .unwrap_or_else(|_| br#"{"cols":0,"rows":0}"#.to_vec())
}

pub fn parse_window(payload: &[u8]) -> Result<(u32, u32), serde_json::Error> {
    let window: WindowSize = serde_json::from_slice(payload)?;
    Ok((window.cols, window.rows))
}

fn oversize_error(length: usize) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("frame payload of {length} bytes exceeds the {MAX_PAYLOAD_SIZE} byte limit"),
    )
}

fn truncated(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::UnexpectedEof {
        io::Error::new(io::ErrorKind::InvalidData, "truncated frame")
    } else {
        error
    }
}

pub fn write_frame<W: Write>(writer: &mut W, kind: u8, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_PAYLOAD_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "frame payload of {} bytes exceeds the {MAX_PAYLOAD_SIZE} byte limit",
                payload.len()
            ),
        ));
    }
    let length = u32::try_from(payload.len()).map_err(|_| oversize_error(payload.len()))?;
    writer.write_all(&length.to_le_bytes())?;
    writer.write_all(&[kind])?;
    writer.write_all(payload)?;
    writer.flush()
}

pub fn read_frame<R: Read>(reader: &mut R) -> io::Result<Option<Frame>> {
    let mut first = [0u8; 1];
    loop {
        match reader.read(&mut first) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    let mut header = [0u8; 4];
    header[0] = first[0];
    reader.read_exact(&mut header[1..]).map_err(truncated)?;
    let length = u32::from_le_bytes(header) as usize;
    if length > MAX_PAYLOAD_SIZE {
        return Err(oversize_error(length));
    }
    let mut kind = [0u8; 1];
    reader.read_exact(&mut kind).map_err(truncated)?;
    let mut payload = vec![0u8; length];
    if length > 0 {
        reader.read_exact(&mut payload).map_err(truncated)?;
    }
    Ok(Some(Frame::new(kind[0], payload)))
}

#[cfg(windows)]
pub async fn write_frame_async<W>(writer: &mut W, kind: u8, payload: &[u8]) -> io::Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::AsyncWriteExt;

    if payload.len() > MAX_PAYLOAD_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "frame payload of {} bytes exceeds the {MAX_PAYLOAD_SIZE} byte limit",
                payload.len()
            ),
        ));
    }
    let length = u32::try_from(payload.len()).map_err(|_| oversize_error(payload.len()))?;
    writer.write_all(&length.to_le_bytes()).await?;
    writer.write_all(&[kind]).await?;
    writer.write_all(payload).await?;
    writer.flush().await
}

#[cfg(windows)]
pub async fn read_frame_async<R>(reader: &mut R) -> io::Result<Option<Frame>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;

    let mut first = [0u8; 1];
    loop {
        match reader.read(&mut first).await {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    let mut header = [0u8; 4];
    header[0] = first[0];
    reader
        .read_exact(&mut header[1..])
        .await
        .map_err(truncated)?;
    let length = u32::from_le_bytes(header) as usize;
    if length > MAX_PAYLOAD_SIZE {
        return Err(oversize_error(length));
    }
    let mut kind = [0u8; 1];
    reader.read_exact(&mut kind).await.map_err(truncated)?;
    let mut payload = vec![0u8; length];
    if length > 0 {
        reader.read_exact(&mut payload).await.map_err(truncated)?;
    }
    Ok(Some(Frame::new(kind[0], payload)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frame_round_trip_over_cursor() {
        let mut buffer = Vec::new();
        write_frame(
            &mut buffer,
            KIND_REQUEST,
            &request_payload(&Request::ping()).unwrap(),
        )
        .unwrap();
        write_frame(&mut buffer, KIND_STDOUT, b"hello").unwrap();
        write_frame(&mut buffer, KIND_EXIT, &exit_payload(3)).unwrap();

        let mut cursor = Cursor::new(buffer);
        let first = read_frame(&mut cursor).unwrap().expect("first frame");
        assert_eq!(first.kind, KIND_REQUEST);
        assert_eq!(parse_request(&first.payload).unwrap(), Request::ping());

        let second = read_frame(&mut cursor).unwrap().expect("second frame");
        assert_eq!(second.kind, KIND_STDOUT);
        assert_eq!(second.payload, b"hello");

        let third = read_frame(&mut cursor).unwrap().expect("third frame");
        assert_eq!(third.kind, KIND_EXIT);
        assert_eq!(parse_exit(&third.payload).unwrap().code, 3);

        assert!(read_frame(&mut cursor).unwrap().is_none());
    }

    #[test]
    fn read_frame_rejects_oversize_length() {
        let mut bytes = ((MAX_PAYLOAD_SIZE as u32) + 1).to_le_bytes().to_vec();
        bytes.push(KIND_STDOUT);
        let mut cursor = Cursor::new(bytes);
        let error = read_frame(&mut cursor).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("exceeds"), "{error}");
    }

    #[test]
    fn write_frame_rejects_oversize_payload_without_writing() {
        let payload = vec![0u8; MAX_PAYLOAD_SIZE + 1];
        let mut buffer = Vec::new();
        let error = write_frame(&mut buffer, KIND_STDOUT, &payload).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(buffer.is_empty());
    }

    #[test]
    fn truncated_frame_is_an_error_not_eof() {
        // Header promises 5 payload bytes, stream ends after 2.
        let mut bytes = 5u32.to_le_bytes().to_vec();
        bytes.push(KIND_STDOUT);
        bytes.extend_from_slice(b"hi");
        let mut cursor = Cursor::new(bytes);
        let error = read_frame(&mut cursor).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn window_payload_round_trips() {
        let payload = window_payload(132, 43);
        assert_eq!(parse_window(&payload).unwrap(), (132, 43));
        assert_eq!(KIND_WINDOW, b'w');
    }

    #[test]
    fn old_request_json_without_pty_fields_still_parses() {
        let parsed = parse_request(br#"{"op":"exec","command":"ls"}"#).unwrap();
        assert_eq!(parsed.op, "exec");
        assert_eq!(parsed.command.as_deref(), Some("ls"));
        assert!(!parsed.pty);
        assert_eq!(parsed.cols, None);
        assert_eq!(parsed.rows, None);
        assert_eq!(parsed.term, None);
    }

    #[test]
    fn ping_request_has_no_pty_fields_when_serialized() {
        let text = String::from_utf8(request_payload(&Request::ping()).unwrap()).unwrap();
        assert!(!text.contains("pty"), "{text}");
        assert!(!text.contains("cols"), "{text}");
        assert!(!text.contains("rows"), "{text}");
        assert!(!text.contains("term"), "{text}");
        let parsed = Request::ping();
        assert!(!parsed.pty);
        assert_eq!(parsed.cols, None);
    }

    #[test]
    fn request_serialization_includes_pty_fields_when_set() {
        let mut request = Request::exec("ls");
        request.pty = true;
        request.cols = Some(100);
        request.rows = Some(30);
        request.term = Some("xterm-256color".to_string());
        let text = String::from_utf8(request_payload(&request).unwrap()).unwrap();
        assert!(text.contains("\"pty\":true"), "{text}");
        assert!(text.contains("\"cols\":100"), "{text}");
        assert!(text.contains("\"rows\":30"), "{text}");
        assert!(text.contains("\"term\":\"xterm-256color\""), "{text}");
        assert_eq!(parse_request(text.as_bytes()).unwrap(), request);
    }

    #[test]
    fn error_payload_round_trips() {
        let payload = error_payload("something failed");
        assert_eq!(parse_error(&payload).unwrap().message, "something failed");
    }

    #[test]
    fn stdin_eof_frame_round_trips() {
        let mut buffer = Vec::new();
        write_frame(&mut buffer, KIND_STDIN_EOF, b"").unwrap();
        let mut cursor = Cursor::new(buffer);
        let frame = read_frame(&mut cursor).unwrap().expect("stdin eof frame");
        assert_eq!(frame.kind, KIND_STDIN_EOF);
        assert!(frame.payload.is_empty());
        assert!(read_frame(&mut cursor).unwrap().is_none());
    }

    #[test]
    fn read_frame_retries_interrupted() {
        struct InterruptOnceReader<R> {
            inner: R,
            interrupted: bool,
        }
        impl<R: Read> Read for InterruptOnceReader<R> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if !self.interrupted {
                    self.interrupted = true;
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"));
                }
                self.inner.read(buf)
            }
        }

        let mut buffer = Vec::new();
        write_frame(&mut buffer, KIND_STDIN_EOF, b"").unwrap();
        let mut reader = InterruptOnceReader {
            inner: Cursor::new(buffer),
            interrupted: false,
        };
        let frame = read_frame(&mut reader).unwrap().expect("frame after eintr");
        assert_eq!(frame.kind, KIND_STDIN_EOF);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn async_frame_round_trip_over_duplex() {
        let (mut client, mut server) = tokio::io::duplex(4096);
        let writer = tokio::spawn(async move {
            write_frame_async(
                &mut client,
                KIND_REQUEST,
                &request_payload(&Request::exec("echo hi")).unwrap(),
            )
            .await
            .unwrap();
            write_frame_async(&mut client, KIND_PONG, b"")
                .await
                .unwrap();
            client
        });
        let client = writer.await.unwrap();
        let first = read_frame_async(&mut server)
            .await
            .unwrap()
            .expect("first frame");
        assert_eq!(first.kind, KIND_REQUEST);
        assert_eq!(
            parse_request(&first.payload).unwrap(),
            Request::exec("echo hi")
        );
        let second = read_frame_async(&mut server)
            .await
            .unwrap()
            .expect("second frame");
        assert_eq!(second.kind, KIND_PONG);
        assert!(second.payload.is_empty());
        drop(client);
        assert!(read_frame_async(&mut server).await.unwrap().is_none());
    }
}
