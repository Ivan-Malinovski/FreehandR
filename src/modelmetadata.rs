//! Offline capabilities bundled with Freehand and public fields imported by an explicit catalog sync.
//! Host-specific reasoning options intentionally remain separate from model limits.
use crate::runtime::agent::default_config;
use crate::util::{self, s};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
use url::Url;

pub const LEVELS: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];
pub const DEFAULT_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const LIMITS: [&str; 2] = ["context_window", "max_output_tokens"];
static BUNDLED: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/model-metadata.json")).expect("bundled model metadata")
});
const HOST_PROVIDERS: &[(&str, &str)] = &[
    ("api.openai.com", "openai"),
    ("chatgpt.com", "openai"),
    ("api.anthropic.com", "anthropic"),
    ("generativelanguage.googleapis.com", "google"),
    ("api.x.ai", "xai"),
    ("api.groq.com", "groq"),
    ("api.mistral.ai", "mistral"),
    ("amazonaws.com", "amazon-bedrock"),
    ("openai.azure.com", "azure"),
    ("services.ai.azure.com", "azure-cognitive-services"),
    ("services.ai.azure.com", "azure"),
    ("aiplatform.googleapis.com", "google-vertex"),
    ("aiplatform.googleapis.com", "google-vertex-anthropic"),
];

type Object = Map<String, Value>;

fn modalities(value: &Value) -> Option<BTreeSet<&str>> {
    let arr = value.as_array().filter(|a| !a.is_empty())?;
    arr.iter().map(|m| m.as_str().filter(|s| !s.is_empty())).collect()
}

pub fn clean(value: &Value) -> Object {
    let mut out = Map::new();
    for k in LIMITS {
        if let Some(n) = value[k].as_u64().filter(|n| (1..=100_000_000).contains(n)) {
            out.insert(k.into(), json!(n));
        }
    }
    if let Some(inputs) = modalities(&value["input_modalities"]) {
        out.insert("input_modalities".into(), json!(inputs));
    }
    if let Some(b) = value["reasoning"].as_bool() {
        out.insert("reasoning".into(), json!(b));
    }
    out
}

pub fn lookup(model: &str) -> Object {
    clean(&BUNDLED["models"][model])
}

fn capabilities(info: &Value) -> Object {
    clean(&json!({"context_window":info["limit"]["context"],"max_output_tokens":info["limit"]["output"],
        "input_modalities":info["modalities"]["input"],"reasoning":info["reasoning"]}))
}

fn merge(entries: &[Object]) -> Value {
    let mut out = Map::new();
    for key in LIMITS {
        if let Some(n) = entries.iter().filter_map(|e| e.get(key)?.as_u64()).min() {
            out.insert(key.into(), json!(n));
        }
    }
    let inputs = entries.iter().filter_map(|e| modalities(e.get("input_modalities")?)).reduce(|mut a, b| {
        a.retain(|m| b.contains(m));
        a
    });
    if let Some(set) = inputs.filter(|set| !set.is_empty()) {
        out.insert("input_modalities".into(), json!(set));
    }
    if let Some(b) = entries.iter().filter_map(|e| e.get("reasoning")?.as_bool()).reduce(|a, b| a && b) {
        out.insert("reasoning".into(), json!(b));
    }
    Value::Object(out)
}

fn models(catalog: &Value) -> impl Iterator<Item = (&String, &Value)> {
    catalog
        .as_object()
        .into_iter()
        .flat_map(|d| d.values())
        .filter_map(|v| v["models"].as_object())
        .flatten()
        .filter(|(_, m)| m.is_object())
}

