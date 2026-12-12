//! Provider-aware model names and reasoning levels. Never hold the renderer while a picker waits for input.
use super::Repl;
use crate::runtime::providers;
use crate::tui::{self, Choice, Choices};
use crate::{chat, models, session, util};
use serde_json::Value;

fn label<'a>(level: &'a str, offered: &[&str]) -> &'a str {
    match level {
        "none" => "off",
        "high" if offered == ["none", "high"] => "on",
        name => name,
    }
}

fn names(offered: &[&str]) -> String {
    let Some((last, others)) = offered.split_last() else { return String::new() };
    let last = label(last, offered);
    if others.is_empty() {
        return last.to_string();
    }
    let before = others.iter().map(|e| label(e, offered)).collect::<Vec<_>>().join(", ");
    format!("{before} or {last}")
}

/// As in difflib, compare the longest matching block, then the unmatched pieces on either side.
fn matched(a: &[char], b: &[char]) -> usize {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let (mut i, mut j, mut best) = (0, 0, 0);
    let mut row = vec![0; b.len() + 1];
    for (x, c) in a.iter().enumerate() {
        let mut prev = 0;
        for (y, d) in b.iter().enumerate() {
            let next = if c == d { prev + 1 } else { 0 };
            prev = row[y + 1];
            row[y + 1] = next;
            if next > best {
                (i, j, best) = (x + 1 - next, y + 1 - next, next)
            }
        }
    }
    if best == 0 {
        return 0;
    }
    best + matched(&a[..i], &b[..j]) + matched(&a[i + best..], &b[j + best..])
}

pub(super) fn close(wanted: &str, available: &[String], cutoff: f64) -> Vec<String> {
    let a: Vec<_> = wanted.chars().take(256).collect();
    let mut scored = vec![];
    for name in available {
        let b: Vec<_> = name.chars().take(256).collect();
        if a.len().min(b.len()) * 5 < a.len() + b.len() {
            continue;
        }
        let score = 2.0 * matched(&b, &a) as f64 / (a.len() + b.len()).max(1) as f64;
        if score >= cutoff {
            scored.push((score, name))
        }
    }
    scored.sort_by(|(x, a), (y, b)| y.total_cmp(x).then_with(|| b.cmp(a)));
    scored.into_iter().take(3).map(|(_, m)| m.clone()).collect()
}

/// Apply the plan's daily metadata refresh between turns. A delayed reply belongs only to the
/// connection, model and automatic window for which it was requested.
pub(super) struct WindowRefresh {
    request: models::Pending,
    scope: String,
    model: String,
    previous: Value,
}

impl WindowRefresh {
    fn new(cfg: &models::Config, request: models::Pending) -> Self {
        Self {
            request,
            scope: models::scope(cfg),
            model: cfg.get("model").and_then(Value::as_str).unwrap_or_default().into(),
            previous: cfg.get("context_window").cloned().unwrap_or_default(),
        }
    }

    fn still_current(&self, cfg: &models::Config) -> bool {
        cfg.get("model").is_some_and(|m| m == &self.model)
            && cfg.get("context_window").unwrap_or(&Value::Null) == &self.previous
            && models::scope(cfg) == self.scope
            && !util::truthy(cfg.get("model_defaults").and_then(|m| m.get("context_window")))
            && !util::truthy(
                cfg.get("model_options").and_then(|m| m.get(&self.model)).and_then(|m| m.get("context_window")),
            )
    }
}

impl Repl {
    pub(super) fn start_discovery(&mut self) {
        let cfg = &self.agent.cfg;
        if session::saved_models(cfg).is_some() {
            return;
        }
        let stale = models::plan_catalog(cfg) && session::models_stale();
        let request = models::warm(cfg);
        self.window_refresh = request.filter(|_| stale).map(|r| WindowRefresh::new(cfg, r));
    }

    pub(super) fn refresh_window(&mut self) {
        let Some(refresh) = self.window_refresh.take_if(|r| r.request.get().is_some()) else { return };
        if !matches!(refresh.request.get(), Some(Ok(_))) || !refresh.still_current(&self.agent.cfg) {
            return;
        }
        let Some(window) = session::context_window(&refresh.model).map(Value::from) else { return };
        if window == refresh.previous {
            return;
        }
        let Ok(_lock) = self.agent.session_lock() else { return };
        let path = self.dir.join("config.json");
        let Ok(mut saved) = util::read_json(&path) else { return };
        if !saved.as_object().is_some_and(|cfg| refresh.still_current(cfg)) {
            return;
        }
        saved["context_window"] = window.clone();
        if util::write_json_ascii(&path, &saved).is_ok() {
            self.agent.cfg.insert("context_window".into(), window);
        }
    }

