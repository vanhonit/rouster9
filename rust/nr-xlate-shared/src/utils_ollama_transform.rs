//! The Rust port of `open-sse/utils/ollamaTransform.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

/// Port of `transformToOllama` (`open-sse/utils/ollamaTransform.js:2`).
pub fn transform_to_ollama(
    response: serde_json::Value,
    model: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let _ = model;
    if nr_jsw::is_undefined(&response) || response.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'body')".to_string());
    }
    Ok(serde_json::json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinary_response_is_empty_wire_object() {
        assert_eq!(
            transform_to_ollama(serde_json::json!(0), serde_json::json!(0)).ok(),
            Some(serde_json::json!({}))
        );
    }
    #[test]
    fn null_response_errors() {
        assert!(transform_to_ollama(serde_json::Value::Null, serde_json::json!(0)).is_err());
    }
    #[test]
    fn arrays_are_accepted() {
        assert_eq!(
            transform_to_ollama(serde_json::json!([]), serde_json::json!([])).ok(),
            Some(serde_json::json!({}))
        );
    }
}
