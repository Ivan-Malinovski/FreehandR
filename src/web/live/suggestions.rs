//! Cache one opt-in prediction for the current successful turn. Persist the attempt before starting
//! the request so reopening a tab or restarting after a crash cannot silently repeat a billed call.
use super::*;
use crate::{background, control};
use std::sync::mpsc;

fn result(turn: &str, status: &str, text: &str) -> Value {
    json!({"turn":turn,"status":status,"text":text})
}

impl Conversation {
    fn stored(&self) -> Value {
        util::read_json(&self.dir.join(".state/suggestion.json")).unwrap_or_default()
    }
    fn save_prediction(&self, value: &Value) -> io::Result<()> {
        util::write_json(&self.dir.join(".state/suggestion.json"), value).map(|_| ())
    }

    pub(super) fn cancel_prediction(&self, v: &mut Inner) {
        if let Some(shared) = v.prediction.take() {
            shared.cancel();
            let Ok(_guard) = FileLock::directory(&self.dir) else { return };
            let saved = self.stored();
            if saved["turn"] == v.suggestion && saved["status"] == "pending" {
                let _ = self.save_prediction(&result(s(&saved, "turn"), "cancelled", ""));
            }
        }
    }

    pub(super) fn invalidate_suggestion(&self, v: &mut Inner, persist: bool) {
        self.cancel_prediction(v);
        let old = v.suggestion.take();
        if !persist || old.is_null() {
            return;
        }
        let Ok(_guard) = FileLock::directory(&self.dir) else { return };
        let path = self.dir.join(".state/workbench.json");
        if let Ok(mut marker) = util::read_json(&path) {
            if marker["turn_id"] == old {
                if let Some(m) = marker.as_object_mut() {
                    m.remove("turn_id");
                    let _ = util::write_json(&path, &marker);
                }
            }
        }
    }

    pub fn suggest(self: &Arc<Self>, turn: &str, cancel: bool) -> Result<Value> {
        let mut v = self.inner.lock().unwrap();
        self.follow(&mut v);
        let answer = |status| result(turn, status, "");
        if turn.is_empty() || v.suggestion != turn {
            return Ok(answer("stale"));
        }
        if !cancel
            && (self.closed.load(Ordering::Acquire)
                || v.session.is_none()
                || v.elsewhere
                || locked(&self.dir)
                || v.cfg.get("next_question") != Some(&Value::Bool(true)))
        {
            return Ok(answer("disabled"));
        }
        let guard = FileLock::directory(&self.dir)?;
        let marker = util::read_json(&self.dir.join(".state/workbench.json")).unwrap_or_default();
        if marker["turn_id"] != turn {
            return Ok(answer("stale"));
        }
        if cancel {
            if let Some(shared) = v.prediction.take() {
                shared.cancel();
            }
            let cancelled = answer("cancelled");
            self.save_prediction(&cancelled)?;
            return Ok(cancelled);
        }
        let saved = self.stored();
        if saved["turn"] == turn {
            // There is no worker for a pending record from a previous process.
            if saved["status"] == "pending" && v.prediction.is_none() {
                return Ok(answer("cancelled"));
            }
            return Ok(saved);
        }
        let pending = answer("pending");
        self.save_prediction(&pending)?;
        drop(guard);
        let shared = Arc::new(Shared::default());
        v.prediction = Some(shared.clone());
        let cfg = v.cfg.clone();
        // Snapshot under the conversation lock. A later user message must never enter this request.
        let context = background::context(&control::history(&self.dir));
        let turn = turn.to_owned();
        let weak = Arc::downgrade(self);
        let worker = std::thread::Builder::new().name("freehand-suggestion".into()).spawn(move || {
            let (done, wait) = mpsc::channel();
            let signal = shared.clone();
            let timer = std::thread::Builder::new().name("freehand-suggestion-timeout".into()).spawn(move || {
                if matches!(wait.recv_timeout(background::TIMEOUT), Err(mpsc::RecvTimeoutError::Timeout)) {
                    signal.cancel();
                }
            });
            let reply = timer.ok().and_then(|_| background::predict(cfg, &context, shared.clone()));
            let _ = done.send(());
            if let Some(c) = weak.upgrade() {
                c.publish_prediction(&turn, &shared, reply);
            }
        });
        if worker.is_err() {
            self.cancel_prediction(&mut v);
            return Ok(answer("cancelled"));
        }
        Ok(pending)
    }

    fn publish_prediction(&self, turn: &str, shared: &Arc<Shared>, reply: Option<String>) {
        let mut v = self.inner.lock().unwrap();
        if !v.prediction.as_ref().is_some_and(|active| Arc::ptr_eq(shared, active)) {
            return;
        }
        v.prediction = None;
        let Ok(_guard) = FileLock::directory(&self.dir) else { return };
        let saved = self.stored();
        if saved["turn"] != turn || saved["status"] != "pending" {
            return;
        }
        let marker = util::read_json(&self.dir.join(".state/workbench.json")).unwrap_or_default();
        let current = !self.closed.load(Ordering::Acquire)
            && v.session.is_some()
            && v.suggestion == turn
            && marker["turn_id"] == turn
            && v.cfg.get("next_question") == Some(&Value::Bool(true))
            && !locked(&self.dir)
            && journal_size(&self.dir) == v.journal_size;
        let mut data = match reply {
            _ if shared.is_cancelled() || !current => result(turn, "cancelled", ""),
            Some(text) if !text.is_empty() => result(turn, "ready", &text),
            Some(_) => result(turn, "empty", ""),
            None => result(turn, "failed", ""),
        };
        if self.save_prediction(&data).is_err() {
            data = result(turn, "failed", "");
        }
        if current {
            data["type"] = json!("suggestion");
            self.emit(&mut v, data);
        }
    }
}
