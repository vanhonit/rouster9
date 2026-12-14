//! Rust port of `open-sse/services/combo.js`.
#![forbid(unsafe_code)]

use serde_json::Value;
use std::cell::RefCell;

fn is_undefined(v: &Value) -> bool {
    crate::js::is_undefined(v)
}
fn prop(v: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(v, key)
}
fn truthy(v: &Value) -> bool {
    nr_jsw::truthy(v)
}
fn js_string(v: &Value) -> String {
    nr_jsw::to_string(v)
}
fn array(v: &Value) -> Option<&Vec<Value>> {
    v.as_array()
}
fn set_marker(items: Vec<Value>) -> Value {
    serde_json::json!({"$set": items})
}
fn iterable_items(v: &Value) -> Result<Option<Vec<Value>>, String> {
    if let Some(items) = v.as_array() {
        return Ok(Some(items.clone()));
    }
    if let Some(items) = v
        .as_object()
        .and_then(|o| o.get("$set"))
        .and_then(Value::as_array)
    {
        return Ok(Some(items.clone()));
    }
    if is_undefined(v) {
        return Ok(None);
    }
    Err("TypeError: required is not iterable".into())
}

const HARD_CAPS: [&str; 4] = ["vision", "pdf", "audioInput", "videoInput"];

/// file.js:87-105
pub fn reorder_by_capabilities(models: Value, required: Value) -> Result<Value, String> {
    let Some(items) = models.as_array() else {
        return Ok(models);
    };
    if items.len() <= 1
        || required.is_null()
        || is_undefined(&required)
        || matches!(required, Value::Bool(false))
        || required.as_str().is_some_and(str::is_empty)
        || required.as_f64().is_some_and(|n| n == 0.0)
    {
        return Ok(models);
    }
    let Some(req) = iterable_items(&required)? else {
        return Ok(models);
    };
    if req.is_empty() && required.as_object().is_some_and(|o| o.contains_key("$set")) {
        return Ok(models);
    }
    let hard: Vec<&str> = req
        .iter()
        .filter_map(Value::as_str)
        .filter(|x| HARD_CAPS.contains(x))
        .collect();
    let soft: Vec<&str> = req
        .iter()
        .filter_map(Value::as_str)
        .filter(|x| !HARD_CAPS.contains(x))
        .collect();
    let mut ranked: Vec<(usize, usize, Value)> = Vec::with_capacity(items.len());
    for (i, model) in items.iter().enumerate() {
        let Some(model_str) = model.as_str() else {
            return Err("TypeError: model.includes is not a function".into());
        };
        let (provider, name) = model_str
            .split_once('/')
            .map_or(("", Value::String(model_str.into())), |(p, m)| {
                (p, Value::String(m.into()))
            });
        let caps = nr_xlate_shared::providers_capabilities::get_capabilities_for_model(
            Value::String(provider.into()),
            name,
            None,
        )?;
        let tier = if hard.iter().any(|c| prop(&caps, c) != Value::Bool(true)) {
            2
        } else if soft.iter().all(|c| prop(&caps, c) == Value::Bool(true)) {
            0
        } else {
            1
        };
        ranked.push((tier, i, model.clone()));
    }
    ranked.sort_by_key(|(tier, i, _)| (*tier, *i));
    Ok(Value::Array(
        ranked.into_iter().map(|(_, _, v)| v).collect(),
    ))
}

