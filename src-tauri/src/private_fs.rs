//! The platform equivalent of `0700`/`0600` for paths that hold secrets.
//!
//! On unix a file mode is enough. Windows has no modes: the same protection is
//! a DACL that grants the current user only, applied with the system `icacls`
//! tool. The functions here return the failure to the caller, which decides
//! whether it is fatal; nothing here ever prints a path or a secret.

use std::path::Path;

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
    let output = Command::new("icacls")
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
    let output = Command::new("whoami")
        .args(["/user", "/fo", "csv"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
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
