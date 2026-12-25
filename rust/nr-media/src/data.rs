//! The provider settings of the media services, written by `rust/tools/generate-media-data.mjs`
//! from the Node registry. Never edit `data/media.json` by hand.

use std::sync::LazyLock;

use serde_json::Value;

static MEDIA: LazyLock<Value> = LazyLock::new(|| {
    // A broken artifact is a build mistake: `the_artifact_parses` catches it.
    serde_json::from_str(include_str!("../data/media.json")).unwrap_or(Value::Null)
});

/// The entry of one provider, `Value::Null` for a provider without media settings.
pub fn provider(id: &str) -> &'static Value {
    &MEDIA["providers"][id]
}

/// `PROVIDER_MEDIA[id]?.[kind]`, for example `embeddingConfig`; `Value::Null` when absent.
pub fn config(id: &str, kind: &str) -> &'static Value {
    &provider(id)["config"][kind]
}

/// `PROVIDER_MODELS["gemini-tts-models"]`.
pub fn gemini_tts_models() -> &'static Value {
    &MEDIA["geminiTtsModels"]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_artifact_parses() {
        assert!(
            MEDIA["providers"]
                .as_object()
                .is_some_and(|all| all.len() > 50)
        );
        assert_eq!(
            config("openai", "embeddingConfig")["baseUrl"],
            "https://api.openai.com/v1/embeddings"
        );
        assert!(config("nope", "embeddingConfig").is_null());
    }
}
