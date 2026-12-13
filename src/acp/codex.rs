//! ACP choices come from either T3's Codex catalog or the live local CLIProxy gateway.
//! A session may switch models within that connection, never to a different credential or pool.
use super::{string, Error, Result};
use crate::runtime::{agent::Agent, providers::RESPONSES};
use crate::util::{self, s, Obj};
use crate::{modelmetadata, models, session};
use serde_json::{json, Value};
use std::path::Path;

struct Model {
    id: String,
    name: String,
    efforts: Vec<Value>,
    default: String,
}

fn valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.trim() == id && !id.chars().any(char::is_control)
}

impl Model {
    fn parse(row: &Value) -> Option<Self> {
        let id = s(row, "slug");
        if !valid(id) {
            return None;
        }
        let descriptor =
            row["capabilities"]["optionDescriptors"].as_array()?.iter().find(|item| item["id"] == "reasoningEffort")?;
        let mut efforts = vec![];
        for choice in descriptor["options"].as_array()? {
            let level = s(choice, "id");
            if valid(level) {
                let label = choice["label"].as_str().unwrap_or(level);
                efforts.push(json!({"value":level, "label":label}));
            }
        }
        let current = s(descriptor, "currentValue");
        // A cached selection from another client cannot opt a new Freehand session into Persistent.
        let default = efforts
            .iter()
            .filter_map(|v| v["value"].as_str())
            .filter(|&level| level != modelmetadata::PERSISTENT)
            .min_by_key(|&level| level != current)?;
        Some(Self { id: id.into(), name: row["name"].as_str().unwrap_or(id).into(), default: default.into(), efforts })
    }

    fn offers(&self, effort: &str) -> bool {
        self.efforts.iter().any(|v| v["value"] == effort)
    }

    // Both session setup and option changes hold the session lock. Never change the user's
    // connection defaults when T3 switches models, including during a provider probe.
    fn apply_locked(&self, agent: &mut Agent, requested: Option<&str>) -> Result<()> {
        let current = agent.cfg["reasoning_effort"].as_str().unwrap_or_default();
        let effort = requested.unwrap_or_else(|| if self.offers(current) { current } else { &self.default });
        let switching = agent.cfg["model"] != self.id;
        if !switching && effort == current {
            return Ok(());
        }
        let effort = json!(effort);
        let path = agent.h.join("config.json");
        let mut disk = util::read_json(&path).map_err(|_| Error::failed())?;
        let cfg = disk.as_object_mut().ok_or_else(Error::failed)?;
        if cfg.iter().any(|(k, v)| agent.cfg.get(k) != Some(v)) {
            return Err(Error::busy("Session settings changed. Reload the session first."));
        }
        let mut changes = Obj::new();
        if switching {
            let (provider, settings) = crate::chat::model_settings(agent, &self.id);
            changes = settings;
            if provider != agent.provider.name() {
                agent.switch_api(&self.id, &provider, changes.clone()).map_err(|_| Error::failed())?;
                changes.insert("provider".into(), json!(provider));
            }
            changes.insert("model".into(), json!(self.id));
        }
        changes.insert("reasoning_effort".into(), effort);
        cfg.extend(changes.clone());
        util::write_json_ascii(&path, &disk).map_err(|_| Error::failed())?;
        agent.cfg.extend(changes);
        Ok(())
    }
}

pub(super) struct Catalog(Vec<Model>);

impl Catalog {
    pub fn proxy(overrides: &Obj) -> std::result::Result<Self, String> {
        let cache = session::models_cache();
        let mut models = vec![];
        for id in models::list(overrides)? {
            let offered = session::efforts_with_cache(overrides, &id, &cache);
            let default = modelmetadata::fit_effort(&json!("high"), &offered);
            let efforts = offered.iter().map(|v| json!({"value":v,"label":v})).collect();
            models.push(Model { name: id.clone(), id, efforts, default: default.as_str().unwrap_or("high").into() });
        }
        if let Some(level) = overrides.get("reasoning_effort").and_then(Value::as_str) {
            if !models.iter().any(|m| m.id == overrides["model"] && m.offers(level)) {
                return Err("Unsupported reasoning effort for the selected CLIProxy model.".into());
            }
        }
        Ok(Self(models))
    }

