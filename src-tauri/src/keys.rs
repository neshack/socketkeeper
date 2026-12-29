use zeroize::Zeroizing;

use crate::error::AppError;
use crate::model::{KeyRecord, now_millis};

/// Result of reading a key file: the record to store, whether a conversion
/// happened, and the detected source format.
pub struct ParsedKey {
    pub record: KeyRecord,
    pub converted: bool,
    pub source_format: String,
}

impl std::fmt::Debug for ParsedKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ParsedKey")
            .field("record", &self.record)
            .field("converted", &self.converted)
            .field("source_format", &self.source_format)
            .finish()
    }
}

/// Reads a key file's text and returns a normalized OpenSSH private key.
///
/// Supported today: PuTTY PPK v2/v3 (encrypted or not) and OpenSSH. Classic
/// PEM/PKCS#1 is reported as unsupported rather than half-parsed, because a
/// silent misread of a private key is worse than an honest refusal.
pub fn parse_key_text(
    label: &str,
    text: &str,
    passphrase: Option<String>,
) -> Result<ParsedKey, AppError> {
    let trimmed = text.trim();

    if trimmed.starts_with("PuTTY-User-Key-File") {
        let encrypted = ppk_is_encrypted(trimmed);
        let pass = match (encrypted, passphrase) {
            (true, Some(p)) => Some(p),
            (true, None) => {
                return Err(AppError::BadKey(
                    "this PuTTY key is encrypted and needs its passphrase".into(),
                ));
            }
            (false, _) => None,
        };
        let key = ssh_key::PrivateKey::from_ppk(trimmed, pass)
            .map_err(|e| AppError::BadKey(describe(&e)))?;
        return build(label, &key, "ppk", true);
    }

    if trimmed.contains("-----BEGIN OPENSSH PRIVATE KEY-----") {
        let parsed = ssh_key::PrivateKey::from_openssh(trimmed)
            .map_err(|e| AppError::BadKey(describe(&e)))?;
        let key = if parsed.is_encrypted() {
            let pass = Zeroizing::new(passphrase.ok_or_else(|| {
                AppError::BadKey("this OpenSSH key is encrypted and needs its passphrase".into())
            })?);
            parsed
                .decrypt(pass.as_bytes())
                .map_err(|e| AppError::BadKey(describe(&e)))?
        } else {
            parsed
        };
        return build(label, &key, "openssh", false);
    }

    if trimmed.contains("-----BEGIN") {
        return Err(AppError::UnsupportedKey);
    }

    Err(AppError::BadKey(
        "the file does not look like a private key".into(),
    ))
}

fn ppk_is_encrypted(text: &str) -> bool {
    text.lines()
        .find_map(|line| line.strip_prefix("Encryption:"))
        .map(|value| value.trim() != "none")
        .unwrap_or(false)
}

fn build(
    label: &str,
    key: &ssh_key::PrivateKey,
    source: &str,
    converted: bool,
) -> Result<ParsedKey, AppError> {
    let mut openssh: Zeroizing<String> = key
        .to_openssh(ssh_key::LineEnding::LF)
        .map_err(|e| AppError::BadKey(describe(&e)))?;
    let record = KeyRecord {
        id: uuid::Uuid::new_v4().to_string(),
        label: label.to_string(),
        algorithm: key.algorithm().to_string(),
        fingerprint: key.fingerprint(ssh_key::HashAlg::Sha256).to_string(),
        source: source.to_string(),
        openssh_pem: std::mem::take(&mut *openssh),
        created_at: now_millis(),
    };
    Ok(ParsedKey {
        record,
        converted,
        source_format: source.to_string(),
    })
}

