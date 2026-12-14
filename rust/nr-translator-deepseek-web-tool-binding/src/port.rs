//! Rust port of the DeepSeek Web tool binding helpers.
#![forbid(unsafe_code)]

use jsonschema::validator_for;
use nr_jsw::props::{get, opt, truthy};
use nr_jsw::{is_undefined, stringify};
use regex::Regex;
use serde_json::{Map, Value, json};

fn record(v: &Value) -> Option<&Map<String, Value>> {
    match v {
        Value::Object(o) => Some(o),
        _ => None,
    }
}

fn requested_definition<'a>(tools: &'a Value, name: &str) -> Option<&'a Map<String, Value>> {
    tools.as_array()?.iter().find_map(|tool| {
        let function = tool.as_object()?.get("function")?.as_object()?;
        (function.get("name").and_then(Value::as_str) == Some(name)).then_some(function)
    })
}

fn tool_args(call: &Value) -> Result<Value, String> {
    let function = get(call, "function")?;
    let arguments = get(&function, "arguments")?;
    nr_xlate_shared::translator_web_tools::parse_loose_json_object(arguments)
}

fn call_name(call: &Value) -> Result<String, String> {
    let function = get(call, "function")?;
    Ok(get(&function, "name")?.as_str().unwrap_or("").to_string())
}

fn calls_value(parsed: &Value) -> Result<Value, String> {
    if parsed.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'toolCalls')".into());
    }
    Ok(opt(parsed, "toolCalls"))
}

fn finish(raw: &Value, parsed: &Value, tools: &Value, bound_only: bool) -> Result<Value, String> {
    let calls = calls_value(parsed)?;
    if !truthy(&calls) {
        return Ok(parsed.clone());
    }
    let Some(items) = calls.as_array() else {
        return Ok(parsed.clone());
    };
    let nonce = nr_xlate_shared::translator_web_tools::get_tool_nonce(tools.clone())?;
    let mut cleaned = Vec::new();
    for call in items {
        let args = tool_args(call)?;
        if args.is_null() {
            return Ok(json!({"content": raw, "toolCalls": null}));
        }
        let nested = opt(&args, "_nonce");
        if bound_only && is_undefined(&nested) {
            cleaned.push(call.clone());
            continue;
        }
        if !is_undefined(&nested) && nested != nonce {
            return Ok(json!({"content": raw, "toolCalls": null}));
        }
        let mut clean = args.as_object().cloned().unwrap_or_default();
        clean.shift_remove("_nonce");
        let name = call_name(call)?;
        if !validate_schema(tools, &name, &Value::Object(clean.clone()))? {
            return Ok(json!({"content": raw, "toolCalls": null}));
        }
        let mut new_call = call.as_object().cloned().unwrap_or_default();
        let mut function = record(&opt(call, "function")).cloned().unwrap_or_default();
        function.insert(
            "arguments".into(),
            Value::String(stringify(&Value::Object(clean))),
        );
        new_call.insert("function".into(), Value::Object(function));
        cleaned.push(Value::Object(new_call));
    }
    Ok(json!({"content": opt(parsed, "content"), "toolCalls": cleaned}))
}

fn validate_schema(tools: &Value, name: &str, args: &Value) -> Result<bool, String> {
    let Some(definition) = requested_definition(tools, name) else {
        return Ok(false);
    };
    let schema = opt(&Value::Object(definition.clone()), "parameters");
    if is_undefined(&schema) {
        return Ok(true);
    }
    if !(schema.is_object() || schema.is_boolean()) {
        return Ok(false);
    }
    let Ok(validator) = validator_for(&schema) else {
        return Ok(false);
    };
    Ok(validator.is_valid(args))
}

// file.js:17
pub fn as_record(value: Value) -> Result<Value, String> {
    Ok(if value.is_object() {
        value
    } else {
        Value::Null
    })
}

// file.js:28-50
pub fn validate_tool_arguments(
    requested_tools: Value,
    name: Value,
    args: Value,
) -> Result<Value, String> {
    let name = name.as_str().unwrap_or("");
    Ok(Value::Bool(validate_schema(&requested_tools, name, &args)?))
}

// file.js:63-82
pub fn finalize_bound_calls(
    raw_text: Value,
    parsed: Value,
    requested_tools: Value,
) -> Result<Value, String> {
    finish(&raw_text, &parsed, &requested_tools, true)
}

// file.js:84-107
pub fn finalize_parsed_tool_calls(
    raw_text: Value,
    parsed: Value,
    requested_tools: Value,
) -> Result<Value, String> {
    finish(&raw_text, &parsed, &requested_tools, false)
}

fn markup_re() -> Regex {
    Regex::new(r"(?i)<\/?(?:｜｜|\|\|?)DSML(?:｜｜|\|\|?)\s*(?:calls|invoke|parameter)\b")
        .expect("literal regex")
}
fn tool_re() -> Regex {
    Regex::new(r"(?i)<\/?(?:tool|tool_call)(?::|\s|>)").expect("literal regex")
}

// file.js:109-116
pub fn has_malformed_deep_seek_tool_markup(text: Value) -> Result<Value, String> {
    let Some(text) = text.as_str() else {
        return Ok(Value::Bool(false));
    };
    if text.trim().is_empty() {
        return Ok(Value::Bool(false));
    }
    Ok(Value::Bool(
        markup_re().is_match(text) || tool_re().is_match(text),
    ))
}

// file.js:119-132
pub fn has_malformed_deep_seek_tool_intent(
    text: Value,
    requested_tools: Value,
) -> Result<Value, String> {
    if has_malformed_deep_seek_tool_markup(text.clone())?.as_bool() == Some(true) {
        return Ok(Value::Bool(true));
    }
    let Some(text) = text.as_str() else {
        return Ok(Value::Bool(false));
    };
    if text.trim().is_empty() {
        return Ok(Value::Bool(false));
    }
    let parsed =
        nr_xlate_shared::translator_web_tools::parse_loose_json_object(Value::String(text.into()))?;
    if parsed.is_null() || is_undefined(&opt(&parsed, "arguments")) {
        return Ok(Value::Bool(false));
    }
    let emitted = [opt(&parsed, "name"), opt(&parsed, "command")]
        .into_iter()
        .find(|v| v.as_str().is_some_and(|s| !s.is_empty()));
    let Some(emitted) = emitted else {
        return Ok(Value::Bool(false));
    };
    let names = nr_xlate_shared::translator_web_tools::get_requested_tool_names(requested_tools)?;
    let resolved =
        nr_xlate_shared::translator_web_tools::resolve_requested_tool_name(emitted, names)?;
    Ok(Value::Bool(!resolved.is_null() && !is_undefined(&resolved)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn record_and_markup() {
        assert!(as_record(json!({"x": 1})).is_ok());
        assert_eq!(
            has_malformed_deep_seek_tool_markup(json!("<tool:")).unwrap(),
            json!(true)
        );
    }
    #[test]
    fn schema_boolean() {
        assert_eq!(
            validate_tool_arguments(json!([]), json!("x"), json!({})).unwrap(),
            json!(false)
        );
    }
    #[test]
    fn finalizers_without_calls() {
        let p = json!({"content":"x","toolCalls":null});
        assert_eq!(
            finalize_bound_calls(json!("r"), p.clone(), json!([])).unwrap(),
            p
        );
        assert_eq!(
            finalize_parsed_tool_calls(json!("r"), p.clone(), json!([])).unwrap(),
            p
        );
    }
    #[test]
    fn intent() {
        assert_eq!(
            has_malformed_deep_seek_tool_intent(json!("x"), json!([])).unwrap(),
            json!(false)
        );
    }
}
