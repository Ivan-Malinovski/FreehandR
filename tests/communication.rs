//! Run separately because the current-session scope also changes the defaults for future chats.
mod common;
use common::*;
use freehand::{chat::Chat, session, util};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn wait(chat: &mut Chat) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while chat.busy() {
        chat.poll();
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn native_communication_settings_respect_scope_and_apply_after_the_running_turn() {
    let home = test_home!();
    let work = tempfile::tempdir().unwrap();
    let cwd = work.path().canonicalize().unwrap();
    let fake = serve(vec![responses_text("first"), responses_text("second")]);
    let cfg = json!({"session_titles":"off","api_base":format!("{}/v1",fake.base), "api_key_env":KEY_ENV,
        "model":"gpt-6.1-sol","progress_updates":true});
    util::write_json(&home.join("config.json"), &cfg).unwrap();
    session::set_trust(&cwd, true).unwrap();
    let mut chat = Chat::new_in(&cwd, true);
    assert!(chat.set_communication("api_base", false, true).is_err());
    chat.send("one", Arc::new(|| {})).unwrap();
    chat.set_communication("progress_updates", false, true).unwrap();
    assert_eq!(chat.pending_communication("progress_updates"), Some(false));
    assert_eq!(session::load_settings()["progress_updates"], true);
    wait(&mut chat);
    assert!(chat.pending_communication("progress_updates").is_none());
    assert_eq!(session::load_settings()["progress_updates"], false);
    assert_eq!(chat.cfg["progress_updates"], false);
    let path = chat.dir.clone().unwrap().join("config.json");
    assert_eq!(util::read_json(&path).unwrap()["progress_updates"], false);
    chat.set_communication("next_question", true, false).unwrap();
    assert!(chat.cfg.get("next_question").is_none());
    assert_eq!(Chat::new_in(&cwd, true).cfg["next_question"], true);
    assert!(util::read_json(&path).unwrap().get("next_question").is_none());
    chat.set_communication("next_question", true, true).unwrap();
    assert_eq!(util::read_json(&path).unwrap()["next_question"], true);
    chat.set_communication("next_question", false, true).unwrap();
    assert_eq!(util::read_json(&path).unwrap()["next_question"], false);
    chat.send("two", Arc::new(|| {})).unwrap();
    wait(&mut chat);
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].body.to_string().contains("## Progress updates"));
    assert!(!requests[1].body.to_string().contains("## Progress updates"));
    assert_eq!(session::load_settings()["api_base"], cfg["api_base"]);
}
