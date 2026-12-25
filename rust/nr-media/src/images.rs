//! Port of `open-sse/handlers/imageGenerationCore.js` and the adapter registry of
//! `imageProviders/index.js` — for now the provider `codex` (see `images/codex.rs`).

mod codex;
mod codex_stream;

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use nr_jsw::{is_undefined, props, stringify, to_string, truthy, undefined};
use serde_json::{Value, json};

use crate::errors::{self, JsError};
use crate::net::{Account, Net, Reply, Request};
use crate::outcome::{MediaResponse, Outcome, Payload, Thrown};
use codex::Parsed;

/// `ADAPTERS` of `imageProviders/index.js` — the providers the original knows.
const KNOWN_IDS: [&str; 26] = [
    "openai",
    "minimax",
    "openrouter",
    "recraft",
    "vercel-ai-gateway",
    "xai",
    "sensenova",
    "sensenova-intl",
    "gemini",
    "codex",
    "sdwebui",
    "comfyui",
    "huggingface",
    "nanobanana",
    "antigravity",
    "fal-ai",
    "stability-ai",
    "black-forest-labs",
    "runwayml",
    "cloudflare-ai",
    "muse-web",
    "chatgpt-web",
    "gemini-web",
    "grok-web",
    "veoaifree-web",
    "uc-web",
];

/// The options of `handleImageGenerationCore` that describe the request.
pub struct ImageCall<'a> {
    pub body: &'a Value,
    pub provider: &'a str,
    pub model: &'a str,
    /// The client asked for `text/event-stream`.
    pub stream_to_client: bool,
    /// `?response_format=binary`: the image bytes instead of JSON.
    pub binary_output: bool,
}

/// `handleImageGenerationCore({ body, modelInfo, credentials, ... })`. `credentials` is changed in
/// place by a token refresh. A stream for the client outlives this call and reports usage and
/// success when it ends, so it holds the network and the account itself.
pub async fn handle<N, A>(
    call: ImageCall<'_>,
    credentials: &mut Value,
    net: &Arc<N>,
    account: &Arc<A>,
) -> Result<Outcome, Thrown>
where
    N: Net + Send + 'static,
    A: Account + Send + 'static,
{
    let body = call.body;
    let prompt = js_read(body, "prompt")?;
    if !truthy(&prompt) {
        return Ok(errors::create_error_result(
            400,
            "Missing required field: prompt",
        ));
    }
    if !KNOWN_IDS.contains(&call.provider) {
        return Ok(errors::create_error_result(
            400,
            &format!(
                "Provider '{}' does not support image generation",
                call.provider
            ),
        ));
    }
    if call.provider != "codex" {
        // Known to the original, not ported yet: never a wrong answer.
        return Err(Thrown {
            name: "Error".to_owned(),
            message: format!("NOT_PORTED images {}", call.provider),
        });
    }
    // buildUrl, buildBody, buildHeaders inside one try: a mistake is a 400 with the
    // reason alone, without a status prefix.
    let built = codex::build_url(credentials, call.model, body)
        .and_then(|url| {
            codex::build_body(&**net, call.model, body).map(|request_body| (url, request_body))
        })
        .and_then(|(url, request_body)| {
            codex::build_headers(&**net, credentials, &request_body)
                .map(|headers| (url, request_body, headers))
        });
    let (url, request_body, headers) = match built {
        Ok(built) => built,
        Err(message) => {
            let message = if message.is_empty() {
                format!("Invalid {} image request", call.provider)
            } else {
                message
            };
            return Ok(errors::create_error_result(400, &message));
        }
    };
    let mut request_body = request_body;

    let mut reply = match net
        .fetch(Request::post(
            url.clone(),
            headers,
            stringify(&request_body),
        ))
        .await
    {
        Ok(reply) => reply,
        Err(error) => {
            let message = errors::format_provider_error(&JsError::from_fetch(&error), &json!(502));
            return Ok(errors::create_error_result(502, &message));
        }
    };

    // The codex executor and adapter are not `noAuth`, so 401/403 refresh once.
    if reply.status == 401 || reply.status == 403 {
        refresh_and_retry(
            &**net,
            &**account,
            credentials,
            call.model,
            body,
            &mut reply,
        )
        .await?;
    }

    // The adapter may rewrite a rejected request once, before the failure locks the account.
    // The text is buffered once: the fallback reads a clone and parseUpstreamError sees the
    // same body again.
    let mut buffered_text: Option<String> = None;
    if !reply.ok() {
        let text = reply.text().await.unwrap_or_default();
        match codex::build_fallback_body(&request_body, reply.status, &text) {
            Some(fallback_body) => {
                match codex::build_headers(&**net, credentials, &fallback_body) {
                    Ok(fallback_headers) => {
                        let request =
                            Request::post(url.clone(), fallback_headers, stringify(&fallback_body));
                        match net.fetch(request).await {
                            Ok(answer) => {
                                request_body = fallback_body;
                                reply = answer;
                            }
                            Err(_) => buffered_text = Some(text),
                        }
                    }
                    Err(_) => buffered_text = Some(text),
                }
            }
            None => buffered_text = Some(text),
        }
    }

    if !reply.ok() {
        let (status, message) = match buffered_text {
            Some(text) => parse_upstream_error_buffered(reply.status, &text).await,
            None => errors::parse_upstream_error(&mut reply).await,
        };
        let formatted =
            errors::format_provider_error(&JsError::with_message(message), &json!(status));
        return Ok(errors::create_error_result(status, &formatted));
    }

    // Parse the provider response — codex overrides with the SSE engine or the native parse.
    let upstream = std::mem::replace(
        &mut reply.body,
        Box::pin(futures_util::stream::iter(Vec::<
            Result<Vec<u8>, crate::net::FetchError>,
        >::new())),
    );
    let parsed =
        match codex::parse_response(upstream, &request_body, call.stream_to_client, net, account)
            .await
        {
            Ok(Parsed::Sse(response)) => {
                return Ok(Outcome::Done {
                    response,
                    usage: None,
                });
            }
            Ok(Parsed::Body(body)) => body,
            Err(parse_error) => {
                let message = if parse_error.message.is_empty() {
                    format!("Invalid response from {}", call.provider)
                } else {
                    parse_error.message
                };
                return Ok(errors::create_error_result(502, &message));
            }
        };
    account.succeeded().await;

    // The codex normalize is the identity, so finalBody is the parsed body itself.
    if call.binary_output
        && let Some(response) = binary_response(body, &parsed, &**net).await?
    {
        return Ok(Outcome::Done {
            response,
            usage: None,
        });
    }
    Ok(Outcome::Done {
        response: json_response(stringify(&parsed)),
        usage: None,
    })
}

