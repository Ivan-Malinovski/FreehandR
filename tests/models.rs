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
