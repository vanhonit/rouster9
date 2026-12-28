//! Ports of `open-sse/utils/usageTracking.js` and `requestDetail.js` usage mapping.
use serde_json::{Map, Value, json};

fn prop(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or_else(nr_jsw::undefined)
}

fn zero(value: Value) -> Value {
    if nr_jsw::is_undefined(&value) || value.is_null() {
        json!(0)
    } else {
        value
    }
}

fn coalesce(first: Value, second: Value) -> Value {
    if nr_jsw::is_undefined(&first) || first.is_null() {
        second
    } else {
        first
    }
}

fn add_numbers(left: &Value, right: &Value) -> Value {
    json!(left.as_i64().unwrap_or(0) + right.as_i64().unwrap_or(0))
}

/// `extractUsageFromResponse` (`open-sse/handlers/chatCore/requestDetail.js:24-42`).
/// The JS object literal keeps these properties even when their values are undefined.
pub fn usage_tokens_from_response(response: &Value) -> Value {
    if !response.is_object() {
        return Value::Null;
    }
    let usage = response.get("usage").cloned().unwrap_or_else(|| json!({}));
    // requestDetail.js:33-42, Claude and Responses API.
    if !nr_jsw::is_undefined(&prop(&usage, "input_tokens")) {
        return json!({
            "prompt_tokens": zero(prop(&usage, "input_tokens")),
            "completion_tokens": zero(prop(&usage, "output_tokens")),
            "cached_tokens": coalesce(
                prop(&usage, "cached_tokens"),
                prop(&prop(&usage, "input_tokens_details"), "cached_tokens"),
            ),
            "cache_read_input_tokens": prop(&usage, "cache_read_input_tokens"),
            "cache_creation_input_tokens": prop(&usage, "cache_creation_input_tokens"),
            "cache_creation_1h_input_tokens": prop(&prop(&usage, "cache_creation"), "ephemeral_1h_input_tokens"),
        });
    }
    // requestDetail.js:45-52, OpenAI Chat Completions.
    if !nr_jsw::is_undefined(&prop(&usage, "prompt_tokens")) {
        return json!({
            "prompt_tokens": zero(prop(&usage, "prompt_tokens")),
            "completion_tokens": zero(prop(&usage, "completion_tokens")),
            "cached_tokens": coalesce(
                prop(&usage, "cached_tokens"),
                prop(&prop(&usage, "prompt_tokens_details"), "cached_tokens"),
            ),
            "reasoning_tokens": prop(&prop(&usage, "completion_tokens_details"), "reasoning_tokens"),
        });
    }
    let usage_metadata = response.get("usageMetadata").cloned().or_else(|| {
        response
            .get("response")
            .and_then(|v| v.get("usageMetadata"))
            .cloned()
    });
    if let Some(meta) = usage_metadata {
        return json!({
            "prompt_tokens": zero(prop(&meta, "promptTokenCount")),
            "completion_tokens": zero(prop(&meta, "candidatesTokenCount")),
            "cached_tokens": zero(prop(&meta, "cachedContentTokenCount")),
            "reasoning_tokens": zero(prop(&meta, "thoughtsTokenCount")),
        });
    }
    if response.get("done") == Some(&Value::Bool(true))
        && (response.get("prompt_eval_count").is_some() || response.get("eval_count").is_some())
    {
        let prompt = zero(prop(response, "prompt_eval_count"));
        let completion = zero(prop(response, "eval_count"));
        return json!({
            "prompt_tokens": prompt.clone(),
            "completion_tokens": completion.clone(),
            "total_tokens": add_numbers(&prompt, &completion),
            "cached_tokens": zero(prop(response, "prompt_eval_cached_count")),
        });
    }
    Value::Null
}

// ---------------------------------------------------------------------------------------------
// `open-sse/utils/usageTracking.js`, ported statement by statement. An absent property and the
// undefined marker are both JS `undefined`; `null` is JS null.
// ---------------------------------------------------------------------------------------------

/// The values of `open-sse/translator/formats.js` this module reads.
mod formats {
    pub const OPENAI: &str = "openai";
    pub const CLAUDE: &str = "claude";
    pub const GEMINI: &str = "gemini";
    pub const GEMINI_CLI: &str = "gemini-cli";
    pub const ANTIGRAVITY: &str = "antigravity";
    pub const OPENAI_RESPONSES: &str = "openai-responses";
    pub const OPENAI_RESPONSE: &str = "openai-response";
}

/// usageTracking.js:21.
const BUFFER_TOKENS: f64 = 2000.0;