/// `adapter.canUseCredentials`: false for an account that cannot make images (ChatGPT Free).
pub fn can_use_credentials(provider: &str, credentials: &Value) -> bool {
    if provider != "codex" {
        return true;
    }
    codex::resolve_chatgpt_plan_type(credentials).as_deref() != Some("free")
}

/// The 401/403 branch: refresh, `Object.assign`, and one rebuilt request. Only the answer is
/// replaced; `requestBody` and `headers` keep the first build, as in the source.
async fn refresh_and_retry<N: Net, A: Account>(
    net: &N,
    account: &A,
    credentials: &mut Value,
    model: &str,
    body: &Value,
    reply: &mut Reply,
) -> Result<(), Thrown> {
    let Some(new_credentials) = account.refresh(credentials).await else {
        // "refresh failed" — nothing observable.
        return Ok(());
    };
    let access = props::opt(&new_credentials, "accessToken");
    let key = props::opt(&new_credentials, "apiKey");
    if !truthy(&access) && !truthy(&key) {
        return Ok(());
    }
    object_assign(credentials, &new_credentials)?;
    account.refreshed(&new_credentials).await;
    let built = codex::build_body(net, model, body)
        .and_then(|retry_body| {
            codex::build_headers(net, credentials, &retry_body).map(|headers| (headers, retry_body))
        })
        .and_then(|(headers, retry_body)| {
            codex::build_url(credentials, model, body).map(|url| (url, headers, retry_body))
        });
    if let Ok((retry_url, retry_headers, retry_body)) = built {
        let request = Request::post(retry_url, retry_headers, stringify(&retry_body));
        if let Ok(answer) = net.fetch(request).await {
            *reply = answer;
        }
    }
    Ok(())
}

/// `parseUpstreamError(providerResponse)` on an already-read body.
async fn parse_upstream_error_buffered(status: u16, text: &str) -> (u16, String) {
    let mut reply = Reply {
        status,
        headers: Vec::new(),
        body: Box::pin(futures_util::stream::iter(vec![Ok(text
            .as_bytes()
            .to_vec())])),
    };
    errors::parse_upstream_error(&mut reply).await
}

