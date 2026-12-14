//! Rust port of `open-sse/translator/request/openai-to-gemini.js`.
#![forbid(unsafe_code)]

mod pinned;

use nr_xlate_shared::{
    formats_gemini, providers_capabilities, request_openai_to_claude, utils_session_manager,
};
use serde_json::{Map, Value, json};

const AG_SIG: &str = nr_xlate_consts::config::DEFAULT_THINKING_AG_SIGNATURE;
const CLI_SIG: &str = nr_xlate_consts::config::DEFAULT_THINKING_GEMINI_CLI_SIGNATURE;

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object()?.get(key)
}
fn arr<'a>(v: &'a Value, key: &str) -> Option<&'a Vec<Value>> {
    get(v, key)?.as_array()
}
fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_owned()
}
fn truth(v: Option<&Value>) -> bool {
    v.is_some_and(nr_jsw::truthy)
}
fn cred<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    get(v, key).filter(|x| !x.is_null() && !crate::js::is_undefined(x))
}

fn record_tool_name(m: &Value, names: &mut Map<String, Value>) {
    if text(get(m, "role")) != "assistant" {
        return;
    }
    for tc in arr(m, "tool_calls").into_iter().flatten() {
        if text(get(tc, "type")) != "function" {
            continue;
        }
        let Some(id) = get(tc, "id").and_then(Value::as_str) else {
            continue;
        };
        names.insert(
            id.into(),
            get(tc, "function")
                .and_then(|x| get(x, "name"))
                .cloned()
                .unwrap_or(Value::Null),
        );
    }
}

fn record_tool_response(m: &Value, responses: &mut std::collections::BTreeMap<String, Vec<Value>>) {
    if get(m, "role").and_then(Value::as_str) != Some("tool") {
        return;
    }
    let Some(id) = get(m, "tool_call_id").and_then(Value::as_str) else {
        return;
    };
    responses
        .entry(id.into())
        .or_default()
        .push(get(m, "content").cloned().unwrap_or(Value::Null));
}

fn push_content(result: &mut Value, role: &str, parts: Value) {
    let Some(contents) = result["contents"].as_array_mut() else {
        return;
    };
    contents.push(json!({"role": role, "parts": parts}));
}

fn sanitize(name: &str) -> String {
    if name.is_empty() {
        return "_unknown".into();
    }
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if !s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        s.insert(0, '_');
    }
    s.chars().take(64).collect()
}

fn parse(v: Option<&Value>) -> Value {
    let s = text(v);
    formats_gemini::try_parse_json(Value::String(s)).unwrap_or(Value::Null)
}

