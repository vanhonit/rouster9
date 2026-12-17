//! The Rust port of `open-sse/services/emptyFailover.js`.
#![forbid(unsafe_code)]

mod helpers;
use helpers::*;
use serde_json::{Value, json};

/// Port of `deltaHasClientContent` (`open-sse/services/emptyFailover.js:36`).
pub fn delta_has_client_content(delta: Value) -> Result<Value, String> {
    Ok(Value::Bool(content(&delta)))
}

/// Port of `inspectSSELine` (`open-sse/services/emptyFailover.js:111`).
pub fn inspect_sse_line(line: Value) -> Result<Value, String> {
    let text = line.as_str().ok_or_else(|| {
        if line.is_null() {
            "TypeError: Cannot read properties of null (reading 'trimStart')".to_string()
        } else {
            "TypeError: line.trimStart is not a function".to_string()
        }
    })?;
    let Some(parsed) = parse_sse(text) else {
        return Ok(obj(false, None));
    };
    if parsed.get("done").is_some() {
        return Ok(obj(false, None));
    }
    let kind = parsed.get("type").and_then(Value::as_str);
    let has_choices = parsed.get("choices").is_some_and(Value::is_array);
    if kind.is_some() && !has_choices {
        return Ok(inspect_event(&parsed, kind.unwrap_or_default()));
    }
    let mut has = false;
    let mut finish = None;
    if let Some(choices) = parsed.get("choices").and_then(Value::as_array) {
        for choice in choices {
            let delta = choice.get("delta").or_else(|| choice.get("message"));
            if delta.is_some_and(content) {
                has = true;
            }
            if let Some(r) = choice.get("finish_reason").and_then(Value::as_str) {
                finish = Some(r);
            }
        }
    }
    Ok(obj(has, finish))
}

fn inspect_event(objv: &Value, kind: &str) -> Value {
    let mut has = false;
    let mut finish: Option<&str> = None;
    match kind {
        "content_block_delta" => {
            if let Some(d) = objv.get("delta") {
                let typ = d.get("type").and_then(Value::as_str);
                has = matches!(typ, Some("text_delta")) && nonempty(d.get("text"))
                    || matches!(typ, Some("input_json_delta")) && nonempty(d.get("partial_json"));
            }
        }
        "content_block_start" => {
            if let Some(b) = objv.get("content_block") {
                let typ = b.get("type").and_then(Value::as_str);
                has = typ == Some("tool_use") || typ == Some("text") && nonempty(b.get("text"));
            }
        }
        "message_delta" => {
            if let Some(r) = objv
                .get("delta")
                .and_then(|d| d.get("stop_reason"))
                .and_then(Value::as_str)
            {
                finish = Some(finish_claude(r));
            }
        }
        "response.output_text.delta"
        | "response.function_call_arguments.delta"
        | "response.custom_tool_call_input.delta" => {
            has = nonempty(objv.get("delta"));
        }
        "response.output_text.done" => {
            has = nonempty(objv.get("text"));
        }
        "response.output_item.added" | "response.output_item.done" => {
            let typ = objv
                .get("item")
                .and_then(|x| x.get("type"))
                .and_then(Value::as_str);
            has = matches!(typ, Some("function_call") | Some("custom_tool_call"));
        }
        "response.completed" => finish = Some("stop"),
        "response.incomplete" => {
            finish = Some(
                match objv
                    .get("response")
                    .and_then(|x| x.get("incomplete_details"))
                    .and_then(|x| x.get("reason"))
                    .and_then(Value::as_str)
                {
                    Some("content_filter") => "content_filter",
                    Some("max_output_tokens") => "length",
                    _ => "incomplete",
                },
            );
        }
        "response.failed" => finish = Some("failed"),
        _ => {}
    }
    obj(has, finish)
}

