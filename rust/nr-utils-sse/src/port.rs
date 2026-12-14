//! The Rust port of `open-sse/utils/sse.js`.
#![forbid(unsafe_code)]

use serde_json::{Value, json};

// open-sse/utils/sse.js:1
pub fn sse_chunk(data: Value) -> Result<Value, String> {
    Ok(Value::String(format!(
        "data: {}\n\n",
        nr_jsw::stringify(&data)
    )))
}

// open-sse/utils/sse.js:6
pub fn chat_chunk_sse(arg0: Value) -> Result<Value, String> {
    if arg0.is_null() {
        return Err(
            "TypeError: Cannot destructure property 'id' of 'object null' as it is null.".into(),
        );
    }
    let object = match arg0 {
        Value::Object(map) => map,
        _ => serde_json::Map::new(),
    };
    let id = object.get("id").cloned().unwrap_or_else(nr_jsw::undefined);
    let created = object
        .get("created")
        .cloned()
        .unwrap_or_else(nr_jsw::undefined);
    let model = object
        .get("model")
        .cloned()
        .unwrap_or_else(nr_jsw::undefined);
    let delta = object
        .get("delta")
        .cloned()
        .unwrap_or_else(nr_jsw::undefined);
    let finish = object.get("finishReason").cloned().unwrap_or(Value::Null);
    let body = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": model,
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
    });
    sse_chunk(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn serializes_object() {
        assert_eq!(sse_chunk(json!({"a": 1})).unwrap(), "data: {\"a\":1}\n\n");
    }
    #[test]
    fn serializes_string() {
        assert_eq!(sse_chunk(json!("x")).unwrap(), "data: \"x\"\n\n");
    }
    #[test]
    fn chat_defaults() {
        let output = chat_chunk_sse(json!({})).unwrap();
        assert!(output.as_str().unwrap().contains("chat.completion.chunk"));
    }
}
