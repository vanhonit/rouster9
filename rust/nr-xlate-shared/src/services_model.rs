//! The Rust port of `open-sse/services/model.js`.
#![forbid(unsafe_code)]

mod model;

use serde_json::Value;

// file.js:27-29
pub fn resolve_provider_alias(alias_or_id: Value) -> Result<Value, String> {
    model::resolve_provider_alias(alias_or_id)
}

// file.js:34-55
pub fn parse_model(model_str: Value) -> Result<Value, String> {
    model::parse_model(model_str)
}

// file.js:61-87
pub fn resolve_model_alias_from_map(alias: Value, aliases: Value) -> Result<Value, String> {
    model::resolve_model_alias_from_map(alias, aliases)
}

// file.js:94-123
pub async fn get_model_info_core(
    model_str: Value,
    aliases_or_getter: Value,
) -> Result<Value, String> {
    model::get_model_info_core(model_str, aliases_or_getter).await
}