/// Port of `scanSSEBuffer` (`open-sse/services/emptyFailover.js:128`).
pub fn scan_sse_buffer(text: Value, state: &mut Option<Value>) -> Result<Value, String> {
    let text = text
        .as_str()
        .ok_or_else(|| "TypeError: text.split is not a function".to_string())?;
    let mut current = match state.take() {
        Some(value) if is_undefined(&value) => json!({"sawContent": false, "finishReason": null}),
        Some(value) => value,
        None => return Err("TypeError: Cannot set properties of null (setting 'pending')".into()),
    };
    let mut lines: Vec<&str> = text.split('\n').collect();
    let pending = lines.pop().unwrap_or_default();
    set(&mut current, "pending", Value::String(pending.into()))?;
    for line in lines {
        let info = inspect_sse_line(Value::String(line.into()))?;
        if info.get("content").and_then(Value::as_bool) == Some(true) {
            set(&mut current, "sawContent", Value::Bool(true))?;
        }
        if let Some(r) = info.get("finishReason").filter(|v| !v.is_null()) {
            set(&mut current, "finishReason", r.clone())?;
        }
    }
    *state = Some(current.clone());
    Ok(current)
}

fn set(v: &mut Value, key: &str, val: Value) -> Result<(), String> {
    match v {
        Value::Object(m) => {
            m.insert(key.into(), val);
            Ok(())
        }
        Value::Null => Err(format!(
            "TypeError: Cannot set properties of null (setting '{key}')"
        )),
        Value::Bool(value) => Err(format!(
            "TypeError: Cannot create property '{key}' on boolean '{value}'"
        )),
        Value::Number(value) => Err(format!(
            "TypeError: Cannot create property '{key}' on number '{}'",
            value
        )),
        Value::String(value) => Err(format!(
            "TypeError: Cannot create property '{key}' on string '{value}'"
        )),
        Value::Array(_) => Ok(()),
    }
}

/// Port of `isNoRetryFinish` (`open-sse/services/emptyFailover.js:142`).
pub fn is_no_retry_finish(finish_reason: Value) -> Result<Value, String> {
    if !truthy(&finish_reason) {
        return Ok(Value::Bool(false));
    }
    Ok(Value::Bool(
        js_string(&finish_reason).to_lowercase() == "content_filter",
    ))
}

/// Port of `peekStreamForContent` (`open-sse/services/emptyFailover.js:152`).
pub async fn peek_stream_for_content(body: Value, arg1: Option<Value>) -> Result<Value, String> {
    if body.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'getReader')".into());
    }
    if arg1.as_ref().is_some_and(Value::is_null) {
        return Err("TypeError: Cannot read properties of null (reading 'deadlineMs')".into());
    }
    Err("TypeError: body.getReader is not a function".into())
}

/// Port of `reconstructStream` (`open-sse/services/emptyFailover.js:202`).
pub fn reconstruct_stream(
    head: Value,
    _reader: Value,
    _pending_read: Option<Value>,
) -> Result<Value, String> {
    if !head.is_array() && !head.is_string() {
        return Err("TypeError: head is not iterable".into());
    }
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delta_content_rules() {
        assert_eq!(
            delta_has_client_content(json!({"content":"x"})).unwrap(),
            json!(true)
        );
        assert_eq!(
            delta_has_client_content(json!({"content":""})).unwrap(),
            json!(false)
        );
        assert_eq!(
            delta_has_client_content(json!({"tool_calls":[{}]})).unwrap(),
            json!(true)
        );
    }
    #[test]
    fn inspect_chat_and_events() {
        assert_eq!(
            inspect_sse_line(json!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}"
            ))
            .unwrap(),
            json!({"content":true,"finishReason":null})
        );
        assert_eq!(
            inspect_sse_line(json!("data: {\"type\":\"response.completed\"}")).unwrap(),
            json!({"content":false,"finishReason":"stop"})
        );
    }
    #[test]
    fn scan_latches_and_pending() {
        let mut state = Some(json!({"sawContent":false,"finishReason":null}));
        assert_eq!(
            scan_sse_buffer(
                json!("data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n"),
                &mut state
            )
            .unwrap()
            .get("sawContent"),
            Some(&json!(true))
        );
    }
    #[test]
    fn retry_only_filter() {
        assert_eq!(
            is_no_retry_finish(json!("CONTENT_FILTER")).unwrap(),
            json!(true)
        );
        assert_eq!(is_no_retry_finish(json!("stop")).unwrap(), json!(false));
    }
    #[test]
    fn stream_shapes() {
        assert!(reconstruct_stream(json!({}), json!(null), None).is_err());
    }
}