fn base(
    model: &Value,
    body: &Value,
    signature: &str,
    session: Option<&Value>,
) -> Result<Value, String> {
    if body.is_null() || crate::js::is_undefined(body) {
        return Err("TypeError: Cannot read properties of null (reading 'temperature')".into());
    }
    let mut result = json!({"model": model, "contents": [], "generationConfig": {},
    "safetySettings":[
        {"category":"HARM_CATEGORY_HATE_SPEECH","threshold":"OFF"},
        {"category":"HARM_CATEGORY_DANGEROUS_CONTENT","threshold":"OFF"},
        {"category":"HARM_CATEGORY_SEXUALLY_EXPLICIT","threshold":"OFF"},
        {"category":"HARM_CATEGORY_HARASSMENT","threshold":"OFF"},
        {"category":"HARM_CATEGORY_CIVIC_INTEGRITY","threshold":"OFF"}
    ]});
    let gem4 = providers_capabilities::is_gemini4_model(model.clone())?
        .as_bool()
        .unwrap_or(false);
    if !gem4 {
        for (from, to) in [
            ("temperature", "temperature"),
            ("top_p", "topP"),
            ("top_k", "topK"),
        ] {
            if let Some(v) = get(body, from) {
                result["generationConfig"][to] = v.clone();
            }
        }
    }
    if let Some(v) = get(body, "max_tokens") {
        result["generationConfig"]["maxOutputTokens"] = v.clone();
    }
    let messages = arr(body, "messages").cloned().unwrap_or_default();
    let mut id_names = Map::new();
    let mut responses: std::collections::BTreeMap<String, Vec<Value>> =
        std::collections::BTreeMap::new();
    for m in &messages {
        record_tool_name(m, &mut id_names);
        record_tool_response(m, &mut responses);
    }
    let mut cursors: Map<String, Value> = Map::new();
    let mut used = std::collections::HashSet::new();
    for (i, msg) in messages.iter().enumerate() {
        let role = text(get(msg, "role"));
        let content = get(msg, "content").cloned().unwrap_or(Value::Null);
        if role == "system" && messages.len() > 1 {
            result["systemInstruction"] = json!({"role":"user","parts":[{"text": if content.is_string() { text(Some(&content)) } else { formats_gemini::extract_text_content(content, None)?.as_str().unwrap_or("").to_owned() }}]});
        } else if role == "user" || (role == "system" && messages.len() == 1) {
            let parts = formats_gemini::convert_open_ai_content_to_parts(content)?;
            if !parts.as_array().is_some_and(|x| !x.is_empty()) {
                continue;
            }
            push_content(&mut result, "user", parts);
        } else if role == "assistant" {
            let mut parts = Vec::new();
            if truth(get(msg, "reasoning_content")) {
                parts.push(json!({"thought":true,"text":get(msg,"reasoning_content").cloned().unwrap_or(Value::Null)}));
                parts.push(json!({"thoughtSignature":signature,"text":""}));
            }
            if truth(get(msg, "content")) {
                let s = if content.is_string() {
                    text(Some(&content))
                } else {
                    formats_gemini::extract_text_content(content.clone(), None)?
                        .as_str()
                        .unwrap_or("")
                        .to_owned()
                };
                if !s.is_empty() {
                    parts.push(json!({"text":s}));
                }
            }
            let calls = arr(msg, "tool_calls").cloned().unwrap_or_default();
            let mut pairs = Vec::new();
            let mut first_function_call_seen = false;
            for tc in calls {
                if text(get(&tc, "type")) != "function" {
                    continue;
                }
                let orig = text(get(&tc, "id"));
                let mut emit = orig.clone();
                let mut n = 2;
                while !emit.is_empty() && !used.insert(emit.clone()) {
                    emit = format!("{orig}-{n}");
                    n += 1;
                }
                let args = parse(get(&tc, "function").and_then(|x| get(x, "arguments")));
                let name = text(get(&tc, "function").and_then(|x| get(x, "name")));
                let mut p = json!({"functionCall":{"id":emit,"name":sanitize(&name),"args":args}});
                if !first_function_call_seen {
                    p["thoughtSignature"] = signature.into();
                    first_function_call_seen = true;
                }
                parts.push(p);
                pairs.push(json!({"orig":orig,"emit":emit,"name":name}));
            }
            if parts.is_empty() {
                continue;
            }
            push_content(&mut result, "model", Value::Array(parts));
            if !pairs.is_empty()
                && (i + 1 < messages.len()
                    || pairs
                        .iter()
                        .any(|p| responses.contains_key(p["orig"].as_str().unwrap_or(""))))
            {
                let mut tp = Vec::new();
                for p in pairs {
                    let id = p["orig"].as_str().unwrap_or("");
                    let c = cursors.get(id).and_then(Value::as_u64).unwrap_or(0) as usize;
                    let resp = responses
                        .get(id)
                        .and_then(|x| x.get(c))
                        .cloned()
                        .unwrap_or(Value::String(String::new()));
                    cursors.insert(id.into(), json!(c + 1));
                    let parsed = parse(Some(&resp));
                    let parsed = if parsed.is_null() {
                        json!({"result":resp})
                    } else if parsed.is_object() {
                        parsed
                    } else {
                        json!({"result":parsed})
                    };
                    let name = if p["name"].as_str().is_some_and(|x| !x.is_empty()) {
                        text(Some(&p["name"]))
                    } else {
                        id_names
                            .get(id)
                            .and_then(Value::as_str)
                            .unwrap_or(id)
                            .into()
                    };
                    tp.push(json!({"functionResponse":{"id":p["emit"],"name":sanitize(&name),"response":{"result":parsed}}}));
                }
                push_content(&mut result, "user", Value::Array(tp));
            }
        }
    }
    if let Some(tools) = arr(body, "tools") {
        let mut decl = Vec::new();
        for t in tools {
            let (name, desc, schema) = if get(t, "name").is_some() {
                (
                    text(get(t, "name")),
                    text(get(t, "description")),
                    get(t, "input_schema")
                        .cloned()
                        .unwrap_or(json!({"type":"object","properties":{}})),
                )
            } else if let Some(f) = get(t, "function") {
                (
                    text(get(f, "name")),
                    text(get(f, "description")),
                    get(f, "parameters")
                        .cloned()
                        .unwrap_or(json!({"type":"object","properties":{}})),
                )
            } else {
                continue;
            };
            let mut s = schema;
            decl.push(json!({"name":sanitize(&name),"description":desc,"parameters":formats_gemini::clean_json_schema_for_antigravity(&mut s)?}));
        }
        if !decl.is_empty() {
            result["tools"] = json!([{"functionDeclarations":decl}]);
        }
    }
    result["contents"] =
        formats_gemini::normalize_gemini_contents(result["contents"].clone(), Some(model.clone()))?;
    let _ = session;
    Ok(result)
}

