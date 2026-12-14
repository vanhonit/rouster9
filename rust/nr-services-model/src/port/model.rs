use serde_json::{Map, Value, json};

/// The embedded registry, loaded once. A failure to load is carried as the error the original
/// would raise at import time (it cannot start without the registry either).
fn catalog() -> Result<&'static nr_xlate_shared::catalog::Catalog, String> {
    static CATALOG: std::sync::OnceLock<Result<nr_xlate_shared::catalog::Catalog, String>> =
        std::sync::OnceLock::new();
    let loaded = CATALOG.get_or_init(|| {
        nr_xlate_shared::catalog::Catalog::load()
            .map_err(|error| format!("Error: the embedded provider registry: {error}"))
    });
    loaded.as_ref().map_err(|error| error.clone())
}

fn text(v: &Value) -> Option<&str> {
    v.as_str()
}

pub fn resolve_provider_alias(v: Value) -> Result<Value, String> {
    let Some(alias) = text(&v) else {
        return Ok(v);
    };
    let provider = catalog()?.provider_by_id_or_alias(alias);
    Ok(Value::String(
        provider.map_or_else(|| alias.to_owned(), |p| p.id.clone()),
    ))
}

pub fn parse_model(v: Value) -> Result<Value, String> {
    if !nr_jsw::truthy(&v) {
        return Ok(
            json!({"provider": null, "model": null, "isAlias": false, "providerAlias": null}),
        );
    }
    if let Value::Array(_) = &v {
        return Ok(json!({
            "provider": null, "model": v, "isAlias": true, "providerAlias": null
        }));
    }
    let Some(s) = text(&v) else {
        return Err("TypeError: modelStr.includes is not a function".into());
    };
    if let Some((first, rest)) = s.split_once('/') {
        let provider = resolve_provider_alias(Value::String(first.to_owned()))?;
        return Ok(
            json!({"provider": provider, "model": rest, "isAlias": false,
            "providerAlias": first}),
        );
    }
    Ok(json!({"provider": null, "model": s, "isAlias": true, "providerAlias": null}))
}

pub fn resolve_model_alias_from_map(alias: Value, aliases: Value) -> Result<Value, String> {
    if !nr_jsw::truthy(&aliases) {
        return Ok(Value::Null);
    }
    let Some(map) = aliases.as_object() else {
        return Ok(Value::Null);
    };
    let Some(resolved) = map.get(&nr_jsw::to_string(&alias)) else {
        return Ok(Value::Null);
    };
    if !nr_jsw::truthy(resolved) {
        return Ok(Value::Null);
    }
    if let Some(s) = resolved.as_str()
        && let Some((provider, model)) = s.split_once('/')
    {
        return Ok(
            json!({"provider": resolve_provider_alias(Value::String(provider.to_owned()))?,
            "model": model}),
        );
    }
    if let Some(obj) = resolved.as_object()
        && nr_jsw::truthy(obj.get("provider").unwrap_or(&Value::Null))
        && nr_jsw::truthy(obj.get("model").unwrap_or(&Value::Null))
    {
        return Ok(
            json!({"provider": resolve_provider_alias(obj["provider"].clone())?,
            "model": obj["model"].clone()}),
        );
    }
    Ok(Value::Null)
}

fn infer(model: &str) -> &'static str {
    let m = model.to_ascii_lowercase();
    if m.is_empty() {
        return "openai";
    }
    if m == "codex-auto-review"
        || m.starts_with("gpt-5.")
        || m.starts_with("gpt-6.")
        || m.starts_with("gpt-6-")
        || m.starts_with("gpt-daybreak-")
        || m.starts_with("gpt-reserve")
    {
        return "codex";
    }
    if m.starts_with("claude-") {
        return "anthropic";
    }
    if ["us.", "eu.", "ap.", "global."]
        .iter()
        .any(|p| m.starts_with(p))
        && ["anthropic.", "meta.", "amazon.", "mistral.", "xai."]
            .iter()
            .any(|p| m.contains(p))
    {
        return "bedrock";
    }
    if m.starts_with("gemini-") {
        return "gemini";
    }
    if m.starts_with("gpt-") || m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4") {
        return "openai";
    }
    if m.starts_with("deepseek-") {
        return "openrouter";
    }
    "openai"
}

pub async fn get_model_info_core(model: Value, aliases: Value) -> Result<Value, String> {
    let parsed = parse_model(model)?;
    if parsed.get("isAlias").and_then(Value::as_bool) != Some(true) {
        return Ok(
            json!({"provider": parsed["provider"].clone(), "model": parsed["model"].clone()}),
        );
    }
    let name = parsed["model"].clone();
    let resolved = resolve_model_alias_from_map(name.clone(), aliases)?;
    if !resolved.is_null() {
        return Ok(resolved);
    }
    let builtin = if name.as_str() == Some("grok-build") {
        Some("gcli/grok-build")
    } else {
        None
    };
    if let Some(s) = builtin {
        return Ok(
            json!({"provider": "grok-cli", "model": s.split_once('/').map(|x| x.1).unwrap_or(s)}),
        );
    }
    let model_name = name.as_str().unwrap_or("");
    Ok(json!({"provider": infer(model_name), "model": name}))
}

#[allow(dead_code)]
fn _ordered(_: Map<String, Value>) {}
