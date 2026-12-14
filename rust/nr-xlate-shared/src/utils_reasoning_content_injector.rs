//! Rust port of `open-sse/utils/reasoningContentInjector.js`.
#![forbid(unsafe_code)]
use serde_json::{Map, Value, json};

fn get(v: &Value, k: &str) -> Value {
    v.as_object()
        .and_then(|m| m.get(k))
        .cloned()
        .unwrap_or_else(nr_jsw::undefined)
}
fn set(map: &mut Map<String, Value>, k: &str, v: Value) {
    map.insert(k.to_owned(), v);
}
fn scope(provider: Option<&str>, model: Option<&str>) -> Option<&'static str> {
    if matches!(
        provider,
        Some("deepseek" | "opencode" | "minimax" | "minimax-cn")
    ) {
        return Some("all");
    }
    if model.is_some_and(|m| m.to_ascii_lowercase().starts_with("kimi-")) {
        return Some("toolCalls");
    }
    if model.is_some_and(|m| m.to_ascii_lowercase().contains("deepseek")) {
        return Some("all");
    }
    None
}
fn alias(model: Option<&str>) -> Option<(&'static str, Option<&'static str>)> {
    match model {
        Some("deepseek-v4-pro-max") => Some(("enabled", Some("max"))),
        Some("deepseek-v4-pro-none") => Some(("disabled", None)),
        _ => None,
    }
}
fn spread_object(value: &Value) -> Map<String, Value> {
    if nr_jsw::truthy(value) {
        value.as_object().cloned().unwrap_or_default()
    } else {
        Map::new()
    }
}
fn extra_value(body: &Value) -> Value {
    get(body, "extra_body")
}
fn apply_rule(body: Value, rule: Option<&str>) -> Value {
    let Some(rule) = rule else {
        return body;
    };
    let Some(obj) = body.as_object() else {
        return body;
    };
    let Some(messages) = obj.get("messages").and_then(Value::as_array) else {
        return body;
    };
    let mut next = body.clone();
    let out: Vec<Value> = messages
        .iter()
        .map(|m| {
            let assistant = get(m, "role").as_str() == Some("assistant");
            let rc = get(m, "reasoning_content");
            let nonempty = rc.as_str().is_some_and(|s| !s.is_empty());
            let has_tools = get(m, "tool_calls")
                .as_array()
                .is_some_and(|a| !a.is_empty());
            if assistant && !nonempty && (rule == "all" || has_tools) {
                let mut copy = m.as_object().cloned().unwrap_or_default();
                set(&mut copy, "reasoning_content", json!(" "));
                Value::Object(copy)
            } else {
                m.clone()
            }
        })
        .collect();
    if let Some(o) = next.as_object_mut() {
        set(o, "messages", Value::Array(out));
    }
    next
}

// file.js:70-76
pub fn inject_reasoning_content(arg0: Value) -> Result<Value, String> {
    if arg0.is_null() {
        return Err(
            "TypeError: Cannot destructure property 'provider' of 'object null' as it is null."
                .to_owned(),
        );
    }
    let provider = get(&arg0, "provider");
    let model = get(&arg0, "model");
    let body = get(&arg0, "body");
    let p = provider.as_str();
    let m = model.as_str();
    let mut next = body.clone();
    let deepseek_alias = (p == Some("deepseek")).then(|| alias(m)).flatten();
    if let (Some((thinking, effort)), Some(src)) = (deepseek_alias, body.as_object()) {
        let mut out = src.clone();
        set(&mut out, "model", json!("deepseek-v4-pro"));
        let mut extra = spread_object(&get(&body, "extra_body"));
        let mut thinking_obj = spread_object(&get(&extra_value(&body), "thinking"));
        set(&mut thinking_obj, "type", json!(thinking));
        set(&mut extra, "thinking", Value::Object(thinking_obj));
        set(&mut out, "extra_body", Value::Object(extra));
        if let Some(e) = effort {
            set(&mut out, "reasoning_effort", json!(e));
        } else {
            out.shift_remove("reasoning_effort");
        }
        next = Value::Object(out);
    }
    Ok(apply_rule(next, scope(p, m)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn primitives_undefined() {
        assert!(nr_jsw::is_undefined(
            &inject_reasoning_content(json!(0)).unwrap()
        ));
    }
    #[test]
    fn inject_all() {
        let v = inject_reasoning_content(
            json!({"provider":"deepseek","model":"x","body":{"messages":[{"role":"assistant"}]}}),
        )
        .unwrap();
        assert_eq!(v["messages"][0]["reasoning_content"], json!(" "));
    }
    #[test]
    fn alias() {
        let v = inject_reasoning_content(
            json!({"provider":"deepseek","model":"deepseek-v4-pro-none","body":{}}),
        )
        .unwrap();
        assert_eq!(v["model"], json!("deepseek-v4-pro"));
    }
}
