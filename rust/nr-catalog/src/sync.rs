//! What a sync of models.dev writes (src/lib/modelCatalog/sync.js): `build` keeps what differs from
//! the static tables, `slim` is the trimmed copy for the add-models skill. No network and no files
//! here. Proof: rust/testkit/catalog-sync-diff.mjs.
use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

use crate::Catalog;
use crate::overlay::base_id;

pub const URL: &str = "https://models.dev/api.json";
/// `CATALOG_VERSION`: a file of another version is written again even when nothing changed upstream.
pub const VERSION: u64 = 3;
/// Gateways round: 200000 against 202752 is not a difference.
const LIMIT_TOLERANCE: f64 = 0.1;

const LEVELS: [&str; 8] = [
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

/// The provider id here, and the id of the same gateway on models.dev.
const ALIASES: [(&str, &str); 13] = [
    ("github", "github-copilot"),
    ("glm", "zai"),
    ("glm-cn", "zhipuai"),
    ("claude", "anthropic"),
    ("gemini", "google"),
    ("kimi", "moonshotai"),
    ("kimi-cn", "moonshotai-cn"),
    ("qwen", "alibaba"),
    ("qwen-cn", "alibaba-cn"),
    ("zhipu", "zhipuai"),
    ("hunyuan", "tencent"),
    ("doubao", "volcengine"),
    ("cloudflare-ai", "cloudflare-workers-ai"),
];

fn upstream_alias(provider: &str) -> Option<&'static str> {
    let found = ALIASES.iter().find(|(local, _)| *local == provider);
    found.map(|(_, upstream)| *upstream)
}

fn positive(value: &Value) -> bool {
    value.as_f64().is_some_and(|number| number > 0.0)
}

fn limits_of(model: &Value) -> Map<String, Value> {
    let names = [("context", "contextWindow"), ("output", "maxOutput")];
    let known = names
        .into_iter()
        .filter(|(from, _)| positive(&model["limit"][from]));
    known
        .map(|(from, to)| (to.to_owned(), model["limit"][from].clone()))
        .collect()
}

/// USD per million tokens in the shape of the price table. A `context` tier becomes `long_context`.
pub fn to_pricing(cost: &Value) -> Option<Value> {
    let priced = |cost: &Value| cost["input"].is_number() && cost["output"].is_number();
    if !priced(cost) {
        return None;
    }
    let rates = |cost: &Value, out: &mut Map<String, Value>| {
        let reasoning = Some(&cost["reasoning"]).filter(|rate| !rate.is_null());
        out.insert("input".into(), cost["input"].clone());
        out.insert("output".into(), cost["output"].clone());
        out.insert(
            "reasoning".into(),
            reasoning.unwrap_or(&cost["output"]).clone(),
        );
        for (from, to) in [("cache_read", "cached"), ("cache_write", "cache_creation")] {
            if cost[from].is_number() {
                out.insert(to.into(), cost[from].clone());
            }
        }
    };
    let mut pricing = Map::new();
    rates(cost, &mut pricing);
    let tiers = cost["tiers"].as_array().into_iter().flatten();
    let tier = tiers.into_iter().find(|tier| {
        let kind = &tier["tier"];
        kind["type"] == "context" && kind["size"].is_number() && priced(tier)
    });
    if let Some(tier) = tier {
        let mut long = Map::new();
        long.insert("threshold".into(), tier["tier"]["size"].clone());
        rates(tier, &mut long);
        pricing.insert("long_context".into(), Value::Object(long));
    }
    Some(Value::Object(pricing))
}

/// The capabilities a gateway declares for one model.
fn declared_of(model: &Value) -> Map<String, Value> {
    let inputs = model["modalities"]["input"].as_array();
    let names = inputs.into_iter().flatten().filter_map(Value::as_str);
    let names = names.filter_map(|input| match input {
        "image" => Some("vision"),
        "pdf" => Some("pdf"),
        "audio" => Some("audioInput"),
        "video" => Some("videoInput"),
        _ => None,
    });
    names
        .map(|name| (name.to_owned(), Value::Bool(true)))
        .collect()
}

fn models_of(provider: &Value) -> impl Iterator<Item = (&String, &Value)> {
    provider["models"].as_object().into_iter().flatten()
}

