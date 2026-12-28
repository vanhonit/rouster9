//! Port of `open-sse/providers/thinkingLevels.js`.
use crate::overlay::codebuddy_provider;
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ThinkingResolver {
    #[serde(rename = "formatLevels", default)]
    pub format_levels: serde_json::Map<String, Value>,
    #[serde(rename = "baseLevels", default)]
    pub base_levels: Vec<String>,
    #[serde(rename = "codexGpt56Levels", default)]
    pub codex_gpt56_levels: Vec<String>,
    #[serde(rename = "patternThinking", default)]
    pub pattern_thinking: Vec<PatternThinking>,
    #[serde(rename = "cxRegistryModels", default)]
    pub cx_registry_models: Vec<CxModel>,
    /// CodeBuddy model id or alias, then the efforts its own catalog publishes.
    #[serde(rename = "codebuddyLevels", default)]
    pub codebuddy_levels: std::collections::HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PatternThinking {
    pub provider: Option<String>,
    pub pattern: String,
    pub levels: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CxModel {
    pub id: String,
    #[serde(rename = "thinkingLevels")]
    pub thinking_levels: Option<Vec<String>>,
}

impl ThinkingResolver {
    fn kiro_supported(model: &str) -> bool {
        let normalized = model.to_lowercase().replace('-', ".");
        if gpt56(&normalized) {
            return true;
        }
        if !normalized.contains("claude") {
            return false;
        }
        let Some((major, minor)) = claude_version(&normalized) else {
            return false;
        };
        !(major < 4.0
            || (major == 4.0
                && (minor.is_none() || minor.is_some_and(|n| n <= 5.0 || n >= 1000.0))))
    }

    pub fn resolve(
        &self,
        catalog: &crate::Catalog,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Option<Vec<String>> {
        let model = model?;
        let codebuddy = provider.and_then(codebuddy_provider);
        let provider = match provider {
            Some("ag") => Some("antigravity"),
            _ => codebuddy.or(provider),
        };
        if provider == Some("kiro") && !Self::kiro_supported(model) {
            return None;
        }
        let caps = catalog.get_capabilities_for_model(provider, Some(model), provider);
        if !crate::capabilities::caps_truthy(caps.get("reasoning")) {
            return None;
        }
        let base_id = strip_suffix(model);
        let model_levels = if provider == Some("codex") {
            self.cx_registry_models
                .iter()
                .find(|entry| entry.id == base_id)
                .and_then(|entry| entry.thinking_levels.clone())
        } else {
            None
        };
        let hit = self.pattern_thinking.iter().find(|entry| {
            // The two CodeBuddy providers share one catalog.
            let same = |own: &str| {
                Some(own) == provider || (codebuddy.is_some() && codebuddy_provider(own).is_some())
            };
            entry.provider.as_deref().is_none_or(same)
                && crate::capabilities::match_pattern(&entry.pattern, model)
        });
        let codebuddy_levels = codebuddy.and_then(|_| {
            let name = base_id.rsplit('/').next().unwrap_or(&base_id);
            let name = strip_suffix(name);
            let name = name.trim_matches(crate::capabilities::is_js_whitespace);
            self.codebuddy_levels.get(name).cloned()
        });
        let levels = model_levels
            .or(codebuddy_levels)
            .or_else(|| caps.get("thinkingLevels").and_then(strings))
            .or_else(|| hit.map(|entry| entry.levels.clone()))
            .or_else(|| {
                if provider.is_some_and(|p| p.starts_with("openai-compatible-"))
                    && openai_max_model(&base_id)
                {
                    Some(self.codex_gpt56_levels.clone())
                } else {
                    None
                }
            })
            .or_else(|| {
                caps.get("thinkingFormat")
                    .and_then(Value::as_str)
                    .and_then(|key| self.format_levels.get(key))
                    .and_then(strings)
            })
            .unwrap_or_else(|| self.base_levels.clone());
        if caps.get("thinkingCanDisable") == Some(&Value::Bool(false)) {
            return Some(levels.into_iter().filter(|level| level != "none").collect());
        }
        Some(levels)
    }
}

fn strings(value: &Value) -> Option<Vec<String>> {
    let items = value.as_array()?.iter();
    Some(items.filter_map(Value::as_str).map(str::to_owned).collect())
}

fn strip_suffix(model: &str) -> String {
    let bytes = model.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] != b'(' {
            continue;
        }
        if let Some(close) = model[i + 1..].find(')') {
            let end = i + 1 + close + 1;
            if model[i + 1..i + 1 + close].is_empty()
                || model[i + 1..i + 1 + close].contains(['(', ')'])
            {
                continue;
            }
            if model[end..]
                .chars()
                .all(crate::capabilities::is_js_whitespace)
            {
                return model[..i].to_owned();
            }
        }
    }
    model.to_owned()
}

fn gpt56(model: &str) -> bool {
    model
        .split(['/', '.'])
        .collect::<Vec<_>>()
        .windows(3)
        .any(|w| w == ["gpt", "5", "6"])
}

/// `parseClaudeVersion` on the lowercased, dot-separated id
/// (`/(?:^|[/.])claude(?:[/.][a-z]+)*[/.](\d+)(?:[/.](\d+))?(?:[./]|$)/`): the leftmost
/// `claude` segment whose version parses wins; when an earlier one does not match, a later
/// `claude` is tried, as the regex engine scans on. The numbers are JS doubles (a 20-digit
/// major is not a parse failure there).
fn claude_version(model: &str) -> Option<(f64, Option<f64>)> {
    let parts: Vec<&str> = model.split(['.', '/']).collect();
    for i in 0..parts.len() {
        if parts[i] != "claude" {
            continue;
        }
        let mut j = i + 1;
        while j < parts.len() && parts[j].chars().all(|c| c.is_ascii_alphabetic()) {
            j += 1;
        }
        let number = |part: Option<&str>| -> Option<f64> {
            let part = part?;
            part.bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| part.parse::<f64>().ok())
                .flatten()
        };
        let Some(major) = number(parts.get(j).copied()) else {
            continue;
        };
        let minor = number(parts.get(j + 1).copied());
        return Some((major, minor));
    }
    None
}

