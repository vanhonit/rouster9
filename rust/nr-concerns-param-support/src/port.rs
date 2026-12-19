//! Port of `open-sse/translator/concerns/paramSupport.js`.
#![forbid(unsafe_code)]

mod rules;

use serde_json::{Map, Value};

fn text(v: &Value) -> Option<&str> {
    if nr_jsw::is_undefined(v) {
        None
    } else {
        v.as_str()
    }
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    hay.to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

fn matches_rule(index: usize, model: &str) -> bool {
    match index {
        0 => contains_ci(model, "claude"),
        1 => contains_ci(model, "gpt-5.4"),
        2 => {
            contains_ci(model, "claude")
                && !(contains_ci(model, "claude")
                    && (contains_ci(model, "opus") || contains_ci(model, "sonnet"))
                    && contains_ci(model, "4.6"))
        }
        4 => contains_ci(model, "glm-5"),
        5 => contains_ci(model, "kimi"),
        10 => contains_ci(model, "minimax"),
        11 => model.to_ascii_lowercase().starts_with("deepseek"),
        12 => muse_ember_1_1_free(model),
        _ => true,
    }
}

// /^muse-ember-1\.1-free(?:\([^()]+\))?$/i — the whole id, optionally with a
// parenthesized suffix whose contents contain no nested parens.
fn muse_ember_1_1_free(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("muse-ember-1.1-free") else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    rest.len() >= 3
        && rest.starts_with('(')
        && rest.ends_with(')')
        && !rest[1..rest.len() - 1].contains(['(', ')'])
}

fn provider_rule(index: usize) -> Option<&'static str> {
    match index {
        1..=2 => Some("github"),
        3 => Some("cloudflare-ai"),
        4..=5 => Some("volcengine-ark"),
        6 => Some("groq"),
        7 => Some("mistral"),
        8 => Some("cerebras"),
        9..=10 => Some("nvidia"),
        11..=12 => Some("opencode-go"),
        13 => Some("openai"),
        _ => None,
    }
}

fn delete(body: &mut Map<String, Value>, key: &str) {
    if body.get(key).is_some_and(|v| !nr_jsw::is_undefined(v)) {
        body.shift_remove(key);
    }
}

fn rename(body: &mut Map<String, Value>, from: &str, to: &str) {
    let Some(value) = body.get(from).filter(|v| !nr_jsw::is_undefined(v)).cloned() else {
        return;
    };
    if body.get(to).is_none_or(nr_jsw::is_undefined) {
        body.insert(to.to_string(), value);
    }
    body.shift_remove(from);
}

fn clamp(body: &mut Map<String, Value>, key: &str, ceiling: f64) {
    if let Some(v) = body.get_mut(key)
        && let Some(n) = v.as_f64()
        && n.is_finite()
        && n > ceiling
    {
        *v = nr_jsw::number(ceiling);
    }
}

fn numeric_key(key: &str) -> bool {
    matches!(
        key,
        "multipleOf"
            | "minimum"
            | "maximum"
            | "minLength"
            | "maxLength"
            | "minItems"
            | "maxItems"
            | "minProperties"
            | "maxProperties"
    )
}

fn coerce(node: &mut Value) {
    match node {
        Value::Array(items) => {
            for item in items {
                coerce(item);
            }
        }
        Value::Object(map) => {
            let keys: Vec<String> = map.keys().cloned().collect();
            for key in keys {
                if let Some(Value::String(s)) = map.get(&key)
                    && numeric_key(&key)
                    && !s.trim().is_empty()
                    && let Ok(n) = s.trim().parse::<f64>()
                    && n.is_finite()
                {
                    map.insert(key.clone(), nr_jsw::number(n));
                }
                if let Some(value) = map.get_mut(&key) {
                    coerce(value);
                }
            }
        }
        _ => {}
    }
}

fn catalog() -> &'static nr_xlate_shared::catalog::Catalog {
    static CATALOG: std::sync::OnceLock<nr_xlate_shared::catalog::Catalog> =
        std::sync::OnceLock::new();
    // INFALLIBLE: the original imports the same tables as static modules and cannot start without them.
    CATALOG.get_or_init(|| {
        nr_xlate_shared::catalog::Catalog::load().expect("the embedded provider registry")
    })
}

