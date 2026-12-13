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
        Self::start(home, &["acp"])
    }

    fn start(home: &Path, args: &[&str]) -> Self {
        Self::launch(home, args, None)
    }

    fn launch(home: &Path, args: &[&str], proxy: Option<&Fake>) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_freehand"));
        cmd.args(args)
            .env_clear()
            .env("HOME", home)
            .env("FREEHAND_HOME", home)
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("TEST_MODEL", "local")
            .current_dir(home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if let Some(fake) = proxy {
            local_proxy(&mut cmd, home, fake);
        }
        let mut child = cmd.spawn().unwrap();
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
fn t3_codex_requires_an_explicit_pool_and_a_valid_catalog() {
    let home = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_freehand"))
            .env_clear()
            .env("HOME", home.path())
            .env("FREEHAND_HOME", home.path())
            .current_dir(home.path())
            .args(args)
            .args(["acp", "--t3-codex", "pool.json"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        String::from_utf8(output.stderr).unwrap()
    };
    assert!(run(&[]).contains("--api-key-env"));
    let args = ["--api-base", "http://127.0.0.1:1", "--api-key-env", "TEST_MODEL"];
    for data in [json!({"driver":"codex","models":[]}), json!({"driver":"other","models":[{"slug":"private"}]})] {
        util::write_json(&home.path().join("pool.json"), &data).unwrap();
        let error = run(&args);
        assert!(error.contains("catalog") && !error.contains("private"));
    }
    assert!(!home.path().join("sessions").exists());
}

#[test]
fn t3_codex_pool_selects_models_and_efforts_per_session() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().canonicalize().unwrap();
    let fake = serve(vec![responses_text("first"), responses_text("second")]);
    let settings = json!({"model":"other","auth":"chatgpt","session_titles":"off"});
    util::write_json(&cwd.join("config.json"), &settings).unwrap();
    let model = |id: &str, default: bool, levels: &[&str]| {
        let choices: Vec<_> = levels.iter().map(|v| json!({"id":v,"label":v})).collect();
        json!({"slug":id,"name":id.to_uppercase(),"isDefault":default,
               "capabilities":{"optionDescriptors":[{"id":"reasoningEffort","type":"select",
               "currentValue":"low","options":choices}]}})
    };
    let catalog = json!({"driver":"codex","models":[model("small",false,&["low","high"]),
        model("large",true,&["low","high","ultra","persistent"])]});
    util::write_json(&cwd.join("pool.json"), &catalog).unwrap();
    let start = || {
        let mut peer = Peer::start(
            &cwd,
            &["--api-base", &fake.base, "--api-key-env", "TEST_MODEL", "acp", "--t3-codex", "pool.json"],
        );
        peer.init();
        peer
    };
    let mut peer = start();
    let params = json!({"cwd":cwd,"mcpServers":[]});
    let opened = peer.rpc(2, "session/new", params.clone())["result"].clone();
    let sid = &opened["sessionId"];
    let options = &opened["configOptions"];
    assert_eq!(options[0]["currentValue"], "large");
    assert_eq!(options[0]["options"][0], json!({"value":"small","name":"SMALL"}));
    assert_eq!(options[1]["category"], "thought_level");
    assert_eq!(options[1]["currentValue"], "low");
    let models = &opened["models"]["availableModels"];
    assert_eq!(models[0]["_meta"]["reasoningEfforts"].as_array().unwrap().len(), 2);
    assert_eq!(models[1]["_meta"]["reasoningEfforts"][3]["value"], "persistent");
    let set = |key: &str, value: &str| json!({"sessionId":sid,"configId":key,"value":value});
    let change = "session/set_config_option";
    let persistent = peer.rpc(3, change, set("reasoning_effort", "persistent"));
    assert_eq!(persistent["result"]["configOptions"][1]["currentValue"], "persistent");
    let ultra = peer.rpc(3, change, set("reasoning_effort", "ultra"));
    assert_eq!(ultra["result"]["configOptions"][1]["currentValue"], "ultra");
    let prompt = json!({"sessionId":sid,"prompt":[{"type":"text","text":"test"}]});
    assert_eq!(peer.rpc(4, "session/prompt", prompt.clone())["result"]["stopReason"], "end_turn");
    let dir = cwd.join("sessions").join(sid.as_str().unwrap());
    let lock = FileLock::try_exclusive(&dir.join(".state/session.lock")).unwrap().unwrap();
    assert_eq!(peer.rpc(5, change, set("model", "small"))["error"]["code"], -32000);
    drop(lock);
    let small = peer.rpc(6, change, set("model", "small"));
    assert_eq!(small["result"]["configOptions"][1]["currentValue"], "low");
    for invalid in [set("model", "other"), set("reasoning_effort", "ultra"), set("api_base", "other")] {
        assert_eq!(peer.rpc(7, change, invalid)["error"]["code"], -32602);
    }
    let high = peer.rpc(8, change, set("reasoning_effort", "high"));
    assert_eq!(high["result"]["configOptions"][1]["currentValue"], "high");
    let other = peer.rpc(9, "session/new", params);
    assert_eq!(other["result"]["configOptions"], *options);
    peer.stop();
    let mut peer = start();
    let load = json!({"sessionId":sid,"cwd":cwd,"mcpServers":[]});
    let loaded = peer.rpc(10, "session/load", load.clone());
    assert_eq!(loaded["result"]["configOptions"], high["result"]["configOptions"]);
    assert_eq!(peer.rpc(11, "session/prompt", prompt)["result"]["stopReason"], "end_turn");
    let legacy = json!({"sessionId":sid,"modelId":"large"});
    assert_eq!(peer.rpc(12, "session/set_model", legacy)["result"], json!({}));
    peer.stop();
    let updated = json!({"driver":"codex","models":[model("large",true,&["low"])]});
    util::write_json(&cwd.join("pool.json"), &updated).unwrap();
    let mut peer = start();
    let loaded = peer.rpc(13, "session/load", load);
    assert_eq!(loaded["result"]["configOptions"][1]["currentValue"], "low");
    peer.stop();
    assert_eq!(util::read_json(&cwd.join("config.json")).unwrap(), settings);
    let cfg = util::read_json(&dir.join("config.json")).unwrap();
    assert_eq!(cfg["reasoning_effort"], "low");
    assert_eq!(cfg["auth"], "api_key");
    assert_eq!(cfg["api_key_env"], "TEST_MODEL");
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for (req, model, effort) in [(&requests[0], "large", "ultra"), (&requests[1], "small", "high")] {
        assert_eq!(req.path, "/responses");
        assert!(req.header("authorization").is_some());
        assert_eq!(req.body["model"], model);
        assert_eq!(req.body["reasoning"]["effort"], effort);
    }
}

#[test]
fn persistent_uses_the_pool_catalog_for_custom_model_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().canonicalize().unwrap();
    let fake = serve(vec![responses_text("done"), responses_text("normal")]);
    config(&cwd, &fake);
    let catalog = json!({"driver":"codex","models":[{"slug":"pool-model","capabilities":{
        "optionDescriptors":[{"id":"reasoningEffort","currentValue":"persistent",
            "options":[{"id":"persistent"},{"id":"high"}]}]}}]});
    util::write_json(&cwd.join("pool.json"), &catalog).unwrap();
    // A pool can report its own current selection. Only an explicit opt-in should activate this mode here.
    let mut ordinary =
        Peer::start(&cwd, &["--api-base", &fake.base, "--api-key-env", "TEST_MODEL", "acp", "--t3-codex", "pool.json"]);
    ordinary.init();
    let opened = ordinary.rpc(2, "session/new", json!({"cwd":cwd,"mcpServers":[]}));
    assert_eq!(opened["result"]["configOptions"][1]["currentValue"], "high");
    ordinary.stop();
    let mut peer = Peer::start(
        &cwd,
        &[
            "--api-base",
            &fake.base,
            "--api-key-env",
            "TEST_MODEL",
            "--effort",
            "persistent",
            "acp",
            "--t3-codex",
            "pool.json",
        ],
    );
    peer.init();
    let opened = peer.rpc(2, "session/new", json!({"cwd":cwd,"mcpServers":[]}));
    let sid = &opened["result"]["sessionId"];
    assert_eq!(opened["result"]["configOptions"][1]["currentValue"], "persistent");
    let prompt = json!({"sessionId":sid,"prompt":[{"type":"text","text":"test"}]});
    assert_eq!(peer.rpc(3, "session/prompt", prompt.clone())["result"]["stopReason"], "end_turn");
    let set = json!({"sessionId":sid,"configId":"reasoning_effort","value":"high"});
    assert!(peer.rpc(4, "session/set_config_option", set)["result"].is_object());
    assert_eq!(peer.rpc(5, "session/prompt", prompt)["result"]["stopReason"], "end_turn");
    peer.stop();
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests[0].body["reasoning"]["effort"], "disabled");
    assert!(requests[0].body["input"].to_string().contains("<persistent_mode>"));
    assert_eq!(requests[1].body["reasoning"]["effort"], "high");
    assert!(!requests[1].body["input"].to_string().contains("<persistent_mode>"));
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