fn entry<'a>(all: &'a mut Map<String, Value>, provider: &str) -> &'a mut Map<String, Value> {
    let slot = all.entry(provider.to_owned()).or_insert_with(|| json!({}));
    if !slot.is_object() {
        *slot = json!({});
    }
    slot.as_object_mut().expect("set to an object above")
}

/// `{models, providers, prices}` of the catalog file.
pub fn build(upstream: &Map<String, Value>, tables: &Catalog) -> Value {
    let registered = || {
        let providers = tables.providers().iter();
        providers.filter(|provider| !provider.models.is_empty())
    };
    // One upstream gateway can stand behind several local ids (glm-cn and zhipu are both zhipuai).
    let mut local_ids: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut registry_ids = HashSet::new();
    for provider in registered() {
        let id = provider.id.as_str();
        registry_ids.insert(id);
        let locals = local_ids
            .entry(upstream_alias(id).unwrap_or(id))
            .or_default();
        if !locals.contains(&id) {
            locals.push(id);
        }
    }

    let mut by_provider: HashMap<&str, Map<String, Value>> = HashMap::new();
    let (mut models, mut providers, mut prices) = (Map::new(), Map::new(), Map::new());
    for (provider_id, provider) in upstream {
        let mut ids = local_ids
            .get(provider_id.as_str())
            .cloned()
            .unwrap_or_default();
        // The upstream name too: a custom gateway can carry it.
        if !ids.contains(&provider_id.as_str()) {
            ids.push(provider_id);
        }
        let mut by_id = Map::new();
        let mut seen = HashSet::new();
        for (model_id, model) in models_of(provider) {
            let id = base_id(model_id);
            by_id.insert(id.clone(), model.clone());
            if !registry_ids.contains(provider_id.as_str()) {
                let limits = limits_of(model);
                if !limits.is_empty() {
                    entry(&mut providers, provider_id)
                        .insert(model_id.clone(), Value::Object(limits));
                }
            }
            // Several upstream ids can be the same model: the first one counts.
            if !seen.insert(id.clone()) {
                continue;
            }
            let pricing = to_pricing(&model["cost"]);
            let declared = declared_of(model);
            for local in &ids {
                if let Some(pricing) = &pricing {
                    prices.insert(format!("{local}:{id}"), pricing.clone());
                }
                if !declared.is_empty() {
                    models.insert(format!("{local}:{id}"), Value::Object(declared.clone()));
                }
            }
        }
        by_provider.insert(provider_id, by_id);
    }

    // Limits of a registered model: only the numbers of its own gateway, only when they differ.
    for provider in registered() {
        let id = provider.id.as_str();
        let source = [Some(id), upstream_alias(id)];
        let source = source
            .into_iter()
            .flatten()
            .find(|name| upstream.contains_key(*name));
        let Some(source) = source.and_then(|name| by_provider.get(name)) else {
            continue;
        };
        for model in &provider.models {
            let Some(found) = source.get(&base_id(&model.id)) else {
                continue;
            };
            let current = tables.static_capabilities_for_model(Some(id), Some(&model.id));
            let mut limits = limits_of(found);
            limits.retain(|name, limit| {
                let fixed = name == "contextWindow" && model.context_length.unwrap_or(0) > 0;
                let limit = limit.as_f64().unwrap_or(f64::NAN);
                let now = current.get(name).and_then(Value::as_f64);
                let now = now.unwrap_or(f64::NAN);
                !fixed && (limit - now).abs() / now > LIMIT_TOLERANCE
            });
            if !limits.is_empty() {
                entry(&mut providers, id).insert(model.id.clone(), Value::Object(limits));
            }
        }
    }

    // MiniMax announces models before the registry lists them; their limits come from MiniMax alone.
    let minimax = registered().filter(|provider| provider.id == "minimax");
    let known = minimax.flat_map(|provider| &provider.models);
    let known: HashSet<String> = known.map(|model| base_id(&model.id)).collect();
    for (id, model) in by_provider.get("minimax").into_iter().flatten() {
        let limits = limits_of(model);
        if !known.contains(id) && !limits.is_empty() {
            entry(&mut providers, "minimax").insert(id.clone(), Value::Object(limits));
        }
    }
    json!({"models": models, "providers": providers, "prices": prices})
}

