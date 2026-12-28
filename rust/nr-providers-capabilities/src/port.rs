//! Port of capabilities.js.
#![forbid(unsafe_code)]

mod data;
mod pinned;

use data::table;
use serde_json::Value;

fn table_get(table: &Value, keys: &[&str]) -> Option<Value> {
    let mut current = table;
    for key in keys {
        current = current.as_object()?.get(*key)?;
    }
    Some(current.clone())
}

fn merged(base: Option<&Value>) -> Value {
    let mut out = table("DEFAULT_CAPABILITIES");
    if let (Value::Object(dst), Some(Value::Object(src))) = (&mut out, base) {
        for (key, value) in src {
            dst.insert(key.clone(), value.clone());
        }
    }
    out
}

fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Number(value) => value.to_string(),
        Value::Array(values) => values.iter().map(js_string).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// Source lines 83-85.
pub fn capabilities_from_service_kind(kind: Value) -> Result<Value, String> {
    let Some(kind) = kind.as_str() else {
        return Ok(Value::Null);
    };
    let result = match kind {
        "imageToText" => serde_json::json!({"vision": true}),
        "image" => serde_json::json!({"imageOutput": true}),
        "stt" => serde_json::json!({"audioInput": true}),
        "tts" => serde_json::json!({"audioOutput": true}),
        "embedding" => serde_json::json!({"tools": false}),
        _ => Value::Null,
    };
    Ok(result)
}

fn refine(
    base: Option<&Value>,
    model: &str,
    catalog_provider: Option<&str>,
    provider: Option<&str>,
) -> Result<Value, String> {
    let mut result = merged(base);
    if let Value::Object(object) = &mut result {
        nr_xlate_shared::catalog::overlay::apply(object, catalog_provider, model, provider);
    }
    let should_add_vision = result.get("vision").and_then(Value::as_bool) != Some(true)
        && nr_xlate_shared::providers_vision_patterns::looks_like_vision_model(Value::String(
            model.into(),
        ))? == Value::Bool(true);
    match &mut result {
        Value::Object(object) if should_add_vision => {
            object.insert("vision".into(), Value::Bool(true));
        }
        _ => {}
    }
    Ok(result)
}

