use serde_json::{Value, json};

const OPENAI_PREFIX: &str = "openai-compatible-";
const ANTHROPIC_PREFIX: &str = "anthropic-compatible-";

fn string(v: &Value) -> Option<&str> {
    v.as_str()
}

fn prop<'a>(v: &'a Value, key: &str) -> &'a Value {
    nr_jsw::get(v, key)
}

fn is_openai(v: &Value) -> bool {
    string(v).is_some_and(|s| s.starts_with(OPENAI_PREFIX))
}

fn is_anthropic(v: &Value) -> bool {
    string(v).is_some_and(|s| s.starts_with(ANTHROPIC_PREFIX))
}

pub fn resolve_api_type(provider: &Value, credentials: &Value) -> Value {
    let stored = prop(prop(credentials, "providerSpecificData"), "apiType");
    if stored == "chat" || stored == "responses" {
        return stored.clone();
    }
    Value::String(
        if string(provider).is_some_and(|s| s.contains("responses")) {
            "responses"
        } else {
            "chat"
        }
        .into(),
    )
}

fn has_input(body: &Value) -> bool {
    let input = prop(body, "input");
    nr_jsw::truthy(input)
        && (input.is_array() || input.is_string())
        && !nr_jsw::truthy(prop(body, "messages"))
}

fn has_openai_indicator(body: &Value) -> bool {
    [
        "stream_options",
        "response_format",
        "logprobs",
        "top_logprobs",
        "n",
        "presence_penalty",
        "frequency_penalty",
    ]
    .iter()
    .any(|key| {
        if *key == "stream_options"
            || *key == "response_format"
            || *key == "presence_penalty"
            || *key == "frequency_penalty"
        {
            nr_jsw::truthy(prop(body, key))
        } else {
            // JS `body[key] !== undefined`: the bridge marks undefined values, while
            // `nr_jsw::get` in the shared copy reads a missing key as null; test both.
            nr_jsw::has_own(body, key) && !nr_jsw::is_undefined(prop(body, key))
        }
    }) || nr_jsw::truthy(prop(body, "logit_bias"))
        || nr_jsw::truthy(prop(body, "user"))
}

pub fn detect_format(body: &Value) -> Result<&'static str, String> {
    if body.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'input')".into());
    }
    if has_input(body) {
        return Ok("openai-responses");
    }
    let request = prop(body, "request");
    if nr_jsw::truthy(prop(request, "contents")) && prop(body, "userAgent") == "antigravity" {
        return Ok("antigravity");
    }
    if prop(body, "contents").is_array() {
        return Ok("gemini");
    }
    if has_openai_indicator(body) {
        return Ok("openai");
    }
    if let Some(messages) = prop(body, "messages").as_array() {
        let first = messages.first().unwrap_or(&Value::Null);
        if let Some(content) = prop(first, "content").as_array() {
            let model_has_no_slash = !string(prop(body, "model")).is_some_and(|s| s.contains('/'));
            if content.first().is_some_and(|c| prop(c, "type") == "text") && model_has_no_slash {
                if nr_jsw::truthy(prop(body, "system"))
                    || nr_jsw::truthy(prop(body, "anthropic_version"))
                {
                    return Ok("claude");
                }
                let claude_image = content.iter().any(|c| {
                    prop(c, "type") == "image" && prop(prop(c, "source"), "type") == "base64"
                });
                let openai_image = content.iter().any(|c| {
                    prop(c, "type") == "image_url"
                        && nr_jsw::truthy(prop(prop(c, "image_url"), "url"))
                });
                if claude_image {
                    return Ok("claude");
                }
                if openai_image {
                    return Ok("openai");
                }
                if content
                    .iter()
                    .any(|c| prop(c, "type") == "tool_use" || prop(c, "type") == "tool_result")
                {
                    return Ok("claude");
                }
            }
        }
        // provider.js:105 `body.system !== undefined`: own key present and not undefined; an
        // explicit null still takes the Claude branch, exactly as JavaScript does.
        if (nr_jsw::has_own(body, "system") && !nr_jsw::is_undefined(prop(body, "system")))
            || nr_jsw::truthy(prop(body, "anthropic_version"))
        {
            return Ok("claude");
        }
    }
    Ok("openai")
}

pub fn target_format(provider: &Value, credentials: &Value) -> Value {
    if is_openai(provider) {
        return resolve_api_type(provider, credentials)
            .as_str()
            .map_or_else(
                || json!("openai"),
                |s| {
                    json!(if s == "responses" {
                        "openai-responses"
                    } else {
                        "openai"
                    })
                },
            );
    }
    if is_anthropic(provider) {
        return json!("claude");
    }
    let Some(name) = string(provider) else {
        return json!("openai");
    };
    let format = match name {
        "codex" => Some("openai-responses"),
        "anthropic" | "claude" => Some("claude"),
        "gemini" => Some("gemini"),
        "commandcode" => Some("commandcode"),
        "antigravity" => Some("antigravity"),
        "cursor" => Some("cursor"),
        _ => None,
    };
    json!(format.unwrap_or("openai"))
}

pub fn transport(provider: &Value, source: &Value) -> Value {
    let Some(provider) = string(provider) else {
        return Value::Null;
    };
    let Some(source) = string(source) else {
        return Value::Null;
    };
    let entry = nr_xlate_shared::providers_registry::provider(provider);
    let transports = prop(&entry, "transports");
    let candidate = if let Some(items) = transports.as_array() {
        items
            .iter()
            .find(|item| prop(item, "format").as_str() == Some(source))
    } else if let Some(items) = transports.as_object() {
        items.get(source)
    } else {
        None
    };
    let Some(candidate) = candidate else {
        return Value::Null;
    };
    candidate.clone()
}

pub fn last_user(body: &Value) -> Result<bool, String> {
    if body.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'messages')".into());
    }
    let messages = if nr_jsw::truthy(prop(body, "messages")) {
        prop(body, "messages")
    } else {
        prop(body, "contents")
    };
    let Some(items) = messages.as_array() else {
        return Ok(true);
    };
    let Some(last) = items.last() else {
        return Ok(true);
    };
    Ok(prop(last, "role") == "user")
}

pub fn has_thinking(body: &Value) -> Result<bool, String> {
    if body.is_null() {
        return Err(
            "TypeError: Cannot read properties of null (reading 'reasoning_effort')".into(),
        );
    }
    Ok(nr_jsw::truthy(prop(body, "reasoning_effort"))
        || prop(prop(body, "thinking"), "type") == "enabled")
}

pub fn normalize(body: &mut Value) -> Result<(), String> {
    if body.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'messages')".into());
    }
    let last = prop(body, "messages").as_array().and_then(|xs| xs.last());
    let should_delete = !last_user(body)? && !last.is_some_and(|msg| prop(msg, "role") == "tool");
    if let Some(map) = should_delete.then(|| body.as_object_mut()).flatten() {
        map.shift_remove("thinking");
    }
    Ok(())
}
