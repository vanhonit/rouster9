//! The Rust port of `open-sse/services/thoughtSignatureStore.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

/// Port of `signatureFamily` (`open-sse/services/thoughtSignatureStore.js:18`).
pub fn signature_family(model: serde_json::Value) -> Result<serde_json::Value, String> {
    let _ = &model;
    unimplemented!("port `signatureFamily` from open-sse/services/thoughtSignatureStore.js")
}

/// Port of `getGeminiThoughtSignature` (`open-sse/services/thoughtSignatureStore.js:123`).
pub async fn get_gemini_thought_signature(
    tool_call_id: serde_json::Value,
    session_id: Option<serde_json::Value>,
    model: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let _ = (&tool_call_id, &session_id, &model);
    unimplemented!(
        "port `getGeminiThoughtSignature` from open-sse/services/thoughtSignatureStore.js"
    )
}

/// Port of `getGeminiThoughtSignatureSync` (`open-sse/services/thoughtSignatureStore.js:181`).
pub fn get_gemini_thought_signature_sync(
    tool_call_id: serde_json::Value,
    session_id: Option<serde_json::Value>,
    model: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let _ = (&tool_call_id, &session_id, &model);
    unimplemented!(
        "port `getGeminiThoughtSignatureSync` from open-sse/services/thoughtSignatureStore.js"
    )
}