#[test]
fn cliproxy_live_acp_switches_protocols_and_reloads_without_a_t3_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().canonicalize().unwrap();
    let reply = json!({"type":"message","role":"assistant","model":"claude-opus-5-5","stop_reason":"end_turn",
        "content":[{"type":"text","text":"second"}],"usage":{"input_tokens":25,"output_tokens":2}});
    let fake =
        serve(vec![proxy_catalog(), responses_text("first"), Reply::Status(200, reply.to_string()), proxy_catalog()]);
    let before = json!({"model":"other","auth":"chatgpt","session_titles":"off","request_extra":{"foreign":true}});
    util::write_json(&cwd.join("config.json"), &before).unwrap();
    let start = || {
        let mut peer = Peer::launch(&cwd, &["acp", "--cliproxy"], Some(&fake));
        peer.init();
        peer
    };
    let mut peer = start();
    let opened = peer.rpc(2, "session/new", json!({"cwd":cwd,"mcpServers":[]}))["result"].clone();
    let sid = &opened["sessionId"];
    let models = &opened["models"];
    assert_eq!(models["currentModelId"], "gpt-6.2-sol");
    assert_eq!(models["availableModels"].as_array().unwrap().len(), 3);
    let prompt = json!({"sessionId":sid,"prompt":[{"type":"text","text":"test"}]});
    assert_eq!(peer.rpc(3, "session/prompt", prompt.clone())["result"]["stopReason"], "end_turn");
    let set = |value: &str| json!({"sessionId":sid,"configId":"model","value":value});
    let change = "session/set_config_option";
    assert_eq!(peer.rpc(4, change, set("not-listed"))["error"]["code"], -32602);
    let model = "team/claude-opus-5-5";
    let selected = peer.rpc(5, change, set(model));
    assert_eq!(selected["result"]["configOptions"][0]["currentValue"], model);
    let key = cwd.join(".config/cliproxyapi/client-key");
    std::fs::write(key, "rotated").unwrap();
    assert_eq!(peer.rpc(6, "session/prompt", prompt)["result"]["stopReason"], "end_turn");
    peer.stop();
    let mut peer = start();
    let loaded = peer.rpc(7, "session/load", json!({"sessionId":sid,"cwd":cwd,"mcpServers":[]}));
    assert_eq!(loaded["result"]["configOptions"], selected["result"]["configOptions"]);
    let cfg = cwd.join("sessions").join(sid.as_str().unwrap()).join("config.json");
    assert_eq!(util::read_json(&cfg).unwrap()["provider"], "anthropic");
    let legacy = json!({"sessionId":sid,"modelId":"gemini-4-neon"});
    assert_eq!(peer.rpc(8, "session/set_model", legacy)["result"], json!({}));
    peer.stop();
    assert_eq!(util::read_json(&cfg).unwrap()["provider"], "openai-chat");
    assert_eq!(util::read_json(&cwd.join("config.json")).unwrap(), before);
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[1].path, "/v1/responses");
    assert!(requests[1].header("authorization") == Some(format!("Bearer {KEY}").as_str()));
    assert!(requests[1].body.get("foreign").is_none());
    assert_eq!(requests[2].path, "/v1/messages");
    assert_eq!(requests[2].body["model"], model);
    assert!(requests[2].body["messages"].to_string().contains("first"));
    assert!(requests[2].header("x-api-key") == Some("rotated"));
}
