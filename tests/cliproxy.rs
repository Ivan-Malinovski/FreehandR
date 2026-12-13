//! Exercise the local CLIProxy gateway using disposable homes and loopback servers only.
mod common;
use common::*;
use freehand::util;
use serde_json::json;
use std::path::Path;
use std::process::Command;

fn cli(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_freehand"));
    cmd.env_clear().env("HOME", home).env("FREEHAND_HOME", home).current_dir(home);
    cmd
}

#[test]
fn cliproxy_discovery_and_login_are_explicit_and_keep_other_profiles() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let fake = serve(vec![proxy_catalog(), proxy_catalog(), proxy_catalog(), proxy_catalog()]);
    let mut cmd = cli(home);
    local_proxy(&mut cmd, home, &fake);
    let path = home.join("config.json");
    let before = json!({"auth":"chatgpt","model":"old","request_extra":{"old":true}});
    util::write_json(&path, &before).unwrap();
    let out = cmd.args(["--cliproxy", "models"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "gpt-6.2-sol\ngemini-4-neon\nteam/claude-opus-5-5\n");
    assert_eq!(util::read_json(&path).unwrap(), before);
    for _ in 0..2 {
        let mut cmd = cli(home);
        local_proxy(&mut cmd, home, &fake);
        let out = cmd.args(["login", "cliproxy", "--default"]).output().unwrap();
        assert!(out.status.success());
        assert!(!String::from_utf8_lossy(&out.stdout).contains(KEY));
    }
    let saved = util::read_json(&path).unwrap();
    assert_eq!(saved["connections"].as_object().unwrap().len(), 2);
    assert_eq!(saved["connections"]["current"]["config"]["model"], "old");
    assert_eq!(saved["model"], "gpt-6.2-sol");
    assert!(saved["request_extra"].is_null());
    assert_eq!(saved["gateway"]["api_base"], format!("{}/v1", fake.base));
    assert!(!saved.to_string().contains(KEY));
    assert!(!home.join("auth.json").exists());
    let mut cmd = cli(home);
    local_proxy(&mut cmd, home, &fake);
    assert_eq!(cmd.arg("models").output().unwrap().stdout, out.stdout);
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    for req in requests.iter() {
        assert_eq!(req.path, "/v1/models");
        assert!(req.header("authorization") == Some(format!("Bearer {KEY}").as_str()));
    }
}

#[test]
fn cliproxy_errors_do_not_change_settings_or_print_private_responses() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let fake = serve(vec![Reply::Status(401, "private response".into()), Reply::Status(200, "{}".into())]);
    for message in ["401", "no chat models"] {
        let mut cmd = cli(home);
        let path = local_proxy(&mut cmd, home, &fake);
        let out = cmd.args(["login", "cliproxy", "--default"]).output().unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && error.contains(message));
        assert!(!error.contains("private response") && !error.contains(KEY));
        std::fs::remove_file(path).unwrap();
    }
    let out = cli(home).args(["--cliproxy", "models"]).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("client-key"));
    assert!(!home.join("config.json").exists());
}

#[test]
fn cliproxy_file_never_signs_a_different_endpoint() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let target = serve(vec![proxy_catalog()]);
    let mut cmd = cli(home);
    local_proxy(&mut cmd, home, &serve(vec![]));
    let gateway = json!({"api_base":format!("{}/v1", target.base), "api_key_env":"CLIPROXY_API_KEY"});
    util::write_json(&home.join("config.json"), &json!({"gateway":gateway})).unwrap();
    let _ = cmd.arg("models").output().unwrap();
    assert!(target.requests.lock().unwrap().iter().all(|r| r.header("authorization").is_none()));
}

#[test]
fn cliproxy_env_override_is_used_for_requests_but_not_inherited_by_bash() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let fake = serve(vec![
        proxy_catalog(),
        responses_call("call_1", "if test -z \"$CLIPROXY_API_KEY\"; then echo hidden; else echo inherited; fi"),
        responses_text("done"),
    ]);
    let mut cmd = cli(home);
    local_proxy(&mut cmd, home, &fake);
    cmd.env("CLIPROXY_API_KEY", "temporary").env("PATH", "/usr/bin:/bin");
    let out = cmd.args(["--cliproxy", "--model", "gpt-6.2-sol", "-p", "test"]).output().unwrap();
    assert!(out.status.success());
    let reqs = fake.requests.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    assert!(reqs.iter().all(|r| r.header("authorization") == Some("Bearer temporary")));
    let output = reqs[2].body["input"].as_array().unwrap().iter().find(|i| i["type"] == "function_call_output");
    assert!(output.unwrap()["output"].as_str().unwrap().contains("hidden"));
    assert!(!home.join("auth.json").exists());
}

#[test]
fn cliproxy_does_not_follow_redirects_or_mix_connection_flags() {
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();
    let receiver = serve(vec![proxy_catalog()]);
    let url = receiver.base.clone();
    let fake = serve(vec![Reply::Raw(Box::new(move |stream| {
        write!(stream, "HTTP/1.1 302 Found\r\nLocation: {url}/models\r\nContent-Length: 0\r\n\r\n").unwrap();
    }))]);
    for args in [
        vec!["--cliproxy", "--api-base", &receiver.base, "models"],
        vec!["--cliproxy", "--provider", "anthropic", "acp"],
        vec!["--cliproxy", "models"],
    ] {
        let mut cmd = cli(tmp.path());
        local_proxy(&mut cmd, tmp.path(), &fake);
        let out = cmd.args(&args).output().unwrap();
        assert!(!out.status.success());
    }
    assert_eq!(fake.requests.lock().unwrap().len(), 1);
    assert!(receiver.requests.lock().unwrap().is_empty());
}
