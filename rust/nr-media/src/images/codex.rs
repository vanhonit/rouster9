//! Port of `open-sse/handlers/imageProviders/codex.js` — the request side (URL, body, headers,
//! the fallback body, the credential claims) and the answer helpers the stream half shares.

use std::sync::Arc;

use nr_jsw::{is_undefined, number, parse, props, spread, stringify, to_lower, to_string, truthy};
use serde_json::{Map, Value, json};

use super::codex_stream;
use crate::data;
use crate::net::{Account, ByteStream, Net, Reply};
use crate::outcome::{MediaResponse, Payload, Thrown};

/// The constants of `codex.js`.
const CODEX_ORIGINATOR: &str = "codex_cli_rs";
const CODEX_MODEL_SUFFIX: &str = "-image";
const CODEX_REF_DETAIL: &str = "high";
const CODEX_IMAGES_MAIN_MODEL: &str = "gpt-6-sol";
const CODEX_IMAGES_FALLBACK_MAIN_MODEL: &str = "gpt-5.6-terra";
/// `CODEX_TOOL_IMAGE_MODELS`.
const CODEX_TOOL_IMAGE_MODELS: [&str; 7] = [
    "gpt-image-1.5",
    "gpt-image-2",
    "gpt-image-2.5",
    "gpt-image-2.5-flare",
    "gpt-image-2.5-sunburst",
    "gpt-image-2.6-flare",
    "gpt-image-2.6-sunburst",
];
/// The text V8 prints when the value of `body.output_format` has no `toLowerCase`.
pub(crate) const OUTPUT_FORMAT_TYPE_ERROR: &str =
    "body.output_format.toLowerCase is not a function";
/// The message the source uses when a stream carried no image.
pub(crate) const NO_IMAGE_MESSAGE: &str =
    "Codex completed without an image. No upstream image result was provided.";

/// `PROVIDERS["codex"].baseUrl` — the Responses endpoint.
fn responses_url() -> String {
    let codex = nr_xlate_shared::providers_registry::provider("codex");
    to_string(&props::opt(&codex, "baseUrl"))
}

/// `CODEX_CLI_VERSION` — `PROVIDERS["codex"].cliVersion`.
fn cli_version() -> String {
    let codex = nr_xlate_shared::providers_registry::provider("codex");
    to_string(&props::opt(&codex, "cliVersion"))
}

/// `PROVIDER_MEDIA.codex.imageConfig.baseUrl` — the native Images generations endpoint.
fn generations_url() -> String {
    let config = data::config("codex", "imageConfig");
    to_string(&props::opt(config, "baseUrl"))
}

/// `CODEX_IMAGES_GENERATIONS_URL.replace(/\/generations$/, "/edits")`.
fn edits_url() -> String {
    let base = generations_url();
    match base.strip_suffix("/generations") {
        Some(prefix) => format!("{prefix}/edits"),
        None => base,
    }
}

/// A missing key or an explicit null / undefined.
fn is_nullish(value: &Value) -> bool {
    value.is_null() || is_undefined(value)
}

/// `decodeOpenAIAuthClaims`: the `https://api.openai.com/auth` claims of a JWT, null when it
/// does not parse.
fn decode_openai_auth_claims(token: &Value) -> Option<Value> {
    let token = if truthy(token) {
        to_string(token)
    } else {
        String::new()
    };
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let b64 = parts[1].replace('-', "+").replace('_', "/");
    let pad = (4 - (b64.chars().count() % 4)) % 4;
    let bytes = super::decode_base64_lenient(&format!("{b64}{}", "=".repeat(pad)));
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let payload = parse(&text)?;
    let claims = props::opt(&payload, "https://api.openai.com/auth");
    if truthy(&claims) { Some(claims) } else { None }
}

/// `decodeAccountId`: the `chatgpt_account_id` of the id token claims.
fn decode_account_id(id_token: &Value) -> Option<String> {
    let claims = decode_openai_auth_claims(id_token)?;
    let id = props::opt(&claims, "chatgpt_account_id");
    if truthy(&id) {
        Some(to_string(&id))
    } else {
        None
    }
}

/// `resolveChatgptPlanType`: token claims first, the stored plan last; null when none.
pub fn resolve_chatgpt_plan_type(credentials: &Value) -> Option<String> {
    let access = decode_openai_auth_claims(&props::opt(credentials, "accessToken"));
    let id = decode_openai_auth_claims(&props::opt(credentials, "idToken"));
    let stored = props::opt(
        &props::opt(credentials, "providerSpecificData"),
        "chatgptPlanType",
    );
    let candidates = [
        claims_plan(access.as_ref()),
        claims_plan(id.as_ref()),
        stored_plan(&stored),
    ];
    candidates.into_iter().flatten().next()
}

