//! `resolveDeclaredInputType` of `open-sse/handlers/embeddingsCore.js`, over
//! `open-sse/config/embeddingParams.js` and the registry model lookup of
//! `open-sse/config/providerModels.js`.

use serde_json::{Value, json};

use nr_jsw::{props, to_lower, trim};

use crate::data;

/// `INPUT_TYPE_PARAM` of `open-sse/config/embeddingParams.js`.
const INPUT_TYPE_PARAM: &str = "input_type";
/// `INPUT_TYPE_VALUES` — a wrong one degrades retrieval silently, an unknown one is
/// rejected upstream, so anything else is dropped.
const INPUT_TYPE_VALUES: [&str; 2] = ["query", "passage"];
/// `DEFAULT_INPUT_TYPE` — the common read-time usage.
const DEFAULT_INPUT_TYPE: &str = "query";

/// `resolveDeclaredInputType(provider, model, body)`.
pub(super) fn resolve_declared_input_type(
    provider: &str,
    model: &str,
    body: &Value,
) -> Option<String> {
    let params = model_params(provider, model);
    resolve_input_type(&params, &props::opt(body, "input_type"))
}

/// `getModelParams(alias, modelId)`. The media artifact stores `PROVIDER_MODELS[alias]`
/// (filtered to the media kinds) under the provider entry's `modelsByAlias`.
fn model_params(provider: &str, model: &str) -> Value {
    let models = data::provider(provider).get("modelsByAlias");
    match find_model(models, model) {
        Some(found) => found
            .get("params")
            .filter(|params| params.is_array())
            .cloned()
            .unwrap_or_else(|| json!([])),
        None => json!([]),
    }
}

/// `findModel(models, modelId)`: the exact id first, then the id with a trailing
/// `(tier)` suffix removed. The dash-to-dot retry only ever applies to kr / kiro,
/// which declare no embedding models.
fn find_model<'a>(models: Option<&'a Value>, model: &str) -> Option<&'a Value> {
    let base = strip_tier_suffix(model);
    models?.as_array()?.iter().find(|entry| {
        let id = entry.get("id").and_then(Value::as_str);
        id == Some(model) || id == Some(base.as_str())
    })
}

/// `modelId.replace(/\([^()]+\)\s*$/, "").trim()` — the last `(tier)` group at the end
/// and the whitespace around it.
fn strip_tier_suffix(model: &str) -> String {
    let start = (0..model.len())
        .filter(|start| model.as_bytes()[*start] == b'(')
        .find(|start| tier_group_matches(model, *start));
    match start {
        Some(start) => trim(&model[..start]).to_owned(),
        None => trim(model).to_owned(),
    }
}

/// Whether `\([^()]+\)\s*$` matches at `start`.
fn tier_group_matches(model: &str, start: usize) -> bool {
    let bytes = model.as_bytes();
    for close in start + 1..bytes.len() {
        match bytes[close] {
            b'(' => return false,
            b')' => return trim(&model[close + 1..]).is_empty(),
            _ => {}
        }
    }
    false
}

/// `resolveInputType` of `open-sse/config/embeddingParams.js`: nothing when the model
/// does not declare the param, the accepted client value, else `"query"`.
fn resolve_input_type(declared_params: &Value, client_value: &Value) -> Option<String> {
    let params = declared_params.as_array()?;
    if !params
        .iter()
        .any(|param| param.as_str() == Some(INPUT_TYPE_PARAM))
    {
        return None;
    }
    let raw = match client_value {
        Value::String(text) => to_lower(trim(text)),
        _ => String::new(),
    };
    if INPUT_TYPE_VALUES.contains(&raw.as_str()) {
        Some(raw)
    } else {
        Some(DEFAULT_INPUT_TYPE.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_tier_suffix_removes_one_trailing_group() {
        assert_eq!(strip_tier_suffix("m (high)"), "m");
        assert_eq!(strip_tier_suffix("m(high)"), "m");
        assert_eq!(strip_tier_suffix("m(x)(y)"), "m(x)");
        assert_eq!(strip_tier_suffix("m"), "m");
        assert_eq!(strip_tier_suffix("  m  "), "m");
    }

    #[test]
    fn resolve_input_type_needs_the_param_declared() {
        assert_eq!(resolve_input_type(&json!([]), &json!("passage")), None);
        assert_eq!(
            resolve_input_type(&json!(["input_type"]), &json!(" PASSAGE ")),
            Some("passage".to_owned())
        );
        assert_eq!(
            resolve_input_type(&json!(["input_type"]), &json!("other")),
            Some("query".to_owned())
        );
        assert_eq!(
            resolve_input_type(&json!(["input_type"]), &Value::Null),
            Some("query".to_owned())
        );
        assert_eq!(
            resolve_input_type(&json!(["input_type"]), &json!(5)),
            Some("query".to_owned())
        );
    }

    #[test]
    fn model_params_reads_the_provider_models() {
        assert_eq!(
            model_params("nvidia", "nvidia/nemotron-3.5-embed-1b (2048)"),
            json!(["input_type"])
        );
        assert_eq!(model_params("openai", "embed-1"), json!([]));
        assert_eq!(model_params("nope", "embed-1"), json!([]));
    }
}
