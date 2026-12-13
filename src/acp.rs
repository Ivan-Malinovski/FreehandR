//! ACP v1, newline-delimited JSON-RPC. Sessions can work concurrently. An editor never receives an
//! underlying provider or MCP error, which could contain a private URL or an authorization header.
mod broker;
mod catalog;
mod content;
mod wire;
pub(crate) use broker::worker;
pub(crate) use wire::run;

use crate::control::Session;
use crate::runtime::agent::{Shared, TurnError, VERSION};
use crate::util::{self, Obj};
use crate::{mcp, session};
use content::Updates;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

const MAX_BYTES: usize = 16 * 1024 * 1024;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
struct Error(i32, String);
impl Error {
    fn new(code: i32, text: &str) -> Self {
        Self(code, text.into())
    }
    fn invalid(text: &str) -> Self {
        Self::new(-32602, text)
    }
    fn busy(text: &str) -> Self {
        Self::new(-32000, text)
    }
    fn failed() -> Self {
        Self::new(-32603, "Freehand could not complete the request.")
    }
}

fn string<'a>(obj: &'a Value, key: &str) -> Result<&'a str> {
    obj[key]
        .as_str()
        .filter(|v| !v.is_empty() && !v.contains('\0'))
        .ok_or_else(|| Error::invalid(&format!("{key} must be a nonempty string.")))
}

#[derive(Clone)]
struct Replies {
    wire: wire::Output,
    pending: Arc<Mutex<HashSet<Value>>>,
}
impl Replies {
    fn send(&self, id: &Value, reply: Result<Value>) {
        let mut msg = json!({"jsonrpc":"2.0","id":id});
        match reply {
            Ok(v) => msg["result"] = v,
            Err(Error(code, message)) => msg["error"] = json!({"code":code,"message":message}),
        }
        self.wire.send(&msg)
    }
    fn finish(&self, id: &Value, reply: Result<Value>) {
        let mut pending = self.pending.lock().unwrap();
        self.send(id, reply);
        pending.remove(id);
    }
}

struct Conversation {
    session: Arc<Mutex<Option<Session>>>,
    shared: Arc<Shared>,
    updates: Arc<Mutex<Updates>>,
    broker: broker::Broker,
    task: Option<JoinHandle<()>>,
}

fn stop_reason(
    result: std::result::Result<(String, String), TurnError>,
    cancelled: bool,
    updates: &mut Updates,
) -> Result<Value> {
    updates.finish();
    if matches!(result, Err(TurnError::SessionBusy(_))) {
        return Err(Error::busy("Session is running in another Freehand process; the prompt was not sent."));
    }
    if cancelled || matches!(result, Err(TurnError::Cancelled)) {
        return Ok(json!({"stopReason":"cancelled"}));
    }
    let (status, summary) = result.map_err(|_| Error::failed())?;
    if !matches!(status.as_str(), "replied" | "interrupted" | "error") {
        updates.text("agent_message_chunk", &summary);
    }
    let reason = match status.as_str() {
        "replied" | "done" => "end_turn",
        "stopped_refusal" => "refusal",
        "stopped_max_turns" => "max_turn_requests",
        "context_full" => "max_tokens",
        "interrupted" => "cancelled",
        _ => return Err(Error::new(-32603, "The Freehand turn failed or reached a usage limit.")),
    };
    Ok(json!({"stopReason":reason}))
}

impl Conversation {
    fn active(&self) -> bool {
        self.session.lock().unwrap().is_none()
    }

    fn prompt(&mut self, id: Value, blocks: &Value, replies: Replies) -> Result<()> {
        let (text, images) = content::parse(blocks)?;
        let mut guard = self.session.lock().unwrap();
        let session = guard.as_ref().ok_or_else(|| Error::busy("A prompt is already running in this session."))?;
        if session::credentials_problem(&session.agent.cfg).is_some() {
            return Err(Error::busy("Authentication required. Run `freehand login` in a terminal first."));
        }
        let mut session = guard.take().unwrap();
        session.agent.reset_cancel();
        let slot = self.session.clone();
        let updates = self.updates.clone();
        let stream = updates.clone();
        self.task = Some(thread::spawn(move || {
            let result = session.turn(&text, images, Arc::new(move |ev| stream.lock().unwrap().event(ev)), |_, _| {});
            let mut idle = slot.lock().unwrap();
            let reply = stop_reason(result, session.agent.shared.is_cancelled(), &mut updates.lock().unwrap());
            *idle = Some(session);
            replies.finish(&id, reply);
        }));
        Ok(())
    }