/// `decodeOpenAIAuthClaims(creds?.accessToken)?.chatgpt_plan_type` and friends.
fn claims_plan(claims: Option<&Value>) -> Option<String> {
    let plan = claims.map(|claims| props::opt(claims, "chatgpt_plan_type"));
    match plan {
        Some(plan) if truthy(&plan) => Some(to_string(&plan)),
        _ => None,
    }
}

/// `creds?.providerSpecificData?.chatgptPlanType`.
fn stored_plan(value: &Value) -> Option<String> {
    if truthy(value) {
        Some(to_string(value))
    } else {
        None
    }
}

/// `stripImageSuffix`.
fn strip_image_suffix(model: &str) -> String {
    match model.strip_suffix(CODEX_MODEL_SUFFIX) {
        Some(base) => base.to_owned(),
        None => model.to_owned(),
    }
}

/// `resolveCodexImageModels`: tool image models run on the hosted main model.
fn resolve_codex_image_models(model: &str) -> (String, Option<String>) {
    if CODEX_TOOL_IMAGE_MODELS.contains(&model) {
        return (CODEX_IMAGES_MAIN_MODEL.to_owned(), Some(model.to_owned()));
    }
    (strip_image_suffix(model), None)
}

/// `hasImageRefs`: a truthy `image` or a non-empty `images` array.
fn has_image_refs(body: &Value) -> bool {
    if truthy(&props::opt(body, "image")) {
        return true;
    }
    matches!(&props::opt(body, "images"), Value::Array(items) if !items.is_empty())
}

/// `hasNativeOutputControls`; `toLowerCase` on a non-string `output_format` throws.
fn has_native_output_controls(model: &str, body: &Value) -> Result<bool, String> {
    if !CODEX_TOOL_IMAGE_MODELS.contains(&model) {
        return Ok(false);
    }
    let n = props::opt(body, "n");
    let n_ok = is_nullish(&n) || n == json!(1);
    let size = props::opt(body, "size");
    let size_ok = !truthy(&size) || size == json!("auto");
    let format = props::opt(body, "output_format");
    let format_ok = if !truthy(&format) {
        true
    } else {
        match &format {
            Value::String(text) => to_lower(text) == "png",
            _ => return Err(OUTPUT_FORMAT_TYPE_ERROR.to_owned()),
        }
    };
    let background = props::opt(body, "background");
    let background_ok = !truthy(&background)
        || matches!(&background, Value::String(text) if text == "auto" || text == "opaque");
    let quality = props::opt(body, "quality");
    let quality_ok = !truthy(&quality)
        || matches!(&quality, Value::String(text) if matches!(text.as_str(), "auto" | "low" | "medium" | "high"));
    let compression = props::opt(body, "output_compression");
    Ok(n_ok && size_ok && format_ok && background_ok && quality_ok && is_nullish(&compression))
}

/// `shouldUseNativeGeneration`.
fn should_use_native_generation(model: &str, body: &Value) -> Result<bool, String> {
    Ok(!has_image_refs(body) && has_native_output_controls(model, body)?)
}

/// `shouldUseNativeEdit`.
fn should_use_native_edit(model: &str, body: &Value) -> Result<bool, String> {
    Ok(has_image_refs(body) && has_native_output_controls(model, body)?)
}

/// `buildUrl`: native generations, native edits, else the Responses endpoint.
pub(crate) fn build_url(_credentials: &Value, model: &str, body: &Value) -> Result<String, String> {
    if should_use_native_generation(model, body)? {
        return Ok(generations_url());
    }
    if should_use_native_edit(model, body)? {
        return Ok(edits_url());
    }
    Ok(responses_url())
}

/// `toDataUrl`: data:image/ and http(s) addresses pass; everything else gets the PNG prefix.
fn to_data_url(input: &Value) -> Option<String> {
    if !truthy(input) {
        return None;
    }
    let Value::String(text) = input else {
        return None;
    };
    let lower = to_lower(text);
    if lower.starts_with("data:image/")
        || lower.starts_with("http://")
        || lower.starts_with("https://")
    {
        return Some(text.clone());
    }
    Some(format!("data:image/png;base64,{text}"))
}