/// Services publish different limits for a model. Use their lower bound and never shadow an exact slug.
pub fn build(catalog: &Value) -> Object {
    let mut groups = BTreeMap::new();
    for (model, info) in models(catalog) {
        let fields = capabilities(info);
        if !model.is_empty() && !fields.is_empty() {
            groups.entry(model.as_str()).or_insert_with(Vec::new).push(fields);
        }
    }
    let mut aliases = BTreeMap::new();
    for (&model, entries) in &groups {
        let bare = model.rsplit('/').next().unwrap_or_default();
        if !bare.is_empty() && !groups.contains_key(bare) {
            aliases.entry(bare).or_insert_with(Vec::new).extend(entries.iter().cloned());
        }
    }
    groups.extend(aliases);
    groups.into_iter().map(|(name, entries)| (name.to_string(), merge(&entries))).collect()
}

pub fn effort_levels(options: &Value) -> Option<String> {
    let options = options.as_array()?;
    let mut known = options.is_empty();
    let mut toggle = false;
    let mut values = BTreeSet::new();
    for option in options {
        match s(option, "type") {
            "toggle" => {
                toggle = true;
                known = true;
            }
            "effort" => {
                if let Some(v) = option["values"].as_array() {
                    known = true;
                    values.extend(v.iter().filter_map(Value::as_str).filter(|s| LEVELS.contains(s)));
                }
            }
            _ => {}
        }
    }
    if toggle {
        values.insert("none");
        if values.len() == 1 {
            values.insert("high");
        }
    }
    known.then(|| LEVELS.iter().copied().filter(|s| values.contains(s)).collect::<Vec<_>>().join(" "))
}

fn host(base: &str) -> Option<String> {
    Url::parse(base).ok()?.host_str().map(|h| h.to_ascii_lowercase())
}

pub fn build_efforts(catalog: &Value) -> Value {
    let mut result = Map::new();
    let providers: BTreeMap<_, _> = catalog.as_object().into_iter().flatten().collect();
    for (name, provider) in providers {
        let Some(models) = provider["models"].as_object() else { continue };
        let key = host(s(provider, "api")).unwrap_or_else(|| name.clone());
        for (model, info) in models {
            if let Some(mut levels) = effort_levels(&info["reasoning_options"]) {
                let table = result.entry(key.clone()).or_insert_with(|| json!({}));
                if let Some(previous) = table[model].as_str() {
                    levels = previous
                        .split_whitespace()
                        .filter(|level| levels.split_whitespace().any(|v| v == *level))
                        .collect::<Vec<_>>()
                        .join(" ");
                }
                table[model] = json!(levels);
            }
        }
    }
    Value::Object(result)
}

fn level(value: &str) -> Option<&'static str> {
    LEVELS.iter().copied().find(|s| *s == value)
}

pub fn efforts(cached: Option<&Value>, base: &str, model: &str) -> Option<Vec<&'static str>> {
    let host = host(base)?;
    if model.is_empty() {
        return None;
    }
    let services: Vec<_> = HOST_PROVIDERS
        .iter()
        .filter(|(suffix, _)| host == *suffix || host.ends_with(&format!(".{suffix}")))
        .map(|(_, name)| *name)
        .chain([host.as_str()])
        .collect();
    let plain = model.split('@').next()?;
    let default = format!("{plain}@default");
    let names = [model, plain, plain.rsplit('/').next()?, &default];
    for table in cached.into_iter().chain([&BUNDLED["efforts"]]) {
        for &service in &services {
            for name in names {
                if let Some(levels) = table[service][name].as_str() {
                    if let Some(values) = levels.split_whitespace().map(level).collect::<Option<Vec<_>>>() {
                        return Some(values);
                    }
                }
            }
        }
    }
    None
}

/// Prefer the stronger choice on a tie. Preserve an explicit "none", but never turn off thinking to fit.
pub fn fit_effort(effort: &Value, offered: &[&str]) -> Value {
    if offered.is_empty() || effort.as_str().is_some_and(|s| offered.contains(&s)) {
        return effort.clone();
    }
    let index = |s: &str| LEVELS.iter().position(|l| *l == s);
    let at = effort
        .as_str()
        .and_then(index)
        .or_else(|| default_config()["reasoning_effort"].as_str().and_then(index))
        .unwrap_or(3);
    let best = offered.iter().filter(|&&s| s != "none").min_by_key(|s| {
        let i = index(s).unwrap_or(3);
        (at.abs_diff(i), std::cmp::Reverse(i))
    });
    json!(best.copied().unwrap_or(offered[0]))
}

