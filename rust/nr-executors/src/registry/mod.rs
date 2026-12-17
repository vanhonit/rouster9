//! The explicit executor map of `open-sse/executors/index.js`, generated from the source by
//! `rust/tools/generate-executor-registry.mjs` (ADR-019, ADR-042).

mod data;

use serde_json::Value;
use std::sync::OnceLock;

/// The generated map, parsed once; a malformed generator artifact remains visible as an empty
/// table and the F2 harness fails every specialized-provider case.
pub fn special_executors() -> &'static Value {
    static EXECUTORS: OnceLock<Value> = OnceLock::new();
    EXECUTORS.get_or_init(|| serde_json::from_str(data::EXECUTORS).unwrap_or(Value::Null))
}

/// `executors[provider]` of `index.js`: the JavaScript constructor name, or `None` for the
/// default executor path.
pub fn specialized_executor_name(provider: &str) -> Option<&'static str> {
    special_executors().get(provider)?.as_str()
}

/// `hasSpecializedExecutor(provider)`.
pub fn has_specialized_executor(provider: &str) -> bool {
    specialized_executor_name(provider).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generated_map_has_the_expected_default_and_special_entries() {
        assert!(has_specialized_executor("cursor"));
        assert_eq!(specialized_executor_name("cursor"), Some("CursorExecutor"));
        assert_eq!(specialized_executor_name("openai"), None);
    }
}