    fn effort(&self) -> &str {
        self.agent.cfg.get("reasoning_effort").and_then(Value::as_str).unwrap_or("None")
    }

    pub(super) fn set_effort(&mut self, arg: &str) {
        let offered = session::model_efforts(&self.agent.cfg, None);
        let model = self.agent.model();
        if offered.is_empty() {
            return self.report(&format!("The reasoning effort of {model} cannot be set."), "dim");
        }
        let current = self.effort();
        let arg = match arg {
            "off" => "none",
            "on" if offered == ["none", "high"] => "high",
            "" => {
                let rows = offered
                    .iter()
                    .map(|&e| {
                        (
                            label(e, &offered).to_string(),
                            if e == current { "current".to_string() } else { String::new() },
                        )
                    })
                    .collect();
                let index = offered.iter().position(|&e| e == current).unwrap_or(0);
                let picker = Choices::new("Reasoning effort", rows).initial(index).fixed();
                self.log.as_ref().and_then(|l| picker.pick(l)).map(|i| offered[i]).unwrap_or("")
            }
            other => other,
        };
        if offered.contains(&arg) {
            if let Err(e) = chat::set_effort(&mut self.agent, &self.dir, arg) {
                self.report(&e, "err")
            }
        } else if !arg.is_empty() {
            self.report(&format!("{model} takes the effort {}", names(&offered)), "err");
        }
        self.report(&format!("Reasoning effort: {}", label(self.effort(), &offered)), "");
    }

    fn models(&mut self) -> Vec<String> {
        if let Some(saved) = session::saved_models(&self.agent.cfg) {
            return saved;
        }
        let scope = models::scope(&self.agent.cfg);
        if let Some((_, list)) = self.models.as_ref().filter(|(key, m)| key == &scope && !m.is_empty()) {
            return list.clone();
        }
        let cfg = self.agent.cfg.clone();
        let got = match &self.log {
            Some(log) if !models::ready(&cfg) => tui::wait(log, "Listing the models", move |_, _| models::list(&cfg)),
            _ => Some(models::list(&cfg)),
        };
        match got {
            Some(Ok(list)) => {
                self.models = Some((scope, list.clone()));
                list
            }
            Some(Err(error)) => {
                self.report(&error, "err");
                vec![]
            }
            None => vec![],
        }
    }

    pub(super) fn choose_model(&mut self) {
        self.set_model("")
    }

    fn model_choice(&mut self, arg: &str) -> Option<String> {
        let current = self.agent.model();
        if !arg.is_empty() && current == arg {
            return Some(current);
        }
        let models = self.models();
        if arg.is_empty() {
            if models.is_empty() {
                self.report("/model NAME switches to another model.", "dim");
                return None;
            }
            let rows = models
                .iter()
                .map(|m| (m.clone(), if m == &current { "current".into() } else { String::new() }))
                .collect();
            let Some(log) = &self.log else {
                return tui::pick(&mut tui::Picker::new("Switch model", rows, &current)).ok().flatten();
            };
            let heading = "Used for this session and new ones · type a name the list does not have to use it";
            let at = models.iter().position(|m| m == &current).unwrap_or(0);
            let choice = Choices::new("Model", rows)
                .initial(at)
                .subtitle(heading)
                .typed("Use “{}”", "a name the service did not list")
                .choose(log);
            return match choice {
                Choice::Typed(name) => {
                    if let Some((_, list)) = &mut self.models {
                        list.push(name.clone())
                    }
                    Some(name)
                }
                Choice::Row(i) => Some(models[i].clone()),
                _ => None,
            };
        }
        if !models.is_empty() && !models.iter().any(|m| m == arg) {
            let log = self.log.as_ref()?;
            let similar = close(arg, &models, 0.4);
            let mut rows: Vec<_> = similar.iter().map(|s| (s.clone(), String::new())).collect();
            rows.push((format!("Use {arg} anyway"), "the service did not list it".into()));
            rows.push((format!("Keep {current}"), String::new()));
            let subtitle = if similar.is_empty() { "" } else { "Did you mean one of these?" };
            let title = format!("{arg} is not a model this service lists");
            let i = Choices::new(&title, rows).subtitle(subtitle).pick(log)?;
            if i != similar.len() {
                return similar.get(i).cloned();
            }
        }
        Some(arg.to_owned())
    }

