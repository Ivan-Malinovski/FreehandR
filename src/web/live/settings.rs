use super::*;
use crate::{chat, modelmetadata, runtime::compaction};

fn change(session: &mut Session, key: &str, value: &Value) -> std::result::Result<(), String> {
    let agent = &mut session.agent;
    let dir = agent.h.clone();
    match key {
        "model" => chat::switch_model(agent, &dir, value.as_str().unwrap_or("")),
        "reasoning_effort" => chat::set_effort(agent, &dir, value.as_str().unwrap_or("")),
        _ => {
            let _lock = agent.session_lock().map_err(|e| e.to_string())?;
            let path = dir.join("config.json");
            let mut cfg = util::read_json(&path).map_err(|e| e.to_string())?;
            cfg[key] = value.clone();
            util::write_json_ascii(&path, &cfg).map_err(|e| e.to_string())?;
            agent.cfg.insert(key.into(), value.clone());
            if key == "progress_updates" {
                agent.load_prompt();
            }
            session::save_setting(key, value.clone())
        }
    }
}

impl Conversation {
    pub(super) fn apply_pending(&self, v: &mut Inner, session: &mut Session) -> Option<String> {
        let mut pending = std::mem::take(&mut v.pending);
        if let Some(model) = pending.remove("model") {
            if let Err(e) = change(session, "model", &model) {
                return Some(e);
            }
        }
        for (key, mut value) in pending {
            if key == "reasoning_effort" {
                value = modelmetadata::fit_effort(&value, &session::model_efforts(&session.agent.cfg, None));
            }
            if let Err(e) = change(session, &key, &value) {
                return Some(e);
            }
        }
        None
    }

    pub fn configure(&self, key: &str, value: &Value) -> Result<Value> {
        let mut v = self.inner.lock().unwrap();
        match key {
            "reasoning_effort" => {
                let model = v.pending.get("model").or_else(|| v.cfg.get("model")).and_then(Value::as_str);
                let offered = session::model_efforts(&v.cfg, model);
                if !value.as_str().is_some_and(|s| offered.contains(&s)) {
                    let m = model.unwrap_or("this model");
                    return Err(Error::refused(if offered.is_empty() {
                        format!("The reasoning effort of {m} cannot be set.")
                    } else {
                        format!("{m} takes the effort {}.", offered.join(", "))
                    }));
                }
            }
            "progress_updates" | "next_question" => {
                if !value.is_boolean() {
                    return Err(Error::refused(format!("{key} must be true or false.")));
                }
            }
            "compaction" => compaction::validate(Some(value)).map_err(Error::refused)?,
            "model" if value.as_str().is_some_and(|s| !s.is_empty()) => {}
            _ => return Err(Error::refused(format!("{key} cannot be set here."))),
        }
        if let Some(mut session) = v.session.take() {
            self.cancel_prediction(&mut v);
            let result = change(&mut session, key, value);
            v.refresh(&session);
            v.session = Some(session);
            result.map_err(Error::refused)?;
        } else {
            v.pending.insert(key.into(), value.clone());
        }
        Ok(self.state_of(&v))
    }

    pub fn set_flag(&self, key: &str, on: bool) -> Result<Value> {
        if !matches!(key, "pinned" | "archived") {
            return Err(Error::bad("A session is pinned or archived."));
        }
        let mut v = self.inner.lock().unwrap();
        let _metadata = FileLock::directory(&self.dir)?;
        let path = self.dir.join("session.json");
        let mut info = util::read_json(&path)?;
        let map = info.as_object_mut().ok_or_else(Error::missing)?;
        if on {
            map.insert(key.into(), json!(true));
            if key == "archived" {
                map.remove("pinned");
            }
        } else {
            map.remove(key);
        }
        util::write_json_ascii(&path, &info)?;
        let state = self.state_of(&v);
        self.emit(&mut v, json!({"type":"flags","state":state}));
        Ok(state)
    }
}
