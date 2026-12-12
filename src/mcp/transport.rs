//! JSON lines over a private subprocess, or Streamable HTTP. An unresponsive server cannot keep the caller
//! waiting indefinitely. Each MCP request has one deadline, including notifications from the other side.
use super::{arguments, describe, expired, fields, Cancel, Result, LIMIT};
use crate::util::{s, truthy};
use crate::{pyjson, render};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{atomic::Ordering, mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) enum Transport {
    Stdio(Process),
    Http(Box<Http>),
    Proxy(super::proxy::Proxy),
}

fn left(end: Instant, timeout: Duration, cancel: &Cancel) -> Result<Duration> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    end.checked_duration_since(Instant::now()).ok_or_else(|| expired(timeout))
}

impl Transport {
    pub fn open(spec: &Value, own_group: bool) -> Result<Self> {
        if truthy(spec.get("url")) {
            Ok(Self::Http(Box::new(Http::new(spec)?)))
        } else {
            Ok(Self::Stdio(Process::start(spec, own_group)?))
        }
    }
    pub fn set_version(&mut self, version: &str) -> Result<()> {
        if let Self::Http(http) = self {
            if !valid_value(version) {
                return Err("invalid protocol version".into());
            }
            http.headers.insert("MCP-Protocol-Version".into(), version.into());
        }
        Ok(())
    }
    pub fn alive(&mut self) -> bool {
        match self {
            Self::Stdio(p) => !p.broken && p.child.try_wait().ok().flatten().is_none(),
            _ => true,
        }
    }
    pub fn send(&mut self, message: &Value, end: Instant, t: Duration, cancel: &Cancel) -> Result<()> {
        let wait = left(end, t, cancel)?;
        match self {
            Self::Stdio(p) => p.send(message, end, t, cancel),
            Self::Http(h) => h.send(message, wait, cancel),
            Self::Proxy(_) => unreachable!(),
        }
    }
    pub fn receive(&mut self, end: Instant, t: Duration, cancel: &Cancel) -> Result<Value> {
        match self {
            Self::Stdio(p) => p.receive(end, t, cancel),
            Self::Http(h) => h
                .inbox
                .pop_front()
                .ok_or_else(|| "the server's answer did not hold the reply that was asked for".into()),
            Self::Proxy(_) => unreachable!(),
        }
    }
}

pub(super) struct Process {
    child: Child,
    own_group: bool,
    stdin: Option<ChildStdin>,
    inbox: mpsc::Receiver<Value>,
    tail: Arc<Mutex<String>>,
    broken: bool,
}

fn drain_errors(mut stream: impl Read, tail: Arc<Mutex<String>>, secrets: Vec<String>) {
    let mut buf = [0; 4096];
    while let Ok(n) = stream.read(&mut buf) {
        if n == 0 {
            break;
        }
        let mut text = tail.lock().unwrap();
        text.push_str(&String::from_utf8_lossy(&buf[..n]));
        for value in &secrets {
            if !value.is_empty() && text.contains(value) {
                *text = text.replace(value, "[redacted]");
            }
        }
        if text.len() > 8000 {
            let start = text.ceil_char_boundary(text.len() - 8000);
            text.drain(..start);
        }
    }
}

