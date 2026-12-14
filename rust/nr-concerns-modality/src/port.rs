//! The Rust port of `open-sse/translator/concerns/modality.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

use serde_json::{Value, json};

fn cap(mime: Option<&str>) -> Option<&'static str> {
    mime.and_then(|m| {
        if m.starts_with("image/") {
            Some("vision")
        } else if m.starts_with("audio/") {
            Some("audioInput")
        } else if m == "application/pdf" {
            Some("pdf")
        } else {
            None
        }
    })
}

fn unsupported(caps: &Value, name: &str) -> bool {
    nr_jsw::get(caps, name) == &Value::Bool(false)
}

fn placeholder(name: &str, last: bool) -> Value {
    let text = match (name, last) {
        ("vision", true) => "[image omitted: model has no vision support]",
        ("audioInput", true) => "[audio omitted: model has no audio support]",
        ("pdf", true) => "[file omitted: model has no document support]",
        ("vision", false) => "[Previous image omitted from context.]",
        ("audioInput", false) => "[Previous audio omitted from context.]",
        _ => "[Previous file omitted from context.]",
    };
    json!({"type":"text", "text":text})
}

fn filter_blocks(items: &mut Vec<Value>, caps: &Value, last: bool, responses: bool, claude: bool) {
    let mut kept = Vec::new();
    let mut removed = Vec::new();
    for block in items.drain(..) {
        let typ = nr_jsw::get(&block, "type").as_str().unwrap_or("");
        let name = if responses {
            match typ {
                "input_image" => Some("vision"),
                "input_file" => Some("pdf"),
                _ => None,
            }
        } else if claude {
            match typ {
                "image" => Some("vision"),
                "document" => Some("pdf"),
                _ => None,
            }
        } else {
            match typ {
                "image_url" | "image" => Some("vision"),
                "input_audio" | "audio_url" => Some("audioInput"),
                "file" => Some("pdf"),
                _ => None,
            }
        };
        if let Some(name) = name.filter(|n| unsupported(caps, n)) {
            if !removed.contains(&name) {
                removed.push(name);
            }
        } else {
            kept.push(block);
        }
    }
    for name in removed {
        kept.push(placeholder(name, last));
    }
    *items = kept;
}

fn strip_openai(body: &mut Value, caps: &Value) {
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    let last = messages.len().saturating_sub(1);
    for (i, msg) in messages.iter_mut().enumerate() {
        if unsupported(caps, "vision") {
            if msg.get("images").and_then(Value::as_array).is_some() {
                nr_jsw::delete(msg, "images");
            }
            for key in ["experimental_attachments", "attachments"] {
                if let Some(a) = msg.get_mut(key).and_then(Value::as_array_mut) {
                    a.retain(|v| {
                        let ct = nr_jsw::get(v, "contentType").as_str();
                        let url = nr_jsw::get(v, "url").as_str();
                        !(ct.is_some_and(|x| x.starts_with("image/"))
                            || url.is_some_and(|x| x.starts_with("data:image/")))
                    });
                }
            }
        }
        if let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) {
            filter_blocks(content, caps, i == last, false, false);
        }
    }
}

fn strip_claude(body: &mut Value, caps: &Value) {
    if let Some(ms) = body.get_mut("messages").and_then(Value::as_array_mut) {
        let last = ms.len().saturating_sub(1);
        for (i, m) in ms.iter_mut().enumerate() {
            if let Some(c) = m.get_mut("content").and_then(Value::as_array_mut) {
                filter_blocks(c, caps, i == last, false, true);
            }
        }
    }
}
fn strip_responses(body: &mut Value, caps: &Value) {
    if let Some(ms) = body.get_mut("input").and_then(Value::as_array_mut) {
        let last = ms.len().saturating_sub(1);
        for (i, m) in ms.iter_mut().enumerate() {
            if let Some(c) = m.get_mut("content").and_then(Value::as_array_mut) {
                filter_blocks(c, caps, i == last, true, false);
                for item in c.iter_mut() {
                    let is_placeholder = nr_jsw::get(item, "type") == "text"
                        && nr_jsw::get(item, "text")
                            .as_str()
                            .is_some_and(|s| s.starts_with('['));
                    if let Some(object) = is_placeholder.then(|| item.as_object_mut()).flatten() {
                        object.insert("type".to_string(), Value::String("input_text".to_string()));
                    }
                }
            }
        }
    }
}
fn strip_gemini(contents: &mut Value, caps: &Value) {
    let Some(ms) = contents.as_array_mut() else {
        return;
    };
    let last = ms.len().saturating_sub(1);
    for (i, m) in ms.iter_mut().enumerate() {
        let Some(parts) = m.get_mut("parts").and_then(Value::as_array_mut) else {
            continue;
        };
        let mut removed = Vec::new();
        parts.retain(|p| {
            let mime = nr_jsw::get(nr_jsw::get(p, "inlineData"), "mimeType")
                .as_str()
                .or_else(|| nr_jsw::get(nr_jsw::get(p, "fileData"), "mimeType").as_str());
            if let Some(n) = cap(mime).filter(|n| unsupported(caps, n)) {
                if !removed.contains(&n) {
                    removed.push(n);
                }
                false
            } else {
                true
            }
        });
        for n in removed {
            let mut x = placeholder(n, i == last);
            if let Value::Object(ref mut o) = x {
                o.shift_remove("type");
            }
            parts.push(x);
        }
    }
}

// file.js:135
// The answer is a JSON boolean (not a Rust `bool`): the generated wrapper of a function that
// mutates its argument only stays warning-free for a `Value` result.
pub fn strip_unsupported_modalities(
    body: &mut Value,
    source_format: String,
    caps: Value,
) -> Result<Value, String> {
    if !nr_jsw::truthy(body) || !nr_jsw::truthy(&caps) {
        return Ok(Value::Bool(false));
    }
    if !unsupported(&caps, "vision")
        && !unsupported(&caps, "audioInput")
        && !unsupported(&caps, "pdf")
    {
        return Ok(Value::Bool(false));
    }
    use nr_xlate_consts::formats as f;
    match source_format.as_str() {
        f::OPENAI | f::OLLAMA | f::KIRO | f::CURSOR | f::COMMANDCODE => strip_openai(body, &caps),
        f::CLAUDE => strip_claude(body, &caps),
        f::OPENAI_RESPONSES | f::OPENAI_RESPONSE | f::CODEX => strip_responses(body, &caps),
        f::GEMINI | f::GEMINI_CLI | f::VERTEX => strip_gemini(&mut body["contents"], &caps),
        f::ANTIGRAVITY => strip_gemini(&mut body["request"]["contents"], &caps),
        _ => strip_openai(body, &caps),
    }
    Ok(Value::Bool(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fast_exit() {
        let mut b = json!({});
        assert!(
            !strip_unsupported_modalities(&mut b, "openai".into(), json!({"vision":true}))
                .unwrap()
                .as_bool()
                .unwrap()
        );
    }
    #[test]
    fn openai_image() {
        let mut b = json!({"messages":[{"content":[{"type":"image_url"}]}]});
        assert!(
            strip_unsupported_modalities(&mut b, "openai".into(), json!({"vision":false}))
                .unwrap()
                .as_bool()
                .unwrap()
        );
    }
    #[test]
    fn null_body() {
        let mut b = Value::Null;
        assert!(
            !strip_unsupported_modalities(&mut b, "openai".into(), json!({"vision":false}))
                .unwrap()
                .as_bool()
                .unwrap()
        );
    }
}
