#![forbid(unsafe_code)]
mod impls;
/// file.js:5
pub fn git_diff(
    diff: serde_json::Value,
    max_lines: Option<f64>,
) -> Result<serde_json::Value, String> {
    impls::git_diff(diff, max_lines)
}
