//! Port of `open-sse/utils/bypassHandler.js` (ADR-047): Claude Code's warmup, count, title and
//! topic-naming requests get a fake answer without touching a provider.
//!
//! `Err` marks an input on which the original throws (a `null` message, a non-array `messages`
//! with a length): the caller defers to the original there.

use serde_json::{Map, Value, json};

use nr_xlate_consts::formats::{CLAUDE, OPENAI};
use nr_xlate_shared::{services_provider, translator_index, utils_stream_helpers};

/// `open-sse/config/runtimeConfig.js:155-157`.
const SKIP_PATTERNS: [&str; 1] = ["Please write a 5-10 word title for the following conversation:"];

// bypassHandler.js:94
const DEFAULT_BYPASS_TEXT: &str = "CLI Command Execution: Clear Terminal";

/// A fake answer: status 200, headers in the source's order (lowercased), the raw body text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BypassResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// A JS property read `v[key]` (`v?.[key]` on null reads undefined): `None` is undefined.
fn prop(value: &Value, key: &str) -> Option<Value> {
    match value {
        Value::Object(object) => object.get(key).cloned(),
        Value::Array(items) => match key {
            "length" => Some(json!(items.len())),
            _ => key
                .parse::<usize>()
                .ok()
                .and_then(|i| items.get(i).cloned()),
        },
        Value::String(text) => {
            let units: Vec<u16> = text.encode_utf16().collect();
            match key {
                "length" => Some(json!(units.len())),
                _ => key
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| units.get(i))
                    .map(|unit| Value::String(String::from_utf16_lossy(&[*unit]))),
            }
        }
        _ => None,
    }
}

/// A read that throws in JS: `x.key` on null.
fn prop_strict(value: &Value, key: &str) -> Result<Option<Value>, String> {
    if value.is_null() {
        // The original reports the V8 message without the `TypeError:` name prefix.
        return Err(format!("Cannot read properties of null (reading '{key}')"));
    }
    Ok(prop(value, key))
}

fn is_str(value: &Option<Value>, expected: &str) -> bool {
    value.as_ref().and_then(Value::as_str) == Some(expected)
}

/// `Array.prototype.join` element text: undefined and null are "".
fn join_text(value: &Option<Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(value) => nr_jsw::to_string(value),
    }
}

// bypassHandler.js:16-22
fn get_text(content: &Option<Value>) -> Result<String, String> {
    match content {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(Value::Array(items)) => {
            let mut parts = Vec::new();
            for item in items {
                if is_str(&prop_strict(item, "type")?, "text") {
                    parts.push(join_text(&prop(item, "text")));
                }
            }
            Ok(parts.join(" "))
        }
        _ => Ok(String::new()),
    }
}

/// `messages.find(m => m.role === role)`: stops at the first match; a null before it throws.
fn find_role(messages: &[Value], role: &str) -> Result<Option<Value>, String> {
    for message in messages {
        if is_str(&prop_strict(message, "role")?, role) {
            return Ok(Some(message.clone()));
        }
    }
    Ok(None)
}

