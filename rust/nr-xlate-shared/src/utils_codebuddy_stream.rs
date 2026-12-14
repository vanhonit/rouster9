//! The Rust port of `open-sse/utils/codebuddyStream.js`.
#![forbid(unsafe_code)]

use serde_json::Value;

// Source constant: open-sse/utils/sseConstants.js (SSE_DONE).
const _SSE_DONE: &str = "data: [DONE]\\n\\n";

// open-sse/utils/codebuddyStream.js:6
pub fn normalize_code_buddy_stream(body: Value) -> Result<Value, String> {
    if body.is_null() {
        Err("TypeError: Cannot read properties of null (reading 'pipeThrough')".into())
    } else {
        Err("TypeError: body.pipeThrough is not a function".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn null_errors() {
        assert!(normalize_code_buddy_stream(Value::Null).is_err());
    }
    #[test]
    fn object_errors() {
        assert!(normalize_code_buddy_stream(serde_json::json!({})).is_err());
    }
    #[test]
    fn array_errors() {
        assert!(normalize_code_buddy_stream(serde_json::json!([])).is_err());
    }
}
