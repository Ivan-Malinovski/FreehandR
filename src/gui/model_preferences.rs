//! Desktop favorites and the active connection's default model.
use crate::{session, util::Obj};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path};

const FAVORITES: &str = "app_model_favorites";

pub(super) struct ModelPreferences {
    settings: Obj,
    favorites: HashMap<String, Vec<String>>,
    default: Option<String>,
}

/// The settings visible from this chat's model picker. Older connections cannot change the active default.
#[derive(Clone, Copy, Default)]
pub(super) struct PickerPreferences<'a> {
    pub favorites: &'a [String],
    pub default: Option<&'a str>,
    pub can_set_default: bool,
}

impl ModelPreferences {
    pub fn load() -> Self {
        let settings = session::load_settings();
        let favorites =
            settings.get(FAVORITES).cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        let config = session::config_from_settings(Path::new("."), true, &Obj::new(), &settings);
        let default = config.get("model").and_then(Value::as_str).filter(|m| !m.is_empty()).map(str::to_owned);
        Self { settings, favorites, default }
    }

    pub fn picker(&self, source: &str, config: &Obj) -> PickerPreferences<'_> {
        let active = session::matches_active_connection(config, &self.settings);
        PickerPreferences {
            favorites: self.favorites.get(source).map(Vec::as_slice).unwrap_or_default(),
            default: self.default.as_deref().filter(|_| active),
            can_set_default: active,
        }
    }

    pub fn set_favorite(&mut self, source: &str, model: &str, on: bool) -> Result<(), String> {
        let _lock = session::settings_lock().map_err(|e| e.to_string())?;
        let mut settings = session::read_settings()?;
        let mut groups = settings.remove(FAVORITES).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        let mut models = groups.remove(source).and_then(|v| v.as_array().cloned()).unwrap_or_default();
        models.retain(|v| v.as_str() != Some(model));
        if on {
            models.push(json!(model));
        }
        if !models.is_empty() {
            groups.insert(source.into(), Value::Array(models));
        }
        settings.insert(FAVORITES.into(), Value::Object(groups));
        session::write_settings(&settings).map_err(|e| e.to_string())?;
        *self = Self::load();
        Ok(())
    }

    pub fn set_default(&mut self, config: &Obj, model: &str) -> Result<(), String> {
        let _lock = session::settings_lock().map_err(|e| e.to_string())?;
        let mut settings = session::read_settings()?;
        if !session::matches_active_connection(config, &settings) {
            return Err("This chat uses a different connection. Open a new chat to set its default model.".into());
        }
        settings.insert("model".into(), json!(model));
        session::sync_connection(&mut settings);
        session::write_settings(&settings).map_err(|e| e.to_string())?;
        *self = Self::load();
        Ok(())
    }
}
