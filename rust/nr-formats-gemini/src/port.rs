//! Rust port of `open-sse/translator/formats/gemini.js`.
#![forbid(unsafe_code)]

mod pinned;
mod convert_open_ai_content_to_parts {
    use serde_json::{Value, json};
    #[expect(clippy::collapsible_if, reason = "preserve source branch structure")]
    pub fn run(content: Value) -> Result<Value, String> {
        let mut out = Vec::new();
        if let Value::String(s) = content {
            out.push(json!({"text": s}));
        } else if let Value::Array(items) = content {
            for item in items {
                let obj = match item.as_object() {
                    Some(x) => x,
                    None => continue,
                };
                let typ = obj.get("type").and_then(Value::as_str).unwrap_or("");
                if typ == nr_xlate_consts::OPENAI_BLOCK::TEXT {
                    if let Some(text) = obj.get("text") {
                        out.push(json!({"text": text}));
                    }
                } else if typ == nr_xlate_consts::OPENAI_BLOCK::IMAGE_URL {
                    let url = obj
                        .get("image_url")
                        .and_then(|x| x.get("url"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if let Some(rest) = url.strip_prefix("data:") {
                        if let Some((mime, data)) = rest.split_once(',') {
                            out.push(json!({"inlineData":{"mime_type":mime.split(';').next().unwrap_or(""),"data":data}}));
                        }
                    } else if url.starts_with("http://") || url.starts_with("https://") {
                        let path = url::Url::parse(url)
                            .ok()
                            .map(|u| u.path().to_ascii_lowercase())
                            .unwrap_or_default();
                        let mime = if path.ends_with(".jpg") || path.ends_with(".jpeg") {
                            "image/jpeg"
                        } else if path.ends_with(".webp") {
                            "image/webp"
                        } else if path.ends_with(".gif") {
                            "image/gif"
                        } else if path.ends_with(".bmp") {
                            "image/bmp"
                        } else {
                            nr_xlate_consts::DEFAULT_IMAGE_MIME
                        };
                        out.push(json!({"fileData":{"fileUri":url,"mimeType":mime}}));
                    }
                } else if typ == nr_xlate_consts::OPENAI_BLOCK::INPUT_AUDIO {
                    if let Some(data) = obj.get("input_audio").and_then(|x| x.get("data")) {
                        let format = obj
                            .get("input_audio")
                            .and_then(|x| x.get("format"))
                            .and_then(Value::as_str)
                            .unwrap_or("wav");
                        let mime = if format == "mp3" {
                            "audio/mpeg".to_owned()
                        } else {
                            format!("audio/{format}")
                        };
                        out.push(json!({"inlineData":{"mime_type":mime,"data":data}}));
                    }
                } else if typ == nr_xlate_consts::OPENAI_BLOCK::AUDIO_URL {
                    let url = obj
                        .get("audio_url")
                        .and_then(|x| x.get("url"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if let Some(rest) = url.strip_prefix("data:") {
                        if let Some((mime, data)) = rest.split_once(',') {
                            out.push(json!({"inlineData":{"mime_type":mime.split(';').next().unwrap_or(""),"data":data}}));
                        }
                    }
                } else if typ == nr_xlate_consts::OPENAI_BLOCK::FILE {
                    let url = obj
                        .get("file")
                        .and_then(|x| x.get("file_data"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if let Some(rest) = url.strip_prefix("data:") {
                        if let Some((mime, data)) = rest.split_once(',') {
                            out.push(json!({"inlineData":{"mime_type":mime.split(';').next().unwrap_or(""),"data":data}}));
                        }
                    }
                }
            }
        }
        Ok(Value::Array(out))
    }
}
mod extract_text_content {
    use serde_json::Value;
    pub fn run(content: Value, separator: Option<String>) -> Result<Value, String> {
        if let Value::String(s) = content {
            return Ok(Value::String(s));
        }
        if let Value::Array(items) = content {
            let sep = separator.unwrap_or_default();
            let texts = items
                .iter()
                .filter(|x| {
                    x.get("type").and_then(Value::as_str)
                        == Some(nr_xlate_consts::OPENAI_BLOCK::TEXT)
                })
                .filter_map(|x| x.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>();
            return Ok(Value::String(texts.join(&sep)));
        }
        Ok(Value::String(String::new()))
    }
}
mod try_parse_json {
    use serde_json::Value;
    pub fn run(value: Value) -> Result<Value, String> {
        nr_xlate_shared::concerns_json::safe_parse_json(value, Value::Null)
    }
}
mod schema {
    use serde_json::{Map, Value};
    fn object(v: &Value) -> bool {
        matches!(v, Value::Object(_))
    }
    fn children(o: &mut Map<String, Value>, f: fn(&mut Value)) {
        if let Some(Value::Object(p)) = o.get_mut("properties") {
            for v in p.values_mut() {
                f(v)
            }
        }
        if let Some(v) = o.get_mut("items") {
            f(v)
        }
        for k in ["allOf", "anyOf", "oneOf", "prefixItems"] {
            if let Some(Value::Array(a)) = o.get_mut(k) {
                for v in a {
                    f(v)
                }
            }
        }
    }
    fn merge(v: &mut Value) {
        let Some(o) = v.as_object_mut() else { return };
        if let Some(Value::Array(items)) = o.shift_remove("allOf") {
            let mut props = Map::new();
            let mut req = Vec::new();
            for x in items {
                if let Some(x) = x.as_object() {
                    if let Some(Value::Object(p)) = x.get("properties") {
                        props.extend(p.clone())
                    }
                    if let Some(Value::Array(r)) = x.get("required") {
                        for n in r {
                            if !req.contains(n) {
                                req.push(n.clone())
                            }
                        }
                    }
                }
            }
            if !props.is_empty() {
                if let Some(Value::Object(p)) = o.get_mut("properties") {
                    p.extend(props)
                } else {
                    o.insert("properties".into(), Value::Object(props));
                }
            }
            if !req.is_empty() {
                o.insert("required".into(), Value::Array(req));
            }
        }
        children(o, merge);
    }
    #[expect(clippy::collapsible_if, reason = "preserve source branch structure")]
    fn flatten(v: &mut Value) {
        let Some(o) = v.as_object_mut() else { return };
        for k in ["anyOf", "oneOf"] {
            if let Some(Value::Array(a)) = o.shift_remove(k) {
                let valid: Vec<&Value> = a
                    .iter()
                    .filter(|x| x.get("type").and_then(Value::as_str) != Some("null"))
                    .collect();
                let best = valid.iter().max_by_key(|x| {
                    if x.get("type").and_then(Value::as_str) == Some("object")
                        || x.get("properties").is_some()
                    {
                        3
                    } else if x.get("type").and_then(Value::as_str) == Some("array")
                        || x.get("items").is_some()
                    {
                        2
                    } else {
                        1
                    }
                });
                if let Some(best) = best {
                    if let Some(b) = best.as_object() {
                        for (k, v) in b {
                            if k != "__proto__" {
                                o.insert(k.clone(), v.clone());
                            }
                        }
                    }
                }
            }
        }
        if let Some(Value::Array(a)) = o.get_mut("type") {
            let n: Vec<Value> = a
                .iter()
                .filter(|x| x.as_str() != Some("null"))
                .cloned()
                .collect();
            let chosen = if o.get("properties").is_some() {
                "object"
            } else if o
                .get("items")
                .is_some_and(|x| x.as_object().is_some_and(|item| !item.is_empty()))
            {
                "array"
            } else if n.iter().any(|x| x.as_str() == Some("string")) {
                "string"
            } else if n.iter().any(|x| x.as_str() == Some("number")) {
                "number"
            } else if n.iter().any(|x| x.as_str() == Some("integer")) {
                "integer"
            } else if n.iter().any(|x| x.as_str() == Some("boolean")) {
                "boolean"
            } else {
                n.iter().find_map(Value::as_str).unwrap_or("string")
            };
            o.insert("type".into(), Value::String(chosen.to_owned()));
        }
        children(o, flatten);
    }
    #[expect(clippy::collapsible_if, reason = "preserve source branch structure")]
    fn prefix(v: &mut Value) {
        let Some(o) = v.as_object_mut() else { return };
        if let Some(Value::Array(a)) = o.shift_remove("prefixItems") {
            if !o.contains_key("items") {
                if a.len() == 1 {
                    o.insert("items".into(), a[0].clone());
                } else if !a.is_empty() {
                    o.insert(
                        "items".into(),
                        Value::Object(Map::from_iter([(String::from("anyOf"), Value::Array(a))])),
                    );
                }
            }
        }
        children(o, prefix)
    }
    fn finalize(v: &mut Value) {
        let Some(o) = v.as_object_mut() else { return };
        let typ = o
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let typ = if ["string", "number", "integer", "boolean", "object", "array"]
            .contains(&typ.as_str())
        {
            typ
        } else if object(o.get("properties").unwrap_or(&Value::Null)) {
            "object".into()
        } else if object(o.get("items").unwrap_or(&Value::Null)) {
            "array".into()
        } else if o.get("description").is_some() {
            "string".into()
        } else {
            "object".into()
        };
        o.insert("type".into(), Value::String(typ.clone()));
        let allowed = [
            "type",
            "description",
            "enum",
            "items",
            "properties",
            "required",
            "nullable",
            "minimum",
            "maximum",
            "pattern",
            "propertyOrdering",
        ];
        o.retain(|k, _| allowed.contains(&k.as_str()));
        if typ == "array" {
            if !o.get("items").is_some_and(object) {
                o.insert("items".into(), serde_json::json!({"type":"string"}));
            }
            if let Some(x) = o.get_mut("items") {
                if x.as_object().is_some_and(|item| item.is_empty()) {
                    *x = serde_json::json!({"type":"string"});
                } else {
                    finalize(x);
                }
            }
        } else {
            o.shift_remove("items");
        }
        if typ == "object" {
            let empty = !o
                .get("properties")
                .is_some_and(|x| x.as_object().is_some_and(|p| !p.is_empty()));
            if empty {
                o.insert(
                    "properties".into(),
                    serde_json::json!({
                        "reason": {
                            "type": "string",
                            "description": "Brief explanation of why you are calling this tool"
                        }
                    }),
                );
                o.insert("required".into(), serde_json::json!(["reason"]));
            }
            if let Some(Value::Object(p)) = o.get_mut("properties") {
                for x in p.values_mut() {
                    if x.is_object() {
                        finalize(x)
                    } else {
                        *x = serde_json::json!({"type":"string"})
                    }
                }
            }
            let property_names: std::collections::HashSet<String> = o
                .get("properties")
                .and_then(Value::as_object)
                .map(|p| p.keys().cloned().collect())
                .unwrap_or_default();
            if let Some(Value::Array(required)) = o.get_mut("required") {
                let mut seen = std::collections::HashSet::new();
                required.retain(|name| {
                    name.as_str().is_some_and(|name| {
                        property_names.contains(name) && seen.insert(name.to_owned())
                    })
                });
                if required.is_empty() {
                    o.shift_remove("required");
                }
            } else {
                o.shift_remove("required");
            }
        } else {
            o.shift_remove("properties");
            o.shift_remove("required");
            o.shift_remove("propertyOrdering");
        }
    }
    pub fn run(schema: &mut Value) -> Result<Value, String> {
        if schema.is_object() {
            merge(schema);
            prefix(schema);
            flatten(schema);
            finalize(schema);
        }
        Ok(schema.clone())
    }
}
mod sanitize {
    use serde_json::Value;
    pub fn run(v: Value) -> Result<Value, String> {
        match v {
            Value::Array(a) => Ok(Value::Array(
                a.into_iter()
                    .map(|x| run(x).unwrap_or(Value::Null))
                    .collect(),
            )),
            Value::Object(o) => Ok(Value::Object(
                o.into_iter()
                    .map(|(k, v)| {
                        (
                            if k == "$ref" { "_ref".into() } else { k },
                            run(v).unwrap_or(Value::Null),
                        )
                    })
                    .collect(),
            )),
            x => Ok(x),
        }
    }
}
mod normalize {
    use serde_json::{Value, json};
    fn san(v: &Value) -> Value {
        super::sanitize::run(v.clone()).unwrap_or_else(|_| v.clone())
    }
    pub fn run(contents: Value, model: Option<Value>) -> Result<Value, String> {
        let fr = nr_xlate_shared::catalog::capabilities::is_gemini_4_model(
            model.as_ref().and_then(Value::as_str),
        );
        let mut out: Vec<Value> = Vec::new();
        let cs = match contents {
            Value::Array(cs) => cs,
            Value::Null => Vec::new(),
            Value::Object(value) if !nr_jsw::is_undefined(&Value::Object(value.clone())) => {
                return Err("TypeError: (contents || []) is not iterable".into());
            }
            Value::Bool(true) => {
                return Err("TypeError: (contents || []) is not iterable".into());
            }
            _ => Vec::new(),
        };
        if let Value::Array(cs) = Value::Array(cs) {
            for c in cs {
                let Some(o) = c.as_object() else { continue };
                let Some(role) = o.get("role").and_then(Value::as_str) else {
                    continue;
                };
                let Some(parts) = o.get("parts").and_then(Value::as_array) else {
                    continue;
                };
                let ps: Vec<Value> = parts
                    .iter()
                    .filter(|p| p.as_object().is_some_and(|x| !x.is_empty()))
                    .map(san)
                    .collect();
                if ps.is_empty() {
                    continue;
                }
                let same_role = out
                    .last()
                    .and_then(|x| x.get("role"))
                    .and_then(Value::as_str)
                    == Some(role);
                if same_role {
                    // INFALLIBLE: every entry of `out` was built by the push below, with an array
                    // under "parts", so the merge always finds it.
                    if let Some(parts) = out
                        .last_mut()
                        .and_then(|entry| entry.get_mut("parts"))
                        .and_then(Value::as_array_mut)
                    {
                        parts.extend(ps);
                    }
                } else {
                    out.push(json!({"role": role, "parts": ps}))
                }
            }
        }
        if !out.is_empty() && out[0]["role"] != "user" {
            out.insert(0, json!({"role":"user","parts":[{"text":"..."}]}));
        }
        if out
            .last()
            .and_then(|x| x.get("role"))
            .and_then(Value::as_str)
            == Some("model")
        {
            let calls: Vec<Value> = out
                .last()
                .and_then(|v| v.get("parts"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|p| p.get("functionCall"))
                .map(|call| {
                    let name = call.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let mut response = json!({"name": name, "response": {"result": "Continue."}});
                    if let Some(id) = call.get("id") {
                        response["id"] = id.clone();
                    }
                    json!({"functionResponse": response})
                })
                .collect();
            if calls.is_empty() {
                out.push(json!({"role":"user","parts":[{"text":"Continue."}]}));
            } else {
                out.push(json!({"role":"user","parts":calls}));
            }
        }
        let _ = fr;
        Ok(Value::Array(out))
    }
}

pub fn convert_open_ai_content_to_parts(
    content: serde_json::Value,
) -> Result<serde_json::Value, String> {
    convert_open_ai_content_to_parts::run(content)
}
pub fn extract_text_content(
    content: serde_json::Value,
    separator: Option<String>,
) -> Result<serde_json::Value, String> {
    extract_text_content::run(content, separator)
}
pub fn try_parse_json(str: serde_json::Value) -> Result<serde_json::Value, String> {
    try_parse_json::run(str)
}
pub fn clean_json_schema_for_antigravity(
    schema: &mut serde_json::Value,
) -> Result<serde_json::Value, String> {
    schema::run(schema)
}
pub fn sanitize_function_response_payload(
    value: serde_json::Value,
) -> Result<serde_json::Value, String> {
    sanitize::run(value)
}
pub fn normalize_gemini_contents(
    contents: serde_json::Value,
    model: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    normalize::run(contents, model)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_deleted_key_keeps_the_order_of_the_others() {
        // `delete schema.required` on a property's schema: the keys after it stay in place
        // (serde_json's `remove` moves the last key into the freed place).
        let mut schema = json!({"type":"object","properties":{"a":{"type":"object",
            "required":["gone"],"properties":{"b":{"type":"string"}},"description":"d"}}});
        let out = clean_json_schema_for_antigravity(&mut schema).unwrap();
        let out = &out["properties"]["a"];
        let keys: Vec<String> = out.as_object().unwrap().keys().cloned().collect();
        let position = |key: &str| keys.iter().position(|k| k == key).unwrap();
        assert!(!keys.iter().any(|k| k == "required"), "{keys:?}");
        assert!(
            position("type") < position("properties")
                && position("properties") < position("description"),
            "{keys:?}"
        );
    }
    use serde_json::json;
    #[test]
    fn convert() {
        assert_eq!(
            convert_open_ai_content_to_parts(json!("x")).unwrap(),
            json!([{"text":"x"}])
        )
    }
    #[test]
    fn extract() {
        assert_eq!(extract_text_content(json!("x"), None).unwrap(), json!("x"))
    }
    #[test]
    fn parse() {
        assert_eq!(try_parse_json(json!("{\"a\":1}")).unwrap(), json!({"a":1}))
    }
    #[test]
    fn schema() {
        assert_eq!(
            clean_json_schema_for_antigravity(&mut json!({})).unwrap()["type"],
            "object"
        )
    }
    #[test]
    fn sanitize() {
        assert_eq!(
            sanitize_function_response_payload(json!({"$ref":1})).unwrap(),
            json!({"_ref":1})
        )
    }
    #[test]
    fn normalize() {
        assert!(
            normalize_gemini_contents(json!([]), None)
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        )
    }
}
