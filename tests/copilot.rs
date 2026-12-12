//! Exercise the official SDK boundary in a separate process. The adapter here never goes online.
use freehand::{pyjson, util};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Stdio},
};

fn cli(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_freehand"));
    cmd.env_clear()
        .env("HOME", root)
        .env("FREEHAND_HOME", root.join("home"))
        .env("FREEHAND_COPILOT_PYTHON", root.join("adapter"))
        .env("PATH", "/usr/bin:/bin")
        .env("SHELL", "/bin/bash")
        .env("COPILOT_PROVIDER_TYPE", "invalid")
        .env("COPILOT_API_URL", "https://example.invalid")
        .stdin(Stdio::null())
        .current_dir(root);
    cmd
}

fn install(root: &Path, body: &str) {
    let path = root.join("adapter");
    let script = format!("#!/usr/bin/env python3\nimport os,sys,json,time\n{body}\n");
    fs::write(&path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

const ADAPTER: &str = r#"
assert not any(k.startswith("COPILOT_PROVIDER") or k=="COPILOT_API_URL" for k in os.environ)
home=os.environ["FREEHAND_HOME"]
def emit(**row):
    print(json.dumps(row),flush=True)
for line in sys.stdin:
    request=json.loads(line)
    op=request.pop("operation")
    with open(os.path.join(home,"operations"),"a") as f:
        print(op,os.getpid(),file=f)
    info={"authenticated":op!="logout","login":"tester","unrelated":"discard"}
    if op=="login":
        assert request=={"allow_plaintext":True}
        emit(login={"url":"https://github.com/login/device","code":str(os.getpid()),"extra":"discard"})
        emit(result=info)
    elif op in ("status","logout"):
        emit(result=info)
    elif op=="models":
        emit(result={"status":info,"models":[{"slug":"demo","name":"Demo"}]})
    else:
        assert op=="call" and request["model"]=="auto" and request["prompt"]
        assert [t["name"] for t in request["tools"]]==["bash"]
        assert set(request)=={"model","prompt","tools","items","effort"}
        if not any(m["role"]=="tool" and "exit 0" in m["content"] for m in request["items"]):
            args=json.dumps({"command":"echo freehand-check > result.txt && cat result.txt"})
            call={"id":"one","type":"function","function":{"name":"bash","arguments":args}}
            output={"role":"assistant","content":"","tool_calls":[call]}
        else:
            emit(event="response.output_text.delta",data={"delta":"done"})
            output={"role":"assistant","content":"done"}
        emit(event="response.output_item.done",data={})
        emit(event="response.completed",data={})
        emit(result={"output":output,"status":"completed","usage":{"input_tokens":30,"output_tokens":4}})
"#;

fn setup() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("home")).unwrap();
    install(tmp.path(), ADAPTER);
    tmp
}

fn login(root: &Path) {
    let out = cli(root).args(["login", "copilot", "--default", "--no-browser", "--allow-plaintext"]).output().unwrap();
    assert!(out.status.success(), "device login failed");
    assert!(String::from_utf8_lossy(&out.stdout).contains("https://github.com/login/device"));
}

fn operations(root: &Path) -> Vec<(String, String)> {
    fs::read_to_string(root.join("home/operations"))
        .unwrap_or_default()
        .lines()
        .map(|line| {
            let (op, pid) = line.split_once(' ').unwrap();
            (op.into(), pid.into())
        })
        .collect()
}

#[test]
fn consent_precedes_startup_and_only_login_metadata_is_cached() {
    let tmp = setup();
    let root = tmp.path();
    let cfg = root.join("home/config.json");
    util::write_json(&cfg, &json!({"model":"old-model"})).unwrap();
    let out = cli(root).args(["login", "copilot", "--no-browser"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--allow-plaintext"));
    assert!(String::from_utf8_lossy(&out.stdout).contains("keychain turned off"));
    assert!(operations(root).is_empty());
    login(root);
    let data = util::read_json(&cfg).unwrap();
    assert_eq!(data["provider"], "copilot");
    assert_eq!(data["connections"]["current"]["config"]["model"], "old-model");
    let out = cli(root).args(["models", "--provider", "copilot"]).output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"demo\n");
    let out = cli(root).arg("status").output().unwrap();
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("GitHub Copilot"));
    assert!(cli(root).args(["logout", "copilot"]).output().unwrap().status.success());
    assert_eq!(operations(root).iter().map(|v| v.0.as_str()).collect::<Vec<_>>(), ["login", "models", "logout"]);
    assert!(!root.join("home/auth.json").exists());
    let status = json!({"authenticated":false,"login":"tester"});
    assert_eq!(fs::read_to_string(root.join("home/copilot-status.json")).unwrap(), pyjson::dumps(&status));
    assert!(!cli(root).arg("status").output().unwrap().status.success());
}

