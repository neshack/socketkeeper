//! Command audit log (`command-log.jsonl` in the app data directory).
//!
//! One JSON object per line, camelCase. Entries name the profile, the kind
//! of activity and — for exec entries — the command and its exit code. The
//! log never carries secret values, typed shell input or prompt text: the
//! secret gate records only that a decision happened, never what it was.

use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::model::now_millis;

pub const LOG_FILE_NAME: &str = "command-log.jsonl";
/// Most entries `list_command_log` returns, newest first.
pub const MAX_ENTRIES: usize = 200;
/// Commands are truncated to this many characters in the recorder.
pub const MAX_COMMAND_CHARS: usize = 500;
/// Maximum file size before `FileCommandLog::record` rotates to the newest lines.
const MAX_LOG_BYTES: u64 = 10 * 1024 * 1024;
const ROTATE_KEEP_LINES: usize = 10_000;
/// Internal marker appended when a profile clear races a lockless writer.
const CLEAR_MARKER_KIND: &str = "clear";
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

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

fn lock_path_for(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(LOG_FILE_NAME);
    let lock_name = format!("{name}.lock");
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(lock_name),
        _ => PathBuf::from(lock_name),
    }
}

/// Serializes appends, rotation and clears across threads and processes that
/// cooperate on the same log directory (the app and the MCP server).
fn acquire_log_lock(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        crate::private_fs::ensure_private_dir(parent)?;
    }
    let lock_path = lock_path_for(path);
    let mut options = std::fs::OpenOptions::new();
    options.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&lock_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    }
    file.lock()?;
    Ok(file)
}

fn append_line(path: &Path, line: &str) -> std::io::Result<u64> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path).and_then(|mut file| {
        crate::private_fs::set_mode(&file, 0o600)?;
        file.write_all(line.as_bytes())?;
        file.flush()?;
        Ok(file.metadata().map(|m| m.len()).unwrap_or(0))
    })
}

fn temp_sibling(path: &Path, fallback_name: &str) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(fallback_name);
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{name}.tmp.{}.{seq}", std::process::id());
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    }
}

