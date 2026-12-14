//! Port of `open-sse/translator/request/gemini-to-openai.js`.

#![forbid(unsafe_code)]

use serde_json::{Map, Value};

trait Constructed {
    type Output;
    fn constructed(self) -> Result<Self::Output, String>;
}

impl<'a> Constructed for Option<&'a mut Map<String, Value>> {
    type Output = &'a mut Map<String, Value>;
    fn constructed(self) -> Result<Self::Output, String> {
        self.ok_or_else(|| "TypeError: internal object construction failed".into())
    }
}

impl<'a> Constructed for Option<&'a mut Vec<Value>> {
    type Output = &'a mut Vec<Value>;
    fn constructed(self) -> Result<Self::Output, String> {
        self.ok_or_else(|| "TypeError: internal array construction failed".into())
    }
}

fn prop(value: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(value, key)
}

fn object(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in entries {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

fn text_of(content: &Value) -> Result<String, String> {
    if let Some(text) = content.as_str() {
        return Ok(text.to_string());
    }
    if content.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'parts')".into());
    }
    let parts = prop(content, "parts");
    if let Some(parts) = parts.as_array() {
        let mut result = String::new();
        for part in parts {
            let text = prop(part, "text");
            if nr_jsw::truthy(&text) {
                result.push_str(&nr_jsw::js_to_string(&text));
            }
        }
        return Ok(result);
    }
    Ok(String::new())
}

fn convert_content(content: &Value) -> Result<Value, String> {
    if content.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'role')".into());
    }
    let role = if prop(content, "role") == Value::String(nr_xlate_consts::GEMINI_ROLE::USER.into())
    {
        nr_xlate_consts::ROLE::USER
    } else {
        nr_xlate_consts::ROLE::ASSISTANT
    };
    let parts_value = prop(content, "parts");
    let Some(source_parts) = parts_value.as_array() else {
        return Ok(Value::Null);
    };
    let mut parts = Vec::new();
    let mut calls = Vec::new();
    let mut results = Vec::new();
    for part in source_parts {
        let text = prop(part, "text");
        if !nr_jsw::is_undefined(&text) {
            parts.push(object([
                (
                    "type",
                    Value::String(nr_xlate_consts::OPENAI_BLOCK::TEXT.into()),
                ),
                ("text", text),
            ]));
        }
        let inline = prop(part, "inlineData");
        if nr_jsw::truthy(&inline) {
            let url = nr_xlate_shared::concerns_image::encode_data_uri(
                prop(&inline, "mimeType"),
                prop(&inline, "data"),
            )?;
            parts.push(object([
                (
                    "type",
                    Value::String(nr_xlate_consts::OPENAI_BLOCK::IMAGE_URL.into()),
                ),
                ("image_url", object([("url", url)])),
            ]));
        }
        let call = prop(part, "functionCall");
        if nr_jsw::truthy(&call) {
            let name = prop(&call, "name");
            let id = {
                let candidate = prop(&call, "id");
                if nr_jsw::truthy(&candidate) {
                    candidate
                } else {
                    Value::String(format!("call_{}", nr_jsw::js_to_string(&name)))
                }
            };
            let args = prop(&call, "args");
            let args = if nr_jsw::truthy(&args) {
                args
            } else {
                object([])
            };
            calls.push(object([
                ("id", id),
                (
                    "type",
                    Value::String(nr_xlate_consts::OPENAI_BLOCK::FUNCTION.into()),
                ),
                (
                    "function",
                    object([
                        ("name", name),
                        ("arguments", Value::String(nr_jsw::stringify(&args))),
                    ]),
                ),
            ]));
        }
        let response = prop(part, "functionResponse");
        if nr_jsw::truthy(&response) {
            let name = prop(&response, "name");
            let candidate = prop(&response, "id");
            let id = if nr_jsw::truthy(&candidate) {
                candidate
            } else {
                Value::String(format!("call_{}", nr_jsw::js_to_string(&name)))
            };
            let response_value = prop(&response, "response");
            let result = prop(&response_value, "result");
            let result = if nr_jsw::truthy(&result) {
                result
            } else if nr_jsw::truthy(&response_value) {
                response_value
            } else {
                object([])
            };
            results.push(object([
                ("role", Value::String(nr_xlate_consts::ROLE::TOOL.into())),
                ("tool_call_id", id),
                ("content", Value::String(nr_jsw::stringify(&result))),
            ]));
        }
    }
    let message = if !calls.is_empty() {
        let mut message = object([(
            "role",
            Value::String(nr_xlate_consts::ROLE::ASSISTANT.into()),
        )]);
        if !parts.is_empty() {
            let content = if parts.len() == 1 {
                prop(&parts[0], "text")
            } else {
                Value::Array(parts.clone())
            };
            message
                .as_object_mut()
                .constructed()?
                .insert("content".into(), content);
        }
        message
            .as_object_mut()
            .constructed()?
            .insert("tool_calls".into(), Value::Array(calls));
        Some(message)
    } else if !parts.is_empty() {
        let collapsed =
            nr_xlate_shared::concerns_message::collapse_text_parts(Value::Array(parts), None)?;
        Some(object([
            ("role", Value::String(role.into())),
            ("content", collapsed),
        ]))
    } else {
        None
    };
    if !results.is_empty() {
        let mut output = results;
        if let Some(message) = message {
            output.push(message);
        }
        return Ok(Value::Array(output));
    }
    Ok(message.unwrap_or(Value::Null))
}

