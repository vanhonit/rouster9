#![forbid(unsafe_code)]

pub mod combo;
mod error_response;
pub mod fusion;
mod handler;
pub mod seams;
pub mod smart;
pub use error_response::{error_response, unavailable_response};
pub use handler::{
    ComboPlan, HandlerError, HandlerOutcome, client_raw_request, handle_chat_with_seams,
    handle_single_model,
};

pub fn handle_chat(_request: serde_json::Value) -> Result<serde_json::Value, ChatHandlerError> {
    Err(ChatHandlerError("NOT_PORTED handleChat".into()))
}

#[derive(Debug)]
pub struct ChatHandlerError(pub String);
impl std::fmt::Display for ChatHandlerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ChatHandlerError {}
pub const NOT_PORTED_ROW: &str =
    r#"{"ev":"result","ok":false,"error":{"name":"Error","message":"NOT_PORTED handleChat"}}"#;
pub const STUB_EXIT: i32 = 3;

pub(crate) fn js_mask_key(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    chars
        .iter()
        .enumerate()
        .map(|(i, c)| if chars.len() - i > 4 { '*' } else { *c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mask() {
        assert_eq!(js_mask_key("<key>"), "*key>");
        assert_eq!(js_mask_key("abcd"), "abcd");
    }
}
