//! Live model and effort choices for an ACP process connected to a local CLIProxy pool.
use super::{string, Error, Result};
use crate::runtime::agent::Agent;
use crate::util::{self, Obj};
use crate::{chat, modelmetadata, models, session};
use serde_json::{json, Value};

pub(super) struct Catalog(Vec<Model>);

struct Model {
    id: String,
    levels: Vec<&'static str>,
}

impl Model {
    fn default_effort(&self) -> Value {
        modelmetadata::fit_effort(&json!("high"), &self.levels)
    }

    fn describe(&self) -> Value {
        let choices: Vec<_> = self.levels.iter().map(|v| json!({"value":v,"label":v})).collect();
        json!({"modelId":self.id,"name":self.id,
            "_meta":{"reasoningEfforts":choices,"reasoningEffort":self.default_effort()}})
    }
}

impl Catalog {
    pub fn proxy(overrides: &Obj) -> std::result::Result<Self, String> {
        let cache = session::models_cache();
        let mut models = vec![];
        for id in models::list(overrides)? {
            let levels = session::efforts_with_cache(overrides, &id, &cache);
            models.push(Model { id, levels });
        }
        if let Some(level) = overrides.get("reasoning_effort").and_then(Value::as_str) {
            if !models.iter().any(|m| m.id == overrides["model"] && m.levels.contains(&level)) {
                return Err("Unsupported reasoning effort for the selected CLIProxy model.".into());
            }
        }
        Ok(Self(models))
    }

    fn find(&self, id: &str) -> Result<&Model> {
        self.0.iter().find(|m| m.id == id).ok_or_else(|| Error::invalid("Model not listed by this connection."))
    }

    fn options(&self, model: &Model, agent: &Agent) -> Value {
        let ids: Vec<_> = self.0.iter().map(|m| json!({"value":m.id,"name":m.id})).collect();
        let mut options = vec![json!({"type":"select","category":"model","id":"model","name":"Model",
            "currentValue":model.id,"options":ids})];
        if !model.levels.is_empty() {
            let levels: Vec<_> = model.levels.iter().map(|v| json!({"value":v,"name":v})).collect();
            options.push(json!({"id":"reasoning_effort","name":"Reasoning effort","category":"thought_level",
                "type":"select","currentValue":agent.cfg["reasoning_effort"],"options":levels}));
        }
        Value::Array(options)
    }

    pub fn setup(&self, agent: &Agent, overrides: &Obj, reply: &mut Value) -> Result<()> {
        // A matching model ID is not proof of a matching connection, especially on session/load.
        let gateway = &overrides["gateway"];
        let route = session::gateway_route(&agent.model(), gateway.as_object().ok_or_else(Error::failed)?);
        if agent.cfg.get("gateway") != Some(gateway) || route.iter().any(|(k, v)| agent.cfg.get(k) != Some(v)) {
            return Err(Error::invalid("This session belongs to a different connection."));
        }
        let model = self.find(&agent.model())?;
        let available: Vec<_> = self.0.iter().map(Model::describe).collect();
        reply["models"] = json!({"currentModelId":model.id,"availableModels":available});
        reply["configOptions"] = self.options(model, agent);
        Ok(())
    }

    pub fn select(&self, agent: &mut Agent, method: &str, params: &Value) -> Result<Value> {
        let legacy = method == "session/set_model";
        let (key, value) = if legacy {
            ("model", string(params, "modelId")?)
        } else {
            (string(params, "configId")?, string(params, "value")?)
        };
        let (model, effort) = match key {
            "model" => (self.find(value)?, None),
            "reasoning_effort" => {
                let model = self.find(&agent.model())?;
                if !model.levels.contains(&value) {
                    return Err(Error::invalid("Unsupported reasoning effort for this model."));
                }
                (model, Some(value))
            }
            _ => return Err(Error::invalid("Unknown configId.")),
        };
        let _lock = agent.session_lock().map_err(|_| Error::busy("Session is in use."))?;
        let path = agent.h.join("config.json");
        let mut disk = util::read_json(&path).map_err(|_| Error::failed())?;
        let cfg = disk.as_object_mut().ok_or_else(Error::failed)?;
        if cfg.iter().any(|(k, v)| agent.cfg.get(k) != Some(v)) {
            return Err(Error::busy("Session settings changed. Reload the session first."));
        }
        // Unlike the terminal picker, ACP changes only this session, never the profile's defaults.
        let mut changes = Obj::new();
        if let Some(level) = effort {
            changes.insert("reasoning_effort".into(), json!(level));
        } else if model.id != agent.model() {
            let (provider, settings) = chat::model_settings(agent, &model.id);
            changes = settings;
            if provider != agent.provider.name() {
                agent.switch_api(&model.id, &provider, changes.clone()).map_err(|_| Error::failed())?;
                changes.insert("provider".into(), json!(provider));
            }
            changes.insert("model".into(), json!(model.id));
        }
        cfg.extend(changes.clone());
        util::write_json_ascii(&path, &disk).map_err(|_| Error::failed())?;
        agent.cfg.extend(changes);
        Ok(if legacy { json!({}) } else { json!({"configOptions":self.options(model, agent)}) })
    }
}
