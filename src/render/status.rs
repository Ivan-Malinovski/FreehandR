//! The status command needs just a snapshot of the counters, including while the worker owns the session.
use super::{clean, cost_of, plan_of, rich, seg, Renderer};
use crate::cli::KEY_SERVICES;
use crate::runtime::{agent, auth, providers};
use crate::util::{self, commas, truthy};
use crate::{session, tui};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::Path;

type Object = Map<String, Value>;

fn get<'a>(data: &'a Object, k: &str) -> &'a str {
    data.get(k).and_then(Value::as_str).unwrap_or("")
}

fn count(data: &Object, k: &str) -> u64 {
    data.get(k).and_then(Value::as_u64).unwrap_or(0)
}

fn credentials(cfg: &Object, meta: &Object) -> Vec<String> {
    let mut found = vec![];
    let store = auth::Store::new(None);
    let plan = get(meta, "auth") == "chatgpt" || agent::plan_signs(cfg);
    if let Some(acct) = store.active().filter(|a| truthy(a.get("refresh_token"))) {
        let who = if get(&acct, "email").is_empty() { get(&acct, "subject") } else { get(&acct, "email") };
        let usage = if truthy(acct.get("plan_usage")) { "" } else { ", plan usage not enabled" };
        let used = if plan { " (in use)" } else { "" };
        found.push(format!("ChatGPT sign-in ({who}){usage}{used}"));
    }
    let saved = store.api_keys();
    let names: BTreeSet<_> =
        KEY_SERVICES.iter().map(|service| service.3).chain(saved.keys().map(String::as_str)).collect();
    for name in names {
        let used = if get(cfg, "api_key_env") == name && !plan { " (in use)" } else { "" };
        if std::env::var_os(name).is_some_and(|s| !s.is_empty()) {
            found.push(format!("{name} in the environment{used}"));
        } else if saved.contains_key(name) {
            found.push(format!("{name} saved{used}"));
        }
    }
    found
}

fn tokens(meta: &Object) -> String {
    let input = count(meta, "input_tokens");
    let cached = if input > 0 {
        format!(" ({:.0}% cached)", 100.0 * count(meta, "cached_tokens") as f64 / input as f64)
    } else {
        String::new()
    };
    let mut text = format!("in {}{cached} · out {}", commas(input), commas(count(meta, "output_tokens")));
    let cost = cost_of(meta, false);
    if !cost.is_empty() {
        text += &format!(" · {cost}")
    }
    text
}

impl Renderer {
    pub fn usage(&mut self, meta: &Object) {
        let calls = count(meta, "model_calls");
        let suffix = if calls == 1 { "" } else { "s" };
        self.info(&format!("This session: {calls} model call{suffix} · {}", tokens(meta)), "");
        if get(meta, "auth") == "chatgpt" {
            self.info(&format!("Your ChatGPT plan's usage: {}", auth::USAGE_URL), "dim");
        }
    }

    pub fn status(&mut self, cfg: &Object, meta: &Object, cwd: &Path, dir: &Path) {
        let cred = credentials(cfg, meta);
        let provider = match get(cfg, "provider") {
            "" => providers::RESPONSES,
            name => name,
        };
        let model = format!("{} · {} · {provider}", get(cfg, "model"), get(cfg, "reasoning_effort"));
        let calls = format!(
            "model calls {} · tool calls {} · context edits {}",
            count(meta, "model_calls"),
            count(meta, "tool_calls"),
            count(meta, "transcript_edits")
        );
        let used = count(meta, "last_context_tokens");
        let window = count(cfg, "context_window");
        let mut context = format!("{} tokens", commas(used));
        if window > 0 {
            context += &format!(" of {} ({:.0}%)", commas(window), 100.0 * used as f64 / window as f64);
        }
        let settings = session::load_settings();
        let servers = settings
            .get("mcp_servers")
            .and_then(Value::as_object)
            .map_or(0, |map| map.values().filter(|s| truthy(s.get("command")) || truthy(s.get("url"))).count());
        let skills = session::skills(cwd, cfg.get("project_instructions") != Some(&Value::Bool(false))).len();
        let suffix = |n| if n == 1 { "" } else { "s" };
        let extras =
            format!("{servers} MCP server{} (/mcp) · {skills} skill{} (/skills)", suffix(servers), suffix(skills));
        let location = tui::short_place(&dir.to_string_lossy(), util::home_dir().to_str(), 0);
        self.grid(vec![
            ("Model", model),
            ("Account", plan_of(cfg, meta)),
            ("Credentials", if cred.is_empty() { "none: /login".into() } else { cred.join(" · ") }),
            ("Context", context),
            ("This session", calls),
            ("Tokens", tokens(meta)),
            ("Extras", extras),
            ("Session", location),
        ]);
    }

    fn grid(&mut self, rows: Vec<(&'static str, String)>) {
        self.close_line();
        self.in_reply = false;
        self.printed = true;
        let lead = self.lead();
        let column = rows.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
        self.layout(false, move |width, _| {
            let mut lines = vec![];
            let room = width.saturating_sub(rich::line_len(&lead) + column + 3).max(1);
            for (label, data) in &rows {
                let style = if data == "none: /login" { "warn" } else { "" };
                let value = clean(data);
                let value = if *label == "Session" { tui::fit(&value, room) } else { value };
                for (i, line) in rich::wrap_tabs(&[seg(value, style)], room, 8).into_iter().enumerate() {
                    let mut row = lead.clone();
                    let key = if i == 0 { *label } else { "" };
                    row.push(seg(format!("{key:<column$}   "), "dim"));
                    row.extend(line);
                    lines.push(rich::truncate(row, width));
                }
            }
            lines
        });
    }
}
