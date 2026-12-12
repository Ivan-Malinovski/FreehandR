use super::{Error, Hub, Result};
use crate::runtime::{
    agent::{plan_signs, VERSION},
    providers,
};
use crate::{
    export, modelmetadata, models, projects,
    session::{self, Info},
    util::{self, s, truthy, Obj},
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub(super) fn service(cfg: &Obj, kind: &str) -> String {
    let provider = cfg.get("provider").and_then(Value::as_str).unwrap_or(providers::RESPONSES);
    let base = cfg.get("api_base").and_then(Value::as_str).unwrap_or("").trim_end_matches('/');
    let own = providers::defaults(provider).0.trim_end_matches('/');
    if provider == providers::COPILOT {
        return "GitHub Copilot".into();
    }
    let host = || crate::render::netloc(base).rsplit('@').next().unwrap_or_default().to_string();
    if !own.is_empty() && !base.is_empty() && base != own {
        return host();
    }
    if provider == providers::ANTHROPIC {
        return "Anthropic API".into();
    }
    if provider == providers::CHAT {
        if let Some(service) = session::services()
            .iter()
            .find(|d| d.provider == provider && d.api_base.unwrap_or("").trim_end_matches('/') == base)
        {
            return format!("{} API", service.label);
        }
        return if base.is_empty() { "No service set".into() } else { host() };
    }
    if kind == "chatgpt" || kind.is_empty() && plan_signs(cfg) {
        "ChatGPT plan".into()
    } else {
        "OpenAI API".into()
    }
}

pub(super) fn expand(raw: &str) -> PathBuf {
    if raw == "~" {
        util::home_dir()
    } else if let Some(s) = raw.strip_prefix("~/") {
        util::home_dir().join(s)
    } else {
        raw.into()
    }
}

pub(super) fn flag(info: &Info, key: &str) -> bool {
    truthy(info.data.get(key))
}

pub(super) fn row(info: &Info, busy: bool) -> Value {
    let folder = info
        .project()
        .map(|p| Path::new(&p).file_name().unwrap_or_default().to_string_lossy().into_owned())
        .unwrap_or_else(|| "No project".into());
    let branch = info.data.get("worktree").map(|v| s(v, "branch")).unwrap_or_default();
    json!({"id":info.id(),"title":info.title,"updated":info.updated,"asked":info.asked,
        "project":folder,"branch":branch,"calls":info.turns,"busy":busy,
        "pinned":flag(info,"pinned"),"archived":flag(info,"archived")})
}

impl Hub {
    pub(super) fn folder(&self, raw: &str) -> Result<PathBuf> {
        let path = if raw.is_empty() { self.cwd.clone() } else { expand(raw) };
        if !path.exists() {
            return Err(Error::bad(&format!("{} does not exist.", path.display())));
        }
        if !path.is_dir() {
            return Err(Error::bad(&format!("{} is not a folder.", path.display())));
        }
        Ok(path.canonicalize()?)
    }

    pub(super) fn location(&self, d: &Value) -> Result<Option<PathBuf>> {
        if d["no_project"] == true || d["no_project"] == "1" || d.get("project") == Some(&Value::Null) {
            return Ok(None);
        }
        self.folder(s(d, "cwd")).map(Some)
    }

    pub(super) fn listed(&self) -> Vec<Info> {
        let mut found = session::all_sessions();
        let known: HashSet<_> = found.iter().map(Info::id).collect();
        let others = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, _)| !known.contains(*id))
            .map(|(_, c)| c.clone())
            .collect::<Vec<_>>();
        for c in others {
            if let Some((since, first)) = c.starting() {
                if let Some(mut info) = session::info(&c.dir) {
                    info.asked = since;
                    if info.title.is_empty() {
                        info.title = first;
                    }
                    found.push(info)
                }
            }
        }
        found.sort_by(|a, b| b.asked.total_cmp(&a.asked));
        found
    }

    fn rows(&self, infos: &[Info]) -> HashMap<PathBuf, Value> {
        let sessions = self.sessions.lock().unwrap().clone();
        infos
            .iter()
            .map(|info| {
                let busy = sessions.get(&info.id()).is_some_and(|c| c.busy_or_elsewhere());
                (info.path.clone(), row(info, busy))
            })
            .collect()
    }

    pub(super) fn overview(&self, q: &Value) -> Result<Value> {
        let cwd = self.location(q)?;
        let settings = session::load_settings();
        let options = projects::Settings::from_map(&settings);
        let found = self.listed();
        let rows = self.rows(&found);
        let limit = s(q, "projects").parse().unwrap_or(projects::MAX_LISTED).max(1);
        let every: HashSet<&str> = s(q, "all").lines().filter(|l| !l.is_empty()).collect();
        let group = |path: Option<&Path>, name: &str, missing: bool, items: &[projects::Row]| {
            let folder = path.map(|p| p.to_string_lossy());
            let archived = found
                .iter()
                .filter(|info| {
                    flag(info, "archived") && info.interactive() && info.project().as_deref() == folder.as_deref()
                })
                .count();
            let all = folder.as_deref().map_or(q["all_no_project"] == "1", |f| every.contains(f));
            let n = if all { items.len() } else { projects::MAX_LISTED };
            let sessions = items.iter().take(n).filter_map(|r| rows.get(&r.dir)).collect::<Vec<_>>();
            json!({"path":path,"name":name,"missing":missing,
            "sessions":sessions,"count":items.len(),"archived":archived})
        };
        let no_project = group(None, "No project", false, &projects::loose(&found));
        let groups = projects::projects(&found, &options.projects, cwd.as_deref());
        let listed = groups.iter().filter_map(|g| g.path.as_deref()).collect::<HashSet<_>>();
        let pins = found
            .iter()
            .filter(|i| {
                i.interactive()
                    && flag(i, "pinned")
                    && !flag(i, "archived")
                    && i.project().is_none_or(|p| listed.contains(Path::new(&p)))
            })
            .filter_map(|i| rows.get(&i.path))
            .collect::<Vec<_>>();
        let projects = groups
            .iter()
            .take(limit)
            .map(|g| group(g.path.as_deref(), &g.name, g.missing, &g.sessions))
            .collect::<Vec<_>>();
        let current = match &cwd {
            None => no_project["sessions"].clone(),
            Some(_) => {
                projects.iter().find(|g| g["path"] == json!(cwd)).map(|g| g["sessions"].clone()).unwrap_or(json!([]))
            }
        };
        let fresh = session::new_config(cwd.as_deref().unwrap_or(&self.cwd), true, &Obj::new());
        let ready = truthy(settings.get("gateway"))
            || if truthy(settings.get("active_connection")) {
                super::workbench::connections::credential(&settings)["ready"] == true
            } else {
                session::credentials_problem(&fresh).is_none()
            };
        Ok(json!({"version":VERSION,"message_modes":["steer","queue"],"cwd":cwd,"no_project":no_project,
            "home":util::home_dir(),"sessions":current,"model":fresh.get("model"),"service":service(&fresh,""),
            "reasoning_effort":fresh.get("reasoning_effort"),"models_scope":models::scope(&fresh),
            "connection":fresh.get("connection_id").and_then(Value::as_str).unwrap_or("current"),
            "projects":projects,"projects_total":groups.len(),
            "pinned":pins,"trust":cwd.as_deref().and_then(session::trust),
            "project":cwd.as_deref().map(session::project_key),"efforts":session::model_efforts(&fresh,None),
            "default_efforts":modelmetadata::DEFAULT_EFFORTS,"theme":options.theme,"show_thinking":options.thinking,
            "ready":ready,"git":cwd.as_deref().and_then(session::git_root).is_some()}))
    }

    pub(super) fn archived(&self, q: &Value) -> Value {
        let path = (q["no_project"] != "1").then_some(s(q, "path"));
        let sessions = session::all_sessions();
        let rows = self.rows(&sessions);
        let hits = sessions
            .iter()
            .filter(|i| i.interactive() && i.project().as_deref() == path && flag(i, "archived"))
            .filter_map(|i| rows.get(&i.path))
            .collect::<Vec<_>>();
        json!({"hits":hits})
    }

    pub(super) fn search(&self, q: &Value) -> Result<Value> {
        let needle = util::clip(s(q, "q"), 200).trim().to_lowercase();
        if needle.is_empty() {
            return Ok(json!({"hits":[],"projects":[]}));
        }
        let infos = session::all_sessions();
        let rows = self.rows(&infos);
        let mut hits = vec![];
        for info in infos.iter().filter(|i| i.interactive() && i.cwd().is_some()) {
            let mut item = rows[&info.path].clone();
            let mut line = String::new();
            if !info.title.to_lowercase().contains(&needle) && !s(&item, "project").to_lowercase().contains(&needle) {
                let Some(l) = line_match(&info.path, &needle) else { continue };
                line = l;
            }
            item["line"] = json!(line);
            hits.push(item);
            if hits.len() == 40 {
                break;
            }
        }
        let folders = projects::projects(&infos, &projects::Settings::load().projects, self.location(q)?.as_deref())
            .into_iter()
            .filter(|p| !p.missing && p.name.to_lowercase().contains(&needle))
            .take(10)
            .map(|p| json!({"path":p.path,"name":p.name,"count":p.sessions.len()}))
            .collect::<Vec<_>>();
        Ok(json!({"hits":hits,"projects":folders}))
    }
}

fn line_match(dir: &Path, needle: &str) -> Option<String> {
    let raw = std::fs::read_to_string(dir.join("log/journal.jsonl")).ok()?;
    if !raw.to_lowercase().contains(needle) {
        return None;
    }
    export::timeline(dir)
        .iter()
        .filter(|e| matches!(s(e, "kind"), "user" | "assistant"))
        .flat_map(|e| s(e, "text").lines())
        .map(str::trim)
        .find_map(|line| {
            let lower = line.to_lowercase();
            let index = lower[..lower.find(needle)?].chars().count();
            let mut snippet = if index > 40 { "…".to_string() } else { String::new() };
            snippet.extend(line.chars().skip(index.saturating_sub(40)).take(80 + index.min(40)));
            Some(snippet)
        })
}
