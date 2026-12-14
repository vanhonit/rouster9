//! Rust port of `open-sse/services/capacityAdapter.js`.
#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};

const CAPS: [&str; 4] = ["vision", "pdf", "audioInput", "videoInput"];
const DEFAULT_MODEL: &str = "oc/mimo-v2.6-flash-free";

fn undefined() -> Value {
    crate::js::undefined()
}

fn prop(v: &Value, key: &str) -> Value {
    if v.is_null() || nr_jsw::is_undefined(v) {
        return undefined();
    }
    nr_jsw::get_undefined(v, key)
}

fn array(v: &Value) -> Option<&Vec<Value>> {
    v.as_array()
}

fn upgrade(v: &Value) -> Option<Value> {
    let value = if nr_jsw::is_object(v) && !v.is_array() {
        prop(v, "model")
    } else {
        v.clone()
    };
    if !nr_jsw::truthy(&value) {
        return None;
    }
    Some(if value.as_str() == Some("oc/mimo-v2.5-free") {
        Value::String(DEFAULT_MODEL.into())
    } else {
        value
    })
}

fn normalize(entry: Value) -> Value {
    if let Some(items) = array(&entry) {
        let models = items.iter().filter_map(upgrade).collect::<Vec<_>>();
        return json!({"enabled": true, "roundRobin": false, "models": models});
    }
    if nr_jsw::is_object(&entry) && !entry.is_array() && !nr_jsw::is_undefined(&entry) {
        let enabled = prop(&entry, "enabled") != Value::Bool(false);
        let round_robin = nr_jsw::truthy(&prop(&entry, "roundRobin"));
        let models = array(&prop(&entry, "models"))
            .map(|items| items.iter().filter_map(upgrade).collect::<Vec<_>>())
            .unwrap_or_default();
        return json!({"enabled": enabled, "roundRobin": round_robin, "models": models});
    }
    json!({"enabled": false, "roundRobin": false, "models": []})
}

fn config(cap: &Value, settings: &Value) -> Value {
    let adapter = prop(settings, "capacityAdapter");
    let entry = normalize(prop(&adapter, &nr_jsw::to_string(cap)));
    let enabled = entry
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let empty = entry
        .get("models")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty);
    if enabled && empty {
        let mut out = entry;
        out["models"] = json!([DEFAULT_MODEL]);
        out
    } else {
        entry
    }
}

// file.js:37-43
pub fn get_capacity_adapter_config(cap: Value, settings: Value) -> Result<Value, String> {
    Ok(config(&cap, &settings))
}

fn enabled_models(settings: &Value) -> Vec<Value> {
    let mut seen = Vec::<Value>::new();
    for cap in CAPS {
        let cfg = config(&Value::String(cap.into()), settings);
        if cfg.get("enabled") != Some(&Value::Bool(true)) {
            continue;
        }
        if let Some(models) = cfg.get("models").and_then(Value::as_array) {
            for model in models {
                if !seen.iter().any(|old| old == model) {
                    seen.push(model.clone());
                }
            }
        }
    }
    seen
}

// file.js:46-59
pub fn get_capacity_adapter_models(settings: Value) -> Result<Value, String> {
    Ok(Value::Array(enabled_models(&settings)))
}

// file.js:63-66
pub fn get_capacity_adapter_strategy(cap: Value, settings: Value) -> Result<Value, String> {
    let cfg = config(&cap, &settings);
    Ok(Value::String(
        if cfg.get("enabled") == Some(&Value::Bool(true))
            && cfg.get("roundRobin") == Some(&Value::Bool(true))
        {
            "round-robin"
        } else {
            "fallback"
        }
        .into(),
    ))
}

fn hard_caps(required: &Value) -> Result<Vec<Value>, String> {
    let value = if nr_jsw::truthy(required) {
        required.clone()
    } else {
        Value::Array(Vec::new())
    };
    let values = if let Some(items) = value
        .as_object()
        .and_then(|object| object.get("$set"))
        .and_then(Value::as_array)
    {
        items.clone()
    } else {
        nr_jsw::for_of_value(&value).map_err(|e| e.to_string())?
    };
    Ok(values
        .into_iter()
        .filter(|v| v.as_str().is_some_and(|s| CAPS.contains(&s)))
        .collect())
}

// file.js:70-78
pub fn get_active_adapter_strategy(
    required_capabilities: Value,
    settings: Value,
) -> Result<Value, String> {
    let hard = hard_caps(&required_capabilities)?;
    for cap in hard {
        let cfg = config(&cap, &settings);
        let enabled = cfg.get("enabled") == Some(&Value::Bool(true));
        let nonempty = cfg
            .get("models")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        if enabled && nonempty {
            return get_capacity_adapter_strategy(cap, settings);
        }
    }
    Ok(Value::String("fallback".into()))
}

