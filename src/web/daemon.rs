//! Share a local desktop server across launches. The old build is kept while a session or terminal is active.
use super::Hub;
use crate::{
    pyjson,
    runtime::{agent::VERSION, auth},
    util::{self, s, FileLock},
};
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{fs, thread};

pub(super) fn build() -> io::Result<String> {
    if let Ok(name) = std::env::var("FREEHAND_WEB_BUILD") {
        if !name.is_empty() {
            return Ok(name);
        }
    }
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(std::env::current_exe()?)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize())[..16].to_string())
}

fn state() -> Option<Value> {
    let path = auth::home().join("web.json");
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let v = util::read_json(&path).ok()?;
    let url = url::Url::parse(s(&v, "url")).ok()?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_none()
        || url.path() != "/"
        || s(&v, "token").is_empty()
    {
        return None;
    }
    Some(v)
}

fn call(v: &Value, shutdown: bool) -> Option<Value> {
    let base = s(v, "url").split_once("/?")?.0;
    let client =
        ureq::AgentBuilder::new().redirects(0).try_proxy_from_env(false).timeout(Duration::from_secs(3)).build();
    let req =
        if shutdown { client.post(&format!("{base}/api/shutdown")) } else { client.get(&format!("{base}/api/ping")) }
            .set("Authorization", &format!("Bearer {}", s(v, "token")))
            .set("Content-Type", "application/json");
    let mut raw = vec![];
    let resp = match if shutdown { req.send_string("{}") } else { req.call() } {
        Ok(response) => response,
        Err(ureq::Error::Status(409, _)) if shutdown => return Some(json!({"busy":true})),
        Err(_) => return None,
    };
    resp.into_reader().take(65536).read_to_end(&mut raw).ok()?;
    serde_json::from_slice(&raw).ok()
}

pub(super) fn ensure() -> io::Result<Value> {
    let home = auth::home();
    fs::DirBuilder::new().mode(0o700).recursive(true).create(&home)?;
    let _guard = FileLock::exclusive(&home.join("web.lock"))?;
    let build = build()?;
    let wait = Duration::from_millis(70);
    if let Some(old) = state() {
        if let Some(hello) = call(&old, false) {
            let stale = hello["build"] != build;
            if !stale || hello["busy"] == true || call(&old, true).is_some_and(|r| r["busy"] == true) {
                return Ok(json!({"url":old["url"],"version":hello["version"],"reused":true,"stale":stale}));
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            while call(&old, false).is_some() {
                if Instant::now() >= deadline {
                    return Err(io::Error::other("The earlier server is still running."));
                }
                thread::sleep(wait);
            }
        }
    }
    let path = home.join("web.log");
    if path.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() > 5_000_000) {
        let _ = fs::rename(&path, home.join("web.log.1"));
    }
    let log =
        fs::OpenOptions::new().create(true).append(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&path)?;
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(["web", "--daemon"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(log);
    // SAFETY: setsid is async-signal-safe and the server needs to outlive the launching terminal.
    unsafe {
        cmd.pre_exec(|| if libc::setsid() < 0 { Err(io::Error::last_os_error()) } else { Ok(()) });
    }
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline && child.try_wait()?.is_none() {
        if let Some(v) = state().filter(|v| v["build"] == build && v["pid"] == child.id()) {
            if call(&v, false).is_some() {
                return Ok(json!({"url":v["url"],"version":VERSION,"reused":false,"stale":false}));
            }
        }
        thread::sleep(wait);
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(io::Error::other(format!("The background server did not start. See {}", path.display())))
}

pub(super) struct Published;
impl Published {
    pub fn open(hub: &Hub) -> io::Result<Self> {
        let root = auth::home();
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&root)?;
        let data = json!({"url":hub.address(),"token":hub.token,"pid":std::process::id(),
            "build":hub.build,"version":VERSION,"started":util::float(util::now())});
        let mut tmp = tempfile::NamedTempFile::new_in(&root)?;
        tmp.write_all(pyjson::dumps(&data).as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(root.join("web.json"))?;
        Ok(Published)
    }
}
impl Drop for Published {
    fn drop(&mut self) {
        if state().is_some_and(|v| v["pid"] == std::process::id()) {
            let _ = fs::remove_file(auth::home().join("web.json"));
        }
    }
}
