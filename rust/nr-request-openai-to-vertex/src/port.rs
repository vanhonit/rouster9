//! The Rust port of `open-sse/translator/request/openai-to-vertex.js`.

#![forbid(unsafe_code)]

use serde_json::Value;

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object()?.get(key)
}

fn post_process_for_vertex(body: &mut Value) {
    let Some(contents) = get(body, "contents").and_then(Value::as_array).cloned() else {
        return;
    };

    for (turn_index, turn) in contents.iter().enumerate() {
        let Some(parts) = get(turn, "parts").and_then(Value::as_array).cloned() else {
            continue;
        };
        for part_index in 0..parts.len() {
            let Some(part_object) = body
                .get_mut("contents")
                .and_then(Value::as_array_mut)
                .and_then(|items| items.get_mut(turn_index))
                .and_then(|item| item.get_mut("parts"))
                .and_then(Value::as_array_mut)
                .and_then(|items| items.get_mut(part_index))
            else {
                continue;
            };
            let Some(part_map) = part_object.as_object_mut() else {
                continue;
            };
            if part_map.contains_key("thoughtSignature") {
                part_map.insert(
                    "thoughtSignature".to_owned(),
                    Value::String(
                        nr_xlate_consts::config::DEFAULT_THINKING_VERTEX_SIGNATURE.to_owned(),
                    ),
                );
            }
            for key in ["functionCall", "functionResponse"] {
                if part_map.get(key).is_some_and(nr_jsw::truthy)
                    && part_map
                        .get(key)
                        .and_then(Value::as_object)
                        .is_some_and(|object| object.contains_key("id"))
                    && let Some(object) = part_map.get_mut(key).and_then(Value::as_object_mut)
                {
                    object.shift_remove("id");
                }
            }
        }
    }
}

/// file.js:12-35
fn post_process_for_vertex_value(mut body: Value) -> Value {
    post_process_for_vertex(&mut body);
    body
}

/// file.js:37-40
pub fn openai_to_vertex_request(
    model: Value,
    body: &mut Value,
    stream: Value,
    credentials: Value,
) -> Result<Value, String> {
    let gemini = nr_xlate_shared::request_openai_to_gemini::openai_to_gemini_request(
        model,
        body.clone(),
        stream,
        credentials,
    )?;
    Ok(post_process_for_vertex_value(gemini))
}