fn satisfies(model: &Value, required: &[Value]) -> Result<bool, String> {
    let text = model
        .as_str()
        .ok_or_else(|| "TypeError: modelStr.indexOf is not a function".to_string())?;
    let (alias, name) = text.split_once('/').unwrap_or(("", text));
    let provider =
        nr_xlate_shared::services_model::resolve_provider_alias(Value::String(alias.into()))?;
    let caps = nr_xlate_shared::providers_capabilities::get_capabilities_for_model(
        provider,
        Value::String(name.into()),
        None,
    )?;
    Ok(required
        .iter()
        .all(|c| c.as_str().and_then(|key| caps.get(key)) == Some(&Value::Bool(true))))
}

// file.js:96-104
pub fn augment_models_with_capacity_adapter(
    models: Value,
    required_capabilities: Value,
    settings: Value,
) -> Result<Value, String> {
    let hard = hard_caps(&required_capabilities)?;
    if hard.is_empty() || array(&models).is_none() || array(&models).is_some_and(Vec::is_empty) {
        return Ok(models);
    }
    let original = models.as_array().cloned().unwrap_or_default();
    if original
        .iter()
        .any(|m| satisfies(m, &hard).unwrap_or(false))
    {
        return Ok(Value::Array(original));
    }
    let pool = enabled_models(&settings)
        .into_iter()
        .filter(|m| !original.iter().any(|old| old == m))
        .filter(|m| satisfies(m, &hard).unwrap_or(false))
        .collect::<Vec<_>>();
    if pool.is_empty() {
        return Ok(Value::Array(original));
    }
    Ok(Value::Array(pool.into_iter().chain(original).collect()))
}

fn block_length(content: &Value) -> usize {
    if let Some(text) = content.as_str() {
        return text.encode_utf16().count();
    }
    if let Some(blocks) = content.as_array() {
        return blocks
            .iter()
            .map(|block| {
                let text = prop(block, "text");
                text.as_str().map_or(50, |s| s.encode_utf16().count())
            })
            .sum();
    }
    0
}

fn role(message: &Value) -> Value {
    prop(message, "role")
}

// file.js:121-160
pub fn strip_history_for_context(body: Value, context_window: Value) -> Result<Value, String> {
    if body.is_null() || nr_jsw::is_undefined(&body) {
        return Err("TypeError: Cannot read properties of null (reading 'messages')".into());
    }
    let key = ["messages", "input", "contents"]
        .into_iter()
        .find(|key| prop(&body, key).as_array().is_some());
    let Some(key) = key else {
        return Ok(body);
    };
    let arr = prop(&body, key).as_array().cloned().unwrap_or_default();
    if arr.is_empty() {
        return Ok(body);
    }
    let is_system = |m: &Value| matches!(role(m).as_str(), Some("system" | "developer"));
    let system = arr
        .iter()
        .filter(|m| is_system(m))
        .cloned()
        .collect::<Vec<_>>();
    let rest = arr
        .iter()
        .filter(|m| !is_system(m))
        .cloned()
        .collect::<Vec<_>>();
    if rest.is_empty() {
        return Ok(body);
    }
    let is_assistant = |m: &Value| matches!(role(m).as_str(), Some("assistant" | "model"));
    let mut i = rest.len();
    while i > 0 && !is_assistant(&rest[i - 1]) {
        i -= 1;
    }
    let tail = rest[i..].to_vec();
    let older = rest[..i].to_vec();
    if older.is_empty() {
        return Ok(body);
    }
    let content = |m: &Value| {
        let value = prop(m, "content");
        if nr_jsw::is_undefined(&value) || value.is_null() {
            prop(m, "parts")
        } else {
            value
        }
    };
    let mut head = older[..older.len().min(6)].to_vec();
    let fallback = if nr_jsw::truthy(&context_window) {
        nr_jsw::to_number(&context_window)
    } else {
        200000.0
    };
    let budget = fallback * 0.8 * 4.0;
    let mut total = system
        .iter()
        .chain(head.iter())
        .chain(tail.iter())
        .map(|m| block_length(&content(m)))
        .sum::<usize>() as f64;
    while total > budget && !head.is_empty() {
        if let Some(dropped) = head.pop() {
            total -= block_length(&content(&dropped)) as f64;
        }
    }
    if head.len() == older.len() {
        return Ok(body);
    }
    let mut out = system;
    out.extend(head);
    out.extend(tail);
    let mut result = body;
    if let Value::Object(ref mut object) = result {
        object.insert(key.into(), Value::Array(out));
    }
    Ok(result)
}

#[allow(dead_code)]
fn _keep_map_order(_: Map<String, Value>) {}