fn trailing_user_items(v: &Value) -> Vec<Value> {
    let Some(items) = v.as_array() else {
        return Vec::new();
    };
    if items.is_empty() {
        return Vec::new();
    }
    let mut i = items.len();
    while i > 0 {
        let role = prop(&items[i - 1], "role");
        if matches!(role.as_str(), Some("assistant" | "model")) {
            break;
        }
        i -= 1;
    }
    items[i..].to_vec()
}
fn add_mime(required: &mut Vec<Value>, mime: &Value) {
    let Some(m) = mime.as_str() else {
        return;
    };
    let cap = if m.starts_with("image/") {
        Some("vision")
    } else if m == "application/pdf" {
        Some("pdf")
    } else if m.starts_with("audio/") {
        Some("audioInput")
    } else if m.starts_with("video/") {
        Some("videoInput")
    } else {
        None
    };
    if let Some(c) = cap
        && !required.iter().any(|x| x.as_str() == Some(c))
    {
        required.push(Value::String(c.into()));
    }
}
fn scan_block(b: &Value, out: &mut Vec<Value>) {
    if !b.is_object() {
        return;
    }
    let t = prop(b, "type");
    if matches!(t.as_str(), Some("image_url" | "image" | "input_image")) {
        add_mime(out, &Value::String("image/x".into()));
    }
    if matches!(t.as_str(), Some("input_audio" | "audio_url" | "audio")) {
        add_mime(out, &Value::String("audio/x".into()));
    }
    if matches!(t.as_str(), Some("input_video" | "video_url" | "video")) {
        add_mime(out, &Value::String("video/x".into()));
    }
    if matches!(t.as_str(), Some("file" | "document" | "input_file")) {
        let source = prop(b, "source");
        let mime = prop(&source, "media_type");
        if is_undefined(&mime) {
            add_mime(out, &Value::String("application/pdf".into()));
        } else {
            add_mime(out, &mime);
        }
    }
    add_mime(out, &prop(&prop(b, "inlineData"), "mimeType"));
    add_mime(out, &prop(&prop(b, "fileData"), "mimeType"));
}
fn scan_message(m: &Value, out: &mut Vec<Value>) {
    if !m.is_object() {
        return;
    }
    if array(&prop(m, "images")).is_some_and(|x| !x.is_empty()) {
        add_mime(out, &Value::String("image/x".into()));
    }
    for key in ["experimental_attachments", "attachments"] {
        if let Some(xs) = array(&prop(m, key)) {
            for a in xs {
                if truthy(a) {
                    let mime = prop(a, "contentType");
                    if !is_undefined(&mime) {
                        add_mime(out, &mime);
                    } else {
                        add_mime(out, &Value::String("image/x".into()));
                    }
                }
            }
        }
    }
    if truthy(&prop(m, "image_url")) || truthy(&prop(m, "image")) {
        add_mime(out, &Value::String("image/x".into()));
    }
    if truthy(&prop(m, "audio_url")) || truthy(&prop(m, "audio")) {
        add_mime(out, &Value::String("audio/x".into()));
    }
    if let Some(xs) = array(&prop(m, "content")) {
        for b in xs {
            scan_block(b, out);
        }
    }
    if let Some(s) = prop(m, "content").as_str() {
        if s.contains("data:image/") {
            add_mime(out, &Value::String("image/x".into()));
        } else if s.contains("data:audio/") {
            add_mime(out, &Value::String("audio/x".into()));
        } else if s.contains("data:application/pdf") {
            add_mime(out, &Value::String("application/pdf".into()));
        }
    }
}

/// file.js:129-207
pub fn detect_required_capabilities(body: Value) -> Result<Value, String> {
    let mut out = Vec::new();
    if !body.is_object() && !body.is_array() {
        return Ok(set_marker(out));
    }
    for m in trailing_user_items(&prop(&body, "messages")) {
        scan_message(&m, &mut out);
    }
    for m in trailing_user_items(&prop(&body, "input")) {
        for b in array(&prop(&m, "content")).into_iter().flatten() {
            scan_block(b, &mut out);
        }
    }
    let contents = prop(&body, "contents");
    let contents = if is_undefined(&contents) {
        prop(&prop(&body, "request"), "contents")
    } else {
        contents
    };
    for c in trailing_user_items(&contents) {
        for b in array(&prop(&c, "parts")).into_iter().flatten() {
            scan_block(b, &mut out);
        }
    }
    Ok(set_marker(out))
}

thread_local! { static ROTATION: RefCell<Vec<(String, usize, usize)>> = const { RefCell::new(Vec::new()) }; }
fn sticky_limit(v: &Value) -> usize {
    let n = nr_jsw::to_number(v);
    if n.is_finite() && n.trunc() > 0.0 {
        n.trunc() as usize
    } else {
        1
    }
}

