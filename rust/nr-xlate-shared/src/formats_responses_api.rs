//! Ports for `open-sse/translator/formats/responsesApi.js`.
#![forbid(unsafe_code)]

mod pinned;

use nr_jsw::{is_undefined, js_trim, stringify, truthy, undefined};
use nr_xlate_consts::{OPENAI_BLOCK, RESPONSES_ITEM, ROLE};
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};

// Source: open-sse/translator/formats/responsesApi.js:27.
const MAX_RESPONSES_CALL_ID_LEN: usize = 64;
static RESPONSES_CALL_ID_SEQ: AtomicU64 = AtomicU64::new(0);

fn obj(pairs: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn prop(v: &Value, key: &str) -> Value {
    v.as_object()
        .and_then(|o| o.get(key))
        .cloned()
        .unwrap_or_else(undefined)
}

fn str_prop(v: &Value, key: &str) -> Option<String> {
    prop(v, key).as_str().map(ToOwned::to_owned)
}

fn json_string(v: &Value) -> String {
    stringify(v)
}

/// file.js:11-24
pub fn normalize_responses_input(input: Value) -> Result<Option<Value>, String> {
    if let Value::String(s) = input {
        let text = if js_trim(&s).is_empty() {
            "...".to_string()
        } else {
            s
        };
        return Ok(Some(Value::Array(vec![obj([
            ("type", Value::String(RESPONSES_ITEM::MESSAGE.into())),
            ("role", Value::String(ROLE::USER.into())),
            (
                "content",
                Value::Array(vec![obj([
                    ("type", Value::String(RESPONSES_ITEM::INPUT_TEXT.into())),
                    ("text", Value::String(text)),
                ])]),
            ),
        ])])));
    }
    if let Value::Array(a) = input {
        if a.is_empty() {
            return normalize_responses_input(Value::String(String::new()));
        }
        return Ok(Some(Value::Array(a)));
    }
    Ok(None)
}

/// file.js:34-37
pub fn clamp_responses_call_id(id: Value) -> Result<Value, String> {
    if !matches!(id, Value::String(ref s) if !s.is_empty()) {
        let seq = RESPONSES_CALL_ID_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        return Ok(Value::String(format!(
            "call_{}_{}",
            pinned::now_ms() as i64,
            seq
        )));
    }
    let s = id.as_str().unwrap_or_default();
    if s.encode_utf16().count() > MAX_RESPONSES_CALL_ID_LEN {
        let units: Vec<u16> = s.encode_utf16().take(MAX_RESPONSES_CALL_ID_LEN).collect();
        return Ok(Value::String(String::from_utf16_lossy(&units)));
    }
    Ok(Value::String(s.to_string()))
}

/// file.js:42-57
pub fn coerce_responses_arguments(value: Value) -> Result<Value, String> {
    if is_undefined(&value) || value.is_null() || value == Value::String(String::new()) {
        return Ok(Value::String("{}".into()));
    }
    if !value.is_string() {
        return Ok(Value::String(json_string(&value)));
    }
    if serde_json::from_str::<Value>(value.as_str().unwrap_or_default()).is_ok() {
        Ok(value)
    } else {
        Ok(Value::String("{}".into()))
    }
}

/// file.js:60-77
pub fn coerce_responses_output(value: Value) -> Result<Value, String> {
    if let Value::String(_) = value {
        return Ok(value);
    }
    if is_undefined(&value) || value.is_null() {
        return Ok(Value::String(String::new()));
    }
    if let Value::Array(items) = value {
        let mut out = String::new();
        for c in items {
            let text = prop(&c, "text");
            if !is_undefined(&text) && !text.is_null() {
                out.push_str(text.as_str().unwrap_or_default());
            } else if !is_undefined(&c) {
                out.push_str(&json_string(&c));
            }
        }
        return Ok(Value::String(out));
    }
    Ok(Value::String(json_string(&value)))
}

fn convert_content(item: &Value) -> Value {
    match prop(item, "content") {
        Value::Array(parts) => Value::Array(
            parts
                .into_iter()
                .map(|c| {
                    let typ = str_prop(&c, "type");
                    if typ.as_deref() == Some(RESPONSES_ITEM::INPUT_TEXT)
                        || typ.as_deref() == Some(RESPONSES_ITEM::OUTPUT_TEXT)
                    {
                        return obj([
                            ("type", Value::String(OPENAI_BLOCK::TEXT.into())),
                            ("text", prop(&c, "text")),
                        ]);
                    }
                    if typ.as_deref() == Some(RESPONSES_ITEM::INPUT_IMAGE) {
                        let image_url = prop(&c, "image_url");
                        let file_id = prop(&c, "file_id");
                        let url = if truthy(&image_url) {
                            image_url
                        } else if truthy(&file_id) {
                            file_id
                        } else {
                            Value::String(String::new())
                        };
                        let detail = prop(&c, "detail");
                        return obj([
                            ("type", Value::String(OPENAI_BLOCK::IMAGE_URL.into())),
                            (
                                "image_url",
                                obj([
                                    ("url", url),
                                    (
                                        "detail",
                                        if truthy(&detail) {
                                            detail
                                        } else {
                                            Value::String("auto".into())
                                        },
                                    ),
                                ]),
                            ),
                        ]);
                    }
                    c
                })
                .collect(),
        ),
        other => other,
    }
}

/// file.js:84-193
pub fn convert_responses_api_format(body: Value) -> Result<Value, String> {
    let body_obj = match &body {
        Value::Object(o) => o,
        Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'input')".into());
        }
        _ => return Ok(body),
    };
    let input = body_obj.get("input").cloned().unwrap_or_else(undefined);
    if !truthy(&input) {
        return Ok(body);
    }
    let mut result = body_obj.clone();
    result.insert("messages".into(), Value::Array(Vec::new()));
    if let (Some(instructions), Some(messages)) = (
        body_obj.get("instructions").filter(|v| truthy(v)),
        result.get_mut("messages").and_then(Value::as_array_mut),
    ) {
        messages.push(obj([
            ("role", Value::String(ROLE::SYSTEM.into())),
            ("content", instructions.clone()),
        ]));
    }
    // const inputItems = normalizeResponsesInput(body.input);
    // if (!inputItems) return body;
    let Some(input_items) = normalize_responses_input(input)? else {
        return Ok(body);
    };
    let messages = result
        .get_mut("messages")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| "invalid messages".to_string())?;
    let mut assistant: Option<Value> = None;
    let mut tool_results: Vec<Value> = Vec::new();
    for item in input_items.as_array().cloned().unwrap_or_default() {
        // const itemType = item.type || (item.role ? RESPONSES_ITEM.MESSAGE : null);
        // (`item.type` of null or undefined throws, as the source does.)
        if item.is_null() || is_undefined(&item) {
            return Err(format!(
                "TypeError: Cannot read properties of {} (reading 'type')",
                if item.is_null() { "null" } else { "undefined" }
            ));
        }
        let typ = {
            let t = prop(&item, "type");
            if truthy(&t) {
                t
            } else if truthy(&prop(&item, "role")) {
                Value::String(RESPONSES_ITEM::MESSAGE.into())
            } else {
                undefined()
            }
        };
        if typ.as_str() == Some(RESPONSES_ITEM::MESSAGE) {
            if let Some(a) = assistant.take() {
                messages.push(a);
            }
            messages.append(&mut tool_results);
            messages.push(obj([
                ("role", prop(&item, "role")),
                ("content", convert_content(&item)),
            ]));
        } else if typ.as_str() == Some(RESPONSES_ITEM::FUNCTION_CALL) {
            if assistant.is_none() {
                assistant = Some(obj([
                    ("role", Value::String(ROLE::ASSISTANT.into())),
                    ("content", Value::Null),
                    ("tool_calls", Value::Array(Vec::new())),
                ]));
            }
            let name = prop(&item, "name");
            if !truthy(&name) || name.as_str().is_none_or(|s| js_trim(s).is_empty()) {
                continue;
            }
            let call = obj([
                ("id", prop(&item, "call_id")),
                ("type", Value::String(OPENAI_BLOCK::FUNCTION.into())),
                (
                    "function",
                    obj([("name", name), ("arguments", prop(&item, "arguments"))]),
                ),
            ]);
            if let Some(a) = assistant
                .as_mut()
                .and_then(Value::as_object_mut)
                .and_then(|o| o.get_mut("tool_calls"))
                .and_then(Value::as_array_mut)
            {
                a.push(call);
            }
        } else if typ.as_str() == Some(RESPONSES_ITEM::FUNCTION_CALL_OUTPUT) {
            if let Some(a) = assistant.take() {
                messages.push(a);
            }
            let output = prop(&item, "output");
            let content = if let Value::String(_) = output {
                output
            } else {
                Value::String(json_string(&output))
            };
            tool_results.push(obj([
                ("role", Value::String(ROLE::TOOL.into())),
                ("tool_call_id", prop(&item, "call_id")),
                ("content", content),
            ]));
        }
    }
    if let Some(a) = assistant {
        messages.push(a);
    }
    messages.append(&mut tool_results);
    for key in [
        "input",
        "instructions",
        "include",
        "prompt_cache_key",
        "store",
        "reasoning",
    ] {
        // `delete result[key]`: the other keys keep their order (serde_json's `remove` would
        // move the last key into the freed place).
        result.shift_remove(key);
    }
    Ok(Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn convert_keeps_the_order_of_the_remaining_keys() {
        // `delete result.input` ...: the other keys keep their order (serde_json's `remove`
        // moves the last key into the freed place).
        let out = convert_responses_api_format(obj([
            ("z", Value::from(1)),
            ("input", Value::String("hello".into())),
            ("a", Value::from(2)),
        ]))
        .unwrap();
        let keys: Vec<String> = out.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["z", "a", "messages"]);
    }
    #[test]
    fn normalize_string() {
        assert!(normalize_responses_input(Value::String("x".into())).is_ok());
    }
    #[test]
    fn clamp_long() {
        assert_eq!(
            clamp_responses_call_id(Value::String("x".repeat(65)))
                .unwrap()
                .as_str()
                .unwrap()
                .len(),
            64
        );
    }
    #[test]
    fn arguments_empty() {
        assert_eq!(
            coerce_responses_arguments(Value::Null).unwrap(),
            Value::String("{}".into())
        );
    }
    #[test]
    fn output_null() {
        assert_eq!(
            coerce_responses_output(Value::Null).unwrap(),
            Value::String(String::new())
        );
    }
    #[test]
    fn convert_no_input() {
        let v = obj([("x", Value::Bool(true))]);
        assert_eq!(convert_responses_api_format(v.clone()).unwrap(), v);
    }
}
