//! Port of `open-sse/translator/request/claude-to-openai.js`.
#![forbid(unsafe_code)]

use nr_xlate_consts::{CLAUDE_BLOCK, OPENAI_BLOCK, ROLE};
use serde_json::{Map, Value};

fn obj(items: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Object(
        items
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}
fn get(v: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(v, key)
}
fn truth(v: &Value) -> bool {
    nr_jsw::truthy(v)
}
fn opts_truth(opts: &Value, key: &str) -> bool {
    truth(&get(opts, key))
}
fn json_string(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

// request/claude-to-openai.js:9-107
pub fn claude_to_open_ai_request(
    model: Value,
    body: Value,
    stream: Value,
    _credentials: Value,
    opts: Option<Value>,
) -> Result<Value, String> {
    if body.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'max_tokens')".into());
    }
    let mut result = Map::new();
    result.insert("model".into(), model);
    result.insert("messages".into(), Value::Array(Vec::new()));
    result.insert("stream".into(), stream);
    let max = get(&body, "max_tokens");
    if truth(&max) {
        // `opts.modelMaxOutput || undefined`: the real limit of the model.
        let limit = opts.as_ref().map(|opts| get(opts, "modelMaxOutput"));
        let ceiling = limit.and_then(|limit| limit.as_f64()).filter(|n| *n != 0.0);
        let n = nr_xlate_shared::formats_max_tokens::adjust_max_tokens(body.clone(), ceiling)?;
        result.insert("max_tokens".into(), nr_jsw::number(n));
    }
    let temperature = get(&body, "temperature");
    if !nr_jsw::is_undefined(&temperature) {
        result.insert("temperature".into(), temperature);
    }
    let opt_value = opts.unwrap_or_else(|| Value::Object(Map::new()));
    let system = get(&body, "system");
    if truth(&system) {
        let mut system_content = if let Some(items) = system.as_array() {
            let mut texts = Vec::new();
            for item in items {
                let text = get(item, "text");
                let text = if truth(&text) {
                    nr_xlate_shared::concerns_message::strip_anthropic_billing_header(text)?
                } else {
                    Value::String(String::new())
                };
                if let Some(s) = text.as_str().filter(|s| !s.is_empty()) {
                    texts.push(s.to_string());
                }
            }
            Value::String(texts.join("\n"))
        } else {
            nr_xlate_shared::concerns_message::strip_anthropic_billing_header(system.clone())?
        };
        if opts_truth(&opt_value, "preserveCacheControl")
            && system
                .as_array()
                .is_some_and(|a| a.iter().any(|s| truth(&get(s, "cache_control"))))
        {
            let mut parts = Vec::new();
            for block in system.as_array().unwrap_or(&Vec::new()) {
                let tv = get(block, "text");
                let cleaned = nr_xlate_shared::concerns_message::strip_anthropic_billing_header(
                    if truth(&tv) {
                        tv
                    } else {
                        Value::String(String::new())
                    },
                )?;
                if let Some(text) = cleaned.as_str().filter(|s| !s.is_empty()) {
                    let mut p = Map::new();
                    p.insert("type".into(), Value::String(OPENAI_BLOCK::TEXT.into()));
                    p.insert("text".into(), Value::String(text.into()));
                    let cc = get(block, "cache_control");
                    if truth(&cc) {
                        p.insert("cache_control".into(), cc);
                    }
                    parts.push(Value::Object(p));
                } else {
                    let cc = get(block, "cache_control");
                    if truth(&cc) && !parts.is_empty() {
                        let last = parts.last_mut().and_then(Value::as_object_mut);
                        if let Some(p) = last {
                            p.insert("cache_control".into(), cc);
                        }
                    }
                }
            }
            system_content = if parts.iter().any(|p| truth(&get(p, "cache_control"))) {
                Value::Array(parts)
            } else {
                Value::String(
                    parts
                        .iter()
                        .filter_map(|p| get(p, "text").as_str().map(str::to_owned))
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
            };
        }
        if truth(&system_content) {
            result_messages(&mut result).push(obj([
                ("role", Value::String(ROLE::SYSTEM.into())),
                ("content", system_content),
            ]));
        }
    }
    let messages = get(&body, "messages");
    if let Some(items) = messages.as_array() {
        for msg in items {
            if let Some(converted) = convert_message(msg, &opt_value)? {
                if let Some(arr) = converted.as_array() {
                    result_messages(&mut result).extend(arr.iter().cloned());
                } else {
                    result_messages(&mut result).push(converted);
                }
            }
        }
    }
    fix_missing(result_messages(&mut result));
    let tools = get(&body, "tools");
    if let Some(items) = tools.as_array() {
        let out = items
            .iter()
            .map(|tool| {
                obj([
                    ("type", Value::String(OPENAI_BLOCK::FUNCTION.into())),
                    (
                        "function",
                        obj([
                            ("name", get(tool, "name")),
                            (
                                "description",
                                Value::String(if truth(&get(tool, "description")) {
                                    nr_jsw::js_to_string(&get(tool, "description"))
                                } else {
                                    String::new()
                                }),
                            ),
                            ("parameters", {
                                let p = get(tool, "input_schema");
                                if truth(&p) {
                                    p
                                } else {
                                    obj([
                                        ("type", Value::String("object".into())),
                                        ("properties", Value::Object(Map::new())),
                                    ])
                                }
                            }),
                        ]),
                    ),
                ])
            })
            .collect();
        result.insert("tools".into(), Value::Array(out));
    }
    let choice = get(&body, "tool_choice");
    if truth(&choice) {
        result.insert("tool_choice".into(), convert_choice(&choice));
    }
    let effort = get(&body, "reasoning_effort");
    if !nr_jsw::is_undefined(&effort) {
        result.insert("reasoning_effort".into(), effort);
    } else {
        let o = get(&body, "output_config");
        let e = get(&o, "effort");
        if !nr_jsw::is_undefined(&e) {
            result.insert("reasoning_effort".into(), e);
        } else {
            let r = get(&body, "reasoning");
            let e = get(&r, "effort");
            if !nr_jsw::is_undefined(&e) {
                result.insert("reasoning_effort".into(), e);
            }
        }
    }
    let reasoning = get(&body, "reasoning");
    if !nr_jsw::is_undefined(&reasoning) {
        result.insert("reasoning".into(), reasoning);
    }
    Ok(Value::Object(result))
}

fn result_messages(result: &mut Map<String, Value>) -> &mut Vec<Value> {
    result
        .get_mut("messages")
        .and_then(Value::as_array_mut)
        // INFALLIBLE: the request result inserts messages before every call
        .expect("messages initialized")
}

// request/claude-to-openai.js:110-144
fn fix_missing(messages: &mut Vec<Value>) {
    let mut i = 0;
    while i < messages.len() {
        let msg = messages[i].clone();
        if get(&msg, "role") == Value::String(ROLE::ASSISTANT.into()) {
            let calls = get(&msg, "tool_calls");
            if let Some(calls) = calls.as_array().filter(|a| !a.is_empty()) {
                let mut ids = Vec::new();
                for c in calls {
                    ids.push(get(c, "id"));
                }
                let mut responded = Vec::new();
                let mut pos = i + 1;
                for (j, n) in messages.iter().enumerate().skip(i + 1) {
                    if get(n, "role") == Value::String(ROLE::TOOL.into())
                        && truth(&get(n, "tool_call_id"))
                    {
                        responded.push(get(n, "tool_call_id"));
                        pos = j + 1;
                    } else {
                        break;
                    }
                }
                let missing: Vec<_> = ids
                    .into_iter()
                    .filter(|id| !responded.contains(id))
                    .collect();
                if !missing.is_empty() {
                    let add = missing
                        .iter()
                        .map(|id| {
                            obj([
                                ("role", Value::String(ROLE::TOOL.into())),
                                ("tool_call_id", id.clone()),
                                ("content", Value::String("[No response received]".into())),
                            ])
                        })
                        .collect::<Vec<_>>();
                    messages.splice(pos..pos, add.iter().cloned());
                    i = pos + add.len() - 1;
                }
            }
        }
        i += 1;
    }
}

// request/claude-to-openai.js:146-155
fn system_reminder(content: &Value) -> String {
    let parts: Vec<String> = if let Some(a) = content.as_array() {
        a.iter()
            .filter(|c| get(c, "type") == Value::String(CLAUDE_BLOCK::TEXT.into()))
            .map(|c| get(c, "text").as_str().unwrap_or("").into())
            .collect()
    } else {
        vec![content.as_str().unwrap_or("").into()]
    };
    let text = parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        String::new()
    } else {
        format!("<instructions>\n{text}\n</instructions>")
    }
}