// file.js:98-157
pub fn strip_unsupported_params(
    provider: Value,
    model: Value,
    body: &mut Value,
) -> Result<Value, String> {
    if !nr_jsw::truthy(&model) || !nr_jsw::truthy(body) || !body.is_object() {
        return Ok(body.clone());
    }
    let Some(model) = text(&model) else {
        return Ok(body.clone());
    };
    let provider = text(&provider);
    let Some(map) = body.as_object_mut() else {
        return Ok(body.clone());
    };
    let _rules = rules::all();
    for index in 0..14 {
        if provider_rule(index).is_some_and(|p| Some(p) != provider) || !matches_rule(index, model)
        {
            continue;
        }
        match index {
            9 => {
                for key in [
                    "client_metadata",
                    "prompt_cache_key",
                    "service_tier",
                    "anthropic_beta",
                    "thinking_budget",
                    "user_id",
                    "custom_field",
                ] {
                    delete(map, key);
                }
                if let Some(Value::Array(messages)) = map.get_mut("messages") {
                    message_fields(messages, true, false);
                }
                if let Some(Value::Array(tools)) = map.get_mut("tools") {
                    for tool in tools {
                        coerce(tool);
                    }
                }
            }
            6..=8 => {
                if let Some(Value::Array(messages)) = map.get_mut("messages") {
                    message_fields(messages, false, true);
                }
            }
            3 => {
                if let Some(Value::Array(messages)) = map.get_mut("messages") {
                    flatten(messages);
                }
            }
            4 | 5 => {
                let mut caps = Vec::new();
                if index == 4 {
                    caps.push(
                        catalog()
                            .get_capabilities_for_model(provider, Some(model), provider)
                            .get("maxOutput")
                            .and_then(Value::as_f64)
                            .filter(|n| n.is_finite() && *n > 0.0),
                    );
                }
                if index == 5 {
                    caps.push(Some(32768.0));
                    caps.push(
                        catalog()
                            .get_capabilities_for_model(provider, Some(model), provider)
                            .get("maxOutput")
                            .and_then(Value::as_f64)
                            .filter(|n| n.is_finite() && *n > 0.0),
                    );
                }
                let ceiling = caps.into_iter().flatten().fold(f64::INFINITY, f64::min);
                if ceiling.is_finite() {
                    for key in ["max_tokens", "max_completion_tokens", "max_output_tokens"] {
                        clamp(map, key, ceiling);
                    }
                }
            }
            12 => delete(map, "stop"),
            13 => rename(map, "max_tokens", "max_completion_tokens"),
            0..=2 => {
                let keys = if index <= 1 {
                    vec!["temperature"]
                } else {
                    vec!["thinking", "reasoning_effort"]
                };
                for key in keys {
                    delete(map, key);
                }
            }
            11 => delete(map, "response_format"),
            _ => {}
        }
    }
    Ok(body.clone())
}

fn message_fields(messages: &mut [Value], rename_reasoning: bool, drop_all: bool) {
    for msg in messages.iter_mut() {
        let Some(m) = msg.as_object_mut() else {
            continue;
        };
        if m.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if rename_reasoning {
            rename_message(m, "reasoning", "reasoning_content");
        }
        if drop_all {
            for key in ["reasoning_content", "reasoning", "reasoning_details"] {
                delete(m, key);
            }
        }
    }
}
fn rename_message(m: &mut Map<String, Value>, from: &str, to: &str) {
    let Some(v) = m.get(from).filter(|v| !nr_jsw::is_undefined(v)).cloned() else {
        return;
    };
    let replace = m
        .get(to)
        .is_none_or(|v| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()));
    if replace {
        m.insert(to.into(), v);
    }
    m.remove(from);
}
fn flatten(messages: &mut [Value]) {
    for msg in messages {
        if let Some(m) = msg.as_object_mut()
            && let Some(Value::Array(parts)) = m.get("content")
        {
            let out = parts
                .iter()
                .map(|p| {
                    if p.get("type").and_then(Value::as_str) == Some("text") {
                        p.get("text").and_then(Value::as_str).unwrap_or("")
                    } else {
                        ""
                    }
                })
                .collect::<String>();
            m.insert("content".into(), Value::String(out));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rename() {
        let mut b = json!({"max_tokens":3});
        strip_unsupported_params(json!("openai"), json!("gpt-5"), &mut b).unwrap();
        assert_eq!(b["max_completion_tokens"], 3);
    }
    #[test]
    fn drop() {
        let mut b = json!({"temperature":3});
        strip_unsupported_params(json!("x"), json!("claude-3"), &mut b).unwrap();
        assert!(b.get("temperature").is_none());
    }
    #[test]
    fn message_rename() {
        let mut b = json!({"messages":[{"role":"assistant","reasoning":"x"}]});
        strip_unsupported_params(json!("nvidia"), json!("x"), &mut b).unwrap();
        assert_eq!(b["messages"][0]["reasoning_content"], "x");
    }
    #[test]
    fn flatten_content() {
        let mut b = json!({"messages":[{"content":[{"type":"text","text":"a"}]}]});
        strip_unsupported_params(json!("cloudflare-ai"), json!("x"), &mut b).unwrap();
        assert_eq!(b["messages"][0]["content"], "a");
    }
    #[test]
    fn muse_ember_stop_drop() {
        let mut b = json!({"model":"muse-ember-1.1-free","messages":[],"stop":["x"]});
        strip_unsupported_params(json!("opencode-go"), json!("muse-ember-1.1-free"), &mut b)
            .unwrap();
        assert!(b.get("stop").is_none());
        let mut b2 = json!({"stop":["x"]});
        strip_unsupported_params(
            json!("opencode-go"),
            json!("muse-ember-1.1-free(high)"),
            &mut b2,
        )
        .unwrap();
        assert!(b2.get("stop").is_none());
        let mut b3 = json!({"stop":["x"]});
        strip_unsupported_params(json!("opencode-go"), json!("muse-ember-1.1-freeZ"), &mut b3)
            .unwrap();
        assert!(b3.get("stop").is_some());
        let mut b4 = json!({"stop":["x"]});
        strip_unsupported_params(json!("openai"), json!("muse-ember-1.1-free"), &mut b4).unwrap();
        assert!(b4.get("stop").is_some());
    }
}
