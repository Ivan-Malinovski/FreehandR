//! A displayed turn can predate file checkpoints, and editing model context can remove a user message.
//! Align the journal, the remaining transcript and the recorded turn boundaries before cutting either.
use crate::{control, export, session, snapshots, util::s};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(crate) fn first(user: &Value) -> &str {
    s(user, "text").trim().lines().next().unwrap_or_default()
}

pub(crate) struct Timeline {
    pub shown: Vec<Value>,
    pub records: Vec<Value>,
}
impl Timeline {
    pub fn read(dir: &Path) -> Self {
        let shown = control::history(dir).into_iter().filter(|e| e["type"] == "user" && e["queued"] != true).collect();
        Self { shown, records: snapshots::entries(&dir.join("messages.json")) }
    }
    pub fn at(&self, n: usize) -> Option<usize> {
        (n + self.records.len()).checked_sub(self.shown.len())
    }
    pub fn record(&self, n: usize) -> Option<&Value> {
        self.at(n).and_then(|i| self.records.get(i))
    }
    pub fn commit(&self, n: usize) -> Option<&str> {
        self.record(n).and_then(|v| v["commit"].as_str()).filter(|s| !s.is_empty())
    }
    pub fn cut(&self, items: &[Value], n: usize) -> Option<usize> {
        let user = self.shown.get(n)?;
        let nth = self.shown[..n].iter().filter(|v| first(v) == first(user)).count();
        export::cut_point(items, self.record(n), s(user, "text"), nth)
    }

    pub fn branch(&self, dir: &Path, items: &[Value], n: usize) -> Result<PathBuf, String> {
        if n >= self.shown.len() {
            return Err("There is no such reply to branch from.".into());
        }
        let next = (n + 1 < self.shown.len()).then_some(n + 1);
        let cut = match next {
            None => items.len(),
            Some(i) => self.cut(items, i).ok_or(
                "A context edit took the next message out of the transcript, so the conversation \
                 cannot be cut after this reply.",
            )?,
        };
        let kept = &self.records[..self.at(n + 1).unwrap_or(0)];
        session::fork_at(dir, items[..cut].to_vec(), Some(kept), next)
    }
}