/// `typeof v === "object"` for a defined value (arrays and null included).
fn is_js_object(value: &Value) -> bool {
    !nr_jsw::is_undefined(value) && (value.is_object() || value.is_array() || value.is_null())
}

/// `v && typeof v === "object"`.
fn is_truthy_object(value: &Value) -> bool {
    nr_jsw::truthy(value) && is_js_object(value)
}

/// `obj[key] !== undefined` for a property of a spread copy.
fn defined(value: Option<&Value>) -> bool {
    value.is_some_and(|v| !nr_jsw::is_undefined(v))
}

/// `v[key]`: the undefined marker for an absent key or a value without properties.
fn get(value: &Value, key: &str) -> Value {
    match value {
        Value::Object(map) if !nr_jsw::is_undefined(value) => {
            map.get(key).cloned().unwrap_or_else(nr_jsw::undefined)
        }
        _ => nr_jsw::undefined(),
    }
}

/// `a ?? b`.
fn nullish(first: Value, second: Value) -> Value {
    if nr_jsw::is_undefined(&first) || first.is_null() {
        second
    } else {
        first
    }
}

/// `a || b`.
fn or(first: Value, second: Value) -> Value {
    if nr_jsw::truthy(&first) {
        first
    } else {
        second
    }
}

/// `v || 0`.
fn or_zero(value: Value) -> Value {
    or(value, json!(0))
}

/// `v != null`.
fn not_nullish(value: &Value) -> bool {
    !nr_jsw::is_undefined(value) && !value.is_null()
}

/// A JS number as a JSON value: an integral double is written as an integer so serde_json and
/// `JSON.stringify` agree; NaN and the infinities have no JSON form (`JSON.stringify` -> null).
fn number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        return json!(value as i64);
    }
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// JS `a + b` over two defined JSON values (a string or an object operand concatenates).
fn js_add(left: &Value, right: &Value) -> Value {
    let stringy = |v: &Value| matches!(v, Value::String(_) | Value::Array(_) | Value::Object(_));
    if stringy(left) || stringy(right) {
        let text = format!(
            "{}{}",
            nr_jsw::js_to_string(left),
            nr_jsw::js_to_string(right)
        );
        return Value::String(text);
    }
    number(nr_jsw::to_number(left) + nr_jsw::to_number(right))
}

/// `{ ...value }`: an object copies its properties, an array its indexes, a primitive nothing.
fn spread(value: &Value) -> Map<String, Value> {
    match value {
        Value::Object(map) if !nr_jsw::is_undefined(value) => map.clone(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, item)| (index.to_string(), item.clone()))
            .collect(),
        _ => Map::new(),
    }
}