/// `handleBypassRequest(body, model, userAgent, ccFilterNaming)` (bypassHandler.js:11-92).
pub fn handle_bypass_request(
    body: &Value,
    model: &str,
    user_agent: &str,
    cc_filter_naming: bool,
    now_ms: &mut dyn FnMut() -> f64,
) -> Result<Option<BypassResponse>, String> {
    // bypassHandler.js:12-13
    if !user_agent.contains("claude-cli") {
        return Ok(None);
    }
    let messages_value = prop_strict(body, "messages")?;
    let length = messages_value.as_ref().and_then(|m| prop(m, "length"));
    if !length.as_ref().is_some_and(nr_jsw::truthy) {
        return Ok(None);
    }
    // A non-array with a truthy length (a string, an object) throws at `messages.filter` or
    // reads index properties: never modelled.
    let Some(Value::Array(messages)) = messages_value else {
        return Err("messages.filter is not a function".into());
    };
    let mut should_bypass = false;
    let mut naming_bypass = false;

    // bypassHandler.js:28-31 (pattern 1: title extraction)
    let last = messages.last().cloned().unwrap_or(Value::Null);
    if is_str(&prop(&last, "role"), "assistant") {
        let content = prop(&last, "content");
        let first = content.as_ref().and_then(|c| prop(c, "0"));
        let text = first.as_ref().and_then(|f| prop(f, "text"));
        if is_str(&text, "{") {
            should_bypass = true;
        }
    }
    // bypassHandler.js:34-39 (pattern 2: warmup)
    if !should_bypass {
        let first = messages.first().and_then(|m| prop(m, "content"));
        if get_text(&first)? == "Warmup" {
            should_bypass = true;
        }
    }
    // bypassHandler.js:42-47 (pattern 3: count)
    if !should_bypass
        && messages.len() == 1
        && is_str(&prop(&messages[0], "role"), "user")
        && get_text(&prop(&messages[0], "content"))? == "count"
    {
        should_bypass = true;
    }
    // bypassHandler.js:50-56 (pattern 4: skip patterns)
    if !should_bypass {
        let mut texts = Vec::new();
        for message in &messages {
            if is_str(&prop_strict(message, "role")?, "user") {
                texts.push(get_text(&prop(message, "content"))?);
            }
        }
        let user_text = texts.join(" ");
        if SKIP_PATTERNS
            .iter()
            .any(|pattern| user_text.contains(pattern))
        {
            should_bypass = true;
        }
    }
    // bypassHandler.js:60-71 (pattern 5: Claude Code topic naming)
    if !should_bypass && cc_filter_naming {
        let system_message = find_role(&messages, "system")?;
        let from_messages = get_text(&system_message.as_ref().and_then(|m| prop(m, "content")))?;
        let from_body = match prop(body, "system") {
            Some(Value::Array(items)) => {
                let mut parts = Vec::new();
                for item in &items {
                    if is_str(&prop_strict(item, "type")?, "text") {
                        parts.push(join_text(&prop(item, "text")));
                    }
                }
                parts.join(" ")
            }
            Some(Value::String(text)) => text,
            _ => String::new(),
        };
        let system_text = if from_messages.is_empty() {
            from_body
        } else {
            from_messages
        };
        if system_text.contains("isNewTopic") {
            should_bypass = true;
            naming_bypass = true;
        }
    }
    if !should_bypass {
        return Ok(None);
    }

    // bypassHandler.js:75-76
    let source_format = services_provider::detect_format(body.clone())?;
    let stream = prop(body, "stream") != Some(Value::Bool(false));
    // bypassHandler.js:79-87
    let text = if naming_bypass {
        let user_message = find_role(&messages, "user")?;
        let user_text = get_text(&user_message.as_ref().and_then(|m| prop(m, "content")))?;
        let title = title_words(&user_text);
        Some(nr_jsw::stringify(
            &json!({"isNewTopic": true, "title": title}),
        ))
    } else {
        None
    };
    let text = text.as_deref().unwrap_or(DEFAULT_BYPASS_TEXT);
    let response = if stream {
        create_streaming_response(&source_format, model, text, now_ms)?
    } else {
        create_non_streaming_response(&source_format, model, text, now_ms)?
    };
    Ok(Some(response))
}

