#![forbid(unsafe_code)]
mod impls;
/// file.js:3
pub fn dedup_log(input: serde_json::Value) -> Result<serde_json::Value, String> {
    impls::dedup_log(input)
}
