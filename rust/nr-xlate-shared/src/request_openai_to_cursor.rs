//! Rust port of `open-sse/translator/request/openai-to-cursor.js`.
#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};

mod convert;

/// Port of `openaiToCursorRequest` (`open-sse/translator/request/openai-to-cursor.js:172`).
pub fn openai_to_cursor_request(
    model: Value,
    body: Value,
    stream: Value,
    credentials: Value,
) -> Result<Value, String> {
    let _ = (&model, &stream, &credentials);
    let messages = match &body {
        Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'messages')".into());
        }
        _ => nr_jsw::get_undefined(&body, "messages"),
    };
    let messages = if nr_jsw::truthy(&messages) {
        messages
    } else {
        Value::Array(Vec::new())
    };
    let converted = convert::convert_messages(&messages)?;
    let mut out = match &body {
        Value::Object(_) | Value::Array(_) | Value::String(_) => nr_jsw::spread(
            &nr_jsw::spread(&Value::Object(Map::new()), &body),
            &Value::Object(Map::new()),
        ),
        _ => Value::Object(Map::new()),
    };
    if let Value::Object(ref mut object) = out {
        for key in [
            "user",
            "metadata",
            "tool_choice",
            "stream_options",
            "system",
        ] {
            object.shift_remove(key);
        }
        object.insert("messages".into(), converted);
        object.insert(
            "max_tokens".into(),
            json!(nr_xlate_consts::config::DEFAULT_MIN_TOKENS),
        );
    }
    Ok(out)
}
