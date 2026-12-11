use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// Resolve account password from:
///   1. Environment (`MYMAIL_ACCOUNT_PASSWORD_<ALIAS>` or `MYMAIL_PASSWORD`)
///   2. System keyring (`secret-tool lookup service mymail account <email>`)
///   3. Owner-only (0600) local secrets file `<data_dir>/secrets.json`
pub fn get_password(data_dir: &Path, email: &str) -> Result<Option<String>, String> {
    let alias = env_alias(email);
    if let Ok(val) = env::var(format!("MYMAIL_ACCOUNT_PASSWORD_{alias}")) {
        if !val.is_empty() {
            return Ok(Some(val));
        }
    }
    if let Ok(val) = env::var("MYMAIL_PASSWORD") {
        if !val.is_empty() {
            return Ok(Some(val));
        }
    }

    if let Ok(out) = Command::new("secret-tool")
        .args(["lookup", "service", "mymail", "account", email])
        .output()
    {
        if out.status.success() {
            let secret = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string();
            if !secret.is_empty() {
                return Ok(Some(secret));
            }
        }
    }

    let path = local_secrets_path(data_dir);
    if path.is_file() {
        let map = read_local_map(&path)?;
        if let Some(secret) = map.get(email) {
            return Ok(Some(secret.clone()));
        }
    }

    Ok(None)
}

/// Store password in system keyring via `secret-tool`, falling back to `0600` local file.
pub fn store_password(data_dir: &Path, email: &str, password: &str) -> Result<String, String> {
    if let Ok(mut child) = Command::new("secret-tool")
        .args([
            "store",
            "--label",
            &format!("MyMail ({email})"),
            "service",
            "mymail",
            "account",
            email,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(password.as_bytes());
        }
        if let Ok(status) = child.wait() {
            if status.success() {
                return Ok("system-keyring".to_string());
            }
        }
    }

    fs::create_dir_all(data_dir)
        .map_err(|e| format!("Failed to create data directory {}: {e}", data_dir.display()))?;
    let path = local_secrets_path(data_dir);
    let mut map = if path.is_file() {
        read_local_map(&path)?
    } else {
        BTreeMap::new()
    };
    map.insert(email.to_string(), password.to_string());
    write_local_map(&path, &map)?;
    Ok("local-0600".to_string())
}

pub fn delete_password(data_dir: &Path, email: &str) -> Result<(), String> {
    let _ = Command::new("secret-tool")
        .args(["clear", "service", "mymail", "account", email])
        .output();

    let path = local_secrets_path(data_dir);
    if path.is_file() {
        let mut map = read_local_map(&path)?;
        if map.remove(email).is_some() {
            write_local_map(&path, &map)?;
        }
    }
    Ok(())
}

fn local_secrets_path(data_dir: &Path) -> PathBuf {
    data_dir.join("secrets.json")
}

fn read_local_map(path: &Path) -> Result<BTreeMap<String, String>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read local secret store {}: {e}", path.display()))?;
    serde_json::from_str(&raw)
        .map_err(|e| format!("Invalid local secret store {}: {e}", path.display()))
}

fn write_local_map(path: &Path, map: &BTreeMap<String, String>) -> Result<(), String> {
    let payload = serde_json::to_string_pretty(map)
        .map_err(|e| format!("Failed to serialize local secrets: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, payload.as_bytes())
        .map_err(|e| format!("Failed to write temporary secret file: {e}"))?;
    #[cfg(unix)]
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("Failed to restrict secret file permissions: {e}"))?;
    fs::rename(&tmp, path)
        .map_err(|e| format!("Failed to persist secret file {}: {e}", path.display()))?;
    Ok(())
}

pub fn env_alias(email: &str) -> String {
    email
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}
