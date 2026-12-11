//! Command audit log (`command-log.jsonl` in the app data directory).
//!
//! One JSON object per line, camelCase. Entries name the profile, the kind
//! of activity and — for exec entries — the command and its exit code. The
//! log never carries secret values, typed shell input or prompt text: the
//! secret gate records only that a decision happened, never what it was.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::model::now_millis;

pub const LOG_FILE_NAME: &str = "command-log.jsonl";
/// Most entries `list_command_log` returns, newest first.
pub const MAX_ENTRIES: usize = 200;
/// Commands are truncated to this many characters in the recorder.
pub const MAX_COMMAND_CHARS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandLogEntry {
    /// Epoch milliseconds.
    pub ts: i64,
    pub profile_id: String,
    pub label: String,
    /// "exec" | "shell" | "secret-approved" | "secret-denied"
    pub kind: String,
    pub command: Option<String>,
    pub exit_code: Option<i64>,
    pub duration_ms: Option<i64>,
}

impl CommandLogEntry {
    pub fn new(
        profile_id: &str,
        label: &str,
        kind: &str,
        command: Option<String>,
        exit_code: Option<i64>,
        duration_ms: Option<i64>,
    ) -> Self {
        Self {
            ts: now_millis(),
            profile_id: profile_id.to_string(),
            label: label.to_string(),
            kind: kind.to_string(),
            command,
            exit_code,
            duration_ms,
        }
    }
}

/// The recorder both transports write through. Implementations must never
/// fail the caller: recording is best-effort audit, not a gate.
pub trait CommandAudit: Send + Sync {
    fn record(&self, entry: &CommandLogEntry);
}

/// A recorder that does nothing. Tests inject it where a file is beside the
/// point.
#[allow(dead_code)]
pub struct NoOpCommandAudit;

impl CommandAudit for NoOpCommandAudit {
    fn record(&self, _entry: &CommandLogEntry) {}
}

/// Appends one JSON line per entry to `path`, flushing per record so a
/// crash does not lose the tail of the audit trail.
pub struct FileCommandLog {
    path: PathBuf,
    inner: Mutex<()>,
}

impl FileCommandLog {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            inner: Mutex::new(()),
        }
    }
}

impl CommandAudit for FileCommandLog {
    fn record(&self, entry: &CommandLogEntry) {
        // Best-effort: a failed append must never fail the command it audits,
        // and the warning carries no entry content.
        let Ok(_guard) = self.inner.lock() else {
            log::warn!("could not record a command audit entry");
            return;
        };
        let mut owned = entry.clone();
        if let Some(command) = &owned.command {
            owned.command = Some(truncate_command(command));
        }
        let Ok(mut line) = serde_json::to_string(&owned) else {
            log::warn!("could not record a command audit entry");
            return;
        };
        line.push('\n');
        if let Some(parent) = self.path.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                log::warn!("could not record a command audit entry");
                return;
            }
        }
        use std::io::Write;
        let result = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .and_then(|mut file| {
                file.write_all(line.as_bytes())?;
                file.flush()
            });
        if result.is_err() {
            log::warn!("could not record a command audit entry");
        }
    }
}

pub fn truncate_command(command: &str) -> String {
    command.chars().take(MAX_COMMAND_CHARS).collect()
}

fn newest_first(entries: Vec<CommandLogEntry>, limit: usize) -> Vec<CommandLogEntry> {
    entries.into_iter().rev().take(limit).collect()
}

pub fn list(path: &Path) -> Result<Vec<CommandLogEntry>, AppError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => {
            return Err(AppError::Io("the command log could not be read".into()));
        }
    };
    let content = String::from_utf8_lossy(&bytes);
    let entries: Vec<CommandLogEntry> = content
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() {
                None
            } else {
                serde_json::from_str(line).ok()
            }
        })
        .collect();
    Ok(newest_first(entries, MAX_ENTRIES))
}

pub fn clear(path: &Path) -> Result<(), AppError> {
    let map_err = || AppError::Io("the command log could not be cleared".into());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| map_err())?;
    }
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map_err(|_| map_err())?;
    file.flush().map_err(|_| map_err())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(ts: i64, command: &str) -> CommandLogEntry {
        CommandLogEntry {
            ts,
            profile_id: "p1".into(),
            label: "Contabo 2".into(),
            kind: "exec".into(),
            command: Some(command.into()),
            exit_code: Some(0),
            duration_ms: Some(12),
        }
    }

    #[test]
    fn append_roundtrips_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_FILE_NAME);
        let log = FileCommandLog::new(path.clone());
        log.record(&entry(1, "uptime"));
        log.record(&entry(2, "id"));
        let listed = list(&path).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].command.as_deref(), Some("id"));
        assert_eq!(listed[1].command.as_deref(), Some("uptime"));
        assert_eq!(listed[0].profile_id, "p1");
        assert_eq!(listed[0].label, "Contabo 2");
        assert_eq!(listed[0].kind, "exec");
        assert_eq!(listed[0].exit_code, Some(0));
        assert_eq!(listed[0].duration_ms, Some(12));
    }

    #[test]
    fn list_caps_at_200_newest() {
        let entries: Vec<CommandLogEntry> =
            (0..250).map(|i| entry(i, &format!("cmd-{i}"))).collect();
        let capped = newest_first(entries, MAX_ENTRIES);
        assert_eq!(capped.len(), 200);
        assert_eq!(capped[0].command.as_deref(), Some("cmd-249"));
        assert_eq!(capped[199].command.as_deref(), Some("cmd-50"));
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_FILE_NAME);
        let log = FileCommandLog::new(path.clone());
        log.record(&entry(1, "uptime"));
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "not json").unwrap();
        writeln!(file, "{{\"ts\":2}}").unwrap();
        drop(file);
        log.record(&entry(3, "id"));
        let listed = list(&path).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].command.as_deref(), Some("id"));
    }

    #[test]
    fn clear_truncates_and_creates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join(LOG_FILE_NAME);
        clear(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        let log = FileCommandLog::new(path.clone());
        log.record(&entry(1, "uptime"));
        clear(&path).unwrap();
        assert!(list(&path).unwrap().is_empty());
    }

    #[test]
    fn a_missing_file_lists_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(list(&dir.path().join(LOG_FILE_NAME)).unwrap().is_empty());
    }

    #[test]
    fn commands_are_truncated_to_500_chars() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_FILE_NAME);
        let log = FileCommandLog::new(path.clone());
        let long = "x".repeat(600);
        let mut e = entry(1, &long);
        e.command = Some(long);
        log.record(&e);
        let listed = list(&path).unwrap();
        assert_eq!(listed[0].command.as_ref().unwrap().chars().count(), 500);
    }

    #[test]
    fn entry_serializes_the_camel_case_contract() {
        let value = serde_json::to_value(CommandLogEntry {
            ts: 42,
            profile_id: "p1".into(),
            label: "L".into(),
            kind: "secret-denied".into(),
            command: None,
            exit_code: None,
            duration_ms: None,
        })
        .unwrap();
        assert_eq!(value["ts"], 42);
        assert_eq!(value["profileId"], "p1");
        assert_eq!(value["label"], "L");
        assert_eq!(value["kind"], "secret-denied");
        assert!(value["command"].is_null());
        assert!(value["exitCode"].is_null());
        assert!(value["durationMs"].is_null());
    }
}