/// The `binaryOutput` block: the first image's bytes, or None for the JSON answer.
async fn binary_response<N: Net>(
    body: &Value,
    final_body: &Value,
    net: &N,
) -> Result<Option<MediaResponse>, Thrown> {
    let data = props::opt(final_body, "data");
    let first = match &data {
        Value::Array(items) => items.first().cloned().unwrap_or_else(undefined),
        _ => undefined(),
    };
    let mut b64 = props::opt(&first, "b64_json");
    if !truthy(&b64) {
        let url = props::opt(&first, "url");
        if truthy(&url) {
            // A failed fetch of the url leaves b64 falsy, as the swallowed catch does.
            b64 = match url_to_base64(net, &to_string(&url)).await {
                Some(encoded) => json!(encoded),
                None => undefined(),
            };
        }
    }
    if !truthy(&b64) {
        return Ok(None);
    }
    let bytes = decode_buffer_from_base64(&b64)?;
    let format = props::opt(body, "output_format");
    let format = if truthy(&format) {
        match &format {
            Value::String(text) => nr_jsw::to_lower(text),
            _ => {
                return Err(Thrown {
                    name: "TypeError".to_owned(),
                    message: codex::OUTPUT_FORMAT_TYPE_ERROR.to_owned(),
                });
            }
        }
    } else {
        "png".to_owned()
    };
    let mime = if format == "jpeg" || format == "jpg" {
        "image/jpeg"
    } else if format == "webp" {
        "image/webp"
    } else {
        "image/png"
    };
    let file = if format == "jpeg" { "jpg" } else { &format };
    let mut headers: Vec<(String, String)> = vec![
        ("content-type".to_owned(), mime.to_owned()),
        (
            "content-disposition".to_owned(),
            format!("inline; filename=\"image.{file}\""),
        ),
        ("access-control-allow-origin".to_owned(), "*".to_owned()),
    ];
    headers.extend(codex::binary_response_headers(final_body));
    headers.sort();
    Ok(Some(MediaResponse {
        status: 200,
        headers,
        body: Payload::Bytes(bytes),
    }))
}

/// `urlToBase64` of `_base.js`: the bytes of an image URL, or None on any failure.
async fn url_to_base64<N: Net>(net: &N, url: &str) -> Option<String> {
    let mut reply = net.fetch(Request::get_public(url.to_owned())).await.ok()?;
    if !reply.ok() {
        return None;
    }
    let bytes = reply.bytes().await.ok()?;
    let encoded = STANDARD.encode(bytes);
    if encoded.is_empty() {
        None
    } else {
        Some(encoded)
    }
}

/// `Buffer.from(text, "base64")`: the URL alphabet is accepted, characters outside the
/// alphabet are skipped, and the first `=` stops the decode.
pub(crate) fn decode_base64_lenient(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0u32;
    for character in text.chars() {
        if character == '=' {
            break;
        }
        let value = match character {
            'A'..='Z' => character as u32 - 'A' as u32,
            'a'..='z' => character as u32 - 'a' as u32 + 26,
            '0'..='9' => character as u32 - '0' as u32 + 52,
            '+' | '-' => 62,
            '/' | '_' => 63,
            _ => continue,
        };
        acc = (acc << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8);
        }
    }
    out
}

/// `Buffer.from(value, "base64")` for a non-string: the TypeError V8 throws.
fn buffer_type_error(value: &Value) -> Thrown {
    let received = match value {
        Value::Number(number) => format!(
            "Received type number ({})",
            nr_jsw::number_to_string(number.as_f64().unwrap_or(f64::NAN))
        ),
        Value::Bool(flag) => format!("Received type boolean ({flag})"),
        Value::Null => "Received null".to_owned(),
        value if is_undefined(value) => "Received undefined".to_owned(),
        Value::Array(_) => "Received an instance of Array".to_owned(),
        _ => "Received an instance of Object".to_owned(),
    };
    Thrown {
        name: "TypeError".to_owned(),
        message: format!(
            "The first argument must be of type string or an instance of Buffer, ArrayBuffer, or Array or an Array-like Object. {received}"
        ),
    }
}

/// `Buffer.from(b64, "base64")`.
fn decode_buffer_from_base64(value: &Value) -> Result<Vec<u8>, Thrown> {
    match value {
        Value::String(text) => Ok(decode_base64_lenient(text)),
        other => Err(buffer_type_error(other)),
    }
}

/// The 200 JSON answer of the source.
fn json_response(body: String) -> MediaResponse {
    MediaResponse {
        status: 200,
        headers: errors::client_headers(),
        body: Payload::Bytes(body.into_bytes()),
    }
}

/// `Object.assign(target, source)`: own enumerable keys appended or overwritten in
/// place; a null / undefined target throws, a primitive target is left alone.
fn object_assign(target: &mut Value, source: &Value) -> Result<(), Thrown> {
    if target.is_null() || is_undefined(target) {
        return Err(Thrown {
            name: "TypeError".to_owned(),
            message: "Cannot convert undefined or null to object".to_owned(),
        });
    }
    let Value::Object(map) = target else {
        return Ok(());
    };
    for (key, value) in nr_jsw::entries(source) {
        map.insert(key, value);
    }
    Ok(())
}

/// `value.key` in strict mode as a [`Thrown`]: the source leaves such reads uncaught.
fn js_read(value: &Value, key: &str) -> Result<Value, Thrown> {
    props::get(value, key).map_err(|error| thrown(&error))
}

/// The `{ name, message }` of a JS error text like `"TypeError: ..."`.
fn thrown(error: &str) -> Thrown {
    match error.split_once(": ") {
        Some((name, message)) => Thrown {
            name: name.to_owned(),
            message: message.to_owned(),
        },
        None => Thrown {
            name: "Error".to_owned(),
            message: error.to_owned(),
        },
    }
}

#[cfg(test)]
mod tests;
