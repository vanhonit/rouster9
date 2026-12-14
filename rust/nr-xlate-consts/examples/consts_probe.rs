use nr_xlate_consts::{config, formats};

fn json_str(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_object(items: &[(&str, &str)]) -> String {
    let mut out = String::from("{");
    for (index, (key, value)) in items.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str(&json_str(key));
        out.push(':');
        out.push_str(&json_str(value));
    }
    out.push('}');
    out
}

fn json_array(items: &[&str]) -> String {
    let mut out = String::from("[");
    for (index, value) in items.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        out.push_str(&json_str(value));
    }
    out.push(']');
    out
}

fn line(name: &str, value: String) {
    println!("{name}\t{value}");
}

fn main() {
    line(
        "ROLE",
        json_object(&[
            ("USER", nr_xlate_consts::ROLE::USER),
            ("ASSISTANT", nr_xlate_consts::ROLE::ASSISTANT),
            ("TOOL", nr_xlate_consts::ROLE::TOOL),
            ("SYSTEM", nr_xlate_consts::ROLE::SYSTEM),
            ("DEVELOPER", nr_xlate_consts::ROLE::DEVELOPER),
        ]),
    );
    line(
        "GEMINI_ROLE",
        json_object(&[
            ("USER", nr_xlate_consts::GEMINI_ROLE::USER),
            ("MODEL", nr_xlate_consts::GEMINI_ROLE::MODEL),
        ]),
    );
    line(
        "OPENAI_BLOCK",
        json_object(&[
            ("TEXT", nr_xlate_consts::OPENAI_BLOCK::TEXT),
            ("IMAGE_URL", nr_xlate_consts::OPENAI_BLOCK::IMAGE_URL),
            ("IMAGE", nr_xlate_consts::OPENAI_BLOCK::IMAGE),
            ("INPUT_AUDIO", nr_xlate_consts::OPENAI_BLOCK::INPUT_AUDIO),
            ("AUDIO_URL", nr_xlate_consts::OPENAI_BLOCK::AUDIO_URL),
            ("FILE", nr_xlate_consts::OPENAI_BLOCK::FILE),
            ("FUNCTION", nr_xlate_consts::OPENAI_BLOCK::FUNCTION),
        ]),
    );
    line(
        "CLAUDE_BLOCK",
        json_object(&[
            ("TEXT", nr_xlate_consts::CLAUDE_BLOCK::TEXT),
            ("IMAGE", nr_xlate_consts::CLAUDE_BLOCK::IMAGE),
            ("DOCUMENT", nr_xlate_consts::CLAUDE_BLOCK::DOCUMENT),
            ("TOOL_USE", nr_xlate_consts::CLAUDE_BLOCK::TOOL_USE),
            ("TOOL_RESULT", nr_xlate_consts::CLAUDE_BLOCK::TOOL_RESULT),
            (
                "TOOL_REFERENCE",
                nr_xlate_consts::CLAUDE_BLOCK::TOOL_REFERENCE,
            ),
            (
                "CONTAINER_UPLOAD",
                nr_xlate_consts::CLAUDE_BLOCK::CONTAINER_UPLOAD,
            ),
            ("THINKING", nr_xlate_consts::CLAUDE_BLOCK::THINKING),
            (
                "REDACTED_THINKING",
                nr_xlate_consts::CLAUDE_BLOCK::REDACTED_THINKING,
            ),
            (
                "SERVER_TOOL_USE",
                nr_xlate_consts::CLAUDE_BLOCK::SERVER_TOOL_USE,
            ),
            (
                "WEB_SEARCH_TOOL_RESULT",
                nr_xlate_consts::CLAUDE_BLOCK::WEB_SEARCH_TOOL_RESULT,
            ),
        ]),
    );
    line(
        "COMMANDCODE_BLOCK",
        json_object(&[
            ("TOOL_CALL", nr_xlate_consts::COMMANDCODE_BLOCK::TOOL_CALL),
            (
                "TOOL_RESULT",
                nr_xlate_consts::COMMANDCODE_BLOCK::TOOL_RESULT,
            ),
        ]),
    );
    line(
        "RESPONSES_ITEM",
        json_object(&[
            ("MESSAGE", nr_xlate_consts::RESPONSES_ITEM::MESSAGE),
            (
                "FUNCTION_CALL",
                nr_xlate_consts::RESPONSES_ITEM::FUNCTION_CALL,
            ),
            (
                "FUNCTION_CALL_OUTPUT",
                nr_xlate_consts::RESPONSES_ITEM::FUNCTION_CALL_OUTPUT,
            ),
            (
                "CUSTOM_TOOL_CALL",
                nr_xlate_consts::RESPONSES_ITEM::CUSTOM_TOOL_CALL,
            ),
            (
                "CUSTOM_TOOL_CALL_OUTPUT",
                nr_xlate_consts::RESPONSES_ITEM::CUSTOM_TOOL_CALL_OUTPUT,
            ),
            (
                "ADDITIONAL_TOOLS",
                nr_xlate_consts::RESPONSES_ITEM::ADDITIONAL_TOOLS,
            ),
            ("REASONING", nr_xlate_consts::RESPONSES_ITEM::REASONING),
            ("OUTPUT_TEXT", nr_xlate_consts::RESPONSES_ITEM::OUTPUT_TEXT),
            ("INPUT_TEXT", nr_xlate_consts::RESPONSES_ITEM::INPUT_TEXT),
            ("INPUT_IMAGE", nr_xlate_consts::RESPONSES_ITEM::INPUT_IMAGE),
            (
                "SUMMARY_TEXT",
                nr_xlate_consts::RESPONSES_ITEM::SUMMARY_TEXT,
            ),
        ]),
    );
    line(
        "VALID_OPENAI_CONTENT_TYPES",
        json_array(&nr_xlate_consts::VALID_OPENAI_CONTENT_TYPES),
    );
    line(
        "VALID_OPENAI_MESSAGE_TYPES",
        json_array(&nr_xlate_consts::VALID_OPENAI_MESSAGE_TYPES),
    );
    line(
        "OPENAI_FINISH",
        json_object(&[
            ("STOP", nr_xlate_consts::OPENAI_FINISH::STOP),
            ("LENGTH", nr_xlate_consts::OPENAI_FINISH::LENGTH),
            ("TOOL_CALLS", nr_xlate_consts::OPENAI_FINISH::TOOL_CALLS),
            (
                "CONTENT_FILTER",
                nr_xlate_consts::OPENAI_FINISH::CONTENT_FILTER,
            ),
        ]),
    );
    line(
        "CLAUDE_STOP",
        json_object(&[
            ("END_TURN", nr_xlate_consts::CLAUDE_STOP::END_TURN),
            ("MAX_TOKENS", nr_xlate_consts::CLAUDE_STOP::MAX_TOKENS),
            ("TOOL_USE", nr_xlate_consts::CLAUDE_STOP::TOOL_USE),
            ("STOP_SEQUENCE", nr_xlate_consts::CLAUDE_STOP::STOP_SEQUENCE),
            ("REFUSAL", nr_xlate_consts::CLAUDE_STOP::REFUSAL),
        ]),
    );
    line(
        "GEMINI_FINISH",
        json_object(&[
            ("STOP", nr_xlate_consts::GEMINI_FINISH::STOP),
            ("MAX_TOKENS", nr_xlate_consts::GEMINI_FINISH::MAX_TOKENS),
            ("SAFETY", nr_xlate_consts::GEMINI_FINISH::SAFETY),
            ("RECITATION", nr_xlate_consts::GEMINI_FINISH::RECITATION),
            ("BLOCKLIST", nr_xlate_consts::GEMINI_FINISH::BLOCKLIST),
            (
                "PROHIBITED_CONTENT",
                nr_xlate_consts::GEMINI_FINISH::PROHIBITED_CONTENT,
            ),
            (
                "MALFORMED_FUNCTION_CALL",
                nr_xlate_consts::GEMINI_FINISH::MALFORMED_FUNCTION_CALL,
            ),
            (
                "UNEXPECTED_TOOL_CALL",
                nr_xlate_consts::GEMINI_FINISH::UNEXPECTED_TOOL_CALL,
            ),
            ("OTHER", nr_xlate_consts::GEMINI_FINISH::OTHER),
        ]),
    );
    line(
        "RESPONSES_STATUS",
        json_object(&[
            ("COMPLETED", nr_xlate_consts::RESPONSES_STATUS::COMPLETED),
            ("INCOMPLETE", nr_xlate_consts::RESPONSES_STATUS::INCOMPLETE),
            ("FAILED", nr_xlate_consts::RESPONSES_STATUS::FAILED),
        ]),
    );
    line(
        "RESPONSES_INCOMPLETE_REASON",
        json_object(&[
            (
                "MAX_OUTPUT_TOKENS",
                nr_xlate_consts::RESPONSES_INCOMPLETE_REASON::MAX_OUTPUT_TOKENS,
            ),
            (
                "CONTENT_FILTER",
                nr_xlate_consts::RESPONSES_INCOMPLETE_REASON::CONTENT_FILTER,
            ),
        ]),
    );
    line(
        "CLAUDE_EVENT",
        json_object(&[
            (
                "CONTENT_BLOCK_START",
                nr_xlate_consts::CLAUDE_EVENT::CONTENT_BLOCK_START,
            ),
            (
                "CONTENT_BLOCK_DELTA",
                nr_xlate_consts::CLAUDE_EVENT::CONTENT_BLOCK_DELTA,
            ),
            (
                "MESSAGE_DELTA",
                nr_xlate_consts::CLAUDE_EVENT::MESSAGE_DELTA,
            ),
        ]),
    );
    line(
        "CLAUDE_DELTA",
        json_object(&[
            ("TEXT", nr_xlate_consts::CLAUDE_DELTA::TEXT),
            ("INPUT_JSON", nr_xlate_consts::CLAUDE_DELTA::INPUT_JSON),
        ]),
    );
    line(
        "RESPONSES_EVENT",
        json_object(&[
            (
                "OUTPUT_ITEM_ADDED",
                nr_xlate_consts::RESPONSES_EVENT::OUTPUT_ITEM_ADDED,
            ),
            (
                "OUTPUT_ITEM_DONE",
                nr_xlate_consts::RESPONSES_EVENT::OUTPUT_ITEM_DONE,
            ),
            (
                "OUTPUT_TEXT_DELTA",
                nr_xlate_consts::RESPONSES_EVENT::OUTPUT_TEXT_DELTA,
            ),
            (
                "OUTPUT_TEXT_DONE",
                nr_xlate_consts::RESPONSES_EVENT::OUTPUT_TEXT_DONE,
            ),
            (
                "FUNCTION_CALL_ARGUMENTS_DELTA",
                nr_xlate_consts::RESPONSES_EVENT::FUNCTION_CALL_ARGUMENTS_DELTA,
            ),
            (
                "CUSTOM_TOOL_CALL_INPUT_DELTA",
                nr_xlate_consts::RESPONSES_EVENT::CUSTOM_TOOL_CALL_INPUT_DELTA,
            ),
            ("COMPLETED", nr_xlate_consts::RESPONSES_EVENT::COMPLETED),
            ("INCOMPLETE", nr_xlate_consts::RESPONSES_EVENT::INCOMPLETE),
            ("FAILED", nr_xlate_consts::RESPONSES_EVENT::FAILED),
        ]),
    );
    line(
        "RESPONSES_EVENT_PREFIX",
        json_str(nr_xlate_consts::RESPONSES_EVENT_PREFIX),
    );
    line("MODEL_FALLBACK", json_str(nr_xlate_consts::MODEL_FALLBACK));
    line(
        "DEFAULT_IMAGE_MIME",
        json_str(nr_xlate_consts::DEFAULT_IMAGE_MIME),
    );
    line(
        "FORMATS",
        json_object(&[
            ("OPENAI", formats::OPENAI),
            ("OPENAI_RESPONSES", formats::OPENAI_RESPONSES),
            ("OPENAI_RESPONSE", formats::OPENAI_RESPONSE),
            ("CLAUDE", formats::CLAUDE),
            ("GEMINI", formats::GEMINI),
            ("GEMINI_CLI", formats::GEMINI_CLI),
            ("VERTEX", formats::VERTEX),
            ("CODEX", formats::CODEX),
            ("ANTIGRAVITY", formats::ANTIGRAVITY),
            ("KIRO", formats::KIRO),
            ("CURSOR", formats::CURSOR),
            ("OLLAMA", formats::OLLAMA),
            ("COMMANDCODE", formats::COMMANDCODE),
        ]),
    );
    line(
        "DEFAULT_THINKING_CLAUDE_SIGNATURE",
        json_str(config::DEFAULT_THINKING_CLAUDE_SIGNATURE),
    );
    line(
        "DEFAULT_THINKING_AG_SIGNATURE",
        json_str(config::DEFAULT_THINKING_AG_SIGNATURE),
    );
    line(
        "DEFAULT_THINKING_VERTEX_SIGNATURE",
        json_str(config::DEFAULT_THINKING_VERTEX_SIGNATURE),
    );
    line(
        "DEFAULT_THINKING_GEMINI_CLI_SIGNATURE",
        json_str(config::DEFAULT_THINKING_GEMINI_CLI_SIGNATURE),
    );
    line("DEFAULT_MAX_TOKENS", config::DEFAULT_MAX_TOKENS.to_string());
    line("DEFAULT_MIN_TOKENS", config::DEFAULT_MIN_TOKENS.to_string());
    line(
        "KIRO_TOOL_NAME_MAX_LENGTH",
        config::KIRO_TOOL_NAME_MAX_LENGTH.to_string(),
    );
    line(
        "KIRO_TOOL_DESCRIPTION_MAX_LENGTH",
        config::KIRO_TOOL_DESCRIPTION_MAX_LENGTH.to_string(),
    );
    line(
        "KIRO_TOOL_ID_MAX_LENGTH",
        config::KIRO_TOOL_ID_MAX_LENGTH.to_string(),
    );
    line(
        "KIRO_AGENTIC_SYSTEM_PROMPT",
        json_str(config::KIRO_AGENTIC_SYSTEM_PROMPT),
    );
    line(
        "CLAUDE_SYSTEM_PROMPT",
        json_str(config::CLAUDE_SYSTEM_PROMPT),
    );
}
