use nr_xlate_consts::{OPENAI_BLOCK, RESPONSES_ITEM};
use nr_xlate_shared::formats_responses_api::{
    clamp_responses_call_id, coerce_responses_arguments, coerce_responses_output,
    normalize_responses_input,
};
use serde_json::Value;

pub fn obj(items: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Object(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
/// `{ ...v }`.
pub fn spread(v: Value) -> Value {
    let indexed = |items: Vec<Value>| {
        let entries = items.into_iter().enumerate();
        Value::Object(entries.map(|(i, v)| (i.to_string(), v)).collect())
    };
    match v {
        Value::Object(_) => v,
        Value::Array(items) => indexed(items),
        Value::String(text) => indexed(text.chars().map(|c| c.to_string().into()).collect()),
        _ => obj([]),
    }
}
pub fn arr(items: Vec<Value>) -> Value {
    Value::Array(items)
}
pub fn prop(v: &Value, k: &str) -> Value {
    nr_jsw::get_undefined(v, k)
}
pub fn str_prop(v: &Value, k: &str) -> Option<String> {
    prop(v, k).as_str().map(str::to_owned)
}
pub fn truthy(v: &Value) -> bool {
    nr_jsw::truthy(v)
}
pub fn json_string(v: &Value) -> String {
    nr_jsw::stringify(v)
}
pub fn normalize_input(v: &Value) -> Option<Vec<Value>> {
    normalize_responses_input(v.clone())
        .ok()
        .flatten()?
        .as_array()
        .cloned()
}
pub fn text_of(v: Value) -> Option<String> {
    v.as_array().map(|a| {
        a.iter()
            .filter_map(|x| str_prop(x, "text"))
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    })
}
pub fn instructions(v: Value) -> String {
    if let Some(s) = v.as_str() {
        return s.into();
    }
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| str_prop(x, "text").or_else(|| str_prop(x, "content")))
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}
pub fn reasoning_item(msg: &Value) -> Option<Value> {
    let encrypted = str_prop(msg, "encrypted_content")
        .or_else(|| str_prop(msg, "reasoning_encrypted_content"))
        .or_else(|| str_prop(&prop(msg, "reasoning"), "encrypted_content"))
        .unwrap_or_default();
    let summary = str_prop(msg, "reasoning_content")
        .or_else(|| {
            msg.get("reasoning")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| {
            msg.get("reasoning_details")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| str_prop(v, "text").or_else(|| str_prop(v, "content")))
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n")
                })
        })
        .unwrap_or_default();
    if encrypted.is_empty() && summary.trim().is_empty() {
        return None;
    }
    let mut x = obj([("type", Value::String(RESPONSES_ITEM::REASONING.into()))]);
    if !summary.is_empty() {
        x["summary"] = arr(vec![obj([
            ("type", Value::String(RESPONSES_ITEM::SUMMARY_TEXT.into())),
            ("text", Value::String(summary)),
        ])]);
    }
    if !encrypted.is_empty() {
        x["encrypted_content"] = Value::String(encrypted);
    }
    Some(x)
}
pub fn clamp(v: Value) -> Value {
    clamp_responses_call_id(v).unwrap_or(Value::Null)
}
pub fn coerce_args(v: Value) -> Value {
    coerce_responses_arguments(v).unwrap_or(Value::String("{}".into()))
}
pub fn coerce_output(v: Value) -> Value {
    coerce_responses_output(v).unwrap_or(Value::String(String::new()))
}
pub fn tool_to_responses(t: &Value) -> Option<Value> {
    if t.get("type").and_then(Value::as_str) != Some(OPENAI_BLOCK::FUNCTION) {
        return Some(t.clone());
    }
    let f = prop(t, "function");
    let n = str_prop(&f, "name")?
        .trim()
        .chars()
        .take(128)
        .collect::<String>();
    if n.is_empty() {
        return None;
    }
    Some(obj([
        ("type", Value::String(OPENAI_BLOCK::FUNCTION.into())),
        ("name", Value::String(n)),
        (
            "description",
            Value::String(str_prop(&f, "description").unwrap_or_default()),
        ),
        ("parameters", normalize_params(prop(&f, "parameters"))),
        ("strict", prop(&f, "strict")),
    ]))
}

pub fn format_hint(t: &Value) -> String {
    let format = prop(t, "format");
    let syntax = str_prop(&format, "syntax");
    let definition = str_prop(&format, "definition");
    [syntax, definition]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn custom_description(t: &Value) -> String {
    let description = str_prop(t, "description").unwrap_or_default();
    let hint = format_hint(t);
    [description, hint]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn custom_arguments(v: Value) -> Value {
    if v.is_string() {
        return obj([("input", v)]);
    }
    obj([("input", Value::String(json_string(&v)))])
}

pub fn custom_parameters() -> Value {
    obj([
        ("type", Value::String("object".into())),
        (
            "properties",
            obj([(
                "input",
                obj([
                    ("type", Value::String("string".into())),
                    (
                        "description",
                        Value::String("Raw freeform input for this custom tool".into()),
                    ),
                ]),
            )]),
        ),
        ("required", arr(vec![Value::String("input".into())])),
        ("additionalProperties", Value::Bool(false)),
    ])
}
pub fn normalize_params(v: Value) -> Value {
    if v.is_null() || nr_jsw::is_undefined(&v) {
        return obj([
            ("type", Value::String("object".into())),
            ("properties", obj([])),
        ]);
    }
    if v.get("type").and_then(Value::as_str) == Some("object") && !v.get("properties").is_some() {
        let mut m = v.as_object().cloned().unwrap_or_default();
        m.insert("properties".into(), obj([]));
        return Value::Object(m);
    }
    v
}
pub fn function_tool(n: String, t: Value) -> Value {
    obj([
        ("type", Value::String(OPENAI_BLOCK::FUNCTION.into())),
        (
            "function",
            obj([
                ("name", Value::String(n)),
                (
                    "description",
                    Value::String(str_prop(&t, "description").unwrap_or_default()),
                ),
                ("parameters", normalize_params(prop(&t, "parameters"))),
                ("strict", prop(&t, "strict")),
            ]),
        ),
    ])
}
pub fn custom_tool(n: String, t: Value) -> Value {
    obj([
        ("type", Value::String(OPENAI_BLOCK::FUNCTION.into())),
        (
            "function",
            obj([
                ("name", Value::String(n)),
                ("description", Value::String(custom_description(&t))),
                ("parameters", custom_parameters()),
            ]),
        ),
    ])
}
