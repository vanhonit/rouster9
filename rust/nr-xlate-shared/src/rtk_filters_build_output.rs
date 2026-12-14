//! Port of `open-sse/rtk/filters/buildOutput.js`.
#![forbid(unsafe_code)]

mod impls;

/// file.js:23
pub fn build_output(input: serde_json::Value) -> Result<serde_json::Value, String> {
    impls::build_output(input)
}
