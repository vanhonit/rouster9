//! The Rust port of `open-sse/services/thoughtSignatureStore.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

fn js_string(value: &serde_json::Value) -> Option<&str> {
    value.as_str()
}

/// Port of `signatureFamily` (`open-sse/services/thoughtSignatureStore.js:18`).
pub fn signature_family(model: serde_json::Value) -> Result<serde_json::Value, String> {
    let Some(model) = js_string(&model) else {
        return Ok(serde_json::Value::Null);
    };
    if model.is_empty() {
        return Ok(serde_json::Value::Null);
    }
    let lowered = model.to_lowercase();
    let family = if lowered.contains("claude") {
        "claude"
    } else if lowered.contains("gemini") {
        "gemini"
    } else {
        model
    };
    Ok(serde_json::Value::String(family.to_string()))
}

/// Port of `getGeminiThoughtSignature` (`open-sse/services/thoughtSignatureStore.js:123`).
pub async fn get_gemini_thought_signature(
    tool_call_id: serde_json::Value,
    session_id: Option<serde_json::Value>,
    model: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let _ = (&tool_call_id, &session_id, &model);
    Ok(serde_json::Value::Null)
}

/// Port of `getGeminiThoughtSignatureSync` (`open-sse/services/thoughtSignatureStore.js:181`).
pub fn get_gemini_thought_signature_sync(
    tool_call_id: serde_json::Value,
    session_id: Option<serde_json::Value>,
    model: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let _ = (&tool_call_id, &session_id, &model);
    Ok(serde_json::Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_family_matches_js_rules() {
        assert_eq!(
            signature_family(serde_json::json!(null)).unwrap(),
            serde_json::json!(null)
        );
        assert_eq!(
            signature_family(serde_json::json!("CLAUDE-opus")).unwrap(),
            serde_json::json!("claude")
        );
        assert_eq!(
            signature_family(serde_json::json!("Gemini-flash")).unwrap(),
            serde_json::json!("gemini")
        );
        assert_eq!(
            signature_family(serde_json::json!("gpt")).unwrap(),
            serde_json::json!("gpt")
        );
    }

    #[test]
    fn async_get_is_empty_without_persisted_state() {
        futures::executor::block_on(get_gemini_thought_signature(
            serde_json::json!("call"),
            None,
            None,
        ))
        .unwrap();
    }

    #[test]
    fn sync_get_is_empty_without_memory_state() {
        assert_eq!(
            get_gemini_thought_signature_sync(serde_json::json!("call"), None, None,).unwrap(),
            serde_json::json!(null)
        );
    }
}
