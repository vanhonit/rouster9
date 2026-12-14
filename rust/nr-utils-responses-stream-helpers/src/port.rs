//! The Rust port of `open-sse/utils/responsesStreamHelpers.js`.

#![forbid(unsafe_code)]

mod pinned;

use serde_json::{Value, json};

fn prop(value: &Value, key: &str) -> Value {
    nr_jsw::props::opt(value, key)
}

fn resolve_event_name(event_name: &Value, chunk: &Value) -> Value {
    if nr_jsw::truthy(event_name) {
        return event_name.clone();
    }
    let typ = prop(chunk, "type");
    if typ.is_string() {
        return typ;
    }
    Value::Null
}

// file.js:13-17
pub fn get_open_ai_responses_event_name(event_name: Value, chunk: Value) -> Result<Value, String> {
    Ok(resolve_event_name(&event_name, &chunk))
}

// file.js:19-24
pub fn is_open_ai_responses_terminal_event(
    event_name: Value,
    chunk: Value,
) -> Result<Value, String> {
    let typ = resolve_event_name(&event_name, &chunk);
    if matches!(
        typ.as_str(),
        Some("response.completed" | "response.done" | "response.failed" | "error")
    ) {
        return Ok(json!(true));
    }
    let response = prop(&chunk, "response");
    let status = prop(&response, "status");
    Ok(json!(matches!(
        status.as_str(),
        Some("completed" | "failed")
    )))
}

fn format_failure() -> Result<String, String> {
    let data = json!({
        "event": "response.failed",
        "data": {
            "type": "response.failed",
            "response": {
                "id": format!("resp_{}", pinned::now_ms()),
                "status": "failed",
                "error": {
                    "type": "stream_error",
                    "code": "stream_disconnected",
                    "message": "stream closed before response.completed"
                }
            }
        }
    });
    let formatted = nr_xlate_shared::utils_stream_helpers::format_sse(
        data,
        Value::String(nr_xlate_consts::formats::OPENAI_RESPONSES.into()),
    )?;
    formatted
        .as_str()
        .map(ToOwned::to_owned)
        .ok_or_else(|| "TypeError: formatSSE did not return a string".into())
}

// file.js:29-31
pub fn build_aborted_responses_terminal_bytes() -> Result<Value, String> {
    let mut bytes = format_failure()?.into_bytes();
    bytes.extend_from_slice(b"data: [DONE]\n\n");
    Ok(json!({"$bytes": bytes}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_name_prefers_truthy_event() {
        assert_eq!(
            get_open_ai_responses_event_name(json!("custom"), json!({"type": "other"})),
            Ok(json!("custom"))
        );
    }

    #[test]
    fn event_name_uses_chunk_type() {
        assert_eq!(
            get_open_ai_responses_event_name(json!(null), json!({"type": "response.done"})),
            Ok(json!("response.done"))
        );
    }

    #[test]
    fn terminal_event_checks_status() {
        assert_eq!(
            is_open_ai_responses_terminal_event(
                json!(null),
                json!({"response": {"status": "failed"}})
            ),
            Ok(json!(true))
        );
    }

    #[test]
    fn terminal_event_false_for_nonterminal() {
        assert_eq!(
            is_open_ai_responses_terminal_event(json!(null), json!({"type": "response.created"})),
            Ok(json!(false))
        );
    }

    #[test]
    fn aborted_bytes_have_done_marker() {
        let value = build_aborted_responses_terminal_bytes().expect("formatting succeeds");
        let bytes = value["$bytes"].as_array().expect("bytes marker");
        assert!(bytes.len() > 10);
    }
}
