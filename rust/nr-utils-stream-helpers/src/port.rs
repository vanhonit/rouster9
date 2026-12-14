//! Port of `open-sse/utils/streamHelpers.js`.
#![forbid(unsafe_code)]

mod pinned;

use serde_json::{Value, json};

fn prop(v: &Value, key: &str) -> Value {
    nr_jsw::props::opt(v, key)
}
fn undef(v: &Value) -> bool {
    nr_jsw::is_undefined(v)
}
fn truthy(v: &Value) -> bool {
    nr_jsw::truthy(v)
}
fn str_value(v: &Value) -> String {
    nr_jsw::stringify(v)
}
fn format_is(v: &Value, name: &str) -> bool {
    v.as_str() == Some(name)
}
fn js_base36(mut n: f64) -> String {
    if n == 0.0 {
        return "0".into();
    }
    let mut out = String::new();
    while n >= 1.0 {
        let rem = (n % 36.0) as u32;
        out.push(char::from_digit(rem, 36).unwrap_or('0'));
        n = (n / 36.0).floor();
    }
    out.chars().rev().collect()
}
fn plain_string(v: &Value) -> String {
    v.as_str().map_or_else(|| str_value(v), ToOwned::to_owned)
}

// file.js:9-39
pub fn parse_sse_line(line: Value, format: Value, stdout: &mut String) -> Result<Value, String> {
    if truthy(&line) && !line.is_string() {
        return Err("TypeError: line.charCodeAt is not a function".into());
    }
    if !truthy(&line) {
        return Ok(Value::Null);
    }
    let line = line.as_str().unwrap_or_default();
    if format_is(&format, nr_xlate_consts::formats::OLLAMA) {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            return Ok(Value::Null);
        }
        return serde_json::from_str(trimmed)
            .map_err(|_| "__NULL__".into())
            .or_else(|e| {
                if e == "__NULL__" {
                    Ok(Value::Null)
                } else {
                    Err(e)
                }
            });
    }
    if line.as_bytes().first().copied() != Some(b'd') {
        return Ok(Value::Null);
    }
    let data = line.get(5..).unwrap_or_default().trim();
    if data == "[DONE]" {
        return Ok(json!({"done": true}));
    }
    match serde_json::from_str::<Value>(data) {
        Ok(v) => Ok(v),
        Err(_) => {
            if !data.is_empty() && data.encode_utf16().count() < 1000 {
                let preview = data.chars().take(100).collect::<String>();
                stdout.push_str(&format!(
                    "[WARN] Failed to parse SSE line ({} chars): {}...\n",
                    data.encode_utf16().count(),
                    preview
                ));
            }
            Ok(Value::Null)
        }
    }
}

// file.js:42-67
pub fn has_valuable_content(chunk: Value, format: Value) -> Result<Value, String> {
    if format_is(&format, nr_xlate_consts::formats::OPENAI) {
        let choices = prop(&chunk, "choices");
        if let Some(first) = choices.as_array().and_then(|a| a.first()) {
            let delta = prop(first, "delta");
            if !undef(&delta) && !delta.is_null() {
                for key in ["content", "reasoning_content"] {
                    let x = prop(&delta, key);
                    if truthy(&x) && x != "" {
                        return Ok(json!(true));
                    }
                }
                let calls = prop(&delta, "tool_calls");
                if calls.as_array().is_some_and(|a| !a.is_empty()) {
                    return Ok(json!(true));
                }
                let finish = prop(first, "finish_reason");
                if truthy(&finish) {
                    return Ok(finish);
                }
                let role = prop(&delta, "role");
                if truthy(&role) {
                    return Ok(role);
                }
                return Ok(json!(false));
            }
        }
    }
    if format_is(&format, nr_xlate_consts::formats::CLAUDE) {
        if prop(&chunk, "type") == "content_block_delta" {
            let delta = prop(&chunk, "delta");
            let empty = ["text", "thinking", "partial_json"].iter().all(|k| {
                let x = prop(&delta, k);
                !truthy(&x) || x == ""
            });
            if empty {
                return Ok(json!(false));
            }
        }
        return Ok(json!(true));
    }
    Ok(json!(true))
}

