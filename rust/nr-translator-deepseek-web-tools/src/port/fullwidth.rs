use nr_jsw::stringify;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

static MARKER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<(?:｜｜DSML｜｜|\|DSML\|)").expect("literal regex"));
static INVOKE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r##"<(?:｜｜DSML｜｜|\|DSML\|)\s*invoke\s+name=[\"']([^\"']+)[\"']\"##,
        r##"s*>([\s\S]*?)</(?:｜｜DSML｜｜|\|DSML\|)\s*invoke\s*>"##,
    ))
    .expect("literal regex")
});
static PARAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r##"<(?:｜｜DSML｜｜|\|DSML\|)\s*parameter\s+name=[\"']([^\"']+)[\"'][^>]*>"##)
        .expect("literal regex")
});
static PARAM_END: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r##"</?(?:｜｜DSML｜｜|\|DSML\|)\s*parameter\s*>|</(?:｜｜DSML｜｜|\|DSML\|)\s*invoke\s*>"##)
        .expect("literal regex")
});
static CALLS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"</?(?:｜｜DSML｜｜|\|DSML\|)\s*calls\s*>").expect("literal regex")
});

fn parse_json(raw: &str) -> Option<Value> {
    nr_jsw::parse(raw)
}

fn args(body: &str) -> Map<String, Value> {
    let mut out = Map::new();
    let opens: Vec<_> = PARAM.captures_iter(body).collect();
    for (i, cap) in opens.iter().enumerate() {
        let Some(name) = cap.get(1) else { continue };
        let start = cap.get(0).map_or(0, |m| m.end());
        let next_open = opens.get(i + 1).and_then(|c| c.get(0)).map(|m| m.start());
        let next_end = PARAM_END.find(&body[start..]).map(|m| start + m.start());
        let end = next_open.or(next_end).unwrap_or(body.len());
        let raw = body[start..end].trim();
        out.insert(
            name.as_str().to_owned(),
            parse_json(raw).unwrap_or_else(|| json!(raw)),
        );
    }
    let fallback = match parse_json(body.trim()) {
        Some(Value::Object(obj)) => obj,
        _ => Map::new(),
    };
    if out.is_empty() {
        out = fallback;
    }
    out
}

pub fn parse_full_width_dsml_calls(
    text: &str,
    id_seed: &str,
    requested_tools: &Value,
) -> Result<Value, String> {
    if !MARKER.is_match(text) {
        return Ok(json!({"content":text,"toolCalls":null,"recognized":false}));
    }
    let requested =
        nr_xlate_shared::translator_web_tools::get_requested_tool_names(requested_tools.clone())?;
    let mut calls = Vec::new();
    let mut ranges = Vec::new();
    let mut saw = false;
    for cap in INVOKE.captures_iter(text) {
        saw = true;
        let Some(raw_name) = cap.get(1) else { continue };
        let name = nr_xlate_shared::translator_web_tools::resolve_requested_tool_name(
            json!(raw_name.as_str()),
            requested.clone(),
        )?;
        if name.is_null() {
            continue;
        }
        let Some(name) = name.as_str() else { continue };
        let values = args(cap.get(2).map_or("", |v| v.as_str()));
        if !nr_xlate_shared::translator_deepseek_web_tool_binding::validate_tool_arguments(
            requested_tools.clone(),
            json!(name),
            Value::Object(values.clone()),
        )?
        .as_bool()
        .unwrap_or(false)
        {
            continue;
        }
        let id = format!("{id_seed}_{}", calls.len());
        calls.push(json!({
            "id": id,
            "type": "function",
            "function": {"name": name, "arguments": stringify(&Value::Object(values))},
        }));
        if let Some(m) = cap.get(0) {
            ranges.push((m.start(), m.end()));
        }
    }
    if !saw || calls.is_empty() {
        return Ok(json!({"content":text,"toolCalls":null,"recognized":saw}));
    }
    for m in CALLS.find_iter(text) {
        ranges.push((m.start(), m.end()));
    }
    let rv: Vec<Value> = ranges
        .into_iter()
        .map(|(start, end)| json!({"start":start,"end":end}))
        .collect();
    let content = nr_xlate_shared::translator_web_tools::strip_ranges(json!(text), json!(rv))?;
    Ok(json!({"content":content,"toolCalls":calls,"recognized":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_parameters() {
        // (the marks are full-width: three bytes each, so the literal is written in two pieces)
        let text = concat!(
            "<｜｜DSML｜｜invoke name=\"add\"> <｜｜DSML｜｜parameter name=\"a\">2",
            "<｜｜DSML｜｜parameter> </｜｜DSML｜｜invoke>"
        );
        let out = parse_full_width_dsml_calls(text, "call", &json!([])).unwrap();
        assert_eq!(out["recognized"], true);
    }
}