pub fn catalog_updates(catalog: &Value) -> Object {
    let mut updates = build(catalog);
    for (slug, info) in models(catalog) {
        let mut entry = Map::new();
        if let Some(name) = info["name"].as_str().filter(|s| !s.is_empty()) {
            entry.insert("display_name".into(), json!(name));
        }
        let cost = |k: &str| info["cost"][k].as_f64().filter(|v| v.is_finite()).map(|v| v / 1e6);
        if let (Some(input), Some(output)) = (cost("input"), cost("output")) {
            entry.insert(
                "pricing".into(),
                json!({"input":util::float(input),
                "cached_input":util::float(cost("cache_read").unwrap_or(0.0)),
                "cache_write":util::float(cost("cache_write").unwrap_or(input)),"output":util::float(output)}),
            );
        }
        if !entry.is_empty() {
            for name in [slug.as_str(), slug.rsplit('/').next().unwrap_or_default()] {
                updates.entry(name).or_insert_with(|| json!({})).as_object_mut().unwrap().extend(entry.clone());
            }
        }
    }
    updates
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fields_and_aliases_are_bounded_and_deterministic() {
        let known = build(&json!({"one":{"models":{
            "a/b":{"modalities":{"input":["text","audio","audio"]},"limit":{"context":5000}},
            "b":{"limit":{"context":9999,"output":-4},"reasoning":false},
            "c/d":{"limit":{"context":2000},"modalities":{"input":["text","image"]}},
            "fake":{"limit":{"context":100_000_001},"extra":"private"}
        }},"two":{"models":{"c/d":{"limit":{"context":4000},"modalities":{"input":["text"]}}}}}));
        assert_eq!(known["b"], json!({"context_window":9999,"reasoning":false}));
        assert_eq!(known["a/b"]["input_modalities"], json!(["audio", "text"]));
        assert_eq!(known["d"], json!({"context_window":2000,"input_modalities":["text"]}));
        assert!(!known.contains_key("fake"));
    }
    #[test]
    fn distinguish_fixed_unknown_switchable_and_listed_efforts() {
        assert_eq!(effort_levels(&json!([])).as_deref(), Some(""));
        assert_eq!(effort_levels(&json!([{"type":"budget"}])), None);
        assert_eq!(effort_levels(&json!([{"type":"toggle"}])).as_deref(), Some("none high"));
        let cache = json!({"openai":{"model":"low high","fixed":"","wrong":"unsupported"},
            "api.openai.com":{"model":"max"}});
        let base = "https://api.openai.com/v1";
        assert_eq!(efforts(Some(&cache), base, "org/model@version").unwrap(), ["low", "high"]);
        assert!(efforts(Some(&cache), base, "fixed").unwrap().is_empty());
        assert_eq!(efforts(Some(&cache), base, "wrong"), None);
        assert_eq!(efforts(Some(&cache), "https://unrelated-openai.com/v1", "model"), None);
        assert_eq!(fit_effort(&json!("medium"), &["low", "high"]), "high");
        assert_eq!(fit_effort(&json!("low"), &["none", "high"]), "high");
        assert_eq!(fit_effort(&json!("none"), &["none", "high"]), "none");
        assert_eq!(fit_effort(&json!("high"), &[]), "high");
    }
    #[test]
    fn bundled_models_are_usable_offline() {
        assert!(BUNDLED["models"].as_object().unwrap().len() > 1000);
        assert!(!lookup("gpt-5").is_empty());
        assert!(efforts(None, "https://api.openai.com/v1", "gpt-5").is_some());
    }
}
