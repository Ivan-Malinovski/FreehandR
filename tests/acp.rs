//! An editor connection is a byte stream. No real credentials, sessions or model requests are needed.
mod common;
use common::*;
use freehand::util::{self, FileLock};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

struct Peer {
    child: Child,
    inbox: mpsc::Receiver<Value>,
    seen: Vec<Value>,
}

impl Peer {
    fn new(home: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_freehand"))
            .arg("acp")
            .env_clear()
            .env("HOME", home)
            .env("FREEHAND_HOME", home)
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("TEST_MODEL", "local")
            .current_dir(home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, inbox) = mpsc::channel();
        let reader = BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in reader.lines().map_while(Result::ok) {
                if tx.send(serde_json::from_str(&line).expect("only JSON-RPC on stdout")).is_err() {
                    break;
                }
            }
        });
        Self { child, inbox, seen: vec![] }
    }

    fn send(&mut self, id: i64, method: &str, params: Value) {
        let mut msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        if id >= 0 {
            msg["id"] = json!(id)
        }
        writeln!(self.child.stdin.as_mut().unwrap(), "{msg}").unwrap();
    }

    fn read(&mut self) -> Value {
        let v = self.inbox.recv_timeout(Duration::from_secs(8)).unwrap();
        self.seen.push(v.clone());
        v
    }

    fn until(&mut self, id: i64) -> Value {
        loop {
            let v = self.read();
            if v["id"] == id {
                return v;
            }
            assert_eq!(v["method"], "session/update");
        }
    }

    fn rpc(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(id, method, params);
        self.until(id)
    }
    fn init(&mut self) {
        let hello = self.rpc(1, "initialize", json!({"protocolVersion":2}));
        assert_eq!(hello["result"]["protocolVersion"], 1);
        assert_eq!(hello["result"]["agentCapabilities"]["loadSession"], true);
    }

    fn stop(mut self) {
        self.child.stdin.take();
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn config(dir: &Path, server: &Fake) {
    util::write_json(
        &dir.join("config.json"),
        &json!({"model":"offline","api_key_env":"TEST_MODEL",
        "api_base":server.base,"provider":"openai-responses","session_titles":"off"}),
    )
    .unwrap();
}

#[test]
fn session_and_prompt_validation_lease_and_late_lock_contention() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().canonicalize().unwrap();
    let fake = serve(vec![]);
    config(&cwd, &fake);
    let mut peer = Peer::new(&cwd);
    assert_eq!(peer.rpc(0, "session/new", json!({}))["error"]["code"], -32600);
    peer.init();
    peer.send(-1, "unsupported", json!({}));
    assert_eq!(peer.rpc(1, "unknown", json!({}))["error"]["code"], -32601);
    for specs in [json!(null), json!([{}]), json!([{"name":"bad","command":"test","args":[]}])] {
        assert_eq!(peer.rpc(2, "session/new", json!({"cwd":cwd,"mcpServers":specs}))["error"]["code"], -32602);
    }
    let sid = peer.rpc(3, "session/new", json!({"cwd":cwd,"mcpServers":[]}))["result"]["sessionId"].clone();
    let dir = cwd.join("sessions").join(sid.as_str().unwrap());
    assert_eq!(util::read_json(&dir.join("config.json")).unwrap()["project_instructions"], false);
    let load = json!({"sessionId":sid,"cwd":cwd,"mcpServers":[]});
    let mut other = Peer::new(&cwd);
    other.init();
    assert!(other.rpc(4, "session/load", load)["error"].is_object());
    other.stop();
    let bad = json!({"sessionId":sid,"prompt":[{"type":"image","data":"AA==","mimeType":"image/png"}]});
    assert_eq!(peer.rpc(4, "session/prompt", bad)["error"]["code"], -32602);
    let _lock = FileLock::try_exclusive(&dir.join(".state/session.lock")).unwrap().unwrap();
    let prompt = json!({"sessionId":sid,"prompt":[{"type":"text","text":"keep me"}]});
    let busy = peer.rpc(5, "session/prompt", prompt);
    assert_eq!(busy["error"]["code"], -32000);
    assert!(busy["error"]["message"].as_str().unwrap().contains("not sent"));
    assert!(!dir.join("messages.json").exists());
    assert!(fake.requests.lock().unwrap().is_empty());
    peer.stop();
}

#[test]
fn streams_bash_replays_images_and_refreshes_mcp_without_persisting_parameters() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().canonicalize().unwrap();
    let fake = serve(vec![responses_call("cmd", "printf ok"), responses_text("done"), responses_text("again")]);
    config(&cwd, &fake);
    let mut peer = Peer::new(&cwd);
    peer.init();
    let spec = json!({"name":"notes","command":"unused","args":[],"env":[{"name":"LITERAL","value":"do not save"}]});
    let sid = peer.rpc(2, "session/new", json!({"cwd":cwd,"mcpServers":[spec]}))["result"]["sessionId"].clone();
    let session = cwd.join("sessions").join(sid.as_str().unwrap());
    let marker = session.join(".state/acp-mcp.json");
    for path in [marker.clone(), session.join("session.json"), session.join("config.json")] {
        assert!(!std::fs::read_to_string(path).unwrap().contains("do not save"));
    }
    let img = json!({"type":"image","mimeType":"image/png","data":"iVBORw0KGgo="});
    let prompt = json!({"sessionId":sid,"prompt":[img,{"type":"resource","resource":{"uri":"demo","text":"hello"}}]});
    assert_eq!(peer.rpc(3, "session/prompt", prompt)["result"]["stopReason"], "end_turn");
    assert!(peer.seen.iter().any(|v| v["params"]["update"]["status"] == "completed"));
    let load = json!({"sessionId":sid,"cwd":cwd,"mcpServers":[]});
    assert_eq!(peer.rpc(4, "session/load", load)["result"], json!({}));
    assert!(peer.seen.iter().any(|v| v["params"]["update"]["content"] == img));
    let prompt = json!({"sessionId":sid,"prompt":[{"type":"text","text":"again"}]});
    assert_eq!(peer.rpc(5, "session/prompt", prompt)["result"]["stopReason"], "end_turn");
    let before = util::read_json(&marker).unwrap();
    assert_eq!(before["removed"], json!(["notes"]));
    peer.stop();
    assert!(!Path::new(before["socket"].as_str().unwrap()).exists());
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests[0].body["tools"].as_array().unwrap().len(), 1);
    let text = requests[0].body["input"][0]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("\n- notes\n") && text.ends_with("demo:\nhello"));
    let last = requests[2].body["input"].as_array().unwrap().iter().rev().find(|m| m["role"] == "user").unwrap();
    assert!(last["content"][0]["text"].as_str().unwrap().ends_with("No MCP servers.\n</context>\n\nagain"));
}

