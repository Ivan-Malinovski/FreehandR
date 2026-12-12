//! A desktop preview is bound to the visible diff. Confirming it uses the prepared restore plan and
//! rechecks the session lock, checkpoint list and on-disk contents without recalculating the user's choice.
use super::*;
use crate::control::timeline::Timeline;
use crate::snapshots::{self, Restore};
use crate::util::s;

#[derive(Debug)]
pub struct UndoReview {
    folder: Snapshots,
    plan: Restore,
    label: String,
    pub files: Vec<Value>,
    pub single: bool,
}

impl UndoReview {
    pub fn prepare(dir: &Path, work: &Path, checkpoint: &str, shown: &str, file: Option<&str>) -> Result<Self, String> {
        if util::FileLock::held(&dir.join(".state/session.lock")) || session::working_in(work, Some(dir)) {
            return Err("A session is working in this folder.".into());
        }
        let folder = Snapshots::new(dir, work);
        let entry = folder
            .last()
            .filter(|e| e["commit"] == checkpoint)
            .ok_or("The latest checkpoint changed. Review the new changes first.")?;
        let result = match file {
            Some(name) => folder.preview_paths(checkpoint, &[name.into()]),
            None => folder.preview_restore_to(checkpoint, true),
        };
        let plan = result.map_err(|e| e.to_string())?;
        if !plan.matches_diff(&folder, shown).map_err(|e| e.to_string())? || folder.last().as_ref() != Some(&entry) {
            return Err("Files changed since the diff was shown. Refresh it to review them again.".into());
        }
        let conflicts = plan.conflicts();
        if !conflicts.is_empty() {
            return Err(snapshots::Error::Conflict(conflicts).to_string());
        }
        let files = plan.files().map_err(|e| e.to_string())?;
        if files.is_empty() {
            return Err("There are no changes from this turn to undo.".into());
        }
        Ok(Self { folder, plan, files, label: s(&entry, "label").into(), single: file.is_some() })
    }
}

impl Chat {
    pub fn accept_undo(&mut self, review: UndoReview) -> Result<usize, String> {
        let agent = self.agent.as_mut().ok_or("Wait for this turn to finish before restoring files.")?;
        let dir = &agent.h;
        let work = agent
            .cfg
            .get("workdir")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(Path::new)
            .unwrap_or(&self.cwd);
        if review.folder.index != dir.join("snapshots.json")
            || !dir.is_dir()
            || work.canonicalize().as_ref().ok() != Some(&review.folder.workdir)
        {
            return Err("The conversation or working folder changed. Review the changes again.".into());
        }
        let _lock = agent.session_lock().map_err(|e| e.to_string())?;
        if session::working_in(work, Some(dir)) {
            return Err("Another session is working in this folder.".into());
        }
        let cfg = util::read_json(&dir.join("config.json")).map_err(|e| e.to_string())?;
        if let Some(on_disk) = cfg["workdir"].as_str().filter(|s| !s.is_empty()) {
            if Path::new(on_disk).canonicalize().as_ref().ok() != Some(&review.folder.workdir) {
                return Err("The working folder changed. Review the changes again.".into());
            }
        }
        let done = review.folder.apply(review.plan, false).map_err(|e| e.to_string())?;
        if !done.is_empty() {
            agent.notes.push(crate::control::undo_note(&review.label, &done));
            let path = dir.join(".state/workbench.json");
            if let Ok(mut marker) = util::read_json(&path) {
                if let Some(obj) = marker.as_object_mut() {
                    obj.remove("turn_id");
                    let _ = util::write_json(&path, &marker);
                }
            }
        }
        Ok(done.len())
    }
}

impl Chat {
    fn lock_displayed(&mut self) -> Result<util::FileLock, String> {
        let agent = self.agent.as_ref().ok_or("Wait for this turn to finish.")?;
        let lock = agent.session_lock().map_err(|e| e.to_string())?;
        if self.refresh() {
            return Err("The conversation changed in another window. Choose a message again.".into());
        }
        let agent = self.agent.as_mut().unwrap();
        agent.load_transcript_if_edited("between turns");
        Ok(lock)
    }

    pub fn branch(&mut self, turn: usize) -> Result<PathBuf, String> {
        let _lock = self.lock_displayed()?;
        let agent = self.agent.as_ref().unwrap();
        Timeline::read(&agent.h).branch(&agent.h, &agent.items, turn)
    }
}