fn map_get(map: &Value, key: &Value) -> Option<Value> {
    map.as_object()
        .and_then(|o| o.get("$map"))
        .and_then(Value::as_array)
        .and_then(|pairs| {
            pairs
                .iter()
                .find(|p| p.as_array().is_some_and(|a| a.first() == Some(key)))
                .and_then(|p| p.as_array().and_then(|a| a.get(1)).cloned())
        })
}
fn map_set(map: &mut Value, key: Value, value: Value) {
    if let Some(pairs) = map
        .as_object_mut()
        .and_then(|o| o.get_mut("$map"))
        .and_then(Value::as_array_mut)
    {
        if let Some(pair) = pairs
            .iter_mut()
            .find(|p| p.as_array().is_some_and(|a| a.first() == Some(&key)))
        {
            if let Some(slot) = pair.as_array_mut().and_then(|a| a.get_mut(1)) {
                *slot = value;
            }
        } else {
            pairs.push(json!([key, value]));
        }
    }
}

// file.js:84-110
pub fn ensure_stream_tool_call_ids(
    chunk: &mut Value,
    seen_ids: &mut Value,
) -> Result<Value, String> {
    let choices = prop(chunk, "choices");
    let Some(choices) = choices.as_array() else {
        return Ok(json!(false));
    };
    if choices.is_empty() {
        return Ok(json!(false));
    }
    let mut changed = false;
    let out_choices = chunk
        .as_object_mut()
        .and_then(|o| o.get_mut("choices"))
        .and_then(Value::as_array_mut);
    let Some(out_choices) = out_choices else {
        return Ok(json!(false));
    };
    for choice in out_choices {
        let calls = choice
            .as_object_mut()
            .and_then(|o| o.get_mut("delta"))
            .and_then(Value::as_object_mut)
            .and_then(|o| o.get_mut("tool_calls"))
            .and_then(Value::as_array_mut);
        let Some(calls) = calls else {
            continue;
        };
        for tc in calls {
            let Some(obj) = tc.as_object_mut() else {
                continue;
            };
            let id = obj.get("id").cloned().unwrap_or_else(nr_jsw::undefined);
            if id.as_str().is_some_and(|s| !s.is_empty()) {
                if let Some(index) = obj.get("index") {
                    map_set(seen_ids, index.clone(), id);
                }
                continue;
            }
            let index = obj.get("index").cloned();
            let known = index.as_ref().and_then(|i| map_get(seen_ids, i));
            let id = known.unwrap_or_else(|| {
                let suffix = format!("{:.0}", pinned::now_ms());
                match index.as_ref() {
                    Some(i) => Value::String(format!("call_{}_{}", str_value(i), suffix)),
                    None => Value::String(format!("call_{}", suffix)),
                }
            });
            obj.insert("id".into(), id.clone());
            if let Some(index) = index {
                map_set(seen_ids, index, id);
            }
            changed = true;
        }
    }
    Ok(json!(changed))
}

// file.js:114-123
pub fn fix_invalid_id(parsed: &mut Value) -> Result<Value, String> {
    if parsed.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'id')".into());
    }
    let id = prop(parsed, "id");
    if truthy(&id)
        && (id == "chat"
            || id == "completion"
            || id.as_str().is_some_and(|s| s.encode_utf16().count() < 8))
    {
        let ext = prop(parsed, "extend_fields");
        let fallback = prop(&ext, "requestId");
        let fallback = if truthy(&fallback) {
            fallback
        } else {
            prop(&ext, "traceId")
        };
        let fallback = if truthy(&fallback) {
            str_value(&fallback)
        } else {
            js_base36(pinned::now_ms())
        };
        nr_jsw::props::set(parsed, "id", Value::String(format!("chatcmpl-{fallback}")))?;
        return Ok(json!(true));
    }
    Ok(json!(false))
}

fn clean_usage(v: &Value) -> Value {
    if !v.is_object() {
        return v.clone();
    }
    let mut out = v.clone();
    if let Some(o) = out.as_object_mut() {
        if o.get("usage") == Some(&Value::Null) {
            o.shift_remove("usage");
        } else {
            let has_null_metrics = o
                .get("usage")
                .and_then(Value::as_object)
                .and_then(|u| u.get("perf_metrics"))
                == Some(&Value::Null);
            if has_null_metrics {
                let usage = o.get_mut("usage").and_then(Value::as_object_mut);
                if let Some(u) = usage {
                    u.shift_remove("perf_metrics");
                }
            }
        }
        if let Some(response) = o.get("response").cloned() {
            o.insert("response".into(), clean_usage(&response));
        }
    }
    out
}