/// ssh-key errors describe the parser's problem. They never contain private key
/// bytes, so they are safe to surface, but the long tail is trimmed.
fn describe(error: &ssh_key::Error) -> String {
    let text = error.to_string();
    // Slice on character boundaries: an error message may contain non-ASCII.
    if text.chars().count() > 160 {
        let mut out: String = text.chars().take(157).collect();
        out.push_str("...");
        out
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn openssh_fixture() -> String {
        include_str!("../tests/fixtures/id_ed25519").to_string()
    }

    #[test]
    fn imports_an_openssh_key_without_conversion() {
        let parsed = parse_key_text("fixture", &openssh_fixture(), None).unwrap();
        assert_eq!(parsed.source_format, "openssh");
        assert!(!parsed.converted);
        assert_eq!(parsed.record.algorithm, "ssh-ed25519");
        assert!(parsed.record.fingerprint.starts_with("SHA256:"));
        assert!(parsed.record.openssh_pem.contains("OPENSSH PRIVATE KEY"));
    }

    #[test]
    fn rejects_garbage_without_echoing_it() {
        let err = parse_key_text("fixture", "this is not a key at all", None).unwrap_err();
        assert!(matches!(err, AppError::BadKey(_)));
        let message = err.to_string();
        assert!(!message.contains("this is not a key at all"));
    }

    #[test]
    fn detects_encrypted_ppk_and_refuses_without_passphrase() {
        let text = "PuTTY-User-Key-File-3: ssh-ed25519\nEncryption: aes256-cbc\nComment: x\n";
        let err = parse_key_text("fixture", text, None).unwrap_err();
        assert!(err.to_string().contains("passphrase"));
    }

    #[test]
    fn supports_putty_ppk_v3_and_converts_to_openssh() {
        let parsed =
            parse_key_text("cedim", include_str!("../tests/fixtures/ed25519.ppk"), None).unwrap();
        assert_eq!(parsed.source_format, "ppk");
        assert!(parsed.converted);
        assert_eq!(parsed.record.algorithm, "ssh-ed25519");
        assert!(parsed.record.openssh_pem.contains("OPENSSH PRIVATE KEY"));
        assert!(parsed.record.fingerprint.starts_with("SHA256:"));
    }

    #[test]
    fn supports_putty_ppk_v2() {
        let parsed = parse_key_text(
            "legacy",
            include_str!("../tests/fixtures/rsa3072-v2.ppk"),
            None,
        )
        .unwrap();
        assert_eq!(parsed.source_format, "ppk");
        assert_eq!(parsed.record.algorithm, "ssh-rsa");
        assert!(parsed.record.openssh_pem.contains("OPENSSH PRIVATE KEY"));
    }

    #[test]
    fn converted_keys_round_trip_through_openssh_keygen() {
        // The strongest acceptance check for S3: OpenSSH's own tool must accept
        // every converted key, not only the Rust parser that produced it.
        let cases: [(&str, Option<&str>); 4] = [
            (include_str!("../tests/fixtures/ed25519.ppk"), None),
            (include_str!("../tests/fixtures/rsa3072-v2.ppk"), None),
            (
                include_str!("../tests/fixtures/ed25519-enc.ppk"),
                Some("123"),
            ),
            (
                include_str!("../tests/fixtures/rsa3072-enc-v2.ppk"),
                Some("123"),
            ),
        ];
        for (text, pass) in cases {
            let parsed = parse_key_text("fixture", text, pass.map(str::to_string)).unwrap();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("id");
            std::fs::write(&path, &parsed.record.openssh_pem).unwrap();
            // ssh-keygen refuses a key other users can read: a unix mode or a
            // Windows ACL, depending on the platform.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
            #[cfg(windows)]
            crate::private_fs::restrict_windows(&path).unwrap();
            let output = std::process::Command::new("ssh-keygen")
                .arg("-y")
                .arg("-f")
                .arg(&path)
                .output()
                .expect("ssh-keygen must be available");
            assert!(
                output.status.success(),
                "ssh-keygen rejected the converted key: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    fn decrypts_an_encrypted_ppk_with_its_passphrase() {
        let parsed = parse_key_text(
            "encrypted",
            include_str!("../tests/fixtures/ed25519-enc.ppk"),
            Some("123".to_string()),
        )
        .unwrap();
        assert!(parsed.converted);
        assert!(parsed.record.openssh_pem.contains("OPENSSH PRIVATE KEY"));
    }

    #[test]
    fn a_wrong_passphrase_does_not_produce_a_key() {
        let error = parse_key_text(
            "encrypted",
            include_str!("../tests/fixtures/ed25519-enc.ppk"),
            Some("not-it".to_string()),
        )
        .unwrap_err();
        assert!(matches!(error, AppError::BadKey(_)));
    }

    #[test]
    fn every_supported_fixture_converts_to_a_loadable_openssh_key() {
        // The conversion is only trustworthy if OpenSSH's own parser accepts the
        // output, so each fixture round-trips through from_openssh.
        let cases: [(&str, Option<&str>); 4] = [
            (include_str!("../tests/fixtures/ed25519.ppk"), None),
            (include_str!("../tests/fixtures/rsa3072-v2.ppk"), None),
            (
                include_str!("../tests/fixtures/ed25519-enc.ppk"),
                Some("123"),
            ),
            (
                include_str!("../tests/fixtures/rsa3072-enc-v2.ppk"),
                Some("123"),
            ),
        ];
        for (text, passphrase) in cases {
            let parsed = parse_key_text("fixture", text, passphrase.map(str::to_string)).unwrap();
            let reloaded = ssh_key::PrivateKey::from_openssh(parsed.record.openssh_pem.as_str());
            assert!(reloaded.is_ok(), "converted key did not re-parse");
            assert_eq!(
                reloaded
                    .unwrap()
                    .fingerprint(ssh_key::HashAlg::Sha256)
                    .to_string(),
                parsed.record.fingerprint
            );
        }
    }

    fn encrypted_openssh_fixture(passphrase: &str) -> String {
        let key = ssh_key::PrivateKey::from_openssh(&openssh_fixture()).unwrap();
        let kdf = ssh_key::Kdf::Bcrypt {
            salt: vec![0x11; 16],
            rounds: 1,
        };
        let encrypted = key
            .encrypt_with(ssh_key::Cipher::Aes256Ctr, kdf, 0x1234_5678, passphrase)
            .unwrap();
        encrypted
            .to_openssh(ssh_key::LineEnding::LF)
            .unwrap()
            .to_string()
    }

    #[test]
    fn encrypted_openssh_key_requires_passphrase() {
        let pem = encrypted_openssh_fixture("correct-horse");
        let err = parse_key_text("enc-ssh", &pem, None).unwrap_err();
        assert!(matches!(err, AppError::BadKey(_)));
        assert!(err.to_string().contains("passphrase"));
    }

    #[test]
    fn encrypted_openssh_key_rejects_wrong_passphrase() {
        let pem = encrypted_openssh_fixture("correct-horse");
        let err = parse_key_text("enc-ssh", &pem, Some("wrong-horse".into())).unwrap_err();
        assert!(matches!(err, AppError::BadKey(_)));
    }

    #[test]
    fn encrypted_openssh_key_decrypts_with_right_passphrase() {
        let pem = encrypted_openssh_fixture("correct-horse");
        let parsed = parse_key_text("enc-ssh", &pem, Some("correct-horse".into())).unwrap();
        assert!(!parsed.converted);
        assert_eq!(parsed.source_format, "openssh");
        let stored = ssh_key::PrivateKey::from_openssh(&parsed.record.openssh_pem).unwrap();
        assert!(!stored.is_encrypted());
        let debug = format!("{parsed:?}");
        assert!(!debug.contains("BEGIN OPENSSH PRIVATE KEY"));
    }

    #[test]
    fn rejects_classic_pem_as_unsupported() {
        let classic = "-----BEGIN RSA PRIVATE KEY-----\nMIIE...\n-----END RSA PRIVATE KEY-----\n";
        let err = parse_key_text("classic", classic, None).unwrap_err();
        assert!(matches!(err, AppError::UnsupportedKey));
    }
}