fn write_private_temp(tmp: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| -> std::io::Result<()> {
        let mut file = options.open(tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

/// Replaces the log with `bytes` only if nobody appended since `expected_len`.
/// Returns false when the file grew concurrently, so the caller can fall back
/// to an append-only tombstone instead of dropping those entries.
fn rewrite_log_if_unchanged(path: &Path, expected_len: u64, bytes: &[u8]) -> std::io::Result<bool> {
    let tmp = temp_sibling(path, LOG_FILE_NAME);
    write_private_temp(&tmp, bytes)?;
    let current_len = std::fs::metadata(path)?.len();
    if current_len != expected_len {
        let _ = std::fs::remove_file(&tmp);
        return Ok(false);
    }
    if let Err(error) = crate::private_fs::restrict_path(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(true)
}

impl CommandAudit for FileCommandLog {
    fn record(&self, entry: &CommandLogEntry) {
        // Best-effort: a failed append must never fail the command it audits,
        // and the warning carries no entry content.
        let Ok(_guard) = self.inner.lock() else {
            log::warn!("could not record a command audit entry");
            return;
        };
        let Ok(_file_lock) = acquire_log_lock(&self.path) else {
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
        let Ok(len) = append_line(&self.path, &line) else {
            log::warn!("could not record a command audit entry");
            return;
        };
        if len > MAX_LOG_BYTES && rotate_log(&self.path, ROTATE_KEEP_LINES).is_err() {
            log::warn!("could not rotate the command audit log");
        }
    }
}

fn rotate_log(path: &Path, keep_lines: usize) -> Result<(), AppError> {
    let bytes = std::fs::read(path)?;
    let content = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = content
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let start = lines.len().saturating_sub(keep_lines);
    let mut rotated = lines[start..].join("\n");
    if !rotated.is_empty() {
        rotated.push('\n');
    }
    crate::private_fs::write_private_atomic(path, rotated.as_bytes())
}

pub fn truncate_command(command: &str) -> String {
    command.chars().take(MAX_COMMAND_CHARS).collect()
}

fn newest_first(entries: Vec<CommandLogEntry>, limit: usize) -> Vec<CommandLogEntry> {
    entries.into_iter().rev().take(limit).collect()
}

fn read_entries(path: &Path) -> Result<Vec<CommandLogEntry>, AppError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => {
            return Err(AppError::Io("the command log could not be read".into()));
        }
    };
    let mut entries = Vec::new();
    for raw_line in bytes.split(|&b| b == b'\n') {
        let trimmed = raw_line.trim_ascii();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(text) = std::str::from_utf8(trimmed) else {
            continue;
        };
        let Ok(entry) = serde_json::from_str::<CommandLogEntry>(text) else {
            continue;
        };
        if entry.kind == CLEAR_MARKER_KIND {
            entries.retain(|existing: &CommandLogEntry| existing.profile_id != entry.profile_id);
        } else {
            entries.push(entry);
        }
    }
    Ok(entries)
}

fn entries_for(path: &Path, profile_id: Option<&str>) -> Result<Vec<CommandLogEntry>, AppError> {
    let entries = read_entries(path)?;
    Ok(entries
        .into_iter()
        .filter(|entry| profile_id.is_none_or(|id| entry.profile_id == id))
        .collect())
}

pub fn list_for(path: &Path, profile_id: Option<&str>) -> Result<Vec<CommandLogEntry>, AppError> {
    Ok(newest_first(entries_for(path, profile_id)?, MAX_ENTRIES))
}

fn create_empty_private_log(path: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = crate::private_fs::create_private_file(path, 0o600)?;
    file.flush()?;
    drop(file);
    crate::private_fs::restrict_path(path)
}

fn filter_out_profile(bytes: &[u8], target: &str) -> Vec<u8> {
    let mut kept: Vec<&[u8]> = Vec::new();
    for raw_line in bytes.split(|&b| b == b'\n') {
        let trimmed = raw_line.trim_ascii();
        if trimmed.is_empty() {
            continue;
        }
        let drop_line = std::str::from_utf8(trimmed)
            .ok()
            .and_then(|line| serde_json::from_str::<CommandLogEntry>(line).ok())
            .is_some_and(|entry| entry.profile_id == target);
        if !drop_line {
            kept.push(raw_line);
        }
    }
    let mut out = Vec::new();
    for line in kept {
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out
}

pub fn clear_for(path: &Path, profile_id: Option<&str>) -> Result<(), AppError> {
    let map_err = || AppError::Io("the command log could not be cleared".into());
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        crate::private_fs::ensure_private_dir(parent).map_err(|_| map_err())?;
    }
    let _lock = acquire_log_lock(path).map_err(|_| map_err())?;
    let Some(target) = profile_id else {
        create_empty_private_log(path).map_err(|_| map_err())?;
        return Ok(());
    };
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            create_empty_private_log(path).map_err(|_| map_err())?;
            return Ok(());
        }
        Err(_) => return Err(map_err()),
    };
    let original_len = bytes.len() as u64;
    let filtered = filter_out_profile(&bytes, target);
    let rewritten =
        rewrite_log_if_unchanged(path, original_len, &filtered).map_err(|_| map_err())?;
    if !rewritten {
        // An external writer that ignores the lock appended while we filtered.
        // A tombstone hides prior rows for this profile without losing any of
        // those concurrent entries; the next clean rewrite removes both rows
        // and marker.
        let marker = CommandLogEntry {
            ts: now_millis(),
            profile_id: target.to_string(),
            label: String::new(),
            kind: CLEAR_MARKER_KIND.to_string(),
            command: None,
            exit_code: None,
            duration_ms: None,
        };
        let Ok(mut line) = serde_json::to_string(&marker) else {
            return Err(map_err());
        };
        line.push('\n');
        append_line(path, &line).map_err(|_| map_err())?;
    }
    Ok(())
}

fn kind_label(kind: &str) -> &str {
    match kind {
        "exec" => "Comando",
        "shell" => "Shell",
        "secret-approved" => "Secreto aprobado",
        "secret-denied" => "Secreto denegado",
        other => other,
    }
}

fn format_local_timestamp(ts: i64) -> String {
    match DateTime::<Utc>::from_timestamp_millis(ts) {
        Some(utc) => utc
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
        None => format!("ts={ts}"),
    }
}

fn format_local_with_offset(ts: i64) -> String {
    match DateTime::<Utc>::from_timestamp_millis(ts) {
        Some(utc) => utc
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S %:z")
            .to_string(),
        None => format!("ts={ts}"),
    }
}

fn format_duration(duration_ms: i64) -> String {
    if duration_ms < 1000 {
        format!("{duration_ms} ms")
    } else {
        format!("{:.1} s", duration_ms as f64 / 1000.0)
    }
}

fn fence_for(text: &str) -> String {
    let mut longest = 0usize;
    let mut current = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
}

pub fn render_report(scope_label: &str, entries: &[CommandLogEntry], generated_ms: i64) -> String {
    let mut out = String::new();
    out.push_str("# Reporte de actividad — Socketkeeper\n\n");
    out.push_str(&format!("- **Alcance:** {scope_label}\n"));
    out.push_str(&format!(
        "- **Generado:** {}\n",
        format_local_with_offset(generated_ms)
    ));
    out.push_str(&format!("- **Entradas:** {}\n", entries.len()));
    if let (Some(first), Some(last)) = (entries.first(), entries.last()) {
        out.push_str(&format!(
            "- **Rango:** {} — {}\n",
            format_local_timestamp(first.ts),
            format_local_timestamp(last.ts)
        ));
    }
    out.push_str("\n## Actividad\n");
    if entries.is_empty() {
        out.push_str("\nSin actividad registrada.\n");
        return out;
    }
    out.push('\n');
    for (index, entry) in entries.iter().enumerate() {
        out.push_str(&format!(
            "### {}. {} · {}\n\n",
            index + 1,
            format_local_timestamp(entry.ts),
            kind_label(&entry.kind)
        ));
        out.push_str(&format!("- **Perfil:** {}\n", entry.label));
        match entry.command.as_deref() {
            Some(command) => {
                let fence = fence_for(command);
                out.push_str(&format!(
                    "- **Comando:**\n\n{fence}text\n{command}\n{fence}\n\n"
                ));
            }
            None => {
                let detail = match entry.kind.as_str() {
                    "shell" => "Sesión interactiva (shell)",
                    "secret-denied" => "Solicitud de secreto denegada por el operador",
                    "secret-approved" => "Solicitud de secreto aprobada por el operador",
                    other => other,
                };
                out.push_str(&format!("- **Detalle:** {detail}\n"));
            }
        }
        if let Some(exit_code) = entry.exit_code {
            out.push_str(&format!("- **Salida:** {exit_code}\n"));
        }
        if let Some(duration_ms) = entry.duration_ms {
            out.push_str(&format!(
                "- **Duración:** {}\n",
                format_duration(duration_ms)
            ));
        }
        out.push('\n');
    }
    out
}

fn write_report(destination: &Path, report: &str) -> Result<(), AppError> {
    let map_err = || AppError::Io("the activity report could not be written".into());
    let tmp = temp_sibling(destination, "report.md");
    write_private_temp(&tmp, report.as_bytes()).map_err(|_| map_err())?;
    let result = (|| -> Result<(), AppError> {
        crate::private_fs::restrict_path(&tmp).map_err(|_| map_err())?;
        std::fs::rename(&tmp, destination).map_err(|_| map_err())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub fn export_report(
    log_path: &Path,
    destination: &Path,
    profile_id: Option<&str>,
    generated_ms: i64,
) -> Result<(), AppError> {
    let mut entries = entries_for(log_path, profile_id)?;
    entries.sort_by_key(|entry| entry.ts);
    let scope_label = match profile_id {
        None => "Todos los perfiles".to_string(),
        Some(id) => entries
            .iter()
            .rev()
            .find(|entry| entry.profile_id == id)
            .map(|entry| entry.label.clone())
            .unwrap_or_else(|| id.to_string()),
    };
    let report = render_report(&scope_label, &entries, generated_ms);
    write_report(destination, &report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone};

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

    fn local_ms(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> i64 {
        Local
            .with_ymd_and_hms(year, month, day, hour, minute, second)
            .single()
            .expect("valid local time")
            .timestamp_millis()
    }

    #[test]
    fn append_roundtrips_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_FILE_NAME);
        let log = FileCommandLog::new(path.clone());
        log.record(&entry(1, "uptime"));
        log.record(&entry(2, "id"));
        let listed = list_for(&path, None).unwrap();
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
    fn list_for_profile_filters_before_capping() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_FILE_NAME);
        let log = FileCommandLog::new(path.clone());
        for i in 0..205 {
            log.record(&CommandLogEntry::new(
                "p1",
                "Contabo 2",
                "exec",
                Some(format!("p1-cmd-{i}")),
                Some(0),
                Some(1),
            ));
        }
        log.record(&CommandLogEntry::new(
            "p2",
            "Roadmap staging",
            "exec",
            Some("p2-cmd".into()),
            Some(0),
            Some(2),
        ));

        let p2 = list_for(&path, Some("p2")).unwrap();
        assert_eq!(p2.len(), 1);
        assert_eq!(p2[0].command.as_deref(), Some("p2-cmd"));

        let p1 = list_for(&path, Some("p1")).unwrap();
        assert_eq!(p1.len(), MAX_ENTRIES);
        assert_eq!(p1[0].command.as_deref(), Some("p1-cmd-204"));

        let all = list_for(&path, None).unwrap();
        assert_eq!(all.len(), MAX_ENTRIES);
        assert_eq!(all[0].profile_id, "p2");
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
        let listed = list_for(&path, Some("p1")).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].command.as_deref(), Some("id"));
    }

    #[test]
    fn clear_truncates_and_creates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join(LOG_FILE_NAME);
        clear_for(&path, None).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        let log = FileCommandLog::new(path.clone());
        log.record(&entry(1, "uptime"));
        clear_for(&path, None).unwrap();
        assert!(list_for(&path, None).unwrap().is_empty());
    }

    #[test]
    fn clear_for_profile_keeps_other_profiles_and_malformed_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_FILE_NAME);
        let log = FileCommandLog::new(path.clone());
        log.record(&entry(1, "p1-cmd-a"));
        log.record(&CommandLogEntry::new(
            "p2",
            "Roadmap staging",
            "exec",
            Some("p2-cmd".into()),
            Some(0),
            Some(4),
        ));
        log.record(&entry(3, "p1-cmd-b"));
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "not json").unwrap();
        drop(file);

        clear_for(&path, Some("p1")).unwrap();

        let remaining = list_for(&path, None).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].profile_id, "p2");
        assert_eq!(remaining[0].command.as_deref(), Some("p2-cmd"));
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("not json"), "unparsable lines stay untouched");
        assert!(!raw.contains("p1-cmd-a"));
        assert!(!raw.contains("p1-cmd-b"));

        clear_for(&path, Some("p2")).unwrap();
        assert!(list_for(&path, None).unwrap().is_empty());
    }

    #[test]
    fn a_missing_file_lists_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            list_for(&dir.path().join(LOG_FILE_NAME), None)
                .unwrap()
                .is_empty()
        );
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
        let listed = list_for(&path, None).unwrap();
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

    #[test]
    fn report_lists_entries_chronologically_with_local_datetime_and_details() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join(LOG_FILE_NAME);
        let destination = dir.path().join("reporte.md");
        let log = FileCommandLog::new(log_path.clone());
        log.record(&CommandLogEntry {
            ts: local_ms(2026, 12, 31, 13, 40, 2),
            profile_id: "p1".into(),
            label: "Contabo 2".into(),
            kind: "exec".into(),
            command: Some("uptime && df -h /".into()),
            exit_code: Some(0),
            duration_ms: Some(842),
        });
        log.record(&CommandLogEntry {
            ts: local_ms(2026, 12, 31, 13, 41, 5),
            profile_id: "p2".into(),
            label: "Roadmap staging".into(),
            kind: "secret-approved".into(),
            command: None,
            exit_code: None,
            duration_ms: None,
        });
        log.record(&CommandLogEntry {
            ts: local_ms(2026, 12, 31, 13, 42, 10),
            profile_id: "p1".into(),
            label: "Contabo 2".into(),
            kind: "shell".into(),
            command: None,
            exit_code: Some(130),
            duration_ms: Some(47_300),
        });

        export_report(
            &log_path,
            &destination,
            Some("p1"),
            local_ms(2026, 12, 31, 14, 5, 10),
        )
        .unwrap();

        let report = std::fs::read_to_string(&destination).unwrap();
        assert!(report.starts_with("# Reporte de actividad — Socketkeeper\n"));
        assert!(report.contains("- **Alcance:** Contabo 2"));
        assert!(report.contains("- **Generado:** 2026-12-31 14:05:10"));
        assert!(report.contains("- **Entradas:** 2"));
        assert!(report.contains("- **Rango:** 2026-12-31 13:40:02 — 2026-12-31 13:42:10"));
        assert!(report.contains("### 1. 2026-12-31 13:40:02 · Comando"));
        assert!(report.contains("uptime && df -h /"));
        assert!(report.contains("- **Salida:** 0"));
        assert!(report.contains("- **Duración:** 842 ms"));
        assert!(report.contains("### 2. 2026-12-31 13:42:10 · Shell"));
        assert!(report.contains("- **Salida:** 130"));
        assert!(report.contains("- **Duración:** 47.3 s"));
        assert!(!report.contains("Roadmap staging"));
        assert!(!report.contains("Secreto aprobado"));
    }

    #[test]
    fn report_for_all_profiles_includes_secret_decisions_without_values() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join(LOG_FILE_NAME);
        let destination = dir.path().join("reporte.md");
        let log = FileCommandLog::new(log_path.clone());
        log.record(&CommandLogEntry {
            ts: local_ms(2026, 12, 31, 13, 40, 2),
            profile_id: "p1".into(),
            label: "Contabo 2".into(),
            kind: "secret-approved".into(),
            command: None,
            exit_code: None,
            duration_ms: None,
        });
        log.record(&CommandLogEntry {
            ts: local_ms(2026, 12, 31, 13, 41, 5),
            profile_id: "p2".into(),
            label: "Roadmap staging".into(),
            kind: "secret-denied".into(),
            command: None,
            exit_code: None,
            duration_ms: None,
        });

        export_report(
            &log_path,
            &destination,
            None,
            local_ms(2026, 12, 31, 14, 5, 10),
        )
        .unwrap();

        let report = std::fs::read_to_string(&destination).unwrap();
        assert!(report.contains("- **Alcance:** Todos los perfiles"));
        assert!(report.contains("- **Entradas:** 2"));
        assert!(report.contains("Contabo 2"));
        assert!(report.contains("Roadmap staging"));
        assert!(report.contains("Secreto aprobado"));
        assert!(report.contains("Secreto denegado"));
    }

    #[test]
    fn empty_report_is_still_well_formed() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join(LOG_FILE_NAME);
        let destination = dir.path().join("reporte.md");
        export_report(&log_path, &destination, Some("p1"), 0).unwrap();
        let report = std::fs::read_to_string(&destination).unwrap();
        assert!(report.contains("- **Entradas:** 0"));
        assert!(report.contains("Sin actividad registrada."));
    }

    #[test]
    fn export_report_errors_when_destination_cannot_be_written() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join(LOG_FILE_NAME);
        let log = FileCommandLog::new(log_path.clone());
        log.record(&entry(1, "uptime"));
        let destination = dir.path().join("missing").join("reporte.md");
        assert!(export_report(&log_path, &destination, None, 0).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn command_log_uses_private_0600_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private").join(LOG_FILE_NAME);
        let log = FileCommandLog::new(path.clone());
        log.record(&entry(1, "uptime"));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        clear_for(&path, None).unwrap();
        let mode_after_clear = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode_after_clear, 0o600);
    }

    #[test]
    fn command_log_rotates_over_ten_mib_keeping_newest_ten_thousand_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_FILE_NAME);
        let log = FileCommandLog::new(path.clone());

        let pad = "a".repeat(450);
        let seed_count = 21_000usize;
        let mut seed = String::new();
        for i in 0..seed_count {
            let line = serde_json::to_string(&entry(i as i64, &format!("cmd-{i}-{pad}"))).unwrap();
            seed.push_str(&line);
            seed.push('\n');
        }
        assert!(seed.len() > MAX_LOG_BYTES as usize);
        std::fs::write(&path, seed.as_bytes()).unwrap();

        log.record(&entry(21_001, "newest-cmd"));

        let rotated = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = rotated.lines().collect();
        assert_eq!(lines.len(), ROTATE_KEEP_LINES);
        let first_retained = seed_count + 1 - ROTATE_KEEP_LINES;
        assert!(
            lines
                .first()
                .unwrap()
                .contains(&format!("\"command\":\"cmd-{first_retained}-")),
            "oldest retained line should be cmd-{first_retained}"
        );
        assert!(
            lines.last().unwrap().contains("\"command\":\"newest-cmd\""),
            "newest appended line must be retained"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn clear_for_profile_keeps_concurrent_other_profile_entries() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(LOG_FILE_NAME);
        let mut seed = String::new();
        for i in 0..12_000 {
            seed.push_str(
                &serde_json::to_string(&CommandLogEntry::new(
                    "p1",
                    "A",
                    "exec",
                    Some(format!("p1-{i}")),
                    Some(0),
                    Some(1),
                ))
                .unwrap(),
            );
            seed.push('\n');
        }
        std::fs::write(&log, seed).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let appended = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(0));
        let (log2, stop2, appended2) = (log.clone(), stop.clone(), appended.clone());
        let writer = std::thread::spawn(move || {
            use std::io::Write;
            while !stop2.load(std::sync::atomic::Ordering::Relaxed) {
                let mut file = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&log2)
                    .unwrap();
                writeln!(
                    file,
                    "{}",
                    serde_json::to_string(&CommandLogEntry::new(
                        "p2",
                        "B",
                        "exec",
                        Some("keep".into()),
                        Some(0),
                        Some(1),
                    ))
                    .unwrap()
                )
                .unwrap();
                file.sync_all().unwrap();
                appended2.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        });
        for _ in 0..100 {
            if appended.load(std::sync::atomic::Ordering::Relaxed) > 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        clear_for(&log, Some("p1")).unwrap();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        writer.join().unwrap();

        let raw = std::fs::read_to_string(&log).unwrap();
        let kept_p2 = raw.lines().filter(|line| line.contains("\"p2\"")).count() as i64;
        assert_eq!(
            kept_p2,
            appended.load(std::sync::atomic::Ordering::Relaxed),
            "no concurrent entry from another profile may be lost"
        );
        assert!(
            list_for(&log, Some("p1")).unwrap().is_empty(),
            "old p1 entries stay hidden even when a lockless writer forced the tombstone path"
        );
        assert_eq!(list_for(&log, Some("p2")).unwrap().len() as i64, kept_p2);
    }

    #[test]
    fn a_clear_marker_hides_only_prior_entries_of_its_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_FILE_NAME);
        let mut content = String::new();
        content.push_str(&serde_json::to_string(&entry(1, "p1-old")).unwrap());
        content.push('\n');
        content.push_str(
            &serde_json::to_string(&CommandLogEntry::new(
                "p1",
                "",
                CLEAR_MARKER_KIND,
                None,
                None,
                None,
            ))
            .unwrap(),
        );
        content.push('\n');
        content.push_str(&serde_json::to_string(&entry(3, "p1-new")).unwrap());
        content.push('\n');
        content.push_str(
            &serde_json::to_string(&CommandLogEntry::new(
                "p2",
                "Roadmap staging",
                "exec",
                Some("p2-live".into()),
                Some(0),
                Some(1),
            ))
            .unwrap(),
        );
        content.push('\n');
        std::fs::write(&path, content).unwrap();

        let p1 = list_for(&path, Some("p1")).unwrap();
        assert_eq!(p1.len(), 1);
        assert_eq!(p1[0].command.as_deref(), Some("p1-new"));
        let p2 = list_for(&path, Some("p2")).unwrap();
        assert_eq!(p2.len(), 1);
        assert_eq!(p2[0].command.as_deref(), Some("p2-live"));
    }

    #[test]
    fn clear_for_profile_preserves_invalid_utf8_lines_from_other_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_FILE_NAME);
        let mut raw = Vec::new();
        raw.extend_from_slice(
            serde_json::to_string(&entry(1, "p1-cmd"))
                .unwrap()
                .as_bytes(),
        );
        raw.push(b'\n');
        raw.extend_from_slice(&[0xff, 0xfe, b'b', b'a', b'd', b'\n']);
        raw.extend_from_slice(
            serde_json::to_string(&CommandLogEntry::new(
                "p2",
                "B",
                "exec",
                Some("p2-cmd".into()),
                Some(0),
                Some(1),
            ))
            .unwrap()
            .as_bytes(),
        );
        raw.push(b'\n');
        std::fs::write(&path, raw).unwrap();

        clear_for(&path, Some("p1")).unwrap();

        let after = std::fs::read(&path).unwrap();
        assert!(after.windows(2).any(|pair| pair == [0xff, 0xfe]));
        assert_eq!(list_for(&path, Some("p2")).unwrap().len(), 1);
        assert!(list_for(&path, Some("p1")).unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn export_report_keeps_parent_mode_and_writes_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("shared");
        std::fs::create_dir(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        let log = dir.path().join(LOG_FILE_NAME);
        let l = FileCommandLog::new(log.clone());
        l.record(&entry(1, "uptime"));
        let dest = parent.join("r.md");
        export_report(&log, &dest, None, 0).unwrap();
        assert_eq!(
            std::fs::metadata(&parent).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(
            std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn report_fences_backticks_and_isolates_profiles_and_renames() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(LOG_FILE_NAME);
        let t = local_ms(2026, 12, 31, 13, 0, 0);
        let l = FileCommandLog::new(log.clone());
        l.record(&CommandLogEntry {
            ts: t,
            label: "Old".into(),
            command: Some("echo ```x```".into()),
            ..entry(0, "")
        });
        l.record(&CommandLogEntry::new(
            "p2",
            "Other",
            "exec",
            Some("cat /etc/shadow".into()),
            Some(0),
            Some(1),
        ));
        l.record(&CommandLogEntry::new(
            "p1",
            "New",
            "exec",
            Some("id".into()),
            Some(0),
            Some(1),
        ));
        let dest = dir.path().join("r.md");
        export_report(&log, &dest, Some("p1"), t + 1000).unwrap();
        let r = std::fs::read_to_string(&dest).unwrap();
        assert!(r.contains("- **Alcance:** New"));
        assert!(!r.contains("Other") && !r.contains("cat /etc/shadow"));
        assert!(r.contains("````text\necho ```x```\n````"));
        let rpos = r.find("```text\nid\n```").unwrap();
        assert!(r.find("echo ```x```").unwrap() < rpos);
    }
}
