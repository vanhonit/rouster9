//! file.js:669-795
use super::dsml::call_arguments;
use super::tokens::get_attr;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?:<\|tool_call_begin\|>|<｜tool▁call▁begin｜>)[\s\n]*([^<\s]+)",
        r"[\s\n]*(?:<\|tool_call_argument_begin\|>|<｜tool▁call▁argument▁",
        r"begin｜>)([\s\S]*?)(?:<\|tool_call_argument_end\|>|<｜tool▁call▁",
        r"argument▁end｜>)[\s\n]*(?:<\|tool_call_end\|>|<｜tool▁call▁en",
        r"d｜>)",
    ))
    .expect("literal regex")
});
static INVOKE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"<(?:(?:\|DSML\|)|(?:｜｜DSML｜｜))invoke\b([^>]*)>([\s\S]*?)</(?:",
        r"(?:\|DSML\|)|(?:｜｜DSML｜｜))invoke\s*>",
    ))
    .expect("literal regex")
});
static PARAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"<(?:(?:\|DSML\|)|(?:｜｜DSML｜｜))parameter\b([^>]*)>([\s\S]*?)(?",
        r":</(?:(?:\|DSML\|)|(?:｜｜DSML｜｜))parameter\s*>|<(?:(?:\|DSML\|",
        r")|(?:｜｜DSML｜｜))parameter\s*>)",
    ))
    .expect("literal regex")
});
static WRAPPER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"<(?:(?:\|DSML\|)|(?:｜｜DSML｜｜))calls\s*>[\s\S]*?</(?:(?:\|DSML",
        r"\|)|(?:｜｜DSML｜｜))calls\s*>",
    ))
    .expect("literal regex")
});

fn json_or_null(raw: &str) -> Option<Value> {
    nr_jsw::parse(raw)
}
fn resolved(name: &str, requested: &Value) -> Option<String> {
    nr_xlate_shared::translator_web_tools::resolve_requested_tool_name(
        json!(name),
        requested.clone(),
    )
    .ok()?
    .as_str()
    .map(str::to_owned)
}
fn normalize(mut args: Map<String, Value>, name: &str, tools: &Value) -> Map<String, Value> {
    let props = tools
        .as_array()
        .and_then(|xs| {
            xs.iter()
                .find(|t| t.pointer("/function/name").and_then(Value::as_str) == Some(name))
        })
        .and_then(|t| t.pointer("/function/parameters/properties"));
    if let Some(props) = props.and_then(Value::as_object) {
        for (k, v) in &mut args {
            if props
                .get(k)
                .and_then(|p| p.get("type"))
                .and_then(Value::as_str)
                == Some("string")
                && !v.is_string()
            {
                *v = Value::String(nr_jsw::stringify(v));
            }
        }
    }
    args
}

pub fn parse_native_deep_seek_calls(
    text: &str,
    id_seed: &str,
    tools: &Value,
) -> (Value, Vec<(usize, usize)>, bool) {
    let requested = nr_xlate_shared::translator_web_tools::get_requested_tool_names(tools.clone())
        .unwrap_or_else(|_| json!([]));
    let mut calls = Vec::new();
    let mut ranges = Vec::new();
    for c in TOKEN.captures_iter(text).chain(INVOKE.captures_iter(text)) {
        let Some(m) = c.get(0) else { continue };
        let (name, body) = if m.as_str().starts_with("<|tool") || m.as_str().starts_with("<｜tool")
        {
            (
                c.get(1).map_or("", |x| x.as_str()).to_owned(),
                c.get(2).map_or("", |x| x.as_str()),
            )
        } else {
            (
                c.get(1)
                    .and_then(|x| get_attr(x.as_str(), "name"))
                    .unwrap_or_default(),
                c.get(2).map_or("", |x| x.as_str()),
            )
        };
        let Some(name) = resolved(&name, &requested) else {
            continue;
        };
        let mut args = Map::new();
        for p in PARAM.captures_iter(body) {
            if let Some(k) = get_attr(p.get(1).map_or("", |x| x.as_str()), "name") {
                let raw = p.get(2).map_or("", |x| x.as_str()).trim();
                args.insert(
                    k,
                    json_or_null(raw).unwrap_or_else(|| Value::String(raw.into())),
                );
            }
        }
        if args.is_empty() && !body.trim().is_empty() {
            continue;
        }
        args = normalize(args, &name, tools);
        let id = format!("{id_seed}_{}", calls.len());
        calls.push(json!({
            "id": id,
            "type": "function",
            "function": {"name": name, "arguments": call_arguments(&args)},
        }));
        ranges.push((m.start(), m.end()));
    }
    for m in WRAPPER.find_iter(text) {
        if ranges.iter().any(|(s, e)| *s >= m.start() && *e <= m.end()) {
            ranges.push((m.start(), m.end()));
        }
    }
    let recognized = INVOKE.is_match(text)
        || TOKEN.is_match(text)
        || text.contains("DSML")
        || text.contains("<|tool_call_")
        || text.contains("<｜tool▁call▁");
    (
        json!({"content":text,"toolCalls":if calls.is_empty(){Value::Null}else{Value::Array(calls)}}),
        ranges,
        recognized,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_empty() {
        let (_, _, recognized) = parse_native_deep_seek_calls("x", "call", &json!([]));
        assert!(!recognized);
    }
}
