//! Model catalog, effort fitting and the CLI boundary. No requests leave the test server.
mod common;
use common::*;
use freehand::util;
use serde_json::json;
use std::path::Path;
use std::process::Command;

fn cli(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_freehand"));
    c.env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("FREEHAND_HOME", home)
        .current_dir(home);
    c
}

#[test]
fn help_describes_the_picker_and_both_fork_flags() {
    let home = tempfile::tempdir().unwrap();
    let out = cli(home.path()).arg("--help").output().unwrap();
    assert!(out.status.success());
    let help = String::from_utf8(out.stdout).unwrap().split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(help.contains("--fork-session"));
    assert!(help.contains("pick one from this directory"));
}

#[test]
fn reject_empty_chat_routing_options_before_creating_a_session() {
    for (base, model) in [("", "example"), ("http://127.0.0.1:1", ""), ("", "")] {
        let home = tempfile::tempdir().unwrap();
        let settings = json!({"api_base":"http://127.0.0.1:1","model":"saved-model"});
        util::write_json(&home.path().join("config.json"), &settings).unwrap();
        let out = cli(home.path())
            .args(["--provider", "openai-chat", "--api-base", base, "--model", model, "-p", "example"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("needs --api-base and --model"));
        assert!(!home.path().join("sessions").exists());
    }
}

#[test]
fn sync_merges_capabilities_and_pricing_without_auth_or_losing_other_models() {
    let root = tempfile::tempdir().unwrap();
    let d = root.path();
    util::write_json(&d.join("models.json"), &json!({"models":{"existing":{"display_name":"Retained"}}})).unwrap();
    let catalog = json!({
        "a":{"api":"https://shared.test/v1","models":{"org/m":{"name":"My Model","reasoning":true,
            "modalities":{"input":["text","image"]},"limit":{"context":8192,"output":4096},
            "cost":{"input":2,"output":10,"cache_read":0.5},
            "reasoning_options":[{"type":"effort","values":["max","high","low","invalid"]}]}}},
        "b":{"api":"https://shared.test/v2","models":{"org/m":{"reasoning":false,
            "modalities":{"input":["text"]},"limit":{"context":4096,"output":true},
            "reasoning_options":[{"type":"effort","values":["high","low"]}]}}}
    });
    let server = serve(vec![Reply::Status(200, catalog.to_string())]);
    let ret = cli(d).args(["models", "--sync", "--catalog-url", &server.base]).output().unwrap();
    assert!(ret.status.success(), "{}", String::from_utf8_lossy(&ret.stderr));
    assert!(String::from_utf8_lossy(&ret.stdout).contains("Synced 2 model entries"));
    let cache = util::read_json(&d.join("models.json")).unwrap();
    let models = &cache["models"];
    assert_eq!(models["existing"]["display_name"], "Retained");
    assert_eq!(models["m"], models["org/m"]);
    assert_eq!(models["m"]["context_window"], 4096);
    assert_eq!(models["m"]["max_output_tokens"], 4096);
    assert_eq!(models["m"]["reasoning"], false);
    assert_eq!(models["m"]["input_modalities"], json!(["text"]));
    assert_eq!(models["m"]["pricing"]["cached_input"], 0.0000005);
    assert_eq!(models["m"]["pricing"]["cache_write"], 0.000002);
    assert_eq!(cache["efforts"]["shared.test"]["org/m"], "low high");
    assert!(server.requests.lock().unwrap()[0].header("authorization").is_none());
}

#[test]
fn reject_unsupported_explicit_effort_before_creating_a_session() {
    let root = tempfile::tempdir().unwrap();
    let d = root.path();
    let server = serve(vec![responses_text("unreachable")]);
    util::write_json(&d.join("models.json"), &json!({"efforts":{"127.0.0.1":{"example":"low high"}}})).unwrap();
    let ret = cli(d)
        .args(["--api-base", &server.base, "--model", "example", "--effort", "medium", "-p", "test"])
        .output()
        .unwrap();
    assert_eq!(ret.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&ret.stderr).contains("example takes the reasoning effort low, high."));
    assert!(!d.join("sessions").exists());
    assert!(server.requests.lock().unwrap().is_empty());
}
