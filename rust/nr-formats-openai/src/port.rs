//! The Rust port of `open-sse/translator/formats/openai.js`.
#![forbid(unsafe_code)]

use nr_xlate_consts::{CLAUDE_BLOCK, OPENAI_BLOCK, ROLE, VALID_OPENAI_CONTENT_TYPES};
use serde_json::{Map, Value, json};

fn prop(v: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(v, key)
}

fn truthy(v: &Value) -> bool {
    nr_jsw::truthy(v)
}

fn strip_block(block: &Value, keep_cache: bool) -> Value {
    let mut out = match block {
        Value::Object(o) => o.clone(),
        _ => Map::new(),
    };
    out.shift_remove("signature");
    let cache = out.shift_remove("cache_control");
    if keep_cache && cache.as_ref().is_some_and(truthy) {
        out.insert("cache_control".into(), cache.unwrap_or(Value::Null));
    }
    Value::Object(out)
}

fn normalize_tool(tool: Value) -> Vec<Value> {
    let typ = prop(&tool, "type");
    if typ.as_str() == Some(OPENAI_BLOCK::FUNCTION)
        && !nr_jsw::is_undefined(&prop(&tool, "function"))
    {
        return vec![tool];
    }
    let name = prop(&tool, "name");
    let input_schema = prop(&tool, "input_schema");
    let description = prop(&tool, "description");
    if truthy(&name) && (truthy(&input_schema) || truthy(&description)) {
        let parameters = if truthy(&input_schema) {
            input_schema
        } else {
            json!({"type":"object", "properties":{}})
        };
        return vec![json!({"type": OPENAI_BLOCK::FUNCTION, "function": {
            "name": name, "description": if truthy(&description) { nr_jsw::to_string(&description) } else { "".into() }, "parameters": parameters
        }})];
    }
    let declarations = prop(&tool, "functionDeclarations");
    if let Value::Array(items) = declarations {
        return items.into_iter().map(|fnv| {
            let d = prop(&fnv, "description");
            json!({"type": OPENAI_BLOCK::FUNCTION, "function": {
                "name": prop(&fnv, "name"), "description": if truthy(&d) { nr_jsw::to_string(&d) } else { "".into() },
                "parameters": if truthy(&prop(&fnv, "parameters")) { prop(&fnv, "parameters") } else { json!({"type":"object", "properties":{}}) }
            }})
        }).collect();
    }
    vec![tool]
}

// file.js:10-132
pub fn filter_to_open_ai_format(
    body: &mut serde_json::Value,
    opts: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    if body.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'messages')".into());
    }
    let messages = prop(body, "messages");
    if !matches!(messages, Value::Array(_)) {
        return Ok(body.clone());
    }
    let opts = opts.unwrap_or_else(|| json!({}));
    let keep_cache = truthy(&prop(&opts, "preserveCacheControl"));
    let mut mapped = Vec::new();
    for original in messages.as_array().cloned().unwrap_or_default() {
        let mut msg = original;
        #[expect(
            clippy::collapsible_if,
            reason = "preserve the source's role normalization guard"
        )]
        if prop(&msg, "role").as_str() == Some(ROLE::DEVELOPER) {
            if let Value::Object(ref mut o) = msg {
                o.insert("role".into(), Value::String(ROLE::SYSTEM.into()));
            }
        }
        let role = prop(&msg, "role");
        if role.as_str() == Some(ROLE::TOOL)
            || (role.as_str() == Some(ROLE::ASSISTANT) && truthy(&prop(&msg, "tool_calls")))
        {
            mapped.push(msg);
            continue;
        }
        let content = prop(&msg, "content");
        if content.is_string() {
            mapped.push(msg);
            continue;
        }
        if let Value::Array(blocks) = content {
            let mut filtered = Vec::new();
            for block in blocks {
                let typ = prop(&block, "type");
                if typ.as_str() == Some(CLAUDE_BLOCK::THINKING)
                    || typ.as_str() == Some(CLAUDE_BLOCK::REDACTED_THINKING)
                {
                    continue;
                }
                if typ
                    .as_str()
                    .is_some_and(|x| VALID_OPENAI_CONTENT_TYPES.contains(&x))
                    || typ.as_str() == Some(CLAUDE_BLOCK::TOOL_RESULT)
                {
                    filtered.push(strip_block(&block, keep_cache));
                }
            }
            if filtered.is_empty() {
                filtered.push(json!({"type": OPENAI_BLOCK::TEXT, "text":""}));
            }
            if let Value::Object(ref mut o) = msg {
                o.insert("content".into(), Value::Array(filtered));
            }
        }
        mapped.push(msg);
    }
    mapped.retain(|msg| {
        let role = prop(msg, "role");
        if role.as_str() == Some(ROLE::TOOL)
            || (role.as_str() == Some(ROLE::ASSISTANT) && truthy(&prop(msg, "tool_calls")))
        {
            return true;
        }
        let content = prop(msg, "content");
        if let Some(s) = content.as_str() {
            return !s.trim().is_empty();
        }
        if let Value::Array(items) = content {
            return items.iter().any(|b| {
                prop(b, "type").as_str() != Some(OPENAI_BLOCK::TEXT)
                    || truthy(&Value::String(
                        prop(b, "text").as_str().unwrap_or("").trim().into(),
                    ))
            });
        }
        true
    });
    let tools = prop(body, "tools");
    let choice = prop(body, "tool_choice");
    if let Value::Object(o) = body {
        o.insert("messages".into(), Value::Array(mapped));
        if let Value::Array(items) = tools {
            if items.is_empty() {
                o.shift_remove("tools");
            } else {
                o.insert(
                    "tools".into(),
                    Value::Array(items.into_iter().flat_map(normalize_tool).collect()),
                );
            }
        }
        if let Value::Object(c) = choice {
            match prop(&Value::Object(c.clone()), "type").as_str() {
                Some("auto") => {
                    o.insert("tool_choice".into(), Value::String("auto".into()));
                }
                Some("any") => {
                    o.insert("tool_choice".into(), Value::String("required".into()));
                }
                Some("tool") if truthy(&prop(&Value::Object(c.clone()), "name")) => {
                    o.insert(
                        "tool_choice".into(),
                        json!({"type":OPENAI_BLOCK::FUNCTION,"function":{"name":prop(&Value::Object(c), "name")}}),
                    );
                }
                _ => {}
            }
        }
        return Ok(Value::Object(o.clone()));
    }
    Ok(body.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_thinking() {
        let mut v = json!({"messages":[{"role":"user","content":[{"type":"thinking"}]}]});
        let r = filter_to_open_ai_format(&mut v, None).expect("result");
        assert!(r["messages"].as_array().is_some_and(Vec::is_empty));
    }
    #[test]
    fn normalizes_developer() {
        let mut v = json!({"messages":[{"role":"developer","content":"x"}]});
        let r = filter_to_open_ai_format(&mut v, None).expect("result");
        assert_eq!(r["messages"][0]["role"], "system");
    }
    #[test]
    fn removes_empty_tools() {
        let mut v = json!({"messages":[],"tools":[]});
        let r = filter_to_open_ai_format(&mut v, None).expect("result");
        assert!(r.get("tools").is_none());
    }
}