/// Source lines 938-987.
pub fn get_capabilities_for_model(
    provider: Value,
    model: Value,
    catalog_provider: Option<Value>,
) -> Result<Value, String> {
    if !nr_jsw::truthy(&model) {
        return Ok(table("DEFAULT_CAPABILITIES"));
    }
    let Some(model_string) = model.as_str().map(str::to_owned) else {
        return Err("TypeError: model.includes is not a function".into());
    };
    // CodeBuddy's short aliases stand for the ids the tables are keyed by.
    let known = |name: String| match nr_xlate_shared::catalog::overlay::codebuddy_provider(&name) {
        Some(id) => id.to_owned(),
        None => name,
    };
    let is_codebuddy = provider
        .as_str()
        .and_then(nr_xlate_shared::catalog::overlay::codebuddy_provider)
        .is_some();
    let provider_string = known(js_string(&provider));
    let named = |value: &Value| nr_jsw::truthy(value).then(|| known(js_string(value)));
    let source_provider = named(&provider);
    let source_catalog = match &catalog_provider {
        Some(value) => named(value),
        None => source_provider.clone(),
    };
    let (source_provider, source_catalog) = (source_provider.as_deref(), source_catalog.as_deref());
    let base = model_string.rsplit('/').next().unwrap_or(&model_string);
    let providers = table("PROVIDER_CAPABILITIES");

    if provider_string == "commandcode" || provider_string == "cmc" {
        if let Some(value) = table_get(&providers, &["commandcode", &model_string])
            .or_else(|| table_get(&providers, &["commandcode", base]))
        {
            return Ok(merged(Some(&value)));
        }
        let text_only = [
            "deepseek/deepseek-v4-pro",
            "deepseek/deepseek-v4-flash",
            "deepseek/deepseek-v4-flash-fast",
            "zai-org/glm-5.3",
            "zai-org/glm-5.2",
            "zai-org/glm-5.2-fast",
            "zai-org/glm-5.1",
            "zai-org/glm-5",
            "minimaxai/minimax-m2.7",
            "minimax/minimax-m2.7-free",
            "minimaxai/minimax-m2.5",
            "xiaomi/mimo-v2.5-pro",
            "qwen/qwen3.6-max-preview",
            "qwen/qwen3.7-max",
            "meituan/longcat-2.0:free",
            "stepfun/step-3.5-flash",
            "tencent/hy4-preview",
            "tencent/hy3",
            "tencent/hy3-paid",
            "nvidia/nemotron-3-ultra-550b-a55b",
            "poolside/laguna-s-2.1-free",
            "inclusionai/ling-3.0-flash-free",
            "inclusionai/ling-3.0-flash-sante:free",
        ];
        let lower = model_string.to_ascii_lowercase();
        let vision = !text_only.iter().any(|item| {
            lower == *item
                || lower.ends_with(&format!("/{}", item.rsplit('/').next().unwrap_or(item)))
        });
        let mut result = merged(None);
        if let Value::Object(object) = &mut result {
            object.insert("reasoning".into(), Value::Bool(true));
            object.insert("thinkingFormat".into(), Value::String("commandcode".into()));
            object.insert("thinkingEffortSupported".into(), Value::Bool(true));
            object.insert("vision".into(), Value::Bool(vision));
            object.insert("contextWindow".into(), serde_json::json!(1000000));
            object.insert("maxOutput".into(), serde_json::json!(200000));
        }
        return Ok(result);
    }

    if let Some(value) = table_get(&providers, &[&provider_string, &model_string])
        .or_else(|| table_get(&providers, &[&provider_string, base]))
    {
        let mut result = merged(Some(&value));
        if let (true, Value::Object(object)) = (is_codebuddy, &mut result) {
            nr_xlate_shared::catalog::overlay::apply_declared(
                object,
                &model_string,
                source_provider,
            );
        }
        return Ok(result);
    }
    let normalized = regex::Regex::new(r"(?is)^glm-([0-9]+)-([0-9]+)(-.*)?$")
        .map_err(|error| format!("SyntaxError: {error}"))?
        .replace(base, "glm-$1.$2$3")
        .to_string();
    let models = table("MODEL_CAPABILITIES");
    if let Some(value) = table_get(&models, &[base])
        .or_else(|| table_get(&models, &[&model_string]))
        .or_else(|| table_get(&models, &[&normalized]))
    {
        return refine(Some(&value), &model_string, source_catalog, source_provider);
    }
    let dashed = nr_xlate_shared::catalog::capabilities::dashed(&normalized);
    if let Some(patterns) = table("PATTERN_CAPABILITIES").as_array() {
        for item in patterns {
            let pattern = item.get("pattern").and_then(Value::as_str).unwrap_or("");
            let matches = nr_xlate_shared::providers_pricing::match_pattern(
                Value::String(pattern.into()),
                Value::String(normalized.clone()),
            )? == Value::Bool(true)
                || nr_xlate_shared::providers_pricing::match_pattern(
                    Value::String(pattern.into()),
                    Value::String(model_string.clone()),
                )? == Value::Bool(true)
                || (dashed != normalized
                    && nr_xlate_shared::providers_pricing::match_pattern(
                        Value::String(pattern.into()),
                        Value::String(dashed.clone()),
                    )? == Value::Bool(true));
            if matches {
                return refine(
                    item.get("caps"),
                    &model_string,
                    source_catalog,
                    source_provider,
                );
            }
        }
    }
    refine(None, &model_string, source_catalog, source_provider)
}

/// Source lines 990-992.
pub fn is_gemini4_model(model: Value) -> Result<Value, String> {
    let value = js_string(&model).to_ascii_lowercase();
    let pattern = regex::Regex::new(r"(?:^|/)gemini-(?:4|helium)(?:$|[-.(])")
        .map_err(|error| format!("SyntaxError: {error}"))?;
    Ok(Value::Bool(pattern.is_match(&value)))
}
