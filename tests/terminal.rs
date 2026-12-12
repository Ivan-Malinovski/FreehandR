//! The interactive terminal's words and screens, checked against what the Python Freehand shows.
mod common;

use common::*;
use freehand::render::plan_text;
use freehand::runtime::agent::Agent;
use serde_json::{json, Value};

/// An agent for a session with these settings (and run metadata), in a fresh directory.
fn agent_with(config: Value, meta: Value) -> (tempfile::TempDir, Agent) {
    setup();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("session");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("config.json"), config.to_string()).unwrap();
    std::fs::write(root.join("prompt.md"), "You are a test agent.\n").unwrap();
    std::fs::write(root.join("task.md"), "t").unwrap();
    let mut a = Agent::new(&root).unwrap();
    a.log_to_stderr = false;
    // Agent::new keeps the defaults until start() reads config.json; the words need only the settings
    for (k, v) in config.as_object().unwrap() {
        a.cfg.insert(k.clone(), v.clone());
    }
    for (k, v) in meta.as_object().unwrap() {
        a.meta.insert(k.clone(), v.clone());
    }
    (tmp, a)
}

#[test]
fn the_sign_in_is_named_as_python_names_it() {
    // Expected values are what Python's ui.plan_text returned for the same settings (upstream 1abb49f).
    setup();
    let home = std::path::PathBuf::from(std::env::var("FREEHAND_HOME").unwrap());
    std::fs::write(home.join("auth.json"), json!({"api_keys": {"GATEWAY_KEY": "sk-gw-test"}}).to_string()).unwrap();
    std::env::set_var("FH_PLAN_KEY", "sk-env");
    std::env::remove_var("GATEWAY_KEY");
    std::env::remove_var("FH_UNSET_KEY");
    let gateway = "http://127.0.0.1:4000";
    let cases = [
        (
            json!({"provider": "anthropic", "api_base": gateway, "api_key_env": "GATEWAY_KEY"}),
            json!({}),
            "Anthropic API via 127.0.0.1:4000 · GATEWAY_KEY saved",
        ),
        (
            json!({"provider": "anthropic", "api_key_env": "FH_UNSET_KEY"}),
            json!({}),
            "Anthropic API · no key: freehand login anthropic",
        ),
        (
            json!({"api_base": format!("{gateway}/v1"), "api_key_env": "FH_PLAN_KEY"}),
            json!({}),
            "Using FH_PLAN_KEY in the environment via 127.0.0.1:4000",
        ),
        (json!({"api_key_env": "FH_PLAN_KEY"}), json!({}), "Using FH_PLAN_KEY in the environment"),
        (
            json!({"provider": "openai-chat", "api_base": format!("{gateway}/v1/"), "api_key_env": "GATEWAY_KEY"}),
            json!({}),
            "http://127.0.0.1:4000/v1/ · GATEWAY_KEY saved",
        ),
        (
            json!({"provider": "openai-chat", "api_base": "", "api_key_env": "FH_UNSET_KEY"}),
            json!({}),
            "set api_base · no API key",
        ),
        (
            json!({"api_base": format!("{gateway}/v1"), "api_key_env": "FH_UNSET_KEY"}),
            json!({"auth": "api_key"}),
            "Using an API key via 127.0.0.1:4000",
        ),
        (json!({"api_key_env": "FH_UNSET_KEY"}), json!({}), "Not signed in: /login, or set OPENAI_API_KEY"),
        (
            json!({"api_key_env": "FH_UNSET_KEY"}),
            json!({"auth": "chatgpt"}),
            "Using ChatGPT plan · Manage usage: https://chatgpt.com/settings/usage",
        ),
    ];
    for (config, meta, want) in cases {
        let (_tmp, a) = agent_with(config.clone(), meta);
        assert_eq!(plan_text(&a), want, "{config}");
    }
}

#[test]
fn a_gateway_without_a_key_name_explains_how_to_name_one() {
    for (provider, expected) in [
        ("openai-responses", "No API key via gateway.test: --api-key-env names one"),
        ("anthropic", "Anthropic API · no API key via gateway.test: --api-key-env names one"),
    ] {
        let cfg = json!({"provider": provider, "api_key_env": null, "api_base": "https://gateway.test/v1"});
        let (_tmp, a) = agent_with(cfg, json!({}));
        assert_eq!(plan_text(&a), expected);
    }
}