    fn cancel(&self) {
        // The reply waits for both cancellations. Reusing the same session immediately after it is safe.
        let guard = self.session.lock().unwrap();
        if guard.is_none() {
            self.shared.cancel();
            self.broker.cancel();
        }
    }
    fn join(&mut self) {
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}

struct Server {
    replies: Replies,
    sessions: HashMap<String, Conversation>,
    overrides: Obj,
    catalog: Option<catalog::Catalog>,
    initialized: bool,
}

impl Server {
    fn new(wire: wire::Output, overrides: Obj, catalog: Option<catalog::Catalog>) -> Self {
        let replies = Replies { wire, pending: Arc::default() };
        Self { replies, sessions: HashMap::new(), overrides, catalog, initialized: false }
    }

    fn error(&self, code: i32, message: &str) {
        self.replies.send(&Value::Null, Err(Error::new(code, message)))
    }

    fn receive(&mut self, raw: &[u8]) {
        let Ok(msg) = serde_json::from_slice::<Value>(raw) else { return self.error(-32700, "Parse error") };
        let id = &msg["id"];
        let notification = msg.get("id").is_none();
        if msg["jsonrpc"] != "2.0"
            || !msg["method"].is_string()
            || !(id.is_null() || id.is_string() || id.is_i64() || id.is_u64())
        {
            return self.error(-32600, "Invalid request");
        }
        let method = msg["method"].as_str().unwrap();
        if notification && method != "session/cancel" {
            return;
        }
        if !notification && !self.replies.pending.lock().unwrap().insert(id.clone()) {
            return self.error(-32600, "Duplicate outstanding request id");
        }
        let empty = json!({});
        let params = msg.get("params").unwrap_or(&empty);
        let reply = if !params.is_object() {
            Err(Error::invalid("params must be an object."))
        } else {
            self.dispatch(id, method, params)
        };
        if !notification && !matches!(reply, Ok(None)) {
            self.replies.finish(id, reply.map(Option::unwrap));
        }
    }

    fn dispatch(&mut self, id: &Value, method: &str, p: &Value) -> Result<Option<Value>> {
        if method == "initialize" {
            if self.initialized {
                return Err(Error::new(-32600, "Already initialized."));
            }
            if !p["protocolVersion"].as_u64().is_some_and(|v| v > 0) {
                return Err(Error::invalid("protocolVersion must be a positive integer."));
            }
            if p.get("clientCapabilities").is_some_and(|v| !v.is_object()) {
                return Err(Error::invalid("clientCapabilities must be an object."));
            }
            self.initialized = true;
            return Ok(Some(json!({"protocolVersion":1,"agentInfo":{"name":"freehand","version":VERSION},
                "agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true,"embeddedContext":true},
                "mcpCapabilities":{"http":true,"sse":false}},"authMethods":[]})));
        }
        if !self.initialized {
            return Err(Error::new(-32600, "Initialize the connection first."));
        }
        match method {
            "session/new" | "session/load" => self.open(p, method == "session/load").map(Some),
            "session/set_config_option" | "session/set_model" if self.catalog.is_some() => {
                let catalog = self.catalog.as_ref().unwrap();
                let conversation = self
                    .sessions
                    .get(string(p, "sessionId")?)
                    .ok_or_else(|| Error::invalid("Unknown sessionId; create or load the session first."))?;
                let mut guard = conversation.session.lock().unwrap();
                let session = guard.as_mut().ok_or_else(|| Error::busy("A prompt is running in this session."))?;
                catalog.select(&mut session.agent, method, p).map(Some)
            }
            "session/cancel" | "session/prompt" => {
                let conv = self
                    .sessions
                    .get_mut(string(p, "sessionId")?)
                    .ok_or_else(|| Error::invalid("Unknown sessionId; create or load the session first."))?;
                if method == "session/cancel" {
                    conv.cancel();
                    return Ok(Some(json!({})));
                }
                conv.prompt(id.clone(), &p["prompt"], self.replies.clone())?;
                Ok(None)
            }
            _ => Err(Error::new(-32601, "Method not found")),
        }
    }