    pub(super) fn set_model(&mut self, arg: &str) {
        if let Some(name) = self.model_choice(arg) {
            let effort = self.effort().to_string();
            let previous = self.agent.provider.name();
            let had_items = !self.agent.items.is_empty();
            if let Err(e) = chat::switch_model(&mut self.agent, &self.dir, &name) {
                return self.report(&e, "err");
            }
            if had_items && previous != self.agent.provider.name() {
                let api = providers::format_name(self.agent.provider.name());
                self.report(
                    &format!(
                        "Switched to the {api} API; the transcript was converted and earlier \
                    reasoning left out."
                    ),
                    "dim",
                )
            }
            let offered = session::model_efforts(&self.agent.cfg, None);
            if !offered.is_empty() && self.effort() != effort {
                let (from, to) = (label(&effort, &offered), label(self.effort(), &offered));
                self.report(&format!("Reasoning effort: {from} → {to} ({name} takes {})", names(&offered)), "dim")
            }
        }
        self.report(&format!("Model: {}", self.agent.model()), "");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_plan_refresh_updates_only_the_original_sessions_automatic_window() {
        use crate::util::{read_json, write_json_ascii};
        use serde_json::json;
        for change in ["none", "disk", "model", "route", "window", "pinned", "options", "blocked", "offline"] {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("config.json");
            let mut config = json!({
                "provider":providers::RESPONSES, "api_base":providers::defaults(providers::RESPONSES).0,
                "auth":"chatgpt", "model":"gpt-6.1-sol", "workdir":tmp.path(), "context_window":2048,
                "title":"café"});
            if change == "pinned" {
                config["model_defaults"] = json!({"context_window":2048});
            }
            if change == "options" {
                config["model_options"] = json!({"gpt-6.1-sol":{"context_window":2048}});
            }
            write_json_ascii(&path, &config).unwrap();
            let mut repl = Repl::open(tmp.path(), tmp.path()).unwrap();
            // Complete the shared lookup by hand. No sign-in or service request is made.
            let result = models::Pending::default();
            repl.window_refresh = Some(WindowRefresh::new(&repl.agent.cfg, result.clone()));
            repl.refresh_window();
            assert!(repl.window_refresh.is_some());
            let guard = (change == "blocked").then(|| repl.agent.session_lock().unwrap());
            match change {
                "disk" => config["context_window"] = json!(1024),
                "model" => config["model"] = json!("gpt-6.2-sol"),
                "route" => config["api_base"] = json!("https://example.invalid"),
                "window" => {
                    repl.agent.cfg.insert("context_window".into(), json!(4096));
                }
                _ => {}
            }
            config["title"] = json!("edited café");
            write_json_ascii(&path, &config).unwrap();
            let reply = if change == "offline" {
                Err(models::DiscoveryError { code: "network", message: "offline".into() })
            } else {
                Ok(vec!["gpt-6.1-sol".into()])
            };
            result.set(reply).unwrap();
            repl.refresh_window();
            drop(guard);
            if change == "none" {
                config["context_window"] = json!(session::context_window("gpt-6.1-sol").unwrap());
                assert_ne!(config["context_window"], 2048);
                assert_eq!(repl.agent.cfg["context_window"], config["context_window"]);
            } else {
                assert_eq!(repl.agent.cfg["context_window"], if change == "window" { 4096 } else { 2048 }, "{change}");
            }
            assert_eq!(read_json(&path).unwrap(), config, "{change}");
            assert!(std::fs::read_to_string(&path).unwrap().is_ascii());
        }
    }

    #[test]
    fn typo_suggestions_prioritize_the_closest_model_and_efforts_use_toggle_labels() {
        let list = vec!["gpt-6".into(), "unrelated".into(), "gpt-6.1-sol".into()];
        assert_eq!(close("gpt-6.1-so", &list, 0.4), ["gpt-6.1-sol", "gpt-6"]);
        assert_eq!(names(&["none", "high"]), "off or on");
        assert_eq!(names(&["none", "low", "high"]), "off, low or high");
    }
}