/// An object literal handed to `normalizeUsage`; undefined members stay as markers.
fn literal(entries: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in entries {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}

/// `addBufferToUsage` (usageTracking.js:33-57).
pub fn add_buffer_to_usage(usage: &Value) -> Value {
    // usageTracking.js:34.
    if !is_truthy_object(usage) {
        return usage.clone();
    }
    // usageTracking.js:36.
    let mut result = spread(usage);
    let buffer = json!(BUFFER_TOKENS as i64);
    // usageTracking.js:39-41 (Claude format).
    if defined(result.get("input_tokens")) {
        let value = js_add(&result["input_tokens"], &buffer);
        result.insert("input_tokens".into(), value);
    }
    // usageTracking.js:44-46 (OpenAI format).
    if defined(result.get("prompt_tokens")) {
        let value = js_add(&result["prompt_tokens"], &buffer);
        result.insert("prompt_tokens".into(), value);
    }
    // usageTracking.js:49-54.
    if defined(result.get("total_tokens")) {
        let value = js_add(&result["total_tokens"], &buffer);
        result.insert("total_tokens".into(), value);
    } else if defined(result.get("prompt_tokens")) && defined(result.get("completion_tokens")) {
        let value = js_add(&result["prompt_tokens"], &result["completion_tokens"]);
        result.insert("total_tokens".into(), value);
    }
    // usageTracking.js:56.
    Value::Object(result)
}

/// usageTracking.js:75-79.
const CLAUDE_FIELDS: &[&str] = &[
    "input_tokens",
    "output_tokens",
    "cache_read_input_tokens",
    "cache_creation_input_tokens",
    "estimated",
];
/// usageTracking.js:80-84.
const GEMINI_FIELDS: &[&str] = &[
    "promptTokenCount",
    "candidatesTokenCount",
    "totalTokenCount",
    "cachedContentTokenCount",
    "thoughtsTokenCount",
    "estimated",
];
/// usageTracking.js:85-89.
const RESPONSES_FIELDS: &[&str] = &[
    "input_tokens",
    "output_tokens",
    "input_tokens_details",
    "output_tokens_details",
    "estimated",
];
/// usageTracking.js:91-96.
const DEFAULT_FIELDS: &[&str] = &[
    "prompt_tokens",
    "completion_tokens",
    "total_tokens",
    "cached_tokens",
    "reasoning_tokens",
    "prompt_tokens_details",
    "completion_tokens_details",
    "estimated",
];

/// `filterUsageForFormat` (usageTracking.js:59-112).
pub fn filter_usage_for_format(usage: &Value, target_format: &Value) -> Value {
    // usageTracking.js:60.
    if !is_truthy_object(usage) {
        return usage.clone();
    }
    // usageTracking.js:100: `formatFields[targetFormat]`, a lookup by the key's string form.
    let key = nr_jsw::js_to_string(target_format);
    let mut fields: Option<&[&str]> = match key.as_str() {
        formats::CLAUDE => Some(CLAUDE_FIELDS),
        formats::GEMINI => Some(GEMINI_FIELDS),
        formats::OPENAI_RESPONSES => Some(RESPONSES_FIELDS),
        "default" => Some(DEFAULT_FIELDS),
        _ => None,
    };
    // usageTracking.js:103-109.
    let target = target_format.as_str();
    if target == Some(formats::GEMINI_CLI) || target == Some(formats::ANTIGRAVITY) {
        fields = Some(GEMINI_FIELDS);
    } else if target == Some(formats::OPENAI_RESPONSE) {
        fields = Some(RESPONSES_FIELDS);
    } else if fields.is_none() {
        fields = Some(DEFAULT_FIELDS);
    }
    // usageTracking.js:63-71 (pickFields).
    let mut filtered = Map::new();
    for field in fields.unwrap_or(DEFAULT_FIELDS) {
        let value = match usage {
            Value::Array(items) => field
                .parse::<usize>()
                .ok()
                .and_then(|i| items.get(i).cloned())
                .unwrap_or_else(nr_jsw::undefined),
            _ => get(usage, field),
        };
        if !nr_jsw::is_undefined(&value) {
            filtered.insert((*field).to_owned(), value);
        }
    }
    Value::Object(filtered)
}

/// The usage of the last chunk of a translated stream (stream.js:457-460), with the cached tokens
/// of Claude under the OpenAI names. The original drops them for an OpenAI client (ADR-063).
/// `prompt_tokens` already includes them (claude-to-openai.js:38,144).
pub fn client_usage(usage: &Value, client_format: &Value) -> Value {
    let mut shown = filter_usage_for_format(&add_buffer_to_usage(usage), client_format);
    let counted = ["cached_tokens", "prompt_tokens_details"]
        .iter()
        .any(|key| nr_jsw::truthy(&get(&shown, key)));
    if counted || nr_jsw::is_undefined(&get(&shown, "prompt_tokens")) {
        return shown;
    }
    let mut details = Map::new();
    for (name, claude_name) in [
        ("cached_tokens", "cache_read_input_tokens"),
        ("cache_creation_tokens", "cache_creation_input_tokens"),
    ] {
        let count = get(usage, claude_name);
        if count.as_f64().is_some_and(|count| count > 0.0) {
            details.insert(name.to_owned(), count);
        }
    }
    if !details.is_empty() {
        shown["prompt_tokens_details"] = Value::Object(details);
    }
    shown
}

/// `normalizeUsage` (usageTracking.js:117-146).
pub fn normalize_usage(usage: &Value) -> Value {
    // usageTracking.js:118.
    if !nr_jsw::truthy(usage) || !usage.is_object() || nr_jsw::is_undefined(usage) {
        return Value::Null;
    }
    // usageTracking.js:120-125.
    let mut normalized = Map::new();
    let mut assign_number = |key: &str, value: Value| {
        if !not_nullish(&value) {
            return;
        }
        let numeric = nr_jsw::to_number(&value);
        if numeric.is_finite() {
            normalized.insert(key.to_owned(), number(numeric));
        }
    };
    // usageTracking.js:127-134.
    assign_number("prompt_tokens", get(usage, "prompt_tokens"));
    assign_number("completion_tokens", get(usage, "completion_tokens"));
    assign_number("total_tokens", get(usage, "total_tokens"));
    assign_number(
        "cache_read_input_tokens",
        get(usage, "cache_read_input_tokens"),
    );
    assign_number(
        "cache_creation_input_tokens",
        get(usage, "cache_creation_input_tokens"),
    );
    let one_hour = nullish(
        get(usage, "cache_creation_1h_input_tokens"),
        get(&get(usage, "cache_creation"), "ephemeral_1h_input_tokens"),
    );
    assign_number("cache_creation_1h_input_tokens", one_hour);
    assign_number("cached_tokens", get(usage, "cached_tokens"));
    assign_number("reasoning_tokens", get(usage, "reasoning_tokens"));
    // usageTracking.js:137-142.
    let prompt_details = get(usage, "prompt_tokens_details");
    if is_truthy_object(&prompt_details) {
        normalized.insert("prompt_tokens_details".into(), prompt_details);
    }
    let completion_details = get(usage, "completion_tokens_details");
    if is_truthy_object(&completion_details) {
        normalized.insert("completion_tokens_details".into(), completion_details);
    }
    // usageTracking.js:144-145.
    if normalized.is_empty() {
        return Value::Null;
    }
    Value::Object(normalized)
}

/// `hasValidUsage` (usageTracking.js:221-238).
pub fn has_valid_usage(usage: &Value) -> bool {
    // usageTracking.js:222.
    if !is_truthy_object(usage) {
        return false;
    }
    // usageTracking.js:225-235.
    [
        "prompt_tokens",
        "completion_tokens",
        "total_tokens",
        "input_tokens",
        "output_tokens",
        "promptTokenCount",
        "candidatesTokenCount",
    ]
    .iter()
    .any(|field| get(usage, field).as_f64().is_some_and(|value| value > 0.0))
}

/// `extractUsage` (usageTracking.js:243-322). `null` is `Value::Null`.
pub fn extract_usage(chunk: &Value) -> Value {
    // usageTracking.js:244.
    if !is_truthy_object(chunk) {
        return Value::Null;
    }
    let chunk_type = get(chunk, "type");
    // usageTracking.js:249-258: Claude message_start.
    let message_usage = get(&get(chunk, "message"), "usage");
    if chunk_type.as_str() == Some("message_start") && is_truthy_object(&message_usage) {
        let u = message_usage;
        return normalize_usage(&literal(vec![
            ("prompt_tokens", or_zero(get(&u, "input_tokens"))),
            ("completion_tokens", or_zero(get(&u, "output_tokens"))),
            (
                "cache_read_input_tokens",
                get(&u, "cache_read_input_tokens"),
            ),
            (
                "cache_creation_input_tokens",
                get(&u, "cache_creation_input_tokens"),
            ),
            (
                "cache_creation_1h_input_tokens",
                get(&get(&u, "cache_creation"), "ephemeral_1h_input_tokens"),
            ),
        ]));
    }
    // usageTracking.js:261-269: Claude message_delta.
    let usage = get(chunk, "usage");
    if chunk_type.as_str() == Some("message_delta") && is_truthy_object(&usage) {
        return normalize_usage(&literal(vec![
            ("prompt_tokens", or_zero(get(&usage, "input_tokens"))),
            ("completion_tokens", or_zero(get(&usage, "output_tokens"))),
            (
                "cache_read_input_tokens",
                get(&usage, "cache_read_input_tokens"),
            ),
            (
                "cache_creation_input_tokens",
                get(&usage, "cache_creation_input_tokens"),
            ),
            (
                "cache_creation_1h_input_tokens",
                get(&get(&usage, "cache_creation"), "ephemeral_1h_input_tokens"),
            ),
        ]));
    }
    // usageTracking.js:272-282: OpenAI Responses response.completed / response.done.
    let response_usage = get(&get(chunk, "response"), "usage");
    let completed = matches!(
        chunk_type.as_str(),
        Some("response.completed" | "response.done")
    );
    if completed && is_truthy_object(&response_usage) {
        let u = response_usage;
        let cached_tokens = get(&get(&u, "input_tokens_details"), "cached_tokens");
        let details = if nr_jsw::truthy(&cached_tokens) {
            json!({"cached_tokens": cached_tokens.clone()})
        } else {
            nr_jsw::undefined()
        };
        let prompt = or(
            or(get(&u, "input_tokens"), get(&u, "prompt_tokens")),
            json!(0),
        );
        let completion = or(
            or(get(&u, "output_tokens"), get(&u, "completion_tokens")),
            json!(0),
        );
        return normalize_usage(&literal(vec![
            ("prompt_tokens", prompt),
            ("completion_tokens", completion),
            ("cached_tokens", cached_tokens),
            (
                "reasoning_tokens",
                get(&get(&u, "output_tokens_details"), "reasoning_tokens"),
            ),
            ("prompt_tokens_details", details),
        ]));
    }
    // usageTracking.js:285-294: OpenAI, DeepSeek's prompt_cache_hit_tokens included.
    if is_truthy_object(&usage) && !nr_jsw::is_undefined(&get(&usage, "prompt_tokens")) {
        let prompt_details = get(&usage, "prompt_tokens_details");
        let completion_details = get(&usage, "completion_tokens_details");
        let cached = or(
            get(&prompt_details, "cached_tokens"),
            get(&usage, "prompt_cache_hit_tokens"),
        );
        return normalize_usage(&literal(vec![
            ("prompt_tokens", get(&usage, "prompt_tokens")),
            (
                "completion_tokens",
                or_zero(get(&usage, "completion_tokens")),
            ),
            ("cached_tokens", cached),
            (
                "reasoning_tokens",
                get(&completion_details, "reasoning_tokens"),
            ),
            ("prompt_tokens_details", prompt_details),
            ("completion_tokens_details", completion_details),
        ]));
    }
    // usageTracking.js:298-307: Gemini (Antigravity wraps it in `response`).
    let usage_meta = or(
        get(chunk, "usageMetadata"),
        get(&get(chunk, "response"), "usageMetadata"),
    );
    if is_truthy_object(&usage_meta) {
        return normalize_usage(&literal(vec![
            (
                "prompt_tokens",
                or_zero(get(&usage_meta, "promptTokenCount")),
            ),
            (
                "completion_tokens",
                or_zero(get(&usage_meta, "candidatesTokenCount")),
            ),
            ("total_tokens", get(&usage_meta, "totalTokenCount")),
            ("cached_tokens", get(&usage_meta, "cachedContentTokenCount")),
            ("reasoning_tokens", get(&usage_meta, "thoughtsTokenCount")),
        ]));
    }
    // usageTracking.js:312-319: Ollama NDJSON.
    let prompt_eval = get(chunk, "prompt_eval_count");
    if get(chunk, "done") == Value::Bool(true) && prompt_eval.is_number() {
        let prompt = or_zero(prompt_eval);
        let eval = or_zero(get(chunk, "eval_count"));
        let total = js_add(&prompt, &eval);
        return normalize_usage(&literal(vec![
            ("prompt_tokens", prompt),
            ("completion_tokens", eval),
            ("total_tokens", total),
            (
                "cached_tokens",
                or_zero(get(chunk, "prompt_eval_cached_count")),
            ),
        ]));
    }
    // usageTracking.js:321.
    Value::Null
}

/// `mergeUsage` (usageTracking.js:335-356).
pub fn merge_usage(previous: &Value, next: &Value) -> Value {
    // usageTracking.js:336-337.
    if !nr_jsw::truthy(previous) {
        return if nr_jsw::truthy(next) {
            next.clone()
        } else {
            Value::Null
        };
    }
    if !nr_jsw::truthy(next) {
        return previous.clone();
    }
    // usageTracking.js:338-341.
    let mut merged = spread(previous);
    let next_has_cache = not_nullish(&get(next, "cache_read_input_tokens"))
        || not_nullish(&get(next, "cache_creation_input_tokens"));
    let previous_has_cache = not_nullish(&get(previous, "cache_read_input_tokens"))
        || not_nullish(&get(previous, "cache_creation_input_tokens"));
    let prefer_next_input =
        next_has_cache && !previous_has_cache && not_nullish(&get(next, "prompt_tokens"));
    // usageTracking.js:342-354 (`Object.entries(next)`).
    for (key, value) in spread(next) {
        if let Some(v) = value.as_f64().filter(|v| v.is_finite()) {
            if key == "prompt_tokens" && prefer_next_input {
                merged.insert(key, value);
            } else {
                // `Math.max(typeof merged[k] === "number" ? merged[k] : 0, v)`.
                let old = merged.get(&key).and_then(Value::as_f64).unwrap_or(0.0);
                merged.insert(key, number(old.max(v)));
            }
        } else if is_truthy_object(&value) {
            merged.insert(key, value);
        }
    }
    // usageTracking.js:355.
    Value::Object(merged)
}

/// `estimateInputTokens` (usageTracking.js:362-376).
pub fn estimate_input_tokens(body: &Value) -> f64 {
    if !is_truthy_object(body) {
        return 0.0;
    }
    let total_chars = nr_jsw::stringify(body).encode_utf16().count() as f64;
    (total_chars / 4.0).ceil()
}

/// `estimateOutputTokens` (usageTracking.js:381-384).
pub fn estimate_output_tokens(content_length: f64) -> f64 {
    // `!contentLength || contentLength <= 0`: NaN and 0 are falsy.
    if content_length.is_nan() || content_length <= 0.0 {
        return 0.0;
    }
    (content_length / 4.0).floor().max(1.0)
}

/// `formatUsage` (usageTracking.js:392-409).
pub fn format_usage(input_tokens: f64, output_tokens: f64, target_format: &Value) -> Value {
    if target_format.as_str() == Some(formats::CLAUDE) {
        return add_buffer_to_usage(&json!({
            "input_tokens": number(input_tokens),
            "output_tokens": number(output_tokens),
            "estimated": true,
        }));
    }
    add_buffer_to_usage(&json!({
        "prompt_tokens": number(input_tokens),
        "completion_tokens": number(output_tokens),
        "total_tokens": number(input_tokens + output_tokens),
        "estimated": true,
    }))
}

/// `estimateUsage` (usageTracking.js:417-423); an undefined `targetFormat` is OPENAI.
pub fn estimate_usage(body: &Value, content_length: f64, target_format: &Value) -> Value {
    let target = if nr_jsw::is_undefined(target_format) {
        json!(formats::OPENAI)
    } else {
        target_format.clone()
    };
    format_usage(
        estimate_input_tokens(body),
        estimate_output_tokens(content_length),
        &target,
    )
}

/// `logUsage` (usageTracking.js:428-462). Silent unless `LOG_USAGE_VERBOSE=1`
/// (usageTracking.js:8, read once at load like the original's module constant).
pub fn log_usage(provider: &Value, usage: &Value, connection_id: &Value, time: &str) {
    // usageTracking.js:429.
    if !is_truthy_object(usage) {
        return;
    }
    // usageTracking.js:433.
    static DEBUG_USAGE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let verbose =
        DEBUG_USAGE.get_or_init(|| std::env::var("LOG_USAGE_VERBOSE").ok().as_deref() == Some("1"));
    if !verbose {
        return;
    }
    // usageTracking.js:435-442.
    let p = if nr_jsw::truthy(provider) {
        nr_jsw::js_to_string(provider).to_uppercase()
    } else {
        "UNKNOWN".to_owned()
    };
    let in_tokens = or_zero(or(get(usage, "prompt_tokens"), get(usage, "input_tokens")));
    let out_tokens = or_zero(or(
        get(usage, "completion_tokens"),
        get(usage, "output_tokens"),
    ));
    let account = if nr_jsw::truthy(connection_id) {
        let units: Vec<u16> = nr_jsw::js_to_string(connection_id).encode_utf16().collect();
        format!(
            "{}...",
            String::from_utf16_lossy(&units[..units.len().min(8)])
        )
    } else {
        "unknown".to_owned()
    };
    // usageTracking.js:444.
    let mut message = format!(
        "[{time}] 📊 \x1b[32m[USAGE] {p} | in={} | out={} | account={account}\x1b[0m",
        nr_jsw::js_to_string(&in_tokens),
        nr_jsw::js_to_string(&out_tokens)
    );
    // usageTracking.js:447-449.
    if nr_jsw::truthy(&get(usage, "estimated")) {
        message.push_str(" \x1b[33m(estimated)\x1b[0m");
    }
    // usageTracking.js:452-459.
    let cache_read = or(
        or(
            get(usage, "cache_read_input_tokens"),
            get(usage, "cached_tokens"),
        ),
        get(&get(usage, "prompt_tokens_details"), "cached_tokens"),
    );
    if nr_jsw::truthy(&cache_read) {
        let text = nr_jsw::js_to_string(&cache_read);
        message.push_str(&format!(" | cache_read={text}"));
    }
    let cache_creation = get(usage, "cache_creation_input_tokens");
    if nr_jsw::truthy(&cache_creation) {
        let text = nr_jsw::js_to_string(&cache_creation);
        message.push_str(&format!(" | cache_create={text}"));
    }
    let reasoning = get(usage, "reasoning_tokens");
    if nr_jsw::truthy(&reasoning) {
        let text = nr_jsw::js_to_string(&reasoning);
        message.push_str(&format!(" | reasoning={text}"));
    }
    // usageTracking.js:461.
    println!("{message}");
}

/// `Number.isFinite(Number(v)) ? Number(v) : 0` of `a ?? b`.
fn finite(first: &Value, second: &Value) -> f64 {
    let value = if first.is_null() || nr_jsw::is_undefined(first) {
        second
    } else {
        first
    };
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s
            .trim()
            .parse()
            .ok()
            .filter(|n: &f64| n.is_finite())
            .unwrap_or(0.0),
        Value::Bool(true) => 1.0,
        _ => 0.0,
    }
}

