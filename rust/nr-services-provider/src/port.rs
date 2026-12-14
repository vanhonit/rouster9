//! The Rust port of `open-sse/services/provider.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

mod helpers;

use serde_json::{Value, json};

// file.js:28-32
pub fn resolve_open_ai_compatible_api_type(
    provider: Value,
    credentials: Value,
) -> Result<Value, String> {
    Ok(helpers::resolve_api_type(&provider, &credentials))
}

// file.js:35-112
pub fn detect_format(body: Value) -> Result<Value, String> {
    Ok(json!(helpers::detect_format(&body)?))
}

// file.js:135-143
pub fn get_target_format(provider: Value, credentials: Value) -> Result<Value, String> {
    Ok(json!(helpers::target_format(&provider, &credentials)))
}

// file.js:149-154
pub fn resolve_transport(provider: Value, source_format: Value) -> Result<Value, String> {
    Ok(helpers::transport(&provider, &source_format))
}

// file.js:157-162
pub fn is_last_message_from_user(body: Value) -> Result<Value, String> {
    Ok(json!(helpers::last_user(&body)?))
}

// file.js:165-167
pub fn has_thinking_config(body: Value) -> Result<Value, String> {
    Ok(json!(helpers::has_thinking(&body)?))
}

// file.js:171-177
pub fn normalize_thinking_config(body: &mut Value) -> Result<Value, String> {
    helpers::normalize(body)?;
    Ok(body.clone())
}