#[test]
fn one_process_per_agent_imports_the_tool_result_and_the_trace_rebuilds() {
    let tmp = setup();
    let root = tmp.path();
    login(root);
    let out = cli(root).args(["--provider", "copilot", "-p", "test"]).output().unwrap();
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("done"));
    assert_eq!(fs::read_to_string(root.join("result.txt")).unwrap(), "freehand-check\n");
    let ops = operations(root);
    assert_eq!(ops.len(), 3);
    assert_eq!(ops[1].0, "call");
    assert_eq!(ops[1], ops[2]);
    let dir = fs::read_dir(root.join("home/sessions")).unwrap().next().unwrap().unwrap().path();
    let meta = util::read_json(&dir.join(".state/meta.json")).unwrap();
    assert_eq!(meta["auth"], "copilot");
    assert_eq!(meta["model_calls"], 2);
    assert_eq!(meta["bash_calls"], 1);
    assert_eq!(meta["input_tokens"], 60);
    let trace = cli(root).arg("trace").arg(dir.file_name().unwrap()).arg("--verify").output().unwrap();
    assert!(trace.status.success());
}

#[test]
fn invalid_routes_are_refused_before_starting_the_sdk() {
    let tmp = setup();
    let root = tmp.path();
    login(root);
    let out = cli(root)
        .args(["--provider", "copilot", "--api-base", "https://example.invalid", "-p", "test"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("official SDK"));
    assert_eq!(operations(root).len(), 1);
}

#[test]
fn malformed_messages_and_stderr_never_reach_the_terminal_or_change_the_default() {
    let tmp = setup();
    let root = tmp.path();
    for line in ["not a response", "[]"] {
        install(
            root,
            &format!(
                r#"
print('hidden debug',file=sys.stderr)
print('{line}',flush=True)
time.sleep(4)
open(os.path.join(os.environ["FREEHAND_HOME"],"still-running"),"w").close()
"#
            ),
        );
        let out =
            cli(root).args(["login", "copilot", "--default", "--allow-plaintext", "--no-browser"]).output().unwrap();
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("invalid response") && !err.contains("hidden debug"));
        assert!(!root.join("home/still-running").exists());
        assert!(!root.join("home/config.json").is_file());
    }
}

#[test]
fn sdk_credential_errors_are_actionable_and_do_not_trigger_http() {
    let tmp = setup();
    let root = tmp.path();
    login(root);
    install(
        root,
        r#"sys.stdin.readline()
print(json.dumps({"error":"Not configured.","status":401}),flush=True)"#,
    );
    let out = cli(root).args(["-p", "test"]).output().unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("freehand login copilot"));
    assert!(!err.contains("OPENAI_API_KEY"));
}

#[test]
fn check_exercises_the_sdk_model_list_and_tool_loop() {
    let tmp = setup();
    let root = tmp.path();
    login(root);
    let out = cli(root).args(["check", "--provider", "copilot"]).output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 models listed"));
    assert_eq!(operations(root).iter().map(|v| v.0.as_str()).collect::<Vec<_>>(), ["login", "models", "call", "call"]);
}

#[test]
fn a_sign_in_change_replaces_the_adapter_even_mid_turn() {
    let tmp = setup();
    let root = tmp.path();
    login(root);
    let rotated = ADAPTER.replace(
        "        emit(result={\"output\":output",
        r#"        status=os.path.join(home,'copilot-status.json')
        os.rename(status,status+'.old')
        open(status,'w').write(json.dumps({'authenticated':True,'login':'next'}))
        emit(result={"output":output"#,
    );
    install(root, &rotated);
    let out = cli(root).args(["-p", "test"]).output().unwrap();
    assert!(out.status.success());
    let ops = operations(root);
    assert_eq!(ops.len(), 3);
    assert_ne!(ops[1].1, ops[2].1);
}

#[test]
fn refusal_discards_a_tool_call() {
    let tmp = setup();
    let root = tmp.path();
    login(root);
    install(root, &ADAPTER.replace(r#""output":output"#, r#""output":output,"refusal":{"type":"content_filter"}"#));
    let out = cli(root).args(["--json", "-p", "test"]).output().unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let last = stdout.lines().last().unwrap();
    let result: serde_json::Value = serde_json::from_str(last).unwrap();
    assert_eq!(result["status"], "stopped_refusal");
    assert!(out.status.success());
    assert!(!root.join("result.txt").exists());
    assert_eq!(operations(root).len(), 2);
}
