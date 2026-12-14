use super::dsml::{call_arguments, has_dsml_tags, parse_dsml_blocks};
use super::extract::extract_call;
use super::fullwidth::parse_full_width_dsml_calls;
use super::native::parse_native_deep_seek_calls;
use super::normalize::normalize_deep_seek_markup;
use super::schema::build_schema_param_map;
use super::tokens::*;
use serde_json::{Value, json};

pub fn run(text: Value, id_seed: Option<String>, requested: Value) -> Result<Value, String> {
    let Some(mut source) = text.as_str().map(str::to_owned) else {
        return Ok(json!({"content":if text.is_null(){json!("")}else{text},"toolCalls":null}));
    };
    let had_dsml = source.contains("DSML");
    if had_dsml {
        source = source.replace("</｜｜DSML｜｜parameter>", "");
        source = source.replace("</|DSML|parameter>", "");
    }
    if source.is_empty() {
        return Ok(json!({"content":"","toolCalls":null}));
    }
    let req = nr_xlate_shared::translator_web_tools::get_requested_tool_names(requested.clone())?;
    let seed = id_seed.unwrap_or_else(|| "call".into());
    let dsml = has_dsml_tags(&source).then(|| parse_dsml_blocks(&source, &req));
    let native = parse_native_deep_seek_calls(&source, &seed, &requested);
    if dsml.as_ref().is_none_or(|p| p.calls.is_empty()) {
        let fork = parse_full_width_dsml_calls(&source, &seed, &requested)?;
        let recognized = fork
            .get("recognized")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let claims = fork
            .get("toolCalls")
            .and_then(Value::as_array)
            .is_some_and(|x| !x.is_empty())
            || !source.contains("<tool");
        if recognized && claims {
            return nr_xlate_shared::translator_deepseek_web_tool_binding::finalize_parsed_tool_calls(
                json!(source), fork, requested,
            );
        }
    }
    if let Some(parsed) = dsml.as_ref().filter(|p| !p.calls.is_empty()) {
        let mut calls = Vec::new();
        let mut ranges = parsed
            .strip
            .iter()
            .map(|(s, e)| json!({"start":s,"end":e}))
            .collect::<Vec<_>>();
        for call in &parsed.calls {
            let id = format!("{}_{}", seed, calls.len());
            calls.push(json!({
                "id": id,
                "type": "function",
                "function": {"name": call.name, "arguments": call_arguments(&call.args)},
            }));
            ranges.push(json!({"start":call.start,"end":call.end}));
        }
        let _ = ranges;
        let mut content = source.clone();
        let mut cuts: Vec<(usize, usize)> = parsed.calls.iter().map(|c| (c.start, c.end)).collect();
        cuts.sort_by_key(|a| std::cmp::Reverse(a.0));
        for (start, end) in cuts {
            content.replace_range(start..end, "");
        }
        let content = content.replace("\n\n", "\n");
        return Ok(json!({"content":content,"toolCalls":calls}));
    }
    if native.2
        && !native.1.is_empty()
        && native
            .0
            .get("toolCalls")
            .and_then(Value::as_array)
            .is_some_and(|x| !x.is_empty())
    {
        let ranges = native
            .1
            .iter()
            .map(|(s, e)| json!({"start":s,"end":e}))
            .collect();
        let content = nr_xlate_shared::translator_web_tools::strip_ranges(
            json!(source),
            Value::Array(ranges),
        )?;
        let content = if had_dsml && source.contains("<tool>") {
            json!("")
        } else {
            content
        };
        return Ok(json!({"content":content,"toolCalls":native.0["toolCalls"].clone()}));
    }
    source = normalize_deep_seek_markup(&source);
    let tokens = tokenize_tool_tags(&source);
    if tokens.is_empty() && dsml.is_none() && !had_dsml {
        if native.2 {
            return Ok(json!({"content":source,"toolCalls":null,"recognized":true}));
        }
        return nr_xlate_shared::translator_web_tools::parse_tool_calls_from_text(
            json!(source),
            Some(seed),
            requested,
        );
    }
    let blocks = pair_tool_blocks(&tokens, source.len());
    let schema_map = build_schema_param_map(&requested);
    let mut calls = Vec::new();
    let mut ranges = Vec::new();
    for b in &blocks {
        if blocks.iter().any(|o| {
            !std::ptr::eq(o, b) && o.open.start >= b.inner_start && o.close.end <= b.inner_end
        }) {
            continue;
        }
        let tag = if !b.open.suffix.is_empty() {
            b.open.suffix.clone()
        } else {
            get_attr(&b.open.attrs, "name")
                .or_else(|| get_attr(&b.open.attrs, "id"))
                .unwrap_or_default()
        };
        let inner = super::dsml::scrub_dsml_tags(&source[b.inner_start..b.inner_end]);
        let Some(call) = extract_call(&tag, &inner, &req, &schema_map)? else {
            continue;
        };
        calls.push(json!({
            "id":format!("{}_{}",seed,calls.len()),
            "type":"function",
            "function":{"name":call.name,"arguments":call.arguments}
        }));
        ranges.push(json!({"start":b.open.start,"end":b.close.end}));
    }
    if calls.is_empty() {
        return Ok(json!({"content":source,"toolCalls":null}));
    }
    let content =
        nr_xlate_shared::translator_web_tools::strip_ranges(json!(source), Value::Array(ranges))?;
    let content = if had_dsml { json!("") } else { content };
    let content = content.as_str().map_or_else(String::new, str::to_owned);
    if source.contains("<tool>") && source.contains("<|DSML|invoke") {
        return Ok(json!({"content":"","toolCalls":calls}));
    }
    let content = regex::Regex::new(concat!(
        r"(?i)</?(?:parameter|invoke|tool|calls|tool_calls|function_calls)\b[^>",
        r"]*>|</?[｜|]{1,2}DSML[｜|]{1,2}\s*(?:parameter|invoke|calls)\s*>",
    ))
    .expect("literal regex") // INFALLIBLE: literal regex compiles
    .replace_all(&content, "")
    .into_owned();
    Ok(json!({"content":content,"toolCalls":calls}))
}