/// usageTracking.js:165-214 `canonicalizeUsage`: one storage convention, with `prompt_tokens`
/// including the cache.
pub fn canonicalize_usage(usage: &Value) -> Value {
    let undefined = nr_jsw::undefined();
    if !usage.is_object() || nr_jsw::is_undefined(usage) {
        return Value::Null;
    }
    let get = |key: &str| nr_jsw::props::opt(usage, key);
    let details = get("prompt_tokens_details");
    let detail = |key: &str| nr_jsw::props::opt(&details, key);
    let whole = |n: f64| {
        if n.fract() == 0.0 {
            json!(n as i64)
        } else {
            json!(n)
        }
    };
    let completion = finite(&get("completion_tokens"), &get("output_tokens"));
    let reasoning = finite(&get("reasoning_tokens"), &undefined);
    let creation = finite(
        &get("cache_creation_input_tokens"),
        &detail("cache_creation_tokens"),
    );
    let mut prompt = finite(&get("prompt_tokens"), &get("input_tokens"));
    let excludes_cache = nr_jsw::is_undefined(&get("cached_tokens"))
        && (!nr_jsw::is_undefined(&get("cache_read_input_tokens"))
            || !nr_jsw::is_undefined(&get("cache_creation_input_tokens")));
    let cached = if excludes_cache {
        let read = finite(&get("cache_read_input_tokens"), &undefined);
        prompt += read + creation;
        read
    } else {
        finite(&get("cached_tokens"), &detail("cached_tokens"))
    };
    let mut result = json!({
        "prompt_tokens": whole(prompt),
        "completion_tokens": whole(completion),
        "total_tokens": whole(prompt + completion),
        "cached_tokens": whole(cached),
        "cache_creation_input_tokens": whole(creation),
    });
    let hour = nr_jsw::props::opt(&get("cache_creation"), "ephemeral_1h_input_tokens");
    let hour = finite(&get("cache_creation_1h_input_tokens"), &hour).min(creation);
    if hour > 0.0 {
        result["cache_creation_1h_input_tokens"] = whole(hour);
    }
    if reasoning > 0.0 {
        result["reasoning_tokens"] = whole(reasoning);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_preserves_undefined_cache_keys_and_order() {
        let value =
            usage_tokens_from_response(&json!({"usage":{"input_tokens":1,"output_tokens":2}}));
        let keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        assert_eq!(
            keys,
            [
                "prompt_tokens",
                "completion_tokens",
                "cached_tokens",
                "cache_read_input_tokens",
                "cache_creation_input_tokens",
                "cache_creation_1h_input_tokens"
            ]
        );
        assert!(nr_jsw::is_undefined(&value["cached_tokens"]));
    }

    #[test]
    fn usage_maps_cache_creation_fallback() {
        let value = usage_tokens_from_response(
            &json!({"usage":{"input_tokens":1,"output_tokens":2,"cache_creation":{"ephemeral_1h_input_tokens":3}}}),
        );
        assert_eq!(value["cache_creation_1h_input_tokens"], json!(3));
    }

    #[test]
    fn buffer_adds_prompt_and_total() {
        assert_eq!(
            add_buffer_to_usage(&json!({"prompt_tokens":1,"completion_tokens":2}))["total_tokens"],
            json!(2003)
        );
    }

    #[test]
    fn buffer_adds_claude_input_and_concatenates_strings() {
        let value = add_buffer_to_usage(&json!({"input_tokens":3,"output_tokens":1}));
        assert_eq!(
            nr_jsw::stringify(&value),
            r#"{"input_tokens":2003,"output_tokens":1}"#
        );
        assert_eq!(add_buffer_to_usage(&Value::Null), Value::Null);
        let text = add_buffer_to_usage(&json!({"prompt_tokens":"5"}));
        assert_eq!(nr_jsw::stringify(&text), r#"{"prompt_tokens":"52000"}"#);
        let null = add_buffer_to_usage(&json!({"prompt_tokens":null,"completion_tokens":1}));
        assert_eq!(
            nr_jsw::stringify(&null),
            r#"{"prompt_tokens":2000,"completion_tokens":1,"total_tokens":2001}"#
        );
    }

    #[test]
    fn filter_picks_format_fields_in_table_order() {
        let usage = json!({"estimated":true,"total_tokens":3,"prompt_tokens":1,"input_tokens":9});
        assert_eq!(
            nr_jsw::stringify(&filter_usage_for_format(&usage, &json!("openai"))),
            r#"{"prompt_tokens":1,"total_tokens":3,"estimated":true}"#
        );
        assert_eq!(
            nr_jsw::stringify(&filter_usage_for_format(&usage, &json!("claude"))),
            r#"{"input_tokens":9,"estimated":true}"#
        );
        assert_eq!(
            nr_jsw::stringify(&filter_usage_for_format(&usage, &json!("antigravity"))),
            r#"{"estimated":true}"#
        );
    }

    #[test]
    fn an_openai_client_sees_the_cached_tokens_of_claude() {
        let usage = json!({
            "prompt_tokens":90525,"completion_tokens":6,"total_tokens":90531,
            "input_tokens":90525,"output_tokens":6,
            "cache_read_input_tokens":90000,"cache_creation_input_tokens":500
        });
        assert_eq!(
            nr_jsw::stringify(&client_usage(&usage, &json!("openai"))),
            r#"{"prompt_tokens":92525,"completion_tokens":6,"total_tokens":92531,"prompt_tokens_details":{"cached_tokens":90000,"cache_creation_tokens":500}}"#
        );
    }

    #[test]
    fn client_usage_adds_nothing_without_a_cache_or_for_other_formats() {
        let details = |usage: Value, format: &str| {
            client_usage(&usage, &json!(format))
                .get("prompt_tokens_details")
                .cloned()
        };
        let plain = json!({"prompt_tokens":5,"completion_tokens":1});
        assert_eq!(details(plain, "openai"), None);
        let zero = json!({"prompt_tokens":5,"cache_read_input_tokens":0});
        assert_eq!(details(zero, "openai"), None);
        let claude = json!({"input_tokens":5,"cache_read_input_tokens":4});
        assert_eq!(details(claude, "claude"), None);
        let own = json!({
            "prompt_tokens":5,"cache_read_input_tokens":4,
            "prompt_tokens_details":{"cached_tokens":3}
        });
        assert_eq!(details(own, "openai"), Some(json!({"cached_tokens":3})));
    }

    #[test]
    fn extract_and_merge_claude_events() {
        let start = extract_usage(&json!({
            "type":"message_start",
            "message":{"usage":{"input_tokens":3,"output_tokens":1,"cache_read_input_tokens":2}}
        }));
        assert_eq!(
            nr_jsw::stringify(&start),
            r#"{"prompt_tokens":3,"completion_tokens":1,"cache_read_input_tokens":2}"#
        );
        let delta = extract_usage(&json!({"type":"message_delta","usage":{"output_tokens":5}}));
        let merged = merge_usage(&start, &delta);
        assert_eq!(
            nr_jsw::stringify(&merged),
            r#"{"prompt_tokens":3,"completion_tokens":5,"cache_read_input_tokens":2}"#
        );
        assert_eq!(merge_usage(&Value::Null, &Value::Null), Value::Null);
    }

    #[test]
    fn merge_prefers_next_input_when_only_next_has_cache() {
        let previous = json!({"prompt_tokens":100,"completion_tokens":1});
        let next = json!({"prompt_tokens":10,"completion_tokens":0,"cache_read_input_tokens":90});
        assert_eq!(
            nr_jsw::stringify(&merge_usage(&previous, &next)),
            r#"{"prompt_tokens":10,"completion_tokens":1,"cache_read_input_tokens":90}"#
        );
    }

    #[test]
    fn extract_openai_usage_with_cache_hit() {
        let value = extract_usage(&json!({
            "usage":{"prompt_tokens":4,"completion_tokens":0,"prompt_cache_hit_tokens":2}
        }));
        assert_eq!(
            nr_jsw::stringify(&value),
            r#"{"prompt_tokens":4,"completion_tokens":0,"cached_tokens":2}"#
        );
        assert_eq!(extract_usage(&json!({"usage":{}})), Value::Null);
        let ollama = extract_usage(&json!({"done":true,"prompt_eval_count":2,"eval_count":3}));
        assert_eq!(
            nr_jsw::stringify(&ollama),
            r#"{"prompt_tokens":2,"completion_tokens":3,"total_tokens":5,"cached_tokens":0}"#
        );
    }

    #[test]
    fn estimate_matches_the_source_arithmetic() {
        let body = json!({"a":"bcd"});
        let estimated = estimate_usage(&body, 9.0, &json!("openai"));
        assert_eq!(
            nr_jsw::stringify(&estimated),
            r#"{"prompt_tokens":2003,"completion_tokens":2,"total_tokens":2005,"estimated":true}"#
        );
        let claude = estimate_usage(&body, 0.0, &json!("claude"));
        assert_eq!(
            nr_jsw::stringify(&claude),
            r#"{"input_tokens":2003,"output_tokens":0,"estimated":true}"#
        );
        assert_eq!(estimate_output_tokens(f64::NAN), 0.0);
        assert_eq!(estimate_output_tokens(2.0), 1.0);
        assert!(has_valid_usage(&json!({"output_tokens":1})));
        assert!(!has_valid_usage(&json!({"prompt_tokens":"5"})));
    }
}