#[expect(
    clippy::collapsible_if,
    reason = "preserve JS object traversal structure"
)]
fn envelope(model: &Value, gem: Value, credentials: &Value, anti: bool) -> Result<Value, String> {
    let project = cred(credentials, "projectId").cloned().unwrap_or_else(|| {
        if anti {
            json!("")
        } else {
            json!("useful-fuze-00000")
        }
    });
    let request_id = json!(format!("agent-{}", uuid()));
    let sid = cred(credentials, "_clientSessionId")
        .cloned()
        .and_then(|x| utils_session_manager::to_numeric_session_id(x).ok())
        .filter(|x| !x.is_null())
        .or_else(|| {
            let seed = cred(credentials, "email")
                .or_else(|| cred(credentials, "connectionId"))
                .cloned()
                .unwrap_or_else(crate::js::undefined);
            let _ = seed;
            Some(json!(format!("{}{}", uuid(), pinned::now_ms() as i64)))
        })
        .unwrap_or_else(crate::js::undefined);
    let claude = get(&gem, "messages").and_then(Value::as_array).is_some();
    let mut req = json!({
        "sessionId": sid,
        "contents": get(&gem, "contents").cloned().unwrap_or_else(crate::js::undefined),
        "systemInstruction": get(&gem, "systemInstruction")
            .cloned()
            .unwrap_or_else(crate::js::undefined),
        "generationConfig": get(&gem, "generationConfig")
            .cloned()
            .unwrap_or_else(crate::js::undefined),
        "tools": get(&gem, "tools").cloned().unwrap_or_else(crate::js::undefined)
    });
    if claude {
        let mut contents = Vec::new();
        let mut tool_names = std::collections::BTreeMap::new();
        if let Some(messages) = get(&gem, "messages").and_then(Value::as_array) {
            for message in messages {
                if text(get(message, "role")) == "assistant" {
                    if let Some(calls) = get(message, "tool_calls").and_then(Value::as_array) {
                        for call in calls {
                            let id = text(get(call, "id"));
                            let name =
                                text(get(get(call, "function").unwrap_or(&Value::Null), "name"));
                            if !id.is_empty() {
                                tool_names.insert(id, name);
                            }
                        }
                    }
                }
                if let Some(blocks) = get(message, "content").and_then(Value::as_array) {
                    for block in blocks {
                        if text(get(block, "type")) == "tool_use" {
                            let id = text(get(block, "id"));
                            let name = text(get(block, "name"));
                            if !id.is_empty() {
                                tool_names.insert(id, name);
                            }
                        }
                    }
                }
            }
            for message in messages {
                let role = if text(get(message, "role")) == "assistant" {
                    "model"
                } else {
                    "user"
                };
                let mut parts = Vec::new();
                if let Some(blocks) = get(message, "content").and_then(Value::as_array) {
                    for block in blocks {
                        match text(get(block, "type")).as_str() {
                            "text" => parts.push(json!({"text": get(block, "text").cloned().unwrap_or(Value::Null)})),
                            "tool_use" => parts.push(json!({
                                "functionCall": {"id": get(block, "id"), "name": sanitize(&text(get(block, "name"))), "args": get(block, "input").cloned().unwrap_or(json!({}))},
                                "thoughtSignature": AG_SIG
                            })),
                            "tool_result" => parts.push(json!({"functionResponse": {
                                "id": get(block, "tool_use_id"), "name": tool_names.get(&text(get(block, "tool_use_id"))).cloned().unwrap_or_else(|| "tool".into()),
                                "response": {"result": if get(block, "content").and_then(Value::as_array).is_some() { Value::String(get(block, "content").and_then(Value::as_array).map(|items| items.iter().map(|item| if text(get(item, "type")) == "json" { serde_json::to_string(item).unwrap_or_default() } else { text(get(item, "text")) }).collect::<Vec<_>>().join("\n")).unwrap_or_default()) } else { get(block, "content").cloned().unwrap_or(Value::Null) }}
                            }})),
                            _ => {}
                        }
                    }
                } else if let Some(value) = get(message, "content").and_then(Value::as_str) {
                    parts.push(json!({"text": value}));
                }
                if !parts.is_empty() {
                    contents.push(json!({"role": role, "parts": parts}));
                }
            }
        }
        req["contents"] =
            formats_gemini::normalize_gemini_contents(Value::Array(contents), Some(model.clone()))?;
        if let Some(system) = get(&gem, "system").and_then(Value::as_array) {
            let parts: Vec<Value> = system
                .iter()
                .filter_map(|part| get(part, "text").cloned())
                .map(|value| json!({"text": value}))
                .collect();
            req["systemInstruction"] = json!({"role":"user","parts":parts});
        } else if let Some(system) = get(&gem, "system").and_then(Value::as_str) {
            req["systemInstruction"] = json!({"role":"user","parts":[{"text":system}]});
        }
        let max_output = if get(&gem, "tools").is_none() {
            64000
        } else {
            32000
        };
        req["generationConfig"] = json!({
            "temperature": get(&gem, "temperature").and_then(Value::as_f64).unwrap_or(1.0),
            "maxOutputTokens": max_output
        });
        if get(&gem, "tools").is_none() {
            req.as_object_mut()
                .map(|object| object.shift_remove("tools"));
        }
        if get(&gem, "system").is_none() {
            req.as_object_mut()
                .map(|object| object.shift_remove("systemInstruction"));
        }
        if let Some(tools) = get(&gem, "tools").and_then(Value::as_array) {
            let declarations: Vec<Value> = tools
                .iter()
                .map(|tool| {
                    json!({
                        "name": sanitize(&text(get(tool, "name"))),
                        "description": text(get(tool, "description")),
                        "parameters": get(tool, "input_schema").cloned().unwrap_or(json!({"type":"object","properties":{}}))
                    })
                })
                .collect();
            if !declarations.is_empty() {
                req["tools"] = json!([{"functionDeclarations": declarations}]);
            }
        }
    }
    if !anti {
        req["contents"] = get(&gem, "contents")
            .cloned()
            .unwrap_or_else(crate::js::undefined);
        req["generationConfig"] = get(&gem, "generationConfig")
            .cloned()
            .unwrap_or_else(crate::js::undefined);
    }
    if !anti {
        req["safetySettings"] = gem["safetySettings"].clone();
    }
    if gem["tools"].as_array().is_some_and(|x| !x.is_empty()) {
        req["toolConfig"] = json!({"functionCallingConfig":{"mode":"VALIDATED"}});
    }
    if anti && claude {
        let mut ordered = Map::new();
        for key in [
            "sessionId",
            "contents",
            "generationConfig",
            "tools",
            "toolConfig",
            "systemInstruction",
        ] {
            if let Some(value) = req
                .as_object_mut()
                .and_then(|object| object.shift_remove(key))
            {
                if !crate::js::is_undefined(&value) {
                    ordered.insert(key.into(), value);
                }
            }
        }
        req = Value::Object(ordered);
    }
    Ok(
        json!({"project":project,"model":model,"userAgent":if anti{"antigravity"}else{"gemini-cli"},"requestId":request_id,"request":req}),
    )
}
fn uuid() -> String {
    let mut b = [0u8; 16];
    for x in &mut b {
        *x = (pinned::random() * 256.0).floor() as u8;
    }
    b[6] = (b[6] & 15) | 64;
    b[8] = (b[8] & 63) | 128;
    format!(
        "{}-{}-{}-{}-{}",
        hex(&b[0..4]),
        hex(&b[4..6]),
        hex(&b[6..8]),
        hex(&b[8..10]),
        hex(&b[10..])
    )
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// file.js:314-316
pub fn openai_to_gemini_request(
    model: Value,
    body: Value,
    stream: Value,
    credentials: Value,
) -> Result<Value, String> {
    let _ = stream;
    base(
        &model,
        &body,
        AG_SIG,
        cred(&credentials, "_clientSessionId"),
    )
}
/// file.js:319-340
pub fn openai_to_gemini_cli_request(
    model: Value,
    body: Value,
    stream: Value,
    credentials: Value,
) -> Result<Value, String> {
    let _ = stream;
    base(
        &model,
        &body,
        CLI_SIG,
        cred(&credentials, "_clientSessionId"),
    )
}
/// file.js:521-529
pub fn openai_to_antigravity_request(
    model: Value,
    body: &mut Value,
    stream: Value,
    credentials: Value,
) -> Result<Value, String> {
    let _ = stream;
    let model_name = match model.as_str() {
        Some(name) => name.to_ascii_lowercase(),
        None => {
            return Err(if model.is_null() {
                "TypeError: Cannot read properties of null (reading 'toLowerCase')".into()
            } else {
                "TypeError: model.toLowerCase is not a function".into()
            });
        }
    };
    if model_name.contains("claude") {
        let c = request_openai_to_claude::openai_to_claude_request_for_antigravity(
            model.clone(),
            body,
            Value::Null,
        )?;
        return envelope(&model, c, &credentials, true);
    }
    let g = base(
        &model,
        body,
        CLI_SIG,
        cred(&credentials, "_clientSessionId"),
    )?;
    envelope(&model, g, &credentials, true)
}
