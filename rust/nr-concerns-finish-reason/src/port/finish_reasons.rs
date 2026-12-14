//! Finish reason constants mirror `open-sse/translator/schema/finishReasons.js` until the shared crate lands.

#[expect(non_snake_case, reason = "Mirror JavaScript enum member name")]
pub mod OPENAI_FINISH {
    pub const STOP: &str = "stop";
    pub const LENGTH: &str = "length";
    pub const TOOL_CALLS: &str = "tool_calls";
    pub const CONTENT_FILTER: &str = "content_filter";
}

#[expect(non_snake_case, reason = "Mirror JavaScript enum member name")]
pub mod CLAUDE_STOP {
    pub const END_TURN: &str = "end_turn";
    pub const MAX_TOKENS: &str = "max_tokens";
    pub const TOOL_USE: &str = "tool_use";
    pub const STOP_SEQUENCE: &str = "stop_sequence";
    pub const REFUSAL: &str = "refusal";
}

#[expect(non_snake_case, reason = "Mirror JavaScript enum member name")]
pub mod GEMINI_FINISH {
    pub const STOP: &str = "STOP";
    pub const MAX_TOKENS: &str = "MAX_TOKENS";
    pub const SAFETY: &str = "SAFETY";
    pub const RECITATION: &str = "RECITATION";
    pub const BLOCKLIST: &str = "BLOCKLIST";
    pub const PROHIBITED_CONTENT: &str = "PROHIBITED_CONTENT";
}
