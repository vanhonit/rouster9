//! Native provider table from `open-sse/utils/clientDetector.js`.

pub fn providers(client: &str) -> Option<&'static [&'static str]> {
    match client {
        "claude" => Some(&["claude", "anthropic"]),
        "gemini-cli" => Some(&["gemini-cli"]),
        "antigravity" => Some(&["antigravity"]),
        "codex" => Some(&["codex"]),
        _ => None,
    }
}
