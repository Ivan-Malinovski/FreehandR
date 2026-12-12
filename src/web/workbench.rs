//! Local workbench requests. Resolve a folder from a conversation or the sidebar before touching its files.
mod folders;
use super::{
    live::{self, Conversation},
    sidebar, storage, Error, Hub, Result,
};
use crate::{
    projects,
    runtime::{agent::VERSION, auth},
    session,
    util::{self, s, Obj},
};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) fn problem(status: u16, msg: &str) -> Error {
    Error::new(status, msg).code("workbench")
}

fn free_space() -> u64 {
    rustix::fs::statvfs(auth::home()).map(|v| v.f_bavail.saturating_mul(v.f_frsize)).unwrap_or(0)
}

fn repair(confirm: bool) -> Result<Value> {
    let _lock = session::settings_lock()?;
    let path = session::settings_path();
    if !confirm || session::read_settings().is_ok() || !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(problem(400, "Only an invalid config can be reset here."));
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let backup = path.with_file_name(format!("config.recovery-{now}.json"));
    folders::move_new(&path, &backup)?;
    if let Err(e) = session::write_settings(&Obj::new()) {
        let _ = folders::move_new(&backup, &path);
        return Err(e.into());
    }
    Ok(json!({"backup":backup}))
}

impl Hub {
    fn context(&self, d: &Value) -> Result<(Arc<Conversation>, PathBuf)> {
        let sid = s(d, "session");
        if sid.is_empty() {
            return Err(problem(409, "Open or create a conversation first."));
        }
        let c = self.controller(sid)?;
        let cwd = c.workdir().canonicalize().ok().filter(|p| p.is_dir()).ok_or_else(|| {
            problem(409, "The working folder is missing. Restore it or start a conversation in another folder.")
        })?;
        Ok((c, cwd))
    }

    fn activity(&self) -> Result<Value> {
        let ui = storage::read()?;
        let seen = serde_json::from_str::<Value>(s(&ui, "freehand.seen")).unwrap_or_default();
        let sessions = self.sessions.lock().unwrap().clone();
        let mut items = vec![];
        for info in self.listed() {
            let id = info.id();
            let c = sessions.get(&id);
            let busy = c.is_some_and(|c| c.busy()) || live::locked(&info.path);
            let mut row = sidebar::row(&info, busy);
            let ended = util::read_json(&info.path.join(".state/workbench.json")).unwrap_or_default();
            let meta = &info.meta;
            let outcome = s(&ended, "outcome");
            let status = meta.get("status").and_then(Value::as_str).unwrap_or("");
            let status = if !busy && status == "running" {
                "interrupted"
            } else if outcome.is_empty() {
                status
            } else {
                outcome
            };
            let cfg = util::read_json(&info.path.join("config.json")).unwrap_or_default();
            let service = sidebar::service(
                cfg.as_object().unwrap_or(&Obj::new()),
                meta.get("auth").and_then(Value::as_str).unwrap_or(""),
            );
            let count = |k| meta.get(k).cloned().unwrap_or(json!(0));
            row["cost"] = count("cost_usd");
            row["cost_known"] = meta.get("cost_known").cloned().unwrap_or(json!(true));
            row["model"] = json!(s(&cfg, "model"));
            row["plan"] = json!(matches!(service.as_str(), "ChatGPT plan" | "GitHub Copilot"));
            row["service"] = json!(service);
            row["input"] = count("input_tokens");
            row["output"] = count("output_tokens");
            row["status"] = json!(status);
            row["seen"] = seen.get(&id).cloned().unwrap_or(json!(0));
            row["summary"] = json!(if outcome == status { s(&ended, "summary") } else { "" });
            if busy {
                row["since"] = json!(if info.asked > 0. { info.asked } else { info.updated });
                row["doing"] = Value::Null;
                row["steps"] = count("model_calls");
                row["commands"] = count("bash_calls");
                if let Some(c) = c {
                    c.activity(&mut row);
                }
            }
            items.push(row);
        }
        let note = "Local session estimates, not a provider bill or remaining subscription quota.";
        Ok(json!({"items":items,"note":note}))
    }

    fn health(&self) -> Value {
        let error = session::read_settings().err();
        let home = auth::home();
        let bytes = home.join("workbench.sqlite3").metadata().map(|m| m.len()).unwrap_or(0);
        json!({"version":VERSION,"pid":std::process::id(),"started":self.started,"busy":self.busy(),
            "build":self.build,"home":home,"git":util::which("git").is_some(),"disk_free":free_space(),
            "ui_bytes":bytes,"terminals":self.terminals.count(),"config_ok":error.is_none(),"config_error":error})
    }

    pub(super) fn workbench(&self, action: &str, d: &Value) -> Result<Value> {
        match action {
            "health" => Ok(self.health()),
            "trash" => Ok(folders::trash()),
            "workspaces" => folders::workspaces(),
            "usage" | "tasks" => self.activity(),
            "model-metadata" => {
                let model = s(d, "model");
                if model.chars().count() > 500 {
                    return Err(problem(400, "Invalid model ID."));
                }
                Ok(json!({"model":model,"metadata":session::model_metadata(model,None)}))
            }
            _ => {
                let (c, cwd) = self.context(d)?;
                match action {
                    "terminals" => Ok(self.terminals.list(s(d, "session"), d)),
                    "files" => folders::listing(if d["root"] == "session" { &c.dir } else { &cwd }, s(d, "path")),
                    "csv" => folders::csv(&cwd, s(d, "path")),
                    _ => Err(problem(404, "Not found.")),
                }
            }
        }
    }

    pub(super) fn workbench_post(&self, action: &str, d: &Value) -> Result<Value> {
        let _lock = self.workbench_lock.lock().unwrap();
        match action {
            "repair-config" => repair(d["confirm"] == true),
            "restore" | "purge" => folders::trash_action(action, d),
            "cleanup" => self.cleanup_workspace(d),
            _ => {
                let (c, cwd) = self.context(d)?;
                match action {
                    "terminal" => self.terminals.action(&cwd, s(d, "session"), d),
                    "promote" | "save-as" => self.save_copy(&c, &cwd, d, action == "promote"),
                    "open-folder" | "editor" => folders::editor(&cwd, d, action == "editor"),
                    _ => Err(problem(404, "Not found.")),
                }
            }
        }
    }
}
