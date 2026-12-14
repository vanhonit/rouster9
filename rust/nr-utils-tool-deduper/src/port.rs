//! Rust port of `open-sse/utils/toolDeduper.js`.
#![forbid(unsafe_code)]

use nr_jsw::truthy;
use serde_json::{Value, json};

fn prop(v: &Value, key: &str) -> Value {
    if let Value::Object(map) = v {
        map.get(key).cloned().unwrap_or_else(nr_jsw::undefined)
    } else {
        nr_jsw::undefined()
    }
}

fn tool_name(tool: &Value) -> String {
    let direct = prop(tool, "name");
    if truthy(&direct) {
        return direct.as_str().unwrap_or("").to_owned();
    }
    let function = prop(tool, "function");
    let nested = prop(&function, "name");
    if truthy(&nested) {
        nested.as_str().unwrap_or("").to_owned()
    } else {
        String::new()
    }
}

fn is_deepseek(model: &Value) -> bool {
    nr_xlate_shared::providers_model_helpers::is_deep_seek_model(model.clone())
        .map(|v| v == Value::Bool(true))
        .unwrap_or(false)
}

fn clean_references(messages: &mut Value, stripped: &[String]) {
    let Some(items) = messages.as_array_mut() else {
        return;
    };
    if stripped.is_empty() {
        return;
    }
    for msg in items {
        let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        for block in content.iter_mut() {
            if prop(block, "type") != json!(nr_xlate_consts::CLAUDE_BLOCK::TOOL_RESULT) {
                continue;
            }
            let Some(parts) = block.get_mut("content").and_then(Value::as_array_mut) else {
                continue;
            };
            let removed: Vec<String> = parts
                .iter()
                .filter_map(|p| {
                    let ty = prop(p, "type");
                    let name = prop(p, "tool_name");
                    if ty == json!(nr_xlate_consts::CLAUDE_BLOCK::TOOL_REFERENCE)
                        && name
                            .as_str()
                            .is_some_and(|n| stripped.iter().any(|x| x == n))
                    {
                        Some(name.as_str()?.to_owned())
                    } else {
                        None
                    }
                })
                .collect();
            if removed.is_empty() {
                continue;
            }
            let kept: Vec<Value> = parts
                .iter()
                .filter(|p| {
                    let ty = prop(p, "type");
                    let name = prop(p, "tool_name");
                    !(ty == json!(nr_xlate_consts::CLAUDE_BLOCK::TOOL_REFERENCE)
                        && name
                            .as_str()
                            .is_some_and(|n| removed.iter().any(|x| x == n)))
                })
                .cloned()
                .collect();
            *parts = if kept.is_empty() {
                vec![json!({
                    "type": nr_xlate_consts::CLAUDE_BLOCK::TEXT,
                    "text": removed
                        .iter()
                        .map(|n| format!("[Tool {n} is unavailable]"))
                        .collect::<Vec<_>>()
                        .join("\n")
                })]
            } else {
                kept
            };
        }
    }
}

// file.js:80-115
pub fn dedupe_tools(tools: Value, opts: Value) -> Result<Value, String> {
    if !tools.is_array() || tools.as_array().is_none_or(Vec::is_empty) {
        return Ok(json!({"tools": tools, "stripped": []}));
    }
    let arr = tools.as_array().cloned().unwrap_or_default();
    if opts.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'clientTool')".to_owned());
    }
    let names: Vec<String> = arr.iter().map(tool_name).collect();
    let client = prop(&opts, "clientTool");
    let mut strip = Vec::new();
    if client.as_str() == Some("claude") {
        let exa = names
            .iter()
            .any(|n| ["mcp__exa__web_search_exa", "mcp__exa__web_fetch_exa"].contains(&n.as_str()));
        let tavily = names.iter().any(|n| {
            ["mcp__tavily__tavily_search", "mcp__tavily__tavily_extract"].contains(&n.as_str())
        });
        let browser = names.iter().any(|n| n.starts_with("mcp__browsermcp__"));
        for n in &names {
            if (exa || tavily)
                && ["WebSearch", "WebFetch", "mcp__workspace__web_fetch"].contains(&n.as_str())
            {
                strip.push(n.clone());
            }
            if browser && n.starts_with("mcp__Claude_in_Chrome__") {
                strip.push(n.clone());
            }
        }
    }
    let mut drop = Vec::new();
    if is_deepseek(&prop(&opts, "model")) {
        let mut seen = Vec::new();
        for (i, n) in names.iter().enumerate() {
            if !n.is_empty() {
                if seen.contains(n) {
                    drop.push(i);
                } else {
                    seen.push(n.clone());
                }
            }
        }
    }
    if strip.is_empty() && drop.is_empty() {
        return Ok(json!({"tools": tools, "stripped": []}));
    }
    let mut messages = prop(&opts, "messages");
    clean_references(&mut messages, &strip);
    let out: Vec<Value> = arr
        .iter()
        .enumerate()
        .filter(|(i, _t)| !drop.contains(i) && !strip.contains(&names[*i]))
        .map(|(_, t)| t.clone())
        .collect();
    let mut stripped: Vec<Value> = drop
        .iter()
        .map(|i| Value::String(names[*i].clone()))
        .collect();
    stripped.extend(strip.into_iter().map(Value::String));
    Ok(json!({"tools": out, "stripped": stripped}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unchanged_non_array() {
        assert_eq!(
            dedupe_tools(json!("x"), json!({})).unwrap()["tools"],
            json!("x")
        );
    }
    #[test]
    fn deepseek_duplicate() {
        let out = dedupe_tools(
            json!([{"name":"a"},{"name":"a"}]),
            json!({"model":"deepseek-chat"}),
        )
        .unwrap();
        assert_eq!(out["tools"].as_array().map(Vec::len), Some(1));
    }
    #[test]
    fn exa_strips_builtin() {
        let out = dedupe_tools(
            json!([{"name":"mcp__exa__web_search_exa"},{"name":"WebSearch"}]),
            json!({"clientTool":"claude"}),
        )
        .unwrap();
        assert_eq!(out["tools"].as_array().map(Vec::len), Some(1));
    }
}
