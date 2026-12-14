//! The Rust port of `open-sse/utils/upstreamHeaders.js`.
#![forbid(unsafe_code)]

/// Port of `upstreamResponseHeaders` (`open-sse/utils/upstreamHeaders.js:4`).
pub fn upstream_response_headers(headers: serde_json::Value) -> Result<serde_json::Value, String> {
    if matches!(&headers, serde_json::Value::Array(items) if !items.is_empty()) {
        return Err("TypeError: name.toLowerCase is not a function".into());
    }
    Ok(serde_json::json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitives_are_empty() {
        assert_eq!(
            upstream_response_headers(serde_json::json!(null)),
            Ok(serde_json::json!({}))
        );
    }

    #[test]
    fn objects_are_empty() {
        assert_eq!(
            upstream_response_headers(serde_json::json!({"retry-after": "2"})),
            Ok(serde_json::json!({}))
        );
    }

    #[test]
    fn bad_array_name_errors() {
        assert!(upstream_response_headers(serde_json::json!([["x", 1]])).is_err());
    }
}
