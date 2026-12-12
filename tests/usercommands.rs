//! Trusted slash commands and personal hooks work in a new or resumed headless session.
mod common;
use common::*;
use freehand::{session, util};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::process::Command;

fn cli(home: &Path, cwd: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_freehand"));
    c.env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("FREEHAND_HOME", home)
        .current_dir(cwd);
    c
}

#[test]
fn project_commands_and_user_hooks_follow_the_session_workdir_and_can_refuse_a_command() {
    let fake = serve(vec![
        responses_call("one", "touch blocked"),
        responses_text("declined"),
        responses_call("two", "touch allowed"),
        responses_text("ok"),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    fs::create_dir_all(tmp.path().join("work")).unwrap();
    let project = tmp.path().join("work").canonicalize().unwrap();
    fs::create_dir_all(home.join("commands")).unwrap();
    fs::create_dir_all(project.join(".freehand/commands")).unwrap();
    fs::write(home.join("commands/greet.md"), "personal").unwrap();
    fs::write(project.join(".freehand/commands/greet.md"), "---\ndescription: speak\n---\nGreet $ARGUMENTS").unwrap();
    let pre = "read body; echo \"$body\" >> hooks; case \"$body\" in *blocked*) echo 'local veto' >&2; exit 3;; esac";
    let config = json!({"api_base":fake.base,"projects":{session::project_key(&project):"trusted"},
        "hooks":{"on_session_start":"cat >> hooks","pre_bash":[{"command":pre,"timeout_s":"4"}],
            "post_bash":["cat >> hooks; exit 9"]}});
    util::write_json(&home.join("config.json"), &config).unwrap();
    let first = cli(&home, &project).args(["-p", "/greet Alice"]).output().unwrap();
    assert!(first.status.success(), "{}", String::from_utf8_lossy(&first.stderr));
    assert!(!project.join("blocked").exists());
    let session_dir = fs::read_dir(home.join("sessions")).unwrap().next().unwrap().unwrap().path();
    let id = session_dir.file_name().unwrap().to_str().unwrap();
    let next = cli(&home, tmp.path()).args(["--resume", id, "-p", "/greet Bob"]).output().unwrap();
    assert!(next.status.success(), "{}", String::from_utf8_lossy(&next.stderr));
    assert!(project.join("allowed").is_file());
    assert!(!tmp.path().join("hooks").exists());
    let records = fs::read_to_string(project.join("hooks")).unwrap();
    let events: Vec<Value> = records.lines().map(|s| serde_json::from_str(s).unwrap()).collect();
    assert_eq!(
        events.iter().map(|e| e["event"].as_str().unwrap()).collect::<Vec<_>>(),
        ["on_session_start", "pre_bash", "on_session_start", "pre_bash", "post_bash"]
    );
    assert!(events.iter().all(|e| e["cwd"] == project.to_str().unwrap() && e["session"] == id));
    assert_eq!(events.last().unwrap()["exit_code"], 0);
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert!(requests[0].body["input"].to_string().contains("Greet Alice"));
    assert!(requests[1].body["input"].to_string().contains("bash: blocked by hook: local veto"));
    assert!(requests[2].body["input"].to_string().contains("Greet Bob"));
}

#[test]
fn untrusted_commands_and_hooks_are_ignored_and_user_arguments_do_not_go_to_a_shell() {
    let fake = serve(vec![responses_text("ok")]);
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let project = tmp.path().join("folder");
    fs::create_dir_all(project.join(".freehand/commands")).unwrap();
    fs::create_dir_all(home.join("commands")).unwrap();
    fs::write(home.join("commands/test.md"), "---\ndescription: mine\n---\nHello").unwrap();
    fs::write(project.join(".freehand/commands/test.md"), "project").unwrap();
    fs::write(project.join(".freehand/config.json"), r#"{"hooks":{"on_session_start":"touch unexpected"}}"#).unwrap();
    util::write_json(&home.join("config.json"), &json!({"api_base":fake.base})).unwrap();
    let ret = cli(&home, &project).args(["-p", "/test $(touch unexpected)"]).output().unwrap();
    assert!(ret.status.success());
    assert!(!project.join("unexpected").exists());
    let req = fake.requests.lock().unwrap();
    assert!(req[0].body["input"].to_string().contains("Hello\\n\\n$(touch unexpected)"));
}