    fn open(&mut self, p: &Value, load: bool) -> Result<Value> {
        if self.sessions.len() >= 64 && (!load || !self.sessions.contains_key(util::s(p, "sessionId"))) {
            return Err(Error::new(-32001, "Too many open sessions; start another ACP connection."));
        }
        let cwd = Path::new(string(p, "cwd")?);
        if !cwd.is_absolute() || !cwd.is_dir() {
            return Err(Error::invalid("cwd must be an existing absolute directory."));
        }
        let cwd = cwd.canonicalize().map_err(|_| Error::failed())?;
        let invalid = || Error::invalid("Invalid session or MCP configuration.");
        let specs = broker::validate(&p["mcpServers"], &cwd).ok_or_else(invalid)?;
        let dir = if load {
            let sid = string(p, "sessionId")?;
            if !mcp::valid_name(sid) {
                return Err(Error::invalid("Invalid sessionId."));
            }
            let dir = session::sessions_dir().join(sid);
            let config = dir.join("config.json");
            if dir.is_symlink() || config.is_symlink() || !config.is_file() {
                return Err(Error::invalid("Session not found."));
            }
            let cfg = util::read_json(&config).map_err(|_| invalid())?;
            if Path::new(string(&cfg, "workdir")?).canonicalize().ok().as_ref() != Some(&cwd) {
                return Err(Error::invalid("cwd does not match the saved session directory."));
            }
            if self.sessions.get(sid).is_some_and(Conversation::active) {
                return Err(Error::busy("Cannot load a session while a prompt is running."));
            }
            if let Some(mut old) = self.sessions.remove(sid) {
                old.join();
            }
            dir
        } else {
            session::create(Some(&cwd), true, &self.overrides, true).map_err(|_| Error::failed())?
        };
        let sid = dir.file_name().unwrap().to_string_lossy().into_owned();
        if dir.join(".state").is_symlink() {
            return Err(invalid());
        }
        std::fs::create_dir_all(dir.join(".state")).map_err(|_| Error::failed())?;
        let _lock = util::FileLock::try_exclusive(&dir.join(".state/session.lock"))
            .map_err(|_| Error::failed())?
            .ok_or_else(|| Error::busy("Session is running in another Freehand process."))?;
        let broker = broker::Broker::bind(&dir, specs).map_err(|_| invalid())?;
        let mut session = Session::new(&dir, &cwd).map_err(|_| Error::failed())?;
        let mut reply = if load { json!({}) } else { json!({"sessionId":sid}) };
        if let Some(pool) = &self.catalog {
            pool.setup(&session.agent, &self.overrides, &mut reply)?;
        }
        let mut known = mcp::servers(&session::load_settings());
        mcp::bound_servers(&mut known, &dir).map_err(|_| invalid())?;
        session.names = Some(known.into_iter().filter(|(_, v)| v["_acp_removed"] != true).map(|(n, _)| n).collect());
        session.refresh = load && !session.agent.items.is_empty();
        let shared = session.agent.shared.clone();
        let mut updates = Updates::new(sid.clone(), self.replies.wire.clone());
        if load {
            updates.replay(&dir)
        }
        self.sessions.insert(
            sid.clone(),
            Conversation {
                session: Arc::new(Mutex::new(Some(session))),
                shared,
                updates: Arc::new(Mutex::new(updates)),
                broker,
                task: None,
            },
        );
        Ok(reply)
    }

    fn close(&mut self) {
        for conv in self.sessions.values() {
            conv.cancel();
        }
        for conv in self.sessions.values_mut() {
            conv.join();
        }
        self.sessions.clear();
    }
}