/// The efforts one model accepts, and whether its thinking can be turned off. A model that names no
/// efforts says nothing here.
fn thinking_of(model: &Value) -> Option<Value> {
    let options = model["reasoning_options"].as_array()?;
    let kind = |name: &str| options.iter().find(|option| option["type"] == name);
    let efforts = kind("effort")?["values"].as_array()?.iter();
    let mut levels: Vec<&str> = efforts
        .filter_map(Value::as_str)
        .filter(|level| LEVELS.contains(level))
        .collect();
    if levels.iter().all(|level| *level == "none") {
        return None;
    }
    let named = levels.contains(&"none");
    let can_disable = named || kind("toggle").is_some() || kind("budget_tokens").is_some();
    if can_disable && !named {
        levels.insert(0, "none");
    }
    Some(json!({"levels": levels, "canDisable": can_disable}))
}

/// Not in the original: `{"provider:model": {levels, canDisable}}` for the models that neither the
/// registry nor the capability table lists. What is written by hand always wins, so a new model
/// works before anyone adds it and a known one never changes.
pub fn thinking(upstream: &Map<String, Value>, tables: &Catalog) -> Value {
    let by_hand: HashSet<String> = tables
        .capabilities
        .models
        .keys()
        .map(|id| base_id(id))
        .collect();
    let mut all = Map::new();
    for provider in tables.providers() {
        let id = provider.id.as_str();
        let source = [Some(id), upstream_alias(id)].into_iter().flatten();
        let source = source.filter_map(|name| upstream.get(name)).next();
        let Some(source) = source.filter(|_| !provider.models.is_empty()) else {
            continue;
        };
        let listed: HashSet<String> = provider
            .models
            .iter()
            .map(|model| base_id(&model.id))
            .collect();
        for (model_id, model) in models_of(source) {
            let base = base_id(model_id);
            if listed.contains(&base) || by_hand.contains(&base) {
                continue;
            }
            if let Some(rule) = thinking_of(model) {
                all.entry(format!("{id}:{base}")).or_insert(rule);
            }
        }
    }
    Value::Object(all)
}

/// The trimmed copy: inputs other than text, the limits, and whether the model reasons.
pub fn slim(upstream: &Map<String, Value>) -> Value {
    let row = |model: &Value| {
        let inputs = model["modalities"]["input"].as_array();
        let inputs = inputs.into_iter().flatten();
        let inputs: Vec<&Value> = inputs.filter(|input| **input != "text").collect();
        let mut row = Map::new();
        row.insert("i".into(), json!(inputs));
        for (from, to) in [("context", "c"), ("output", "o")] {
            if let Some(limit) = model["limit"].get(from) {
                row.insert(to.into(), limit.clone());
            }
        }
        if model["reasoning"] == true {
            row.insert("r".into(), Value::Bool(true));
        }
        Value::Object(row)
    };
    let providers = upstream.iter().map(|(id, provider)| {
        let models = models_of(provider).map(|(id, model)| (id.clone(), row(model)));
        (id.clone(), Value::Object(models.collect()))
    });
    Value::Object(providers.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_is_kept_only_for_models_nobody_listed() {
        let efforts = |values: Value| json!({"type": "effort", "values": values});
        let model = |options: Value| json!({"reasoning_options": options});
        let upstream = json!({"anthropic": {"models": {
            "claude-opus-5-6": model(json!([efforts(json!(["low"]))])),
            "claude-opus-9": model(json!([efforts(json!(["low", "high", "odd", null]))])),
            "claude-haiku-9": model(json!([{"type": "toggle"}, efforts(json!(["low", "max"]))])),
            "claude-named-9": model(json!([efforts(json!(["none", "high"]))])),
            "claude-silent-9": model(json!([{"type": "toggle"}])),
            "claude-old-9": {},
        }}});
        let tables = Catalog::load().unwrap();
        let rules = thinking(upstream.as_object().unwrap(), &tables);
        let names: Vec<&String> = rules.as_object().unwrap().keys().collect();
        assert!(
            !names.iter().any(|name| name.ends_with("opus-5-6")),
            "{names:?}"
        );
        assert!(
            !names
                .iter()
                .any(|name| name.ends_with("silent-9") || name.ends_with("old-9"))
        );
        assert_eq!(
            rules["claude:claude-opus-9"],
            json!({"levels": ["low", "high"], "canDisable": false})
        );
        assert_eq!(
            rules["claude:claude-haiku-9"],
            json!({"levels": ["none", "low", "max"], "canDisable": true})
        );
        assert_eq!(
            rules["claude:claude-named-9"],
            json!({"levels": ["none", "high"], "canDisable": true})
        );
    }
}
