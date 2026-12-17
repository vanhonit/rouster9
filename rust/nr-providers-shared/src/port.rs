//! The Rust port of `open-sse/providers/shared.js`.

#![forbid(unsafe_code)]

pub mod merge_beta;

use nr_jsw::{is_undefined, js_to_string};
use serde_json::{Value, json};

// providers/shared.js:61-70
const ANTHROPIC_BETA_BASE: &[&str] = &[
    "claude-code-20250219",
    "oauth-2025-04-20",
    "interleaved-thinking-2025-05-14",
    "context-management-2025-06-27",
    "prompt-caching-scope-2026-01-05",
    "structured-outputs-2025-12-15",
    "fast-mode-2026-02-01",
    "redact-thinking-2026-02-12",
    "token-efficient-tools-2026-03-28",
];

// providers/shared.js:72
const ANTHROPIC_BETA_HEAVY_AGENT: &[&str] = &["advanced-tool-use-2025-11-20", "effort-2025-11-24"];

// providers/shared.js:78
const ANTHROPIC_BETA_REDACT_THINKING: &str = "redact-thinking-2026-02-12";

// providers/shared.js:9-17
pub fn map_stainless_os() -> Result<Value, String> {
    let platform = nr_jsw::env::platform();
    let result = match platform {
        "darwin" => "MacOS".to_string(),
        "win32" => "Windows".to_string(),
        "linux" => "Linux".to_string(),
        "freebsd" => "FreeBSD".to_string(),
        _ => format!("Other::{platform}"),
    };
    Ok(Value::String(result))
}

// providers/shared.js:19-26
pub fn map_stainless_arch() -> Result<Value, String> {
    let arch = nr_jsw::env::arch();
    let result = match arch {
        "x64" => "x64".to_string(),
        "arm64" => "arm64".to_string(),
        "ia32" => "x86".to_string(),
        _ => format!("other::{arch}"),
    };
    Ok(Value::String(result))
}

// providers/shared.js:80-82
pub fn wants_thinking_summaries(body: Value) -> Result<Value, String> {
    let thinking = nr_jsw::props::opt(&body, "thinking");
    let display = nr_jsw::props::opt(&thinking, "display");
    Ok(Value::Bool(
        display == Value::String("summarized".to_string()),
    ))
}

// providers/shared.js:84-88
pub fn select_anthropic_beta(model: Value, body: Value) -> Result<Value, String> {
    let model = if is_undefined(&model) {
        String::new()
    } else {
        js_to_string(&model)
    };
    let body = if is_undefined(&body) {
        Value::Null
    } else {
        body
    };
    let thinking = wants_thinking_summaries(body)? == Value::Bool(true);
    let mut flags: Vec<&str> = ANTHROPIC_BETA_BASE
        .iter()
        .copied()
        .filter(|flag| *flag != ANTHROPIC_BETA_REDACT_THINKING || !thinking)
        .collect();
    let re = regex::Regex::new(r"^claude-(opus|sonnet)")
        .map_err(|error| format!("RegexError: {error}"))?;
    if re.is_match(&model) {
        flags.extend_from_slice(ANTHROPIC_BETA_HEAVY_AGENT);
    }
    Ok(json!(flags.join(",")))
}