fn openai_max_model(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    lower.split('/').any(|part| {
        part.strip_prefix("gpt-").is_some_and(|rest| {
            (rest.starts_with("5.6") || rest.starts_with('6'))
                && rest
                    .chars()
                    .nth(if rest.starts_with("5.6") { 3 } else { 1 })
                    .is_none_or(|c| c == '-' || c == '.')
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suffix_is_leftmost_and_trailing_whitespace_only() {
        assert_eq!(strip_suffix("x(a)(b)"), "x(a)");
        assert_eq!(strip_suffix("gpt-5.6-sol (ultra)  "), "gpt-5.6-sol ");
        assert_eq!(strip_suffix("x(a"), "x(a");
        // JS `\s` (not the wider Unicode White_Space): NBSP and LS strip, NEL does not.
        assert_eq!(strip_suffix("gpt-5.6-sol(ultra)\u{A0}"), "gpt-5.6-sol");
        assert_eq!(strip_suffix("gpt-5.6-sol(ultra) \u{2028}"), "gpt-5.6-sol");
        assert_eq!(
            strip_suffix("gpt-5.6-sol(ultra)\u{85}"),
            "gpt-5.6-sol(ultra)\u{85}"
        );
    }
    #[test]
    fn kiro_gates_versions() {
        assert!(!ThinkingResolver::kiro_supported("gpt-5.5"));
        assert!(ThinkingResolver::kiro_supported("gpt-5.6"));
        assert!(!ThinkingResolver::kiro_supported("claude-opus-4-5"));
        assert!(ThinkingResolver::kiro_supported("claude-opus-4-6"));
        assert!(ThinkingResolver::kiro_supported("claude-opus-5"));
        assert!(!ThinkingResolver::kiro_supported("other-model"));
        // The regex scans on to a later `claude` when an earlier one does not match.
        assert!(ThinkingResolver::kiro_supported(
            "claude.opus4.claude.opus.4.7"
        ));
        assert!(ThinkingResolver::kiro_supported("claude.x.claude.opus.4.7"));
        // Numbers are JS doubles: a 20-digit major is no parse failure there.
        assert!(ThinkingResolver::kiro_supported("claude-opus-99999999999"));
        assert!(ThinkingResolver::kiro_supported(
            "claude-opus-5-99999999999"
        ));
        // A date-suffix minor (>= 1000) on a 4.x model stays on the legacy path.
        assert!(!ThinkingResolver::kiro_supported(
            "claude-opus-4-99999999999"
        ));
        assert!(ThinkingResolver::kiro_supported("claude-opus-04-7"));
        // Backtracks to "no minor" when the minor segment is not digits-only.
        assert!(!ThinkingResolver::kiro_supported("claude.opus.4.5x"));
        assert!(!ThinkingResolver::kiro_supported("claude.opus.4.56x7"));
        assert!(!ThinkingResolver::kiro_supported("claude.45x"));
        assert!(!ThinkingResolver::kiro_supported("claude.opus4.5"));
        assert!(!ThinkingResolver::kiro_supported("claude.4a.5"));
        assert!(!ThinkingResolver::kiro_supported("claude.3.opus"));
        assert!(!ThinkingResolver::kiro_supported("claude.opus.4.x"));
        assert!(ThinkingResolver::kiro_supported("claude.opus.4.7.3.2"));
    }
}
