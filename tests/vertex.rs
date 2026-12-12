//! Vertex AI through Google's Application Default Credentials. Both metadata and model servers
//! run on loopback. Header values are generated per test and never written to a file or diagnostic.
mod common;
use common::*;
use freehand::{pyjson, util};
use serde_json::json;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

fn cli(root: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_freehand"));
    c.env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("FREEHAND_HOME", root.join("home"))
        .env("CLOUDSDK_CONFIG", root.join("cloud"))
        .env("FREEHAND_SESSION", root.join("session"))
        .stdin(Stdio::null())
        .current_dir(root);
    c
}

#[test]
fn vertex_login_saves_only_the_project_route_and_reports_the_missing_sign_in() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for project in ["", "1project", "example.org/x", "My_Project"] {
        let out = cli(root).args(["login", "vertex", "--project", project]).output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stderr).contains("Google Cloud project ID"));
        assert!(!root.join("home/config.json").exists());
    }
    let out = cli(root).env("CLOUDSDK_CORE_PROJECT", "my-project").args(["login", "vertex-claude"]).output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("gcloud auth application-default login"));
    let path = root.join("home/config.json");
    let cfg = util::read_json(&path).unwrap();
    assert_eq!(cfg["auth"], "google");
    assert_eq!(cfg["provider"], "anthropic");
    assert_eq!(cfg["api_base"], "https://aiplatform.googleapis.com/v1/projects/my-project/locations/global");
    fs::create_dir_all(root.join("cloud")).unwrap();
    fs::write(root.join("cloud/application_default_credentials.json"), "{}").unwrap();
    let out = cli(root).args(["login", "vertex", "--project", "my-project"]).output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Google Vertex AI in the project my-project"));
    let cfg = util::read_json(&path).unwrap();
    assert_eq!(cfg["provider"], "openai-chat");
    assert_eq!(cfg["model"], "google/gemini-4-neon");
    assert!(cfg["api_base"].as_str().unwrap().ends_with("/locations/global/endpoints/openapi"));
    assert!(cfg["api_key_env"].is_null() && !root.join("home/auth.json").exists());
    let out = cli(root).env("GOOGLE_APPLICATION_CREDENTIALS", root.join("nowhere")).arg("models").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("GOOGLE_APPLICATION_CREDENTIALS names"));
}

fn drive(provider: &str, model: &str, suffix: &str, replies: Vec<Reply>) -> (Fake, Fake) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("session");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("task.md"), "say hello").unwrap();
    fs::write(dir.join("prompt.md"), "offline").unwrap();
    let model_api = serve(replies);
    let tokens = [uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string()];
    let metadata = serve(
        tokens
            .iter()
            .map(|t| {
                Reply::Status(
                    200,
                    pyjson::dumps(&json!({
                        "access_token":t,"expires_in":3600,"token_type":"Bearer"
                    })),
                )
            })
            .collect(),
    );
    let base = format!("{}/v1/projects/my-project/locations/global{suffix}", model_api.base);
    let cfg = json!({"provider":provider,"model":model,"workdir":tmp.path(),"api_base":base,"auth":"google",
        "max_turns":3,"max_retries":0,"retry_budget_s":5,"stream_idle_timeout_ms":3000});
    util::write_json_ascii(&dir.join("config.json"), &cfg).unwrap();
    let out = cli(tmp.path())
        .env("GCE_METADATA_HOST", metadata.base.trim_start_matches("http://"))
        .arg("run")
        .output()
        .unwrap();
    assert!(out.status.success(), "isolated Vertex request failed");
    for t in &tokens {
        assert!(!String::from_utf8_lossy(&out.stderr).contains(t));
        assert!(!fs::read_to_string(dir.join("transcript.json")).unwrap().contains(t));
    }
    assert!(metadata.requests.lock().unwrap().iter().all(|r| r.header("metadata-flavor") == Some("Google")));
    for (i, r) in model_api.requests.lock().unwrap().iter().enumerate() {
        assert!(r.header("authorization").is_some_and(|h| h == format!("Bearer {}", tokens[i])));
        assert!(r.header("x-api-key").is_none());
    }
    (model_api, metadata)
}

#[test]
fn gemini_refreshes_application_default_credentials_after_a_401() {
    let success = json!({"model":"gemini-4-neon","choices":[{"index":0,"delta":{"content":"ok"},
        "finish_reason":"stop"}]});
    let replies = vec![Reply::Status(401, "{}".into()), Reply::Sse(sse(&[success]) + "data: [DONE]\n\n")];
    let (api, meta) = drive("openai-chat", "google/gemini-4-neon", "/endpoints/openapi", replies);
    assert_eq!(meta.requests.lock().unwrap().len(), 2);
    let reqs = api.requests.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[1].path, "/v1/projects/my-project/locations/global/endpoints/openapi/chat/completions");
    assert_eq!(reqs[1].body["model"], "google/gemini-4-neon");
}

#[test]
fn vertex_claude_uses_a_bearer_and_puts_the_model_in_the_streaming_url() {
    let data = json!({"type":"message","role":"assistant","model":"claude-opus-5-5","stop_reason":"end_turn",
        "content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":5,"output_tokens":1}});
    let (api, _) = drive("anthropic", "claude-opus-5-5", "", vec![Reply::Status(200, pyjson::dumps(&data))]);
    let reqs = api.requests.lock().unwrap();
    assert_eq!(
        reqs[0].path,
        "/v1/projects/my-project/locations/global/publishers/anthropic/models/\
        claude-opus-5-5:streamRawPredict"
    );
    assert_eq!(reqs[0].body["anthropic_version"], "vertex-2023-10-16");
    assert!(reqs[0].body.get("model").is_none());
}