    pub fn load(path: &Path, overrides: &mut Obj) -> std::result::Result<Self, &'static str> {
        if !overrides.contains_key("api_base")
            || !overrides.contains_key("api_key_env")
            || overrides.get("provider").is_some_and(|p| p != RESPONSES)
        {
            return Err("--t3-codex requires an OpenAI Responses pool with --api-base and --api-key-env.");
        }
        let invalid = "Expected a T3 Code Codex provider catalog. Refresh the source provider in T3 Code.";
        let data = util::read_json(path).map_err(|_| invalid)?;
        if data["driver"] != "codex" {
            return Err(invalid);
        }
        let rows = data["models"].as_array().ok_or(invalid)?;
        let mut models = Vec::new();
        for row in rows {
            let model = Model::parse(row).ok_or(invalid)?;
            if models.iter().any(|m: &Model| m.id == model.id) {
                return Err(invalid);
            }
            models.push(model);
        }
        let index = rows.iter().position(|m| m["isDefault"] == true).unwrap_or(0);
        let initial = models.get(index).ok_or(invalid)?;
        let id = overrides.entry("model").or_insert_with(|| json!(initial.id));
        let model = models.iter().find(|m| m.id == *id).ok_or("Unknown Codex model.")?;
        let level = overrides.entry("reasoning_effort").or_insert_with(|| json!(model.default));
        if !model.offers(level.as_str().unwrap_or_default()) {
            return Err("Unsupported reasoning effort for the selected Codex model.");
        }
        // Never inherit a ChatGPT sign-in from an unrelated Freehand connection.
        overrides.insert("provider".into(), json!(RESPONSES));
        overrides.insert("auth".into(), json!("api_key"));
        Ok(Self(models))
    }

    fn model(&self, id: &str) -> Result<&Model> {
        self.0.iter().find(|m| m.id == id).ok_or_else(|| Error::invalid("Model not listed by this connection."))
    }

    fn options(&self, model: &Model, agent: &Agent) -> Value {
        let choices: Vec<_> = self.0.iter().map(|m| json!({"value":m.id,"name":m.name})).collect();
        let levels: Vec<_> = model.efforts.iter().map(|e| json!({"value":e["value"],"name":e["label"]})).collect();
        let mut options = vec![json!({"id":"model","name":"Model","category":"model","type":"select",
            "currentValue":model.id,"options":choices})];
        if !levels.is_empty() {
            options.push(json!({"id":"reasoning_effort","name":"Reasoning effort","category":"thought_level",
                "type":"select","currentValue":agent.cfg["reasoning_effort"],"options":levels}));
        }
        Value::Array(options)
    }

    pub fn setup(&self, agent: &mut Agent, overrides: &Obj, load: bool, reply: &mut Value) -> Result<()> {
        let route =
            overrides.get("gateway").and_then(Value::as_object).map(|gw| session::gateway_route(&agent.model(), gw));
        let expected = route.as_ref().unwrap_or(overrides);
        if agent.cfg.get("gateway").filter(|v| !v.is_null()) != overrides.get("gateway")
            || ["provider", "auth", "api_base", "api_key_env"].iter().any(|k| agent.cfg.get(*k) != expected.get(*k))
        {
            return Err(Error::invalid("This session belongs to a different connection."));
        }
        let model = self.model(&agent.model())?;
        // The pool already validated the startup effort. Freehand's offline catalog may not know this model.
        let initial = overrides.get("reasoning_effort").and_then(Value::as_str).filter(|_| !load);
        model.apply_locked(agent, initial)?;
        reply["configOptions"] = self.options(model, agent);
        // T3 reads model-specific choices from ACP model metadata before the first selection.
        let available: Vec<_> = self
            .0
            .iter()
            .map(|m| {
                json!({
                    "modelId":m.id, "name":m.name,
                    "_meta":{"reasoningEfforts":m.efforts,"reasoningEffort":m.default}
                })
            })
            .collect();
        reply["models"] = json!({"currentModelId":model.id,"availableModels":available});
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
            "model" => (self.model(value)?, None),
            "reasoning_effort" => {
                let model = self.model(&agent.model())?;
                if !model.offers(value) {
                    return Err(Error::invalid("Unsupported reasoning effort for this model."));
                }
                (model, Some(value))
            }
            _ => return Err(Error::invalid("Unknown configId.")),
        };
        let _lock = agent.session_lock().map_err(|_| Error::busy("Session is in use."))?;
        model.apply_locked(agent, effort)?;
        Ok(if legacy { json!({}) } else { json!({"configOptions":self.options(model, agent)}) })
    }
}