// file.js:9-72
pub fn gemini_to_open_ai_request(
    model: Value,
    body: Value,
    stream: Value,
) -> Result<Value, String> {
    if body.is_null() {
        return Err(
            "TypeError: Cannot read properties of null (reading 'generationConfig')".into(),
        );
    }
    let mut result = object([
        ("model", model),
        ("messages", Value::Array(Vec::new())),
        ("stream", stream),
    ]);
    let generation = prop(&body, "generationConfig");
    if nr_jsw::truthy(&generation) {
        let max = prop(&generation, "maxOutputTokens");
        if nr_jsw::truthy(&max) {
            let temp = object([("max_tokens", max), ("tools", prop(&body, "tools"))]);
            let adjusted = nr_xlate_shared::formats_max_tokens::adjust_max_tokens(temp, None)?;
            result
                .as_object_mut()
                .constructed()?
                .insert("max_tokens".into(), nr_jsw::number(adjusted));
        }
        let temperature = prop(&generation, "temperature");
        if !nr_jsw::is_undefined(&temperature) {
            result
                .as_object_mut()
                .constructed()?
                .insert("temperature".into(), temperature);
        }
        let top_p = prop(&generation, "topP");
        if !nr_jsw::is_undefined(&top_p) {
            result
                .as_object_mut()
                .constructed()?
                .insert("top_p".into(), top_p);
        }
    }
    let system = prop(&body, "systemInstruction");
    if nr_jsw::truthy(&system) {
        let text = text_of(&system)?;
        if !text.is_empty() {
            let messages = result
                .get_mut("messages")
                .and_then(Value::as_array_mut)
                .constructed()?;
            messages.push(object([
                ("role", Value::String(nr_xlate_consts::ROLE::SYSTEM.into())),
                ("content", Value::String(text)),
            ]));
        }
    }
    let contents = prop(&body, "contents");
    if let Some(contents) = contents.as_array() {
        for content in contents {
            let converted = convert_content(content)?;
            if !converted.is_null() {
                if let Some(items) = converted.as_array() {
                    result
                        .get_mut("messages")
                        .and_then(Value::as_array_mut)
                        .constructed()?
                        .extend(items.iter().cloned());
                } else {
                    result
                        .get_mut("messages")
                        .and_then(Value::as_array_mut)
                        .constructed()?
                        .push(converted);
                }
            }
        }
    }
    let tools = prop(&body, "tools");
    if let Some(tools) = tools.as_array() {
        let mut output = Vec::new();
        for tool in tools {
            let declarations = prop(tool, "functionDeclarations");
            if let Some(declarations) = declarations.as_array() {
                for func in declarations {
                    let name = prop(func, "name");
                    let description = prop(func, "description");
                    let description = if nr_jsw::truthy(&description) {
                        description
                    } else {
                        Value::String(String::new())
                    };
                    let parameters = prop(func, "parameters");
                    let parameters = if nr_jsw::truthy(&parameters) {
                        parameters
                    } else {
                        object([
                            ("type", Value::String("object".into())),
                            ("properties", object([])),
                        ])
                    };
                    output.push(object([
                        (
                            "type",
                            Value::String(nr_xlate_consts::OPENAI_BLOCK::FUNCTION.into()),
                        ),
                        (
                            "function",
                            object([
                                ("name", name),
                                ("description", description),
                                ("parameters", parameters),
                            ]),
                        ),
                    ]));
                }
            }
        }
        result
            .as_object_mut()
            .constructed()?
            .insert("tools".into(), Value::Array(output));
    }
    Ok(result)
}
