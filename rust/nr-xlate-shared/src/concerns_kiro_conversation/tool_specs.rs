// file.js:92
use nr_xlate_consts::config::{KIRO_TOOL_DESCRIPTION_MAX_LENGTH, KIRO_TOOL_NAME_MAX_LENGTH};
use serde_json::{Map, Value, json};
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        _ => nr_jsw::stringify(v),
    }
}
fn cp(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
fn clean(v: Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.into_iter().map(clean).collect()),
        Value::Object(o) => Value::Object(
            o.into_iter()
                .filter(|(k, v)| {
                    k != "additionalProperties"
                        && !(k == "required" && v.as_array().is_some_and(|x| x.is_empty()))
                })
                .map(|(k, v)| (k, clean(v)))
                .collect(),
        ),
        x => x,
    }
}
fn schema(v: &Value) -> Value {
    let mut o = match v {
        Value::Object(x) => clean(Value::Object(x.clone()))
            .as_object()
            .cloned()
            .unwrap_or_default(),
        _ => Map::new(),
    };
    o.insert("type".into(), json!("object"));
    if !o.get("properties").is_some_and(Value::is_object) {
        o.insert("properties".into(), json!({}));
    }
    let props = o
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(Value::Array(a)) = o.get("required") {
        let mut out = Vec::new();
        for x in a.iter().filter_map(Value::as_str) {
            if props.contains_key(x) && !out.iter().any(|y| y == x) {
                out.push(x.to_string());
            }
        }
        if out.is_empty() {
            o.shift_remove("required");
        } else {
            o.insert(
                "required".into(),
                Value::Array(out.into_iter().map(Value::String).collect()),
            );
        }
    }
    Value::Object(o)
}
pub fn normalize_kiro_tool_specs(tools: Value) -> Result<Value, String> {
    let mut specs = Vec::new();
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut used = Vec::new();
    if let Value::Array(arr) = tools {
        for (i, t) in arr.into_iter().enumerate() {
            let Some(o) = t.as_object() else { continue };
            let f = o.get("function").and_then(Value::as_object);
            let Some(raw) = f
                .and_then(|x| x.get("name"))
                .or_else(|| o.get("name"))
                .and_then(Value::as_str)
                .filter(|x| !x.trim().is_empty())
            else {
                continue;
            };
            if pairs.iter().any(|(x, _)| x == raw) {
                continue;
            }
            let mut name: String = raw
                .trim()
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            name = name.trim_matches('_').to_string();
            if name.is_empty() {
                name = format!("tool_{}", i + 1);
            }
            name = cp(&name, KIRO_TOOL_NAME_MAX_LENGTH as usize);
            let base = name.clone();
            let mut n = 2;
            while used.contains(&name) {
                let tail = format!("_{}", n);
                n += 1;
                name = format!(
                    "{}{}",
                    cp(&base, KIRO_TOOL_NAME_MAX_LENGTH as usize - tail.len()),
                    tail
                );
            }
            used.push(name.clone());
            pairs.push((raw.to_string(), name.clone()));
            let desc = f
                .and_then(|x| x.get("description"))
                .or_else(|| o.get("description"))
                .map(text)
                .unwrap_or_else(|| format!("Tool: {}", raw));
            let sv = f
                .and_then(|x| x.get("parameters"))
                .or_else(|| o.get("parameters"))
                .or_else(|| o.get("input_schema"))
                .unwrap_or(&Value::Null);
            specs.push(json!({"toolSpecification": {
                "name": name,
                "description": cp(&desc, KIRO_TOOL_DESCRIPTION_MAX_LENGTH as usize),
                "inputSchema": {"json": schema(sv)}
            }}));
        }
    }
    Ok(
        json!({"specs": specs, "nameMap": {"$map": pairs.into_iter().map(|(a,b)| json!([a,b])).collect::<Vec<_>>()}}),
    )
}

#[cfg(test)]
mod order_tests {
    use super::normalize_kiro_tool_specs;
    use serde_json::json;

    #[test]
    fn a_deleted_key_keeps_the_order_of_the_others() {
        // `delete spec.required`: the keys after it stay in place (serde_json's `remove` moves
        // the last key into the freed place).
        let tools = json!([{ "name": "t", "input_schema": { "type": "object", "required": ["gone"],
            "properties": {}, "description": "d" } }]);
        let out = normalize_kiro_tool_specs(tools).unwrap();
        let schema = &out["specs"][0]["toolSpecification"]["inputSchema"]["json"];
        let keys: Vec<String> = schema.as_object().unwrap().keys().cloned().collect();
        let position = |key: &str| keys.iter().position(|k| k == key).unwrap();
        assert!(!keys.iter().any(|k| k == "required"), "{keys:?}");
        assert!(position("properties") < position("description"), "{keys:?}");
    }
}
