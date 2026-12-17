use serde_json::{Map, Value, json};

pub fn undefined() -> Value {
    json!({"$undefined": true})
}
pub fn is_undefined(v: &Value) -> bool {
    v == &undefined()
}
pub fn prop<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|o| o.get(key))
}
pub fn string_prop<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    prop(v, key).and_then(Value::as_str)
}
pub fn array_prop<'a>(v: &'a Value, key: &str) -> Option<&'a Vec<Value>> {
    prop(v, key).and_then(Value::as_array)
}
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(x) => *x,
        Value::Number(x) => x.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Value::String(x) => !x.is_empty(),
        Value::Array(_) => true,
        Value::Object(_) => !is_undefined(v),
    }
}
pub fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(x) => x.to_string(),
        Value::Number(x) => x.to_string(),
        Value::String(x) => x.clone(),
        Value::Array(_) => "".into(),
        Value::Object(_) => "[object Object]".into(),
    }
}
pub fn content(delta: &Value) -> bool {
    if !matches!(delta, Value::Object(_) | Value::Array(_))
        || delta.is_null()
        || is_undefined(delta)
    {
        return false;
    }
    string_prop(delta, "content").is_some_and(|s| !s.is_empty())
        || array_prop(delta, "content").is_some_and(|a| !a.is_empty())
        || array_prop(delta, "tool_calls").is_some_and(|a| !a.is_empty())
        || string_prop(delta, "output_text").is_some_and(|s| !s.is_empty())
}
pub fn nonempty(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str).is_some_and(|s| !s.is_empty())
}
pub fn obj(content: bool, finish: Option<&str>) -> Value {
    let mut m = Map::new();
    m.insert("content".into(), Value::Bool(content));
    m.insert(
        "finishReason".into(),
        finish.map_or(Value::Null, |s| Value::String(s.into())),
    );
    Value::Object(m)
}
pub fn parse_sse(line: &str) -> Option<Value> {
    let line = line.trim_start();
    if line.is_empty() || !line.starts_with("data:") {
        return None;
    }
    let data = line.get(5..)?.trim();
    if data == "[DONE]" {
        return Some(json!({"done": true}));
    }
    serde_json::from_str(data).ok()
}
pub fn finish_claude(reason: &str) -> &'static str {
    match reason {
        "max_tokens" => "length",
        "tool_use" => "tool_calls",
        "refusal" => "content_filter",
        _ => "stop",
    }
}