/// `collectImageRefs`: the `images` array first, then the single `image`.
fn collect_image_refs(body: &Value) -> Vec<String> {
    let mut refs = Vec::new();
    if let Value::Array(items) = props::opt(body, "images") {
        for item in &items {
            if let Some(url) = to_data_url(item) {
                refs.push(url);
            }
        }
    }
    if let Some(url) = to_data_url(&props::opt(body, "image")) {
        refs.push(url);
    }
    refs
}

/// `buildContent`: three content parts per reference, then the prompt.
fn build_content(prompt: &Value, refs: &[String], detail: &Value) -> Value {
    let mut content = Vec::new();
    for (index, url) in refs.iter().enumerate() {
        content.push(
            json!({ "type": "input_text", "text": format!("<image name=image{}>", index + 1) }),
        );
        content.push(json!({ "type": "input_image", "image_url": url, "detail": detail }));
        content.push(json!({ "type": "input_text", "text": "</image>" }));
    }
    content.push(json!({ "type": "input_text", "text": prompt }));
    Value::Array(content)
}

/// `body.quality || "auto"` and friends.
fn fallback_auto(value: &Value) -> Value {
    if truthy(value) {
        value.clone()
    } else {
        json!("auto")
    }
}

/// `buildNativeEditBody` — key order model, prompt, images, n, size, quality, background.
fn build_native_edit_body(model: &str, body: &Value) -> Value {
    let images: Vec<Value> = collect_image_refs(body)
        .into_iter()
        .map(|image_url| json!({ "image_url": image_url }))
        .collect();
    let mut object = Map::new();
    object.insert("model".to_owned(), json!(model));
    object.insert("prompt".to_owned(), props::opt(body, "prompt"));
    object.insert("images".to_owned(), Value::Array(images));
    object.insert("n".to_owned(), json!(1));
    object.insert("size".to_owned(), json!("auto"));
    object.insert(
        "quality".to_owned(),
        fallback_auto(&props::opt(body, "quality")),
    );
    object.insert(
        "background".to_owned(),
        fallback_auto(&props::opt(body, "background")),
    );
    Value::Object(object)
}

/// `buildNativeGenerationBody` — the edit body plus `output_format`.
fn build_native_generation_body(model: &str, body: &Value) -> Value {
    let mut object = build_native_edit_body(model, body);
    if let Value::Object(fields) = &mut object {
        fields.shift_remove("images");
        fields.insert("output_format".to_owned(), json!("png"));
    }
    object
}

/// `(body.output_format || "png").toLowerCase()` with the V8 error text.
fn output_format_string(body: &Value) -> Result<String, String> {
    let format = props::opt(body, "output_format");
    if !truthy(&format) {
        return Ok("png".to_owned());
    }
    match &format {
        Value::String(text) => Ok(to_lower(text)),
        _ => Err(OUTPUT_FORMAT_TYPE_ERROR.to_owned()),
    }
}

/// `buildBody`: native generation, native edit, else the Responses image-tool request.
pub(crate) fn build_body(net: &impl Net, model: &str, body: &Value) -> Result<Value, String> {
    if should_use_native_generation(model, body)? {
        return Ok(build_native_generation_body(model, body));
    }
    if should_use_native_edit(model, body)? {
        return Ok(build_native_edit_body(model, body));
    }
    let refs = collect_image_refs(body);
    let detail_value = props::opt(body, "image_detail");
    let detail = if truthy(&detail_value) {
        detail_value
    } else {
        json!(CODEX_REF_DETAIL)
    };
    let (responses_model, tool_model) = resolve_codex_image_models(model);
    let output_format = output_format_string(body)?;
    let mut img_tool = Map::new();
    img_tool.insert("type".to_owned(), json!("image_generation"));
    img_tool.insert("output_format".to_owned(), json!(output_format));
    if let Some(tool_model) = &tool_model {
        let action = if refs.is_empty() { "generate" } else { "edit" };
        img_tool.insert("action".to_owned(), json!(action));
        img_tool.insert("model".to_owned(), json!(tool_model));
    }
    let size = props::opt(body, "size");
    if truthy(&size) && size != json!("") {
        img_tool.insert("size".to_owned(), size);
    }
    let quality = props::opt(body, "quality");
    if truthy(&quality) && quality != json!("") {
        img_tool.insert("quality".to_owned(), quality);
    }
    let background = props::opt(body, "background");
    if truthy(&background) && background != json!("") {
        img_tool.insert("background".to_owned(), background);
    }
    let mut message = Map::new();
    message.insert("type".to_owned(), json!("message"));
    message.insert("role".to_owned(), json!("user"));
    message.insert(
        "content".to_owned(),
        build_content(&props::opt(body, "prompt"), &refs, &detail),
    );
    let tool_choice = match &tool_model {
        Some(_) => json!({ "type": "image_generation" }),
        None => json!("auto"),
    };
    let mut request = Map::new();
    request.insert("model".to_owned(), json!(responses_model));
    request.insert("instructions".to_owned(), json!(""));
    request.insert("input".to_owned(), json!([Value::Object(message)]));
    request.insert("tools".to_owned(), json!([Value::Object(img_tool)]));
    request.insert("tool_choice".to_owned(), tool_choice);
    request.insert("parallel_tool_calls".to_owned(), json!(false));
    request.insert("prompt_cache_key".to_owned(), json!(net.uuid()));
    request.insert("stream".to_owned(), json!(true));
    request.insert("store".to_owned(), json!(false));
    request.insert("reasoning".to_owned(), Value::Null);
    Ok(Value::Object(request))
}