/// file.js:232-260
pub fn get_rotated_models(
    models: Value,
    combo_name: Value,
    strategy: Value,
    sticky: Value,
) -> Result<Value, String> {
    let Some(items) = models.as_array() else {
        return Ok(models);
    };
    if items.len() <= 1 || strategy.as_str() != Some("round-robin") {
        return Ok(models);
    }
    let key = if truthy(&combo_name) {
        js_string(&combo_name)
    } else {
        "__default__".into()
    };
    let limit = sticky_limit(&sticky);
    let (index, count) = ROTATION.with(|s| {
        s.borrow()
            .iter()
            .find(|x| x.0 == key)
            .map(|x| (x.1, x.2))
            .unwrap_or((0, 0))
    });
    let current = index % items.len();
    let mut out = Vec::with_capacity(items.len());
    out.extend(items[current..].iter().cloned());
    out.extend(items[..current].iter().cloned());
    let (ni, nc) = if count + 1 >= limit {
        ((current + 1) % items.len(), 0)
    } else {
        (current, count + 1)
    };
    ROTATION.with(|s| {
        let mut s = s.borrow_mut();
        s.retain(|x| x.0 != key);
        s.push((key, ni, nc));
    });
    Ok(Value::Array(out))
}

/// file.js:283-295
pub fn get_combo_models_from_data(model_str: Value, combos_data: Value) -> Result<Value, String> {
    let Some(model) = model_str.as_str() else {
        return Err("TypeError: modelStr.includes is not a function".into());
    };
    if model.contains('/') {
        return Ok(Value::Null);
    }
    let combos = if combos_data.is_array() {
        combos_data
    } else {
        prop(&combos_data, "combos")
    };
    let Some(items) = combos.as_array() else {
        return Ok(Value::Null);
    };
    for c in items {
        if prop(c, "name").as_str() == Some(model) {
            let ms = prop(c, "models");
            if ms.as_array().is_some_and(|x| !x.is_empty()) {
                return Ok(ms);
            }
        }
    }
    Ok(Value::Null)
}

/// file.js:302-334
pub fn is_zero_content_response(data: Value) -> Result<Value, String> {
    let Some(obj) = data.as_object() else {
        return Ok(Value::Bool(false));
    };
    if let Some(choices) = obj.get("choices").and_then(Value::as_array) {
        if choices.is_empty() {
            return Ok(Value::Bool(true));
        }
        let choice = &choices[0];
        if choice.is_null() {
            return Ok(Value::Bool(true));
        }
        let msg = {
            let m = prop(choice, "message");
            if is_undefined(&m) {
                prop(choice, "delta")
            } else {
                m
            }
        };
        let content = prop(&msg, "content");
        let has_content = content.as_str().is_some_and(|s| !s.trim().is_empty())
            || content.as_array().is_some_and(|x| !x.is_empty());
        let tools = prop(&msg, "tool_calls")
            .as_array()
            .is_some_and(|x| !x.is_empty())
            || truthy(&prop(&msg, "function_call"));
        let reasoning = prop(&msg, "reasoning_content")
            .as_str()
            .is_some_and(|s| !s.trim().is_empty());
        let finish = prop(choice, "finish_reason");
        let normal = matches!(
            finish.as_str(),
            Some("stop" | "length" | "tool_calls" | "function_call")
        );
        if !has_content
            && !tools
            && !reasoning
            && (!normal || matches!(finish.as_str(), Some("in_progress" | "incomplete")))
        {
            return Ok(Value::Bool(true));
        }
    }
    if let Some(content) = obj.get("content").and_then(Value::as_array) {
        let has = content.iter().any(|c| {
            prop(c, "type").as_str() == Some("tool_use")
                || (prop(c, "type").as_str() == Some("text")
                    && prop(c, "text")
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty()))
        });
        let stop = prop(&data, "stop_reason");
        if !has && (!truthy(&stop) || matches!(stop.as_str(), Some("in_progress" | "incomplete"))) {
            return Ok(Value::Bool(true));
        }
    }
    Ok(Value::Bool(false))
}