/// `userText.trim().split(/\s+/).slice(0, 3).join(" ")` (bypassHandler.js:82).
fn title_words(text: &str) -> String {
    let trimmed = nr_jsw::trim(text);
    trimmed
        .split(is_js_whitespace)
        .filter(|word| !word.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join(" ")
}

/// JS `\s`: WhiteSpace and LineTerminator (U+FEFF included, U+0085 excluded).
fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

// bypassHandler.js:99-122
fn create_openai_response(model: &Value, text: &str, now_ms: &mut dyn FnMut() -> f64) -> Value {
    let id = format!("chatcmpl-{}", nr_jsw::number_to_string(now_ms()));
    let created = (now_ms() / 1000.0).floor();
    json!({
        "id": id,
        "object": "chat.completion",
        "created": nr_jsw::number(created),
        "model": model,
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": text},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
    })
}

// bypassHandler.js:279-313
fn create_openai_streaming_chunks(complete: &Value) -> Vec<Value> {
    let content = complete["choices"][0]["message"]["content"].clone();
    vec![
        json!({
            "id": complete["id"], "object": "chat.completion.chunk", "created": complete["created"],
            "model": complete["model"],
            "choices": [{"index": 0, "delta": {"role": "assistant", "content": content}, "finish_reason": null}]
        }),
        json!({
            "id": complete["id"], "object": "chat.completion.chunk", "created": complete["created"],
            "model": complete["model"],
            "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
            "usage": complete["usage"]
        }),
    ]
}

/// The translated items of every chunk plus the flush (`translated?.length > 0`).
fn translate_all(
    source_format: &Value,
    model: &str,
    chunks: Vec<Value>,
) -> Result<Vec<Value>, String> {
    let mut state = translator_index::init_state(source_format.clone())?;
    if let Some(object) = state.as_object_mut() {
        object.insert("model".into(), Value::String(model.to_owned()));
    }
    let mut out = Vec::new();
    for chunk in chunks.into_iter().chain([Value::Null]) {
        // JS `translateResponse(FORMATS.OPENAI, sourceFormat, chunk, state)`.
        let translated = translator_index::translate_response(
            json!(OPENAI),
            source_format.clone(),
            chunk,
            &mut state,
        )?;
        if let Value::Array(items) = translated {
            out.extend(items);
        }
    }
    Ok(out)
}

/// `Response.headers` iterates names alphabetically, not insertion order.
fn json_headers() -> Vec<(String, String)> {
    vec![
        ("access-control-allow-origin".into(), "*".into()),
        ("content-type".into(), "application/json".into()),
    ]
}

// bypassHandler.js:128-176
fn create_non_streaming_response(
    source_format: &Value,
    model: &str,
    text: &str,
    now_ms: &mut dyn FnMut() -> f64,
) -> Result<BypassResponse, String> {
    let model_value = Value::String(model.to_owned());
    let openai = create_openai_response(&model_value, text, now_ms);
    if source_format.as_str() == Some(OPENAI) {
        return Ok(BypassResponse {
            status: 200,
            headers: json_headers(),
            body: nr_jsw::stringify(&openai),
        });
    }
    let translated = translate_all(
        source_format,
        model,
        create_openai_streaming_chunks(&openai),
    )?;
    let merged = merge_chunks_to_response(&translated, source_format, now_ms)?;
    Ok(BypassResponse {
        status: 200,
        headers: json_headers(),
        body: nr_jsw::stringify(&merged),
    })
}

// bypassHandler.js:182-224
fn create_streaming_response(
    source_format: &Value,
    model: &str,
    text: &str,
    now_ms: &mut dyn FnMut() -> f64,
) -> Result<BypassResponse, String> {
    let model_value = Value::String(model.to_owned());
    let openai = create_openai_response(&model_value, text, now_ms);
    let translated = translate_all(
        source_format,
        model,
        create_openai_streaming_chunks(&openai),
    )?;
    let mut body = String::new();
    for item in translated {
        let frame = utils_stream_helpers::format_sse(item, source_format.clone())?;
        body.push_str(frame.as_str().unwrap_or_default());
    }
    body.push_str("data: [DONE]\n\n");
    // `Response.headers` iteration is lexicographic (the F4c wire contract).
    let headers = vec![
        ("access-control-allow-origin".into(), "*".into()),
        ("cache-control".into(), "no-cache".into()),
        ("connection".into(), "keep-alive".into()),
        ("content-type".into(), "text/event-stream".into()),
    ];
    Ok(BypassResponse {
        status: 200,
        headers,
        body,
    })
}

/// `{...(x || {})}` of a usage value: only an object has own enumerable keys here.
fn spread_into(target: &mut Map<String, Value>, value: &Option<Value>) -> Result<(), String> {
    match value {
        None | Some(Value::Null | Value::Bool(_) | Value::Number(_)) => Ok(()),
        Some(Value::Object(object)) => {
            for (key, item) in object {
                target.insert(key.clone(), item.clone());
            }
            Ok(())
        }
        Some(_) => Err("unsupported: usage spread of a string or an array".into()),
    }
}

// bypassHandler.js:230-274
fn merge_chunks_to_response(
    chunks: &[Value],
    source_format: &Value,
    now_ms: &mut dyn FnMut() -> f64,
) -> Result<Value, String> {
    let Some(last) = chunks.last() else {
        return Ok(create_openai_response(
            &json!("unknown"),
            DEFAULT_BYPASS_TEXT,
            now_ms,
        ));
    };
    let mut final_chunk = last.clone();
    if source_format.as_str() == Some(CLAUDE) {
        let find = |kind: &str| -> Result<Option<Value>, String> {
            for chunk in chunks {
                if is_str(&prop_strict(chunk, "type")?, kind) {
                    return Ok(Some(chunk.clone()));
                }
            }
            Ok(None)
        };
        if find("message_stop")?.is_some() {
            let message_delta = find("message_delta")?;
            let message_start = find("message_start")?;
            let start_message = message_start.as_ref().and_then(|s| prop(s, "message"));
            if let Some(mut message) = start_message.filter(nr_jsw::truthy) {
                let start_usage = prop(&message, "usage");
                let delta_usage = message_delta.as_ref().and_then(|d| prop(d, "usage"));
                let truthy = |v: &Option<Value>| v.as_ref().is_some_and(nr_jsw::truthy);
                if truthy(&start_usage) || truthy(&delta_usage) {
                    let mut usage = Map::new();
                    spread_into(&mut usage, &start_usage.clone().filter(nr_jsw::truthy))?;
                    spread_into(&mut usage, &delta_usage.filter(nr_jsw::truthy))?;
                    for key in [
                        "cache_read_input_tokens",
                        "cache_creation_input_tokens",
                        "input_tokens",
                    ] {
                        if let Some(value) = start_usage.as_ref().and_then(|u| prop(u, key)) {
                            usage.insert(key.into(), value);
                        }
                    }
                    if let Some(object) = message.as_object_mut() {
                        object.insert("usage".into(), Value::Object(usage));
                    }
                }
                final_chunk = message;
            }
        }
    }
    Ok(final_chunk)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock() -> impl FnMut() -> f64 {
        || 1_700_000_000_123.0
    }

    #[test]
    fn only_claude_cli_requests_are_considered() {
        let body = json!({"messages": [{"role": "user", "content": "Warmup"}]});
        let mut now = clock();
        assert_eq!(
            handle_bypass_request(&body, "m", "curl/8", false, &mut now),
            Ok(None)
        );
        let answer = handle_bypass_request(&body, "m", "claude-cli/1.0", false, &mut now).unwrap();
        assert!(answer.is_some());
    }

    #[test]
    fn openai_non_streaming_warmup_answer() {
        let body = json!({"stream": false, "messages": [{"role": "user", "content": "Warmup"}]});
        let mut now = clock();
        let answer = handle_bypass_request(&body, "gpt-x", "claude-cli", false, &mut now)
            .unwrap()
            .unwrap();
        assert_eq!(answer.headers, json_headers());
        assert_eq!(
            answer.body,
            concat!(
                r#"{"id":"chatcmpl-1700000000123","object":"chat.completion","created":1700000000,"model":"gpt-x","#,
                r#""choices":[{"index":0,"message":{"role":"assistant","content":"CLI Command Execution: Clear Terminal"},"#,
                r#""finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#
            )
        );
    }

    #[test]
    fn naming_needs_the_setting_and_takes_three_words() {
        let body = json!({
            "messages": [{"role": "system", "content": "reply isNewTopic"}, {"role": "user", "content": "  fix the  login bug now "}]
        });
        let mut now = clock();
        assert_eq!(
            handle_bypass_request(&body, "m", "claude-cli", false, &mut now),
            Ok(None)
        );
        let answer = handle_bypass_request(&body, "m", "claude-cli", true, &mut now)
            .unwrap()
            .unwrap();
        assert!(
            answer
                .body
                .contains(r#"{\"isNewTopic\":true,\"title\":\"fix the login\"}"#),
            "{}",
            answer.body
        );
        assert!(answer.body.ends_with("data: [DONE]\n\n"));
    }

    #[test]
    fn shared_hub_turns_openai_chunk_into_claude_events() {
        let body =
            json!({"system": "isNewTopic", "messages": [{"role": "user", "content": "Warmup"}]});
        assert!(nr_jsw::has_own(&body, "system"));
        let source = services_provider::detect_format(body).unwrap();
        assert_eq!(source, json!(CLAUDE));
        let mut state = translator_index::init_state(source.clone()).unwrap();
        let converted = translator_index::translate_response(
            json!(OPENAI),
            source,
            json!({"id":"chatcmpl-1700000000123","model":"m","choices":[{"delta":{"role":"assistant","content":"x"},"finish_reason":null}]}),
            &mut state,
        )
        .unwrap();
        assert_eq!(converted[0]["type"], "message_start");
    }

    #[test]
    fn a_null_message_defers() {
        let body = json!({"messages": [null, {"role": "user", "content": "hello"}]});
        let mut now = clock();
        assert!(handle_bypass_request(&body, "m", "claude-cli", false, &mut now).is_err());
        let body = json!({"messages": "abc"});
        assert!(handle_bypass_request(&body, "m", "claude-cli", false, &mut now).is_err());
    }

    #[test]
    fn title_split_uses_js_whitespace() {
        assert_eq!(
            title_words("\u{FEFF}a\u{0085}b c d"),
            "a\u{0085}b c d"
                .split(' ')
                .take(3)
                .collect::<Vec<_>>()
                .join(" ")
        );
        assert_eq!(title_words("   "), "");
    }
}