/// `buildHeaders`: the codex CLI identity; names and order as the source object.
pub(crate) fn build_headers(
    net: &impl Net,
    credentials: &Value,
    request_body: &Value,
) -> Result<Vec<(String, String)>, String> {
    let stored_account = props::opt(
        &props::opt(credentials, "providerSpecificData"),
        "chatgptAccountId",
    );
    let account_id = if truthy(&stored_account) {
        to_string(&stored_account)
    } else {
        decode_account_id(&props::opt(credentials, "idToken")).unwrap_or_default()
    };
    let prompt = props::opt(request_body, "prompt");
    let input = props::opt(request_body, "input");
    let accept = if truthy(&prompt) && !truthy(&input) {
        "application/json"
    } else {
        "text/event-stream, application/json"
    };
    let access = props::opt(credentials, "accessToken");
    let bearer = if truthy(&access) {
        to_string(&access)
    } else {
        String::new()
    };
    Ok(vec![
        ("accept".to_owned(), accept.to_owned()),
        ("authorization".to_owned(), format!("Bearer {bearer}")),
        ("chatgpt-account-id".to_owned(), account_id),
        ("content-type".to_owned(), "application/json".to_owned()),
        ("originator".to_owned(), CODEX_ORIGINATOR.to_owned()),
        ("session_id".to_owned(), net.uuid()),
        (
            "user-agent".to_owned(),
            format!("codex_cli_rs/{}", cli_version()),
        ),
        ("version".to_owned(), cli_version()),
        ("x-client-request-id".to_owned(), net.uuid()),
    ])
}

/// `buildFallbackBody`: one retry on the fallback main model for a hosted GPT Image request the
/// ChatGPT backend refuses.
pub(crate) fn build_fallback_body(
    request_body: &Value,
    status: u16,
    error_text: &str,
) -> Option<Value> {
    let tools = props::opt(request_body, "tools");
    let hosted = props::opt(request_body, "model") == json!(CODEX_IMAGES_MAIN_MODEL)
        && matches!(&tools, Value::Array(items) if items.first().is_some_and(|first| truthy(&props::opt(first, "model"))));
    if status != 400 || !hosted || !unsupported_model_text(error_text) {
        return None;
    }
    Some(spread(
        request_body,
        &json!({ "model": CODEX_IMAGES_FALLBACK_MAIN_MODEL }),
    ))
}

/// `CODEX_MODEL_UNSUPPORTED_RE.test(text)` — a case-insensitive substring.
fn unsupported_model_text(text: &str) -> bool {
    to_lower(text).contains("model is not supported when using codex")
}

/// `Number.isSafeInteger`.
pub(crate) fn is_safe_integer(value: &Value) -> bool {
    let Some(as_float) = value.as_f64() else {
        return false;
    };
    as_float.fract() == 0.0 && as_float.abs() <= 9007199254740991.0
}

/// The `{ reported, tokens }` pair `readImageUsage` returns.
pub(crate) struct ImageUsage {
    pub reported: Value,
    pub tokens: Value,
}

