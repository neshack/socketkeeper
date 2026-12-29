//! The platform equivalent of `0700`/`0600` for paths that hold secrets.
//!
//! On unix a file mode is enough. Windows has no modes: the same protection is
//! a DACL that grants the current user only, applied with the system `icacls`
//! tool. The functions here return the failure to the caller, which decides
//! whether it is fatal; nothing here ever prints a path or a secret.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::AppError;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Creates `dir` and restricts it to the current user.
pub fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    restrict_windows(dir)?;
    Ok(())
}

/// Restricts an already-created path to the current user.
pub fn restrict_path(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        restrict_windows(path)?;
    }
    #[cfg(unix)]
    {
        let _ = path;
    }
    Ok(())
}

/// Applies a unix mode to an open file; a no-op on Windows, where the DACL is
/// set on the path by [`restrict_path`].
pub fn set_mode(file: &std::fs::File, mode: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    {
        let _ = (file, mode);
    }
    Ok(())
}

fn open_private_file(path: &Path, mode: u32, create_new: bool) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true);
    if create_new {
        opts.create_new(true);
    } else {
        opts.create(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    let file = opts.open(path)?;
    set_mode(&file, mode)?;
    Ok(file)
}

/// Creates or truncates a file with `mode` applied at open time on Unix.
#[allow(dead_code)]
pub fn create_private_file(path: &Path, mode: u32) -> std::io::Result<std::fs::File> {
    open_private_file(path, mode, false)
}

fn unique_temp_path(path: &Path) -> PathBuf {
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("private");
    let tmp_name = format!(".{name}.tmp.{pid}.{seq}");
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    }
}

/// Atomically writes `bytes` to `path` with `0o600` (or Windows current-user DACL)
/// applied to the temporary file before it is renamed into place.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        ensure_private_dir(dir)?;
    }
    let tmp = unique_temp_path(path);
    let result = (|| -> Result<(), AppError> {
        use std::io::Write;
        let mut file = open_private_file(&tmp, 0o600, true)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // Windows has no modes: the DACL is the protection, and it travels with
        // the file through the rename.
        restrict_path(&tmp)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(windows)]
fn system32_tool(name: &str) -> PathBuf {
    if let Some(root) = std::env::var_os("SystemRoot") {
        let candidate = PathBuf::from(root)
            .join("System32")
            .join(format!("{name}.exe"));
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(name)
}

/// Replaces the DACL of `path` with one full-control entry for the current
/// user. A directory entry is inheritable, so files created inside it start
/// private too.
#[cfg(windows)]
pub fn restrict_windows(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let sid = current_user_sid()?;
    let grant = if path.is_dir() {
        format!("*{sid}:(OI)(CI)F")
    } else {
        format!("*{sid}:F")
    };
    let output = Command::new(system32_tool("icacls"))
        .arg(path)
        .arg("/inheritance:r")
        .arg("/grant:r")
        .arg(grant)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "icacls could not restrict a private path: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

/// The current user's SID, from `whoami /user`. A SID is used instead of a
/// name because account names are localized and may not resolve at all
/// (an Azure AD account name failed icacls on the machine this was built on).
#[cfg(windows)]
fn current_user_sid() -> std::io::Result<String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use std::sync::OnceLock;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    static SID: OnceLock<String> = OnceLock::new();

    if let Some(sid) = SID.get() {
        return Ok(sid.clone());
    }
    let output = Command::new(system32_tool("whoami"))
        .args(["/user", "/fo", "csv"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if !output.status.success() {
        return Err(std::io::Error::other(format!(
            "whoami failed while determining current Windows user SID: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    // The labels around the SID are localized; the SID itself is not.
    for field in text.split('"') {
        let candidate = field.trim();
        if candidate.starts_with("S-1-") && candidate.matches('-').count() >= 4 {
            let _ = SID.set(candidate.to_string());
            return Ok(candidate.to_string());
        }
    }
    Err(std::io::Error::other(
        "could not determine the current Windows user SID",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_directory_is_created_and_still_exists() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested").join("private");
        ensure_private_dir(&target).unwrap();
        assert!(target.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }

    #[test]
    fn write_private_atomic_writes_file_with_private_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("vault.json");
        write_private_atomic(&target, b"secret-bytes").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"secret-bytes");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(entries.len(), 1, "no leftover temp files should remain");
    }

    #[test]
    fn create_private_file_sets_requested_mode() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("askpass.sh");
        let mut file = create_private_file(&target, 0o700).unwrap();
        file.write_all(b"#!/bin/sh\n").unwrap();
        drop(file);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_private_directory_grants_only_the_current_user() {
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("secret");
        std::fs::create_dir(&target).unwrap();
        restrict_windows(&target).unwrap();

        let output = Command::new("icacls").arg(&target).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            !text.contains("(I)"),
            "inherited entries must be gone: {text}"
        );
        assert!(
            text.contains("(F)"),
            "the current user keeps full control: {text}"
        );
    }
}
