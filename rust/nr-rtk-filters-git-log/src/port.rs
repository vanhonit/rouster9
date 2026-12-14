#![forbid(unsafe_code)]
mod impls;
/// file.js:6
pub fn git_log(
    text: serde_json::Value,
    max_lines: serde_json::Value,
) -> Result<serde_json::Value, String> {
    impls::git_log(text, max_lines)
}