#[test]
fn duplicate_ids_are_rejected_and_cancellation_releases_the_same_session() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().canonicalize().unwrap();
    let fake = serve(vec![responses_call("cmd", "sleep 15"), responses_text("ok")]);
    config(&cwd, &fake);
    let mut peer = Peer::new(&cwd);
    peer.init();
    let sid = peer.rpc(2, "session/new", json!({"cwd":cwd,"mcpServers":[]}))["result"]["sessionId"].clone();
    let prompt = json!({"sessionId":sid,"prompt":[{"type":"text","text":"start"}]});
    peer.send(3, "session/prompt", prompt.clone());
    while peer.read()["params"]["update"]["sessionUpdate"] != "tool_call" {}
    peer.send(3, "unknown", json!({}));
    let msg = peer.read();
    assert_eq!(msg["id"], Value::Null);
    assert_eq!(msg["error"]["code"], -32600);
    assert_eq!(peer.rpc(4, "session/prompt", prompt.clone())["error"]["code"], -32000);
    peer.send(-1, "session/cancel", json!({"sessionId":sid}));
    assert_eq!(peer.until(3)["result"]["stopReason"], "cancelled");
    assert_eq!(peer.rpc(5, "session/prompt", prompt)["result"]["stopReason"], "end_turn");
    peer.stop();
}

#[test]
fn a_missing_socket_must_not_hold_the_editor_open_at_exit() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().canonicalize().unwrap();
    let mut peer = Peer::new(&cwd);
    peer.init();
    let sid = peer.rpc(2, "session/new", json!({"cwd":cwd,"mcpServers":[]}))["result"]["sessionId"].clone();
    let dir = cwd.join("sessions").join(sid.as_str().unwrap());
    let info = util::read_json(&dir.join(".state/acp-mcp.json")).unwrap();
    std::fs::remove_file(info["socket"].as_str().unwrap()).unwrap();
    peer.child.stdin.take();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(exit) = peer.child.try_wait().unwrap() {
            assert!(exit.success());
            break;
        }
        assert!(std::time::Instant::now() < deadline, "shutdown waited for an inaccessible socket");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn private_stdio_is_literal_persistent_and_never_falls_back_to_a_global_server() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().canonicalize().unwrap();
    let mut peer = Peer::new(&cwd);
    peer.init();
    let server = json!({"name":"host","command":std::env::current_exe().unwrap(),
        "args":["--exact","stdio_fixture","--nocapture"],
        "env":[{"name":"ACP_LITERAL","value":"${HOME}"}]});
    let new = peer.rpc(2, "session/new", json!({"cwd":cwd,"mcpServers":[server]}));
    let sid = new["result"]["sessionId"].as_str().unwrap();
    let dir = cwd.join("sessions").join(sid);
    let invoke = || {
        Command::new(env!("CARGO_BIN_EXE_freehand"))
            .env_clear()
            .env("FREEHAND_HOME", &cwd)
            .env("HOME", &cwd)
            .env("FREEHAND_SESSION", &dir)
            .args(["mcp", "call", "host", "echo", "{}"])
            .output()
            .unwrap()
    };
    for n in [1, 2] {
        let r = invoke();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        assert_eq!(String::from_utf8_lossy(&r.stdout).trim(), format!("{} | {n}", "${HOME}"));
    }
    let global = json!({"mcp_servers":{"host":{"command":"does-not-exist"}}});
    util::write_json(&cwd.join("config.json"), &global).unwrap();
    let reload = peer.rpc(3, "session/load", json!({"sessionId":sid,"cwd":cwd,"mcpServers":[]}));
    assert_eq!(reload["result"], json!({}));
    let r = invoke();
    assert!(!r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("no longer supplied"));
    peer.stop();
}

#[test]
fn stdio_fixture() {
    let Ok(literal) = std::env::var("ACP_LITERAL") else { return };
    println!();
    let mut n = 0;
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let request: Value = serde_json::from_str(&line).unwrap();
        let response = match request["method"].as_str().unwrap_or_default() {
            "initialize" => json!({"protocolVersion":"2025-06-18"}),
            "tools/call" => {
                n += 1;
                json!({"content":[{"type":"text","text":format!("{literal} | {n}")}]})
            }
            _ => continue,
        };
        println!("{}", json!({"jsonrpc":"2.0","id":request["id"],"result":response}));
    }
}