impl Process {
    fn start(spec: &Value, own_group: bool) -> Result<Self> {
        let mut cmd = Command::new(s(spec, "command"));
        let env = fields(spec, "env");
        cmd.args(arguments(spec)).envs(&env);
        if let Some(dir) = spec["cwd"].as_str().filter(|s| !s.is_empty()) {
            cmd.current_dir(dir);
        }
        if own_group {
            cmd.process_group(0);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not start {} ({e})", s(spec, "command")))?;
        let stdin = child.stdin.take().unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let err = child.stderr.take().unwrap();
        let tail = Arc::new(Mutex::new(String::new()));
        let (tx, inbox) = mpsc::sync_channel(32);
        let p = Self { child, own_group, stdin: Some(stdin), inbox, tail: tail.clone(), broken: false };
        let fd = p.stdin.as_ref().unwrap().as_raw_fd();
        // SAFETY: fd belongs to this child's input pipe and stays open here.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let secrets = env
            .into_values()
            .chain(
                std::env::vars()
                    .filter(|(name, _)| {
                        let name = name.to_uppercase();
                        ["KEY", "TOKEN", "SECRET", "PASSWORD"].iter().any(|k| name.contains(k))
                    })
                    .map(|(_, v)| v),
            )
            .collect();
        std::thread::spawn(move || drain_errors(err, tail, secrets));
        std::thread::spawn(move || {
            let mut line = Vec::new();
            loop {
                line.clear();
                let Ok(n) = reader.by_ref().take(LIMIT as u64 + 1).read_until(b'\n', &mut line) else { break };
                if n == 0 || n > LIMIT {
                    break;
                }
                if let Ok(msg @ Value::Object(_)) = serde_json::from_slice(&line) {
                    if tx.send(msg).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(p)
    }

    fn said(&self) -> String {
        let tail = self.tail.lock().unwrap();
        let text = render::clean(tail.trim());
        if text.is_empty() {
            String::new()
        } else {
            format!("; it said:\n{}", &text[text.ceil_char_boundary(text.len().saturating_sub(2000))..])
        }
    }

    fn send(&mut self, message: &Value, end: Instant, t: Duration, cancel: &Cancel) -> Result<()> {
        let body = pyjson::dumps(message) + "\n";
        let mut left_bytes = body.as_bytes();
        while !left_bytes.is_empty() {
            let wait = left(end, t, cancel)?;
            match self.stdin.as_mut().unwrap().write(left_bytes) {
                Ok(n) if n > 0 => left_bytes = &left_bytes[n..],
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(wait.min(Duration::from_millis(5)))
                }
                _ => {
                    self.broken = true;
                    return Err(format!("the server stopped{}", self.said()));
                }
            }
        }
        Ok(())
    }

    fn receive(&mut self, end: Instant, t: Duration, cancel: &Cancel) -> Result<Value> {
        loop {
            let wait = left(end, t, cancel)?;
            match self.inbox.recv_timeout(wait.min(Duration::from_millis(50))) {
                Ok(m) => return Ok(m),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.broken = true;
                    let stop = Instant::now() + wait.min(Duration::from_millis(100));
                    loop {
                        if let Ok(Some(status)) = self.child.try_wait() {
                            let code = status.code().map_or_else(|| status.to_string(), |n| n.to_string());
                            return Err(format!("the server stopped (exit status {code}){}", self.said()));
                        }
                        if Instant::now() >= stop {
                            return Err(format!("the server closed its output before replying{}", self.said()));
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.stdin.take();
        let stop = Instant::now() + Duration::from_millis(100);
        while let Ok(None) = self.child.try_wait() {
            if Instant::now() >= stop {
                // SAFETY: only signal the process group this transport created, while its leader is unreaped.
                if self.own_group {
                    unsafe {
                        libc::killpg(self.child.id() as i32, libc::SIGKILL);
                    }
                } else {
                    let _ = self.child.kill();
                }
                let _ = self.child.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn valid_value(s: &str) -> bool {
    !s.chars().any(|c| c.is_control() && c != '\t')
}

pub(super) struct Http {
    address: String,
    label: String,
    headers: BTreeMap<String, String>,
    inbox: VecDeque<Value>,
    agent: ureq::Agent,
}

impl Http {
    fn new(spec: &Value) -> Result<Self> {
        let address = s(spec, "url");
        let url = url::Url::parse(address).map_err(|_| "invalid MCP server URL")?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err("expected an HTTP or HTTPS URL".into());
        }
        let headers = fields(spec, "headers");
        for (k, v) in &headers {
            if k.is_empty()
                || k.bytes().any(|c| !(c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c)))
                || matches!(k.to_ascii_lowercase().as_str(), "content-length" | "host" | "transfer-encoding")
                || !valid_value(v)
            {
                return Err("invalid MCP header".into());
            }
        }
        let local = matches!(url.host(), Some(url::Host::Domain("localhost")))
            || url
                .host_str()
                .and_then(|host| host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().ok())
                .is_some_and(|ip| ip.is_loopback());
        let agent = ureq::AgentBuilder::new().try_proxy_from_env(!local).redirects(0).build();
        Ok(Self { address: address.to_owned(), label: describe(spec), headers, inbox: VecDeque::new(), agent })
    }

    fn take(&mut self, line: &[u8]) {
        match serde_json::from_slice(line) {
            Ok(v @ Value::Object(_)) => self.inbox.push_back(v),
            Ok(Value::Array(list)) => self.inbox.extend(list.into_iter().filter(Value::is_object)),
            _ => {}
        }
    }

    fn send(&mut self, msg: &Value, wait: Duration, cancel: &Cancel) -> Result<()> {
        let mut request = self
            .agent
            .post(&self.address)
            .timeout(wait)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json, text/event-stream")
            .set("User-Agent", &format!("freehand/{}", super::VERSION));
        for (k, v) in &self.headers {
            request = request.set(k, v);
        }
        let response = match request.send_bytes(pyjson::dumps(msg).as_bytes()) {
            Ok(reply) if (200..300).contains(&reply.status()) => reply,
            Ok(reply) => return Err(format!("the server answered HTTP {}", reply.status())),
            Err(ureq::Error::Status(code, _)) => return Err(format!("the server answered HTTP {code}")),
            Err(ureq::Error::Transport(e)) => return Err(format!("could not reach {} ({})", self.label, e.kind())),
        };
        if let Some(sid) = response.header("Mcp-Session-Id").filter(|s| !s.is_empty()) {
            if !valid_value(sid) {
                return Err("invalid MCP session id".into());
            }
            self.headers.insert("Mcp-Session-Id".into(), sid.into());
        }
        if response.status() == 202 || response.status() == 204 {
            return Ok(());
        }
        let sse = response.content_type().eq_ignore_ascii_case("text/event-stream");
        let mut reader = BufReader::new(response.into_reader().take(LIMIT as u64 + 1));
        let mut buf = vec![];
        if sse {
            let wanted = msg.get("id").filter(|_| msg.get("method").is_some());
            let mut line = vec![];
            while !cancel.load(Ordering::Relaxed) {
                line.clear();
                let n = reader.read_until(b'\n', &mut line).map_err(|e| e.to_string())?;
                if reader.get_ref().limit() == 0 {
                    return Err("the MCP response is too large".into());
                }
                while matches!(line.last(), Some(b'\r' | b'\n')) {
                    line.pop();
                }
                if let Some(data) = line.strip_prefix(b"data:") {
                    if !buf.is_empty() {
                        buf.push(b'\n');
                    }
                    buf.extend_from_slice(data.trim_ascii_start());
                } else if line.is_empty() && !buf.is_empty() {
                    self.take(&buf);
                    buf.clear();
                    if wanted.is_some_and(|id| {
                        self.inbox.iter().any(|v| {
                            v.get("id") == Some(id)
                                && v.get("method").is_none()
                                && (v.get("result").is_some() || v.get("error").is_some())
                        })
                    }) {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
        } else {
            reader.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            if buf.len() > LIMIT {
                return Err("the MCP response is too large".into());
            }
            self.take(&buf);
        }
        Ok(())
    }
}