/// `readImageUsage`: only whole, non-negative counts count; the tokens object keeps the
/// source's key order.
pub(crate) fn read_image_usage(raw: &Value) -> Option<ImageUsage> {
    if !nr_jsw::is_object(raw) || raw.is_array() {
        return None;
    }
    let mut input = props::opt(raw, "input_tokens");
    if is_nullish(&input) {
        input = props::opt(raw, "prompt_tokens");
    }
    let mut output = props::opt(raw, "output_tokens");
    if is_nullish(&output) {
        output = props::opt(raw, "completion_tokens");
    }
    if !is_safe_integer(&input) || input.as_f64().is_some_and(|f| f < 0.0) {
        return None;
    }
    if !is_safe_integer(&output) || output.as_f64().is_some_and(|f| f < 0.0) {
        return None;
    }
    let input_number = input.as_f64().unwrap_or(0.0);
    let output_number = output.as_f64().unwrap_or(0.0);
    let total = props::opt(raw, "total_tokens");
    let total = if is_safe_integer(&total) {
        total
    } else {
        number(input_number + output_number)
    };
    let mut tokens = Map::new();
    tokens.insert("prompt_tokens".to_owned(), number(input_number));
    tokens.insert("completion_tokens".to_owned(), number(output_number));
    tokens.insert("total_tokens".to_owned(), total);
    let cached = props::opt(&props::opt(raw, "input_tokens_details"), "cached_tokens");
    let cached = if is_nullish(&cached) {
        props::opt(&props::opt(raw, "prompt_tokens_details"), "cached_tokens")
    } else {
        cached
    };
    if is_safe_integer(&cached) && cached.as_f64().is_some_and(|f| f >= 0.0) {
        tokens.insert("cached_tokens".to_owned(), cached);
    }
    let reasoning = props::opt(
        &props::opt(raw, "output_tokens_details"),
        "reasoning_tokens",
    );
    let reasoning = if is_nullish(&reasoning) {
        props::opt(
            &props::opt(raw, "completion_tokens_details"),
            "reasoning_tokens",
        )
    } else {
        reasoning
    };
    if is_safe_integer(&reasoning) && reasoning.as_f64().is_some_and(|f| f >= 0.0) {
        tokens.insert("reasoning_tokens".to_owned(), reasoning);
    }
    Some(ImageUsage {
        reported: raw.clone(),
        tokens: Value::Object(tokens),
    })
}

/// `extractStreamError`: the first message the chain carries, as a string.
pub(crate) fn extract_stream_error(data: &Value) -> Option<String> {
    if !truthy(data) {
        return None;
    }
    if let Value::String(text) = data {
        return Some(text.clone());
    }
    let direct = props::opt(data, "error");
    let message = props::opt(&direct, "message");
    if truthy(&message) {
        return Some(to_string(&message));
    }
    let nested = props::opt(&props::opt(data, "response"), "error");
    let message = props::opt(&nested, "message");
    if truthy(&message) {
        return Some(to_string(&message));
    }
    let item = props::opt(&props::opt(data, "item"), "error");
    let message = props::opt(&item, "message");
    if truthy(&message) {
        return Some(to_string(&message));
    }
    let status_details = props::opt(
        &props::opt(&props::opt(data, "response"), "status_details"),
        "error",
    );
    let message = props::opt(&status_details, "message");
    if truthy(&message) {
        return Some(to_string(&message));
    }
    if let Value::String(text) = &direct {
        return Some(text.clone());
    }
    let top = props::opt(data, "message");
    if let Value::String(text) = &top {
        return Some(text.clone());
    }
    None
}

/// `imageResult`: `{ created, data, usage? }` in the source key order.
pub(crate) fn image_result(created: Value, data: Value, usage: Option<&ImageUsage>) -> Value {
    let mut object = Map::new();
    object.insert("created".to_owned(), created);
    object.insert("data".to_owned(), data);
    if let Some(found) = usage {
        object.insert("usage".to_owned(), found.reported.clone());
    }
    Value::Object(object)
}

/// `nowSec` of `_base.js` — one read of the clock.
pub(crate) fn now_sec(net: &impl Net) -> f64 {
    (net.now_ms() / 1000.0).floor()
}

/// `nativeImageSseResponse`: the native answer as a single `done` event.
fn native_sse_response(result: &Value) -> MediaResponse {
    let body = format!("event: done\ndata: {}\n\n", stringify(result));
    MediaResponse {
        status: 200,
        headers: vec![
            ("access-control-allow-origin".to_owned(), "*".to_owned()),
            (
                "cache-control".to_owned(),
                "no-cache, no-transform".to_owned(),
            ),
            ("content-type".to_owned(), "text/event-stream".to_owned()),
        ],
        body: Payload::Bytes(body.into_bytes()),
    }
}

/// What `parseResponse` hands back: a client SSE response or the collected body value.
pub(crate) enum Parsed {
    Sse(MediaResponse),
    Body(Value),
}

