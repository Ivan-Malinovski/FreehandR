//! The native composer only requests a suggestion when visible and empty. Accepting it edits the draft
//! and leaves its cached text available if the person clears the draft.
use super::*;
use crate::background::suggestion;
use std::time::{Duration, Instant};

const DELAY: Duration = Duration::from_millis(250);

pub(super) struct Question {
    dir: PathBuf,
    turn: String,
    phase: Phase,
}
enum Phase {
    Waiting(Option<Instant>),
    Pending(Arc<Shared>, Receiver<Option<String>>),
    Ready(String, bool),
    Dismissed,
}

impl Drop for Question {
    fn drop(&mut self) {
        if let Phase::Pending(shared, _) = &self.phase {
            shared.cancel();
            let _ = suggestion::cancel(&self.dir, &self.turn, false);
        }
    }
}

fn ready(saved: &Value) -> Option<String> {
    (saved["status"] == "ready").then(|| saved["text"].as_str().map(str::to_owned)).flatten()
}

impl Question {
    pub(super) fn load(dir: &Path) -> Option<Self> {
        let turn = suggestion::turn_id(dir).as_str()?.to_owned();
        Some(Self { dir: dir.to_owned(), turn, phase: Phase::Waiting(None) })
    }

    fn request(&self, cfg: Map<String, Value>, wake: Notify) -> Phase {
        let dir = self.dir.clone();
        let turn = self.turn.clone();
        let size = suggestion::journal_size(&dir);
        match suggestion::claim(&dir, &turn, false) {
            Ok(Some(saved)) => return ready(&saved).map_or(Phase::Dismissed, |s| Phase::Ready(s, false)),
            Ok(None) => {}
            Err(_) => return Phase::Dismissed,
        }
        let shared = Arc::new(Shared::default());
        let (tx, rx) = mpsc::channel();
        let publish = move |signal: &Arc<Shared>, reply| {
            let data = suggestion::finish(&dir, &turn, signal, reply, size, true);
            if tx.send(data.as_ref().and_then(ready)).is_ok() {
                wake();
            }
        };
        if suggestion::launch(&self.dir, &self.turn, cfg, shared.clone(), publish).is_err() {
            let _ = suggestion::cancel(&self.dir, &self.turn, false);
            return Phase::Dismissed;
        }
        Phase::Pending(shared, rx)
    }

    fn dismiss(&mut self) {
        match &self.phase {
            Phase::Pending(signal, _) => signal.cancel(),
            Phase::Ready(_, _) => {}
            Phase::Waiting(_) | Phase::Dismissed => {
                self.phase = Phase::Dismissed;
                return;
            }
        }
        let _ = suggestion::cancel(&self.dir, &self.turn, true);
        self.phase = Phase::Dismissed;
    }
}

impl Chat {
    pub(super) fn reload_question(&mut self) {
        self.question = self.dir.as_deref().and_then(Question::load);
    }

    pub fn dismiss_question(&mut self) {
        if let Some(q) = &mut self.question {
            q.dismiss();
        }
    }

    pub fn update_question(
        &mut self,
        draft: &Draft,
        loading: bool,
        visible: bool,
        now: Instant,
        wake: Notify,
    ) -> Option<Duration> {
        if self.busy() || self.cfg.get("next_question") != Some(&Value::Bool(true)) {
            return None;
        }
        let q = self.question.as_mut()?;
        if !visible {
            match &q.phase {
                Phase::Waiting(_) => q.phase = Phase::Waiting(None),
                Phase::Pending(..) => q.dismiss(),
                _ => {}
            }
            return None;
        }
        if loading || !draft.files.is_empty() || !draft.text.is_empty() {
            if !matches!(q.phase, Phase::Ready(_, true)) || loading || !draft.files.is_empty() {
                q.dismiss();
            }
            return None;
        }
        match &mut q.phase {
            Phase::Waiting(due) => {
                let at = *due.get_or_insert(now + DELAY);
                if now < at {
                    return Some(at - now);
                }
                q.phase = q.request(self.cfg.clone(), wake);
            }
            Phase::Pending(_, rx) => match rx.try_recv() {
                Ok(Some(text)) => q.phase = Phase::Ready(text, false),
                Ok(None) | Err(TryRecvError::Disconnected) => q.phase = Phase::Dismissed,
                Err(TryRecvError::Empty) => {}
            },
            _ => {}
        }
        None
    }

    pub fn suggestion(&self) -> Option<&str> {
        let q = self.question.as_ref()?;
        match &q.phase {
            Phase::Ready(text, _) if self.cfg.get("next_question") == Some(&Value::Bool(true)) => Some(text),
            _ => None,
        }
    }

    pub fn accept_question(&mut self, draft: &mut Draft) -> bool {
        if !draft.text.is_empty() || !draft.files.is_empty() || self.suggestion().is_none() {
            return false;
        }
        let Some(q) = &mut self.question else { return false };
        if suggestion::turn_id(&q.dir) != q.turn || util::FileLock::held(&q.dir.join(".state/session.lock")) {
            self.question = None;
            return false;
        }
        if let Phase::Ready(text, accepted) = &mut q.phase {
            draft.text.clone_from(text);
            *accepted = true;
            return true;
        }
        false
    }
}
