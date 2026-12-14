//! Rust port of `open-sse/translator/concerns/claudeMessage.js`.
#![forbid(unsafe_code)]

mod pinned;

use nr_xlate_consts::{CLAUDE_BLOCK, MODEL_FALLBACK, RESPONSES_ITEM, ROLE, formats};
use nr_xlate_shared::concerns_finish_reason::from_open_ai_finish;
use serde_json::{Map, Value, json};

fn prop(value: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(value, key)
}

fn index(value: &Value, n: usize) -> Value {
    match value {
        Value::Array(items) => items.get(n).cloned().unwrap_or_else(nr_jsw::undefined),
        Value::Object(object) => object
            .get(&n.to_string())
            .cloned()
            .unwrap_or_else(nr_jsw::undefined),
        _ => nr_jsw::undefined(),
    }
}

fn nullish(value: &Value) -> bool {
    value.is_null() || nr_jsw::is_undefined(value)
}

fn or_value(first: Value, second: Value) -> Value {
    if nr_jsw::truthy(&first) {
        first
    } else {
        second
    }
}

fn parse_tool_arguments(value: Value) -> Value {
    if !nr_jsw::truthy(&value) {
        return json!({});
    }
    // JavaScript typeof null and arrays are both "object" here.
    if value.is_object() || value.is_array() || value.is_null() {
        return value;
    }
    match value {
        Value::String(text) => nr_jsw::parse(&text).unwrap_or_else(|| json!({})),
        _ => json!({}),
    }
}

fn object(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in entries {
        map.insert(key.into(), value);
    }
    Value::Object(map)
}

// file.js:5-13
fn parse_arguments(value: Value) -> Value {
    parse_tool_arguments(value)
}

// file.js:15-55
pub fn open_ai_completion_to_claude_message(response_body: Value) -> Result<Value, String> {
    let choices = if nullish(&response_body) {
        nr_jsw::undefined()
    } else {
        prop(&response_body, "choices")
    };
    let choice = if nullish(&choices) {
        nr_jsw::undefined()
    } else {
        index(&choices, 0)
    };
    if nullish(&choice) {
        return Ok(response_body);
    }

    let message_value = or_value(prop(&choice, "message"), json!({}));
    let mut content = Vec::new();

    let reasoning_content = prop(&message_value, "reasoning_content");
    let provider_fields = prop(&message_value, "provider_specific_fields");
    let provider_reasoning = prop(&provider_fields, "reasoning_content");
    let reasoning_field = prop(&message_value, "reasoning");
    let reasoning = if nr_jsw::truthy(&reasoning_content) {
        reasoning_content
    } else if nr_jsw::truthy(&provider_reasoning) {
        provider_reasoning
    } else if matches!(&reasoning_field, Value::String(_)) {
        reasoning_field
    } else {
        Value::String(String::new())
    };
    if nr_jsw::truthy(&reasoning) {
        content.push(object([
            ("type", json!(CLAUDE_BLOCK::THINKING)),
            ("thinking", reasoning),
        ]));
    }

    let message_content = prop(&message_value, "content");
    match &message_content {
        Value::String(text) if !text.is_empty() => {
            content.push(object([
                ("type", json!(CLAUDE_BLOCK::TEXT)),
                ("text", json!(text)),
            ]));
        }
        _ => {}
    }

    let calls = or_value(prop(&message_value, "tool_calls"), json!([]));
    let calls = nr_jsw::for_of_value(&calls).map_err(String::from)?;
    for tool_call in calls {
        let function = or_value(prop(&tool_call, "function"), json!({}));
        let id_value = or_value(
            prop(&tool_call, "id"),
            json!(format!(
                "toolu_{}_{}",
                nr_jsw::number_to_string(pinned::now_ms()),
                content.len()
            )),
        );
        let name = or_value(
            prop(&function, "name"),
            or_value(prop(&tool_call, "name"), json!("")),
        );
        let arguments = or_value(prop(&function, "arguments"), prop(&tool_call, "arguments"));
        content.push(object([
            ("type", json!(CLAUDE_BLOCK::TOOL_USE)),
            ("id", json!(nr_jsw::js_to_string(&id_value))),
            ("name", name),
            ("input", parse_arguments(arguments)),
        ]));
    }
    if content.is_empty() {
        content.push(object([
            ("type", json!(CLAUDE_BLOCK::TEXT)),
            ("text", json!("")),
        ]));
    }

    let usage = or_value(prop(&response_body, "usage"), json!({}));
    let id_value = or_value(
        prop(&response_body, "id"),
        json!(format!(
            "msg_{}",
            nr_jsw::number_to_string(pinned::now_ms())
        )),
    );
    let id = nr_jsw::js_to_string(&id_value);
    let id = id.strip_prefix("chatcmpl-").unwrap_or(&id).to_string();
    let model = or_value(prop(&response_body, "model"), json!(MODEL_FALLBACK));
    let finish = from_open_ai_finish(prop(&choice, "finish_reason"), json!(formats::CLAUDE))?;
    let input_tokens = or_value(
        prop(&usage, "prompt_tokens"),
        or_value(prop(&usage, "input_tokens"), json!(0)),
    );
    let output_tokens = or_value(
        prop(&usage, "completion_tokens"),
        or_value(prop(&usage, "output_tokens"), json!(0)),
    );
    Ok(object([
        ("id", json!(id)),
        ("type", json!(RESPONSES_ITEM::MESSAGE)),
        ("role", json!(ROLE::ASSISTANT)),
        ("model", model),
        ("content", Value::Array(content)),
        ("stop_reason", finish),
        ("stop_sequence", Value::Null),
        (
            "usage",
            object([
                ("input_tokens", input_tokens),
                ("output_tokens", output_tokens),
            ]),
        ),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_choices_returns_input() {
        let input = json!({"x": 1});
        assert_eq!(
            open_ai_completion_to_claude_message(input.clone()).unwrap(),
            input
        );
    }

    #[test]
    fn string_content() {
        let input = json!({"id":"x","model":"m","choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]});
        let out = open_ai_completion_to_claude_message(input).unwrap();
        assert_eq!(out["content"][0]["text"], "hi");
    }

    #[test]
    fn tool_call_without_id() {
        let input = json!({"choices":[{"message":{"tool_calls":[{"function":{"name":"f","arguments":"{}"}}]}}]});
        let out = open_ai_completion_to_claude_message(input).unwrap();
        assert!(out["content"][0]["id"].as_str().is_some());
    }

    #[test]
    fn missing_id_and_model() {
        let input = json!({"choices":[{"message":{"content":"x"}}]});
        let out = open_ai_completion_to_claude_message(input).unwrap();
        assert_eq!(out["model"], MODEL_FALLBACK);
        assert!(out["id"].as_str().is_some());
    }
}
