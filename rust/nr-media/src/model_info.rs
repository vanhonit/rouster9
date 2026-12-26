//! Port of `lookup` and `buildInfo` of `src/app/api/v1/models/info/route.js`: what one model takes.
//! The data is written by `rust/tools/generate-model-info.mjs`; never edit it by hand.

use std::sync::LazyLock;

use serde_json::{Value, json};

static DATA: LazyLock<Value> = LazyLock::new(|| {
    // A broken artifact is a build mistake: `the_artifact_parses` catches it.
    serde_json::from_str(include_str!("../data/model-info.json")).unwrap_or(Value::Null)
});

const VOICES_API: [&str; 5] = [
    "elevenlabs",
    "edge-tts",
    "deepgram",
    "inworld",
    "local-device",
];
const SEARCH_PARAMS: [&str; 7] = [
    "query",
    "max_results",
    "country",
    "language",
    "time_range",
    "domain_filter",
    "search_type",
];
const FETCH_PARAMS: [&str; 3] = ["url", "format", "max_characters"];

fn endpoint(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "llm" | "imageToText" => "/v1/chat/completions",
        "image" => "/v1/images/generations",
        "tts" => "/v1/audio/speech",
        "stt" => "/v1/audio/transcriptions",
        "embedding" => "/v1/embeddings",
        "webSearch" => "/v1/search",
        // The original names this path; the endpoint itself is `/v1/web/fetch`.
        "webFetch" => "/v1/fetch",
        _ => return None,
    })
}

/// `lookup(id, kind)`: `id` is `alias/model` or `provider/model`; `kind` picks one of two models
/// that share an id.
pub fn lookup(id: &str, wanted: Option<&str>) -> Option<Value> {
    let (alias, model_id) = id.split_once('/')?;
    let provider = DATA["aliases"][alias].as_str().unwrap_or(alias);
    let wanted = wanted.filter(|kind| !kind.is_empty());
    let models = [alias, provider]
        .iter()
        .find_map(|key| DATA["models"][*key].as_array());
    let found = models
        .into_iter()
        .flatten()
        .find(|model| model["id"] == model_id && wanted.is_none_or(|kind| model["kind"] == kind));
    if let Some(model) = found {
        return Some(build(alias, provider, model));
    }
    let web = &DATA["web"][provider];
    let name = web["name"].as_str().unwrap_or("undefined");
    let model = match model_id {
        "search" if !web["search"].is_null() => json!({"id": "search",
            "name": format!("{name} Search"), "kind": "webSearch", "params": SEARCH_PARAMS}),
        "fetch" if !web["fetch"].is_null() => json!({"id": "fetch",
            "name": format!("{name} Fetch"), "kind": "webFetch", "params": FETCH_PARAMS}),
        _ => return None,
    };
    Some(build(alias, provider, &model))
}

fn build(alias: &str, provider: &str, model: &Value) -> Value {
    let kind = model["kind"].as_str().unwrap_or("llm");
    let mut out = json!({
        "id": format!("{alias}/{}", model["id"].as_str().unwrap_or_default()),
        "name": model["name"],
        "kind": kind,
        "owned_by": alias,
        "endpoint": endpoint(kind),
    });
    let shown = [
        "params",
        "capabilities",
        "options",
        "dimensions",
        "contextWindow",
    ];
    for key in shown {
        if !model[key].is_null() {
            out[key] = model[key].clone();
        }
    }
    if kind == "tts" && VOICES_API.contains(&provider) {
        out["voicesUrl"] = json!(format!("/v1/audio/voices?provider={provider}"));
    }
    if kind == "webSearch" {
        let search = &DATA["web"][provider]["search"];
        for (key, name) in [
            ("searchTypes", "searchTypes"),
            ("maxMaxResults", "maxResults"),
            ("requiredOptions", "required"),
        ] {
            if !search[key].is_null() {
                out[name] = search[key].clone();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_artifact_parses() {
        assert!(
            DATA["models"]
                .as_object()
                .is_some_and(|all| all.len() > 100)
        );
        assert_eq!(lookup("no-slash", None), None);
        assert_eq!(lookup("nobody/x", None), None);
    }
}