// file.js:153-170
pub fn format_sse(data: Value, source_format: Value) -> Result<Value, String> {
    if data.is_null() || undef(&data) {
        return Ok(Value::String("data: null\n\n".into()));
    }
    if truthy(&prop(&data, "done")) {
        return Ok(Value::String("data: [DONE]\n\n".into()));
    }
    if truthy(&prop(&data, "event")) && truthy(&prop(&data, "data")) {
        let event = plain_string(&prop(&data, "event"));
        let body = nr_jsw::stringify(&clean_usage(&prop(&data, "data")));
        return Ok(Value::String(format!("event: {event}\ndata: {body}\n\n")));
    }
    let data = clean_usage(&data);
    let typ = prop(&data, "type");
    let body = nr_jsw::stringify(&data);
    if format_is(&source_format, nr_xlate_consts::formats::CLAUDE) && truthy(&typ) {
        return Ok(Value::String(format!(
            "event: {}\ndata: {body}\n\n",
            plain_string(&typ)
        )));
    }
    Ok(Value::String(format!("data: {body}\n\n")))
}

// file.js:184-191
pub fn build_stream_error_bytes(
    status_code: Value,
    message: Value,
    client_format: Value,
) -> Result<Value, String> {
    let status = status_code.as_f64().unwrap_or(0.0);
    let (kind, code) = match status {
        400.0 => ("invalid_request_error", "bad_request"),
        401.0 => ("authentication_error", "invalid_api_key"),
        402.0 => ("billing_error", "payment_required"),
        403.0 => ("permission_error", "insufficient_quota"),
        404.0 => ("invalid_request_error", "model_not_found"),
        406.0 => ("invalid_request_error", "model_not_supported"),
        429.0 => ("rate_limit_error", "rate_limit_exceeded"),
        500.0 => ("server_error", "internal_server_error"),
        502.0 => ("server_error", "bad_gateway"),
        503.0 => ("server_error", "service_unavailable"),
        504.0 => ("server_error", "gateway_timeout"),
        _ if status >= 500.0 => ("server_error", "internal_server_error"),
        _ => ("invalid_request_error", ""),
    };
    let message = if truthy(&message) {
        message
    } else {
        Value::String("An error occurred".into())
    };
    let body = json!({"error": {"message": message, "type": kind, "code": code}});
    let is_claude = format_is(&client_format, nr_xlate_consts::formats::CLAUDE);
    let frame = if is_claude {
        format_sse(
            json!({"type": "error", "error": prop(&body, "error")}),
            client_format,
        )?
    } else {
        format_sse(json!({"error": prop(&body, "error")}), client_format)?
    };
    let text = if is_claude {
        frame.as_str().unwrap_or_default().to_owned()
    } else {
        format!("{}data: [DONE]\n\n", frame.as_str().unwrap_or_default())
    };
    Ok(json!({"$bytes": text.into_bytes()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse() {
        assert_eq!(
            parse_sse_line("data: [DONE]".into(), Value::Null, &mut String::new()).unwrap(),
            json!({"done":true})
        );
    }
    #[test]
    fn valuable() {
        assert_eq!(
            has_valuable_content(json!({}), json!("other")).unwrap(),
            json!(true)
        );
    }
    #[test]
    fn ids() {
        let mut m = json!({"$map":[]});
        let mut chunk = json!({});
        assert_eq!(
            ensure_stream_tool_call_ids(&mut chunk, &mut m).unwrap(),
            json!(false)
        );
    }
    #[test]
    fn invalid() {
        let mut v = json!({"id":"x"});
        assert_eq!(fix_invalid_id(&mut v).unwrap(), json!(true));
    }
    #[test]
    fn sse() {
        assert_eq!(
            format_sse(json!(1), Value::Null).unwrap(),
            json!("data: 1\n\n")
        );
    }
    #[test]
    fn error_bytes() {
        assert!(build_stream_error_bytes(json!(500), json!("x"), json!("openai")).is_ok());
    }
}