/// `parseResponse`: the native Images answer, or the event stream collected or piped to the
/// client.
pub(crate) async fn parse_response<N, A>(
    upstream: ByteStream,
    request_body: &Value,
    stream_to_client: bool,
    net: &Arc<N>,
    account: &Arc<A>,
) -> Result<Parsed, Thrown>
where
    N: Net + Send + 'static,
    A: Account + Send + 'static,
{
    let prompt = props::opt(request_body, "prompt");
    let input = props::opt(request_body, "input");
    let native = truthy(&prompt) && !truthy(&input);
    if native {
        let mut reply = Reply {
            status: 0,
            headers: Vec::new(),
            body: upstream,
        };
        let payload = match reply.text().await {
            Ok(text) => parse(&text),
            Err(_) => None,
        };
        let Some(payload) = payload else {
            return Err(Thrown {
                name: "Error".to_owned(),
                message: "Codex Images API returned invalid JSON.".to_owned(),
            });
        };
        let data = match props::opt(&payload, "data") {
            Value::Array(items) => Value::Array(items),
            _ => json!([]),
        };
        let has_image = data.as_array().is_some_and(|items| {
            items.iter().any(|item| {
                truthy(&props::opt(item, "b64_json")) || truthy(&props::opt(item, "url"))
            })
        });
        if !has_image {
            let error = props::opt(&payload, "error");
            let error = if truthy(&error) { error } else { json!({}) };
            let raw_message = props::opt(&error, "message");
            let message = if truthy(&raw_message) {
                to_string(&raw_message)
            } else {
                "Codex Images API returned no image.".to_owned()
            };
            return Err(Thrown {
                name: "Error".to_owned(),
                message,
            });
        }
        let usage = read_image_usage(&props::opt(&payload, "usage"));
        let created = props::opt(&payload, "created");
        let created = if truthy(&created) {
            created
        } else {
            number(now_sec(&**net))
        };
        let result = image_result(created, data, usage.as_ref());
        if stream_to_client {
            if let Some(found) = &usage {
                account.used(&found.tokens).await;
            }
            account.succeeded().await;
            return Ok(Parsed::Sse(native_sse_response(&result)));
        }
        if let Some(found) = &usage {
            account.used(&found.tokens).await;
        }
        return Ok(Parsed::Body(result));
    }
    if stream_to_client {
        let response = codex_stream::client_response(upstream, net.clone(), account.clone());
        return Ok(Parsed::Sse(response));
    }
    let collected = match codex_stream::collect(upstream, &**net).await {
        Ok(collected) => collected,
        Err(thrown) => {
            return Err(Thrown {
                name: "Error".to_owned(),
                message: thrown.message,
            });
        }
    };
    let b64 = collected.image_b64.filter(truthy);
    let Some(b64) = b64 else {
        let message = collected
            .upstream_error
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| NO_IMAGE_MESSAGE.to_owned());
        return Err(Thrown {
            name: "Error".to_owned(),
            message,
        });
    };
    if let Some(found) = &collected.usage {
        account.used(&found.tokens).await;
    }
    let created = number(now_sec(&**net));
    Ok(Parsed::Body(image_result(
        created,
        json!([{ "b64_json": b64 }]),
        collected.usage.as_ref(),
    )))
}

/// `binaryResponseHeaders`: the X-Usage headers, the expose value keeping the capital names.
pub(crate) fn binary_response_headers(final_body: &Value) -> Vec<(String, String)> {
    let usage = props::opt(final_body, "usage");
    let Some(metadata) = read_image_usage(&usage) else {
        return Vec::new();
    };
    let prompt_tokens = to_string(&props::opt(&metadata.tokens, "prompt_tokens"));
    let completion_tokens = to_string(&props::opt(&metadata.tokens, "completion_tokens"));
    let mut headers = vec![
        ("X-Usage-Prompt-Tokens".to_owned(), prompt_tokens),
        ("X-Usage-Completion-Tokens".to_owned(), completion_tokens),
    ];
    let total = props::opt(&usage, "total_tokens");
    if is_safe_integer(&total) && total.as_f64().is_some_and(|as_float| as_float >= 0.0) {
        headers.push(("X-Usage-Total-Tokens".to_owned(), to_string(&total)));
    }
    let expose = headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    headers.push(("Access-Control-Expose-Headers".to_owned(), expose));
    // `new Response` answers its header names in lowercase.
    for (name, _) in &mut headers {
        name.make_ascii_lowercase();
    }
    headers
}

#[cfg(test)]
mod tests;