// request/claude-to-openai.js:157-285
fn convert_message(msg: &Value, opts: &Value) -> Result<Option<Value>, String> {
    let mut content = get(msg, "content");
    // A client may send one block without its array.
    if content.is_object() && !nr_jsw::is_undefined(&content) {
        content = Value::Array(vec![content]);
    }
    if get(msg, "role") == Value::String(ROLE::SYSTEM.into()) {
        let text = system_reminder(&content);
        return Ok((!text.is_empty()).then(|| {
            obj([
                ("role", Value::String(ROLE::USER.into())),
                ("content", Value::String(text)),
            ])
        }));
    }
    let role = if get(msg, "role") == Value::String(ROLE::USER.into())
        || get(msg, "role") == Value::String(ROLE::TOOL.into())
    {
        ROLE::USER
    } else {
        ROLE::ASSISTANT
    };
    if let Some(s) = content.as_str() {
        return Ok(Some(obj([
            ("role", Value::String(role.into())),
            ("content", Value::String(s.into())),
        ])));
    }
    let Some(blocks) = content.as_array() else {
        return Ok(None);
    };
    let mut parts = Vec::new();
    let mut calls = Vec::new();
    let mut results = Vec::new();
    for block in blocks {
        match get(block, "type").as_str().unwrap_or("") {
            "text" => {
                let mut p = Map::new();
                p.insert("type".into(), Value::String(OPENAI_BLOCK::TEXT.into()));
                p.insert("text".into(), get(block, "text"));
                let cc = get(block, "cache_control");
                if opts_truth(opts, "preserveCacheControl") && truth(&cc) {
                    p.insert("cache_control".into(), cc);
                }
                parts.push(Value::Object(p));
            }
            "image" => {
                let src = get(block, "source");
                if get(&src, "type") == Value::String("base64".into()) {
                    parts.push(obj([
                        ("type", Value::String(OPENAI_BLOCK::IMAGE_URL.into())),
                        (
                            "image_url",
                            obj([(
                                "url",
                                nr_xlate_shared::concerns_image::encode_data_uri(
                                    get(&src, "media_type"),
                                    get(&src, "data"),
                                )?,
                            )]),
                        ),
                    ]));
                }
            }
            "tool_use" => calls.push(obj([
                ("id", get(block, "id")),
                ("type", Value::String(OPENAI_BLOCK::FUNCTION.into())),
                (
                    "function",
                    obj([
                        ("name", get(block, "name")),
                        (
                            "arguments",
                            Value::String(json_string(&{
                                let x = get(block, "input");
                                if truth(&x) { x } else { obj([]) }
                            })),
                        ),
                    ]),
                ),
            ])),
            "tool_result" => {
                let c = get(block, "content");
                let mut text = String::new();
                let mut images = Vec::new();
                if let Some(s) = c.as_str() {
                    text = s.into()
                } else if let Some(a) = c.as_array() {
                    for x in a {
                        if get(x, "type") == Value::String(CLAUDE_BLOCK::IMAGE.into())
                            && get(&get(x, "source"), "type") == Value::String("base64".into())
                        {
                            let src = get(x, "source");
                            images.push(obj([
                                ("type", Value::String(OPENAI_BLOCK::IMAGE_URL.into())),
                                (
                                    "image_url",
                                    obj([(
                                        "url",
                                        nr_xlate_shared::concerns_image::encode_data_uri(
                                            get(&src, "media_type"),
                                            get(&src, "data"),
                                        )?,
                                    )]),
                                ),
                            ]));
                        }
                    }
                    let texts = a
                        .iter()
                        .filter(|x| get(x, "type") == Value::String(CLAUDE_BLOCK::TEXT.into()))
                        .map(|x| get(x, "text").as_str().unwrap_or("").into())
                        .collect::<Vec<String>>();
                    text = texts.join("\n");
                    if text.is_empty() && images.is_empty() {
                        text = json_string(&c)
                    }
                } else if truth(&c) {
                    text = json_string(&c)
                }
                results.push(obj([
                    ("role", Value::String(ROLE::TOOL.into())),
                    ("tool_call_id", get(block, "tool_use_id")),
                    ("content", Value::String(text)),
                ]));
                if !images.is_empty() {
                    parts.push(obj([
                        ("type", Value::String(OPENAI_BLOCK::TEXT.into())),
                        (
                            "text",
                            Value::String(format!(
                                "[Image from tool result {}]",
                                get(block, "tool_use_id").as_str().unwrap_or("")
                            )),
                        ),
                    ]));
                    parts.extend(images);
                }
            }
            _ => {}
        }
    }
    if !results.is_empty() {
        if !parts.is_empty() {
            let p = nr_xlate_shared::concerns_message::collapse_text_parts(
                Value::Array(parts),
                Some(opts.clone()),
            )?;
            let mut out = results;
            out.push(obj([
                ("role", Value::String(ROLE::USER.into())),
                ("content", p),
            ]));
            return Ok(Some(Value::Array(out)));
        }
        return Ok(Some(Value::Array(results)));
    }
    if !calls.is_empty() {
        let mut m = Map::new();
        m.insert("role".into(), Value::String(ROLE::ASSISTANT.into()));
        if !parts.is_empty() {
            m.insert(
                "content".into(),
                nr_xlate_shared::concerns_message::collapse_text_parts(
                    Value::Array(parts),
                    Some(opts.clone()),
                )?,
            );
        }
        m.insert("tool_calls".into(), Value::Array(calls));
        return Ok(Some(Value::Object(m)));
    }
    if !parts.is_empty() {
        return Ok(Some(obj([
            ("role", Value::String(role.into())),
            (
                "content",
                nr_xlate_shared::concerns_message::collapse_text_parts(
                    Value::Array(parts),
                    Some(opts.clone()),
                )?,
            ),
        ])));
    }
    if blocks.is_empty() {
        return Ok(Some(obj([
            ("role", Value::String(role.into())),
            ("content", Value::String(String::new())),
        ])));
    }
    Ok(None)
}

// request/claude-to-openai.js:288-299
fn convert_choice(choice: &Value) -> Value {
    if !truth(choice) {
        return Value::String("auto".into());
    }
    if let Some(s) = choice.as_str() {
        return Value::String(s.into());
    }
    match get(choice, "type").as_str().unwrap_or("") {
        "auto" => Value::String("auto".into()),
        "any" => Value::String("required".into()),
        "tool" => obj([
            ("type", Value::String(OPENAI_BLOCK::FUNCTION.into())),
            ("function", obj([("name", get(choice, "name"))])),
        ]),
        _ => Value::String("auto".into()),
    }
}
