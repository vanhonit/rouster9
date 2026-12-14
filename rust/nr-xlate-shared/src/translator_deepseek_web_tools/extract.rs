use super::tokens::{as_string, build_args_from_parameters, get_xml_child, parse_json};
use nr_jsw::stringify;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

// file.js:330-365
pub fn salvage_leading_json_object(text: &str) -> Option<String> {
    let (start, _) = text.char_indices().find(|(_, c)| *c == '{')?;
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (i, ch) in text[start..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                let end = start + i + ch.len_utf8();
                return Some(text[start..end].to_owned());
            }
        }
    }
    None
}

pub struct ExtractedCall {
    pub name: String,
    pub arguments: String,
}

// file.js:367-479
pub fn extract_call(
    tag_name: &str,
    inner_raw: &str,
    requested: &Value,
    schema_map: &BTreeMap<String, Vec<String>>,
) -> Result<Option<ExtractedCall>, String> {
    let inner = inner_raw.trim();
    let name_child = get_xml_child(inner, "name");
    let args_child =
        get_xml_child(inner, "arguments").or_else(|| get_xml_child(inner, "parameters"));
    let param_obj = if args_child.is_some() {
        None
    } else {
        build_args_from_parameters(inner)
    };
    let has_children = name_child.is_some() || args_child.is_some() || param_obj.is_some();
    let mut parsed = if has_children {
        None
    } else {
        parse_json(inner)
    };
    if parsed.is_none() && !has_children {
        parsed = salvage_leading_json_object(inner).and_then(|s| parse_json(&s));
    }
    let json_name = parsed
        .as_ref()
        .and_then(|v| as_string(v.get("name")).or_else(|| as_string(v.get("type"))));
    let resolve = |value: Option<String>| -> Result<Option<String>, String> {
        value.map_or(Ok(None), |v| {
            let r = crate::translator_web_tools::resolve_requested_tool_name(
                Value::String(v),
                requested.clone(),
            )?;
            Ok(r.as_str().map(str::to_owned))
        })
    };
    let child_resolved = resolve(name_child.clone())?;
    let json_resolved = resolve(json_name.clone())?;
    let tag_resolved = resolve((!tag_name.is_empty()).then(|| tag_name.to_owned()))?;
    let mut name = None;
    let mut from_tag = false;
    for (candidate, is_tag) in [
        (child_resolved, false),
        (json_resolved, false),
        (tag_resolved, true),
        (name_child, false),
        (json_name, false),
        ((!tag_name.is_empty()).then(|| tag_name.to_owned()), true),
    ] {
        if name.is_none() && candidate.is_some() {
            name = candidate;
            from_tag = is_tag;
        }
    }
    if name.is_none()
        && tag_name.is_empty()
        && parsed
            .as_ref()
            .and_then(|v| as_string(v.get("command")))
            .is_some()
    {
        let command = parsed.as_ref().and_then(|v| as_string(v.get("command")));
        name = resolve(command)?;
        from_tag = false;
    }
    if let Some(params) = param_obj.as_ref().filter(|_| name.is_none()) {
        let keys: Vec<_> = params
            .as_object()
            .map(|o| o.keys().collect())
            .unwrap_or_default();
        let candidates: Vec<_> = schema_map
            .iter()
            .filter_map(|(tool, allowed)| {
                (!allowed.is_empty() && keys.iter().all(|k| allowed.contains(*k))).then_some(tool)
            })
            .collect();
        if candidates.len() == 1 {
            name = Some(candidates[0].to_owned());
        }
    }
    let Some(name) = name else { return Ok(None) };
    let args = if let Some(raw) = args_child {
        parse_json(&raw).unwrap_or(Value::String(raw))
    } else if let Some(params) = param_obj {
        params
    } else if let Some(value) = parsed {
        if let Some(v) = value.get("arguments") {
            v.clone()
        } else if let Some(v) = value.get("params") {
            v.clone()
        } else if from_tag {
            value
        } else {
            let mut object = value.as_object().cloned().unwrap_or_default();
            for key in ["name", "type", "id", "command", "arguments", "params"] {
                object.shift_remove(key);
            }
            Value::Object(object)
        }
    } else {
        Value::Object(Map::new())
    };
    Ok(Some(ExtractedCall {
        name,
        arguments: stringify(&args),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translator_deepseek_web_tools::schema::build_schema_param_map;
    #[test]
    fn salvage_balanced() {
        assert_eq!(
            salvage_leading_json_object("x{\"a\":{}}bad"),
            Some("{\"a\":{}}".into())
        );
    }
    #[test]
    fn schema_map_is_usable() {
        let tools =
            serde_json::json!([{"function":{"name":"x","parameters":{"properties":{"a":{}}}}}]);
        assert_eq!(build_schema_param_map(&tools)["x"], vec!["a"]);
    }
}
