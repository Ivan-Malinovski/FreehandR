//! CLIProxyAPI's client key is not a provider key. Only the explicit local gateway may use the file;
//! neither a session nor a web request can choose its path or the listener that receives it.
use crate::util::{self, Obj};
use serde_json::{json, Value};

pub const ENV: &str = "CLIPROXY_API_KEY";

fn port() -> u16 {
    std::env::var("FREEHAND_CLIPROXY_PORT").map_or(8317, |s| s.parse().unwrap_or(0))
}

pub fn base() -> String {
    let port = port();
    format!("http://127.0.0.1:{port}/v1")
}

pub fn gateway() -> Value {
    json!({"api_base":base(),"api_key_env":ENV})
}

pub fn active(cfg: &Obj) -> bool {
    cfg.get("gateway").is_some_and(|g| g["api_key_env"] == ENV && *g == gateway())
}

/// Never export the file's contents to the shell or cache them across key rotation.
pub fn credential() -> Result<(String, &'static str), String> {
    if port() == 0 {
        return Err("Set FREEHAND_CLIPROXY_PORT to a port between 1 and 65535.".into());
    }
    let (key, source) = if let Some(key) = std::env::var(ENV).ok().filter(|s| !s.is_empty()) {
        (key, "environment")
    } else if let Some(key) = super::auth::Store::default().api_keys().get(ENV).and_then(Value::as_str) {
        (key.to_owned(), "saved")
    } else {
        let path = util::home_dir().join(".config/cliproxyapi/client-key");
        (std::fs::read_to_string(path).unwrap_or_default(), "client-key")
    };
    let key = key.trim();
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(format!("CLIProxy needs a valid ~/.config/cliproxyapi/client-key or {ENV}."));
    }
    Ok((key.to_owned(), source))
}

/// A session's effective API address can differ from the gateway's model-list endpoint.
pub fn request_key(cfg: &Obj) -> Result<String, String> {
    let base = base();
    let address = cfg.get("api_base").and_then(Value::as_str).unwrap_or_default();
    if !active(cfg) || (address != base && address != base.trim_end_matches("/v1")) {
        return Err("CLIProxy client keys can only be used with the configured local listener.".into());
    }
    credential().map(|(key, _)| key)
}

/// Opt in by linking ~/.freehand/rtk to the installed RTK executable. Do not search a project's PATH.
pub(super) fn rtk_command(cfg: &Obj, cmd: &str) -> Option<String> {
    if !active(cfg) || super::auth::home() != util::home_dir().join(".freehand") {
        return None;
    }
    wrap_rtk(&super::auth::home().join("rtk"), cmd)
}

fn wrap_rtk(bin: &std::path::Path, cmd: &str) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    // Only filter a standalone display command. Never feed compact output to a pipe, file, or another command.
    if cmd.contains(['|', '&', ';', '<', '>', '`', '$', '(', ')', '\n', '\r', '\\']) {
        return None;
    }
    let mut words = cmd.split_ascii_whitespace();
    match (words.next()?, words.next()) {
        ("ls" | "rg" | "grep" | "tree" | "wc", _)
        | ("git", Some("status" | "diff" | "log" | "show"))
        | ("cargo", Some("check" | "build" | "test" | "clippy")) => {}
        _ => return None,
    }
    let meta = bin.metadata().ok()?;
    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
        return None;
    }
    let path = shlex::try_quote(bin.to_str()?).ok()?;
    Some(format!("{path} {cmd}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtk_only_wraps_supported_standalone_commands_when_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("my rtk");
        assert!(wrap_rtk(&bin, "ls").is_none());
        std::os::unix::fs::symlink("/bin/echo", &bin).unwrap();
        for cmd in ["git status", "ls -la", "cargo test --lib", "rg 'a b' src"] {
            let wrapped = wrap_rtk(&bin, cmd).unwrap();
            let args = shlex::split(&wrapped).unwrap();
            assert_eq!(args[0], bin.to_str().unwrap());
            assert_eq!(args[1..], shlex::split(cmd).unwrap());
        }
        for cmd in ["git add .", "rtk ls", "ls | head", "ls >file", "ls && pwd", "ls\npwd", "ls $(pwd)", "sleep 1"] {
            assert!(wrap_rtk(&bin, cmd).is_none());
        }
        assert!(rtk_command(&Obj::new(), "git status").is_none());
    }
}
