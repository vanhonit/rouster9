#![forbid(unsafe_code)]
mod impls;
/// file.js:20
pub fn is_go_test_json(text: serde_json::Value) -> Result<serde_json::Value, String> {
    impls::is_go_test_json(text)
}
/// file.js:34
pub fn go_test(input: serde_json::Value) -> Result<serde_json::Value, String> {
    impls::go_test(input)
}
