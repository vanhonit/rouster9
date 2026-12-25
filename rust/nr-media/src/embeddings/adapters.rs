//! Port of `open-sse/handlers/embeddingProviders/`: the per-provider URL, headers, body
//! and normalize rules.

use serde_json::{Map, Value, json};

use nr_jsw::{entries, number, props, to_number, to_string, trim, truthy, undefined};

use crate::data;
use crate::outcome::Thrown;

use super::js_read;

/// `GITHUB_COPILOT` of `open-sse/config/appConstants.js`, derived from the registry's
/// github `copilot` block.
const GITHUB_COPILOT_VSCODE_VERSION: &str = "1.110.0";
const GITHUB_COPILOT_COPILOT_CHAT_VERSION: &str = "0.38.0";
const GITHUB_COPILOT_USER_AGENT: &str = "GitHubCopilotChat/0.38.0";
const GITHUB_COPILOT_API_VERSION: &str = "2025-04-01";

/// The message of the `MissingBaseUrlError` of `selfhostedEmbedding.js`, verbatim.
const MISSING_BASE_URL_MESSAGE: &str = "Self-hosted Embedding needs an endpoint: set this connection's baseUrl to the OpenAI base URL of your server, e.g. http://host:8080/v1 (note the /v1 — \"/embeddings\" is appended to it). Refusing to fall back to api.openai.com, which would send your input and API key to OpenAI.";

/// The adapter registry of `embeddingProviders/index.js`.
pub(super) enum Adapter {
    /// `createOpenAIEmbeddingAdapter(id)` and the two adapters built from it.
    OpenAi(OpenAiFamily),
    Gemini,
    Github,
    OllamaLocal,
}

/// The shared shape of the OpenAI-compatible adapters.
pub(super) struct OpenAiFamily {
    /// The `PROVIDER_MEDIA` id the registry URL and config headers come from.
    id: String,
    /// Which of the three URL rules applies.
    rule: UrlRule,
}

/// Which URL rule of the family applies.
#[derive(Clone, Copy)]
enum UrlRule {
    /// `embedCfg(id).baseUrl || ENDPOINTS[id]`
    Registry,
    /// openaiCompatNode: the credentials' baseUrl, api.openai.com as the fallback.
    Node,
    /// selfhostedEmbedding: the credentials' baseUrl, required.
    Selfhosted,
}

/// `getEmbeddingAdapter(provider)`.
pub(super) fn get(provider: &str) -> Option<Adapter> {
    const OPENAI_COMPAT_PROVIDERS: [&str; 10] = [
        "openai",
        "openrouter",
        "mistral",
        "voyage-ai",
        "fireworks",
        "together",
        "nebius",
        "nvidia",
        "jina-ai",
        "vercel-ai-gateway",
    ];
    if OPENAI_COMPAT_PROVIDERS.contains(&provider) {
        return Some(Adapter::OpenAi(OpenAiFamily {
            id: provider.to_owned(),
            rule: UrlRule::Registry,
        }));
    }
    match provider {
        "gemini" | "google_ai_studio" => Some(Adapter::Gemini),
        "github" => Some(Adapter::Github),
        "selfhosted-embedding" => Some(Adapter::OpenAi(OpenAiFamily {
            id: "openai".to_owned(),
            rule: UrlRule::Selfhosted,
        })),
        "ollama-local" => Some(Adapter::OllamaLocal),
        // Custom node providers reuse the openai adapter, including its api.openai.com
        // fallback for a missing baseUrl.
        other
            if other.starts_with("openai-compatible-")
                || other.starts_with("custom-embedding-") =>
        {
            Some(Adapter::OpenAi(OpenAiFamily {
                id: "openai".to_owned(),
                rule: UrlRule::Node,
            }))
        }
        _ => None,
    }
}

/// What the core's try block assembles before the fetch.
pub(super) struct Built {
    /// `url`
    pub url: String,
    /// `headers` in the order the source builds them, original case kept.
    pub headers: Vec<(String, String)>,
    /// `requestBody`
    pub body: Value,
}

/// The try block of the core: buildUrl, then buildHeaders, then buildBody. The first
/// error wins and becomes a 400.
pub(super) fn build_request(
    adapter: &Adapter,
    model: &str,
    credentials: &Value,
    input: &Value,
    body: &Value,
    input_type: Option<&str>,
) -> Result<Built, String> {
    let url = build_url(adapter, model, credentials, input)?;
    let headers = build_headers(adapter, credentials)?;
    // The `buildBody` arguments of the core: `encoding_format` defaults to "float" on
    // any falsy client value, `dimensions` is passed through raw.
    let encoding_format_value = strict(body, "encoding_format")?;
    let encoding_format = if truthy(&encoding_format_value) {
        encoding_format_value
    } else {
        json!("float")
    };
    let dimensions = strict(body, "dimensions")?;
    let body = build_body(
        adapter,
        model,
        input,
        &encoding_format,
        &dimensions,
        input_type,
    );
    Ok(Built { url, headers, body })
}

fn build_url(
    adapter: &Adapter,
    model: &str,
    credentials: &Value,
    input: &Value,
) -> Result<String, String> {
    match adapter {
        Adapter::OpenAi(family) => match family.rule {
            UrlRule::Registry => Ok(registry_url(&family.id)),
            UrlRule::Node => node_url(credentials),
            UrlRule::Selfhosted => selfhosted_url(credentials),
        },
        Adapter::Gemini => gemini_url(model, credentials, input),
        Adapter::Github => Ok(registry_url("github")),
        Adapter::OllamaLocal => ollama_url(credentials),
    }
}

/// `embedUrl(id)` of `openai.js`: `embedCfg(id).baseUrl || ENDPOINTS[id]`. Media-only
/// providers without a registry entry keep their URL in `ENDPOINTS`.
fn registry_url(id: &str) -> String {
    let base = props::opt(data::config(id, "embeddingConfig"), "baseUrl");
    if truthy(&base) {
        return to_string(&base);
    }
    const ENDPOINTS: [(&str, &str); 1] = [("jina-ai", "https://api.jina.ai/v1/embeddings")];
    match ENDPOINTS.iter().find(|(known, _)| *known == id) {
        Some((_, url)) => (*url).to_owned(),
        None => to_string(&undefined()),
    }
}

/// openaiCompatNode `buildUrl`: the credentials' baseUrl or api.openai.com, one trailing
/// slash and an `/embeddings` suffix removed, `/embeddings` appended.
fn node_url(credentials: &Value) -> Result<String, String> {
    let specific = props::opt(credentials, "providerSpecificData");
    let raw = props::opt(&specific, "baseUrl");
    let raw = if truthy(&raw) {
        raw
    } else {
        json!("https://api.openai.com/v1")
    };
    match raw {
        Value::String(text) => Ok(openai_base_url(&text)),
        // `${rawBaseUrl.replace(...)}` on a non-string throws in the source.
        _ => Err("rawBaseUrl.replace is not a function".to_owned()),
    }
}

/// `.replace(/\/$/, "").replace(/\/embeddings$/, "") + "/embeddings"`.
fn openai_base_url(raw: &str) -> String {
    let base = raw.strip_suffix('/').unwrap_or(raw);
    let base = base.strip_suffix("/embeddings").unwrap_or(base);
    format!("{base}/embeddings")
}

/// selfhostedEmbedding `buildUrl`: like the node rule but the baseUrl is REQUIRED —
/// falling back to api.openai.com would send a local input and key to OpenAI.
fn selfhosted_url(credentials: &Value) -> Result<String, String> {
    let specific = props::opt(credentials, "providerSpecificData");
    let raw = props::opt(&specific, "baseUrl");
    let text = trim(&to_string(&raw)).to_owned();
    if !truthy(&raw) || text.is_empty() {
        return Err(MISSING_BASE_URL_MESSAGE.to_owned());
    }
    Ok(openai_base_url(&text))
}

/// gemini `buildUrl`: embedContent / batchEmbedContents with the key in the query.
fn gemini_url(model: &str, credentials: &Value, input: &Value) -> Result<String, String> {
    let key = strict(credentials, "apiKey")?;
    let access = strict(credentials, "accessToken")?;
    let api_key = if truthy(&key) {
        key
    } else if truthy(&access) {
        access
    } else {
        undefined()
    };
    let path = gemini_model_path(model);
    let op = if input.is_array() {
        "batchEmbedContents"
    } else {
        "embedContent"
    };
    Ok(format!(
        "https://generativelanguage.googleapis.com/v1beta/{path}:{op}?key={}",
        encode_uri_component(&to_string(&api_key))
    ))
}

/// `modelPath` of `gemini.js`: the `models/` prefix when missing.
fn gemini_model_path(model: &str) -> String {
    if model.starts_with("models/") {
        model.to_owned()
    } else {
        format!("models/{model}")
    }
}

/// ollamaLocal `buildUrl`: the resolved local host with every trailing slash and any
/// `/v1/embeddings` or `/v1` suffix removed, then `/v1/embeddings` appended.
fn ollama_url(credentials: &Value) -> Result<String, String> {
    let raw = nr_xlate_shared::config::resolve_ollama_local_host(credentials.clone())
        .map_err(|error| strip_js_name(&error).to_owned())?;
    let host = if truthy(&raw) {
        to_string(&raw)
    } else {
        String::new()
    };
    let host = host.trim_end_matches('/');
    let host = host.strip_suffix("/v1/embeddings").unwrap_or(host);
    let host = host.strip_suffix("/v1").unwrap_or(host);
    Ok(format!("{host}/v1/embeddings"))
}

fn build_headers(adapter: &Adapter, credentials: &Value) -> Result<Vec<(String, String)>, String> {
    match adapter {
        Adapter::OpenAi(family) => openai_headers(&family.id, credentials),
        Adapter::Gemini => Ok(vec![content_type_json()]),
        Adapter::Github => github_headers(credentials),
        Adapter::OllamaLocal => Ok(ollama_headers(credentials)),
    }
}

/// `_base.js bearerAuth` and the openai adapter headers: `Content-Type`, then
/// `Authorization`, then any `embeddingConfig.headers` of the provider.
fn openai_headers(id: &str, credentials: &Value) -> Result<Vec<(String, String)>, String> {
    let mut headers = vec![content_type_json()];
    let key = strict(credentials, "apiKey")?;
    let access = strict(credentials, "accessToken")?;
    let token = if truthy(&key) { key } else { access };
    headers.push((
        "Authorization".to_owned(),
        format!("Bearer {}", to_string(&token)),
    ));
    // `...(cfg.headers || {})`: a falsy headers value spreads nothing.
    let extra = props::opt(data::config(id, "embeddingConfig"), "headers");
    if truthy(&extra) {
        for (name, value) in entries(&extra) {
            headers.push((name, to_string(&value)));
        }
    }
    Ok(headers)
}

/// github `buildHeaders`: the headers object is REPLACED, so the openai family's
/// Authorization and config headers do not appear.
fn github_headers(credentials: &Value) -> Result<Vec<(String, String)>, String> {
    let copilot = strict(credentials, "copilotToken")?;
    let specific = props::opt(credentials, "providerSpecificData");
    let stored = props::opt(&specific, "copilotToken");
    let access = strict(credentials, "accessToken")?;
    let token = if truthy(&copilot) {
        copilot
    } else if truthy(&stored) {
        stored
    } else {
        access
    };
    Ok(vec![
        content_type_json(),
        (
            "Authorization".to_owned(),
            format!("Bearer {}", to_string(&token)),
        ),
        (
            "copilot-integration-id".to_owned(),
            "vscode-chat".to_owned(),
        ),
        (
            "editor-version".to_owned(),
            format!("vscode/{GITHUB_COPILOT_VSCODE_VERSION}"),
        ),
        (
            "editor-plugin-version".to_owned(),
            format!("copilot-chat/{GITHUB_COPILOT_COPILOT_CHAT_VERSION}"),
        ),
        (
            "user-agent".to_owned(),
            GITHUB_COPILOT_USER_AGENT.to_owned(),
        ),
        (
            "x-github-api-version".to_owned(),
            GITHUB_COPILOT_API_VERSION.to_owned(),
        ),
    ])
}

/// ollamaLocal `buildHeaders`: `Content-Type`, plus `Authorization` only when an apiKey
/// is set.
fn ollama_headers(credentials: &Value) -> Vec<(String, String)> {
    let mut headers = vec![content_type_json()];
    let key = props::opt(credentials, "apiKey");
    if truthy(&key) {
        headers.push((
            "Authorization".to_owned(),
            format!("Bearer {}", to_string(&key)),
        ));
    }
    headers
}

fn content_type_json() -> (String, String) {
    ("Content-Type".to_owned(), "application/json".to_owned())
}

fn build_body(
    adapter: &Adapter,
    model: &str,
    input: &Value,
    encoding_format: &Value,
    dimensions: &Value,
    input_type: Option<&str>,
) -> Value {
    match adapter {
        Adapter::OpenAi(_) | Adapter::Github => {
            openai_body(model, input, encoding_format, dimensions, input_type)
        }
        Adapter::Gemini => gemini_body(model, input, dimensions),
        Adapter::OllamaLocal => ollama_body(model, input, encoding_format, dimensions),
    }
}

/// openai `buildBody`: `{ model, input }`, the format when truthy, `dimensions` only for
/// a finite positive `Number(dimensions)`, `input_type` when the model declares it.
fn openai_body(
    model: &str,
    input: &Value,
    encoding_format: &Value,
    dimensions: &Value,
    input_type: Option<&str>,
) -> Value {
    let mut body = Map::new();
    body.insert("model".to_owned(), json!(model));
    body.insert("input".to_owned(), input.clone());
    if truthy(encoding_format) {
        body.insert("encoding_format".to_owned(), encoding_format.clone());
    }
    // `dimensions != null && dimensions !== ""`, then a finite positive Number.
    if !dimensions.is_null() && !nr_jsw::is_undefined(dimensions) && dimensions != &json!("") {
        let dim = to_number(dimensions);
        if dim.is_finite() && dim > 0.0 {
            body.insert("dimensions".to_owned(), number(dim));
        }
    }
    if let Some(input_type) = input_type {
        body.insert("input_type".to_owned(), json!(input_type));
    }
    Value::Object(body)
}

/// ollamaLocal `buildBody`: like the openai body, without `input_type`.
fn ollama_body(model: &str, input: &Value, encoding_format: &Value, dimensions: &Value) -> Value {
    openai_body(model, input, encoding_format, dimensions, None)
}

/// gemini `buildBody`: embedContent for one input, batchEmbedContents for a list;
/// `outputDimensionality` only for a finite positive `Number(dimensions)`.
fn gemini_body(model: &str, input: &Value, dimensions: &Value) -> Value {
    let path = gemini_model_path(model);
    let dim = to_number(dimensions);
    let has_dimensionality = dim.is_finite() && dim > 0.0;
    if let Some(items) = input.as_array() {
        let requests: Vec<Value> = items
            .iter()
            .map(|text| gemini_request(&path, text, has_dimensionality, dim))
            .collect();
        return json!({ "requests": requests });
    }
    gemini_request(&path, input, has_dimensionality, dim)
}

/// One embedContent request of `gemini.js buildBody`.
fn gemini_request(path: &str, text: &Value, has_dimensionality: bool, dim: f64) -> Value {
    let mut request = Map::new();
    request.insert("model".to_owned(), json!(path));
    request.insert(
        "content".to_owned(),
        json!({ "parts": [{ "text": to_string(text) }] }),
    );
    if has_dimensionality {
        request.insert("outputDimensionality".to_owned(), number(dim));
    }
    Value::Object(request)
}

/// `adapter.normalize(responseBody, model)`. Only gemini's can throw — an item without
/// `values` is a TypeError in the source, which the core does not catch.
pub(super) fn normalize(
    adapter: &Adapter,
    response_body: &Value,
    model: &str,
) -> Result<Value, Thrown> {
    match adapter {
        Adapter::OpenAi(_) | Adapter::Github | Adapter::OllamaLocal => Ok(response_body.clone()),
        Adapter::Gemini => normalize_gemini(response_body, model),
    }
}

/// gemini `normalize`: an upstream list passes through, `embeddings[].values` or
/// `embedding.values` becomes an OpenAI-style list with a zeroed usage.
fn normalize_gemini(response_body: &Value, model: &str) -> Result<Value, Thrown> {
    let object = js_read(response_body, "object")?;
    if object == json!("list") {
        let data = js_read(response_body, "data")?;
        if data.is_array() {
            return Ok(response_body.clone());
        }
    }
    let mut items = Vec::new();
    let embeddings = js_read(response_body, "embeddings")?;
    if embeddings.is_array() {
        for (index, emb) in embeddings
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .enumerate()
        {
            let values = js_read(emb, "values")?;
            let embedding = if truthy(&values) { values } else { json!([]) };
            items.push(json!({ "object": "embedding", "index": index, "embedding": embedding }));
        }
    } else {
        let embedding = js_read(response_body, "embedding")?;
        let values = props::opt(&embedding, "values");
        if truthy(&values) {
            items.push(json!({ "object": "embedding", "index": 0, "embedding": values }));
        }
    }
    Ok(json!({
        "object": "list",
        "data": items,
        "model": model,
        "usage": { "prompt_tokens": 0, "total_tokens": 0 },
    }))
}

/// `value.key` (strict): the message of the TypeError a null / undefined target throws.
fn strict(value: &Value, key: &str) -> Result<Value, String> {
    props::get(value, key).map_err(|error| strip_js_name(&error).to_owned())
}

/// Drops the `TypeError: ` prefix a JS error text carries in front of its message.
fn strip_js_name(error: &str) -> &str {
    error.strip_prefix("TypeError: ").unwrap_or(error)
}

/// `encodeURIComponent`: the unreserved set stays, every UTF-8 byte of the rest becomes
/// `%XX` with capital hex digits.
fn encode_uri_component(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_uri_component_keeps_the_unreserved_set() {
        assert_eq!(
            encode_uri_component("aZ09-_.!~*'() é/+:&"),
            "aZ09-_.!~*'()%20%C3%A9%2F%2B%3A%26"
        );
    }

    #[test]
    fn openai_base_url_strips_one_slash_and_the_suffix() {
        assert_eq!(openai_base_url("http://h:9/v1"), "http://h:9/v1/embeddings");
        assert_eq!(
            openai_base_url("http://h:9/v1/"),
            "http://h:9/v1/embeddings"
        );
        assert_eq!(
            openai_base_url("http://h:9/v1//"),
            "http://h:9/v1//embeddings"
        );
        assert_eq!(
            openai_base_url("http://h:9/v1/embeddings/"),
            "http://h:9/v1/embeddings"
        );
    }

    #[test]
    fn node_url_falls_back_to_openai_and_selfhosted_refuses() {
        let empty = json!({});
        assert_eq!(
            node_url(&empty).unwrap(),
            "https://api.openai.com/v1/embeddings"
        );
        let blank = json!({ "providerSpecificData": { "baseUrl": "   " } });
        assert!(
            selfhosted_url(&blank)
                .unwrap_err()
                .starts_with("Self-hosted Embedding needs an endpoint")
        );
        assert!(
            selfhosted_url(&empty)
                .unwrap_err()
                .ends_with("would send your input and API key to OpenAI.")
        );
    }

    #[test]
    fn ollama_url_strips_the_suffixes_the_source_strips() {
        let spaces = json!({ "providerSpecificData": { "baseUrl": "  http://h:9/v1  " } });
        assert_eq!(ollama_url(&spaces).unwrap(), "http://h:9/v1/embeddings");
        let slashes = json!({ "providerSpecificData": { "baseUrl": "http://h:9/v1//" } });
        assert_eq!(ollama_url(&slashes).unwrap(), "http://h:9/v1/embeddings");
        let full = json!({ "providerSpecificData": { "baseUrl": "http://h:9/v1/embeddings" } });
        assert_eq!(ollama_url(&full).unwrap(), "http://h:9/v1/embeddings");
        let blank = json!({ "providerSpecificData": { "baseUrl": "   " } });
        assert_eq!(
            ollama_url(&blank).unwrap(),
            "http://localhost:11434/v1/embeddings"
        );
    }

    #[test]
    fn gemini_normalizes_only_non_list_shapes() {
        let upstream = json!({
            "embeddings": [{ "values": [1, 2] }, { "values": [3] }],
        });
        assert_eq!(
            normalize(&Adapter::Gemini, &upstream, "gemini-embedding-001").unwrap(),
            json!({
                "object": "list",
                "data": [
                    { "object": "embedding", "index": 0, "embedding": [1, 2] },
                    { "object": "embedding", "index": 1, "embedding": [3] },
                ],
                "model": "gemini-embedding-001",
                "usage": { "prompt_tokens": 0, "total_tokens": 0 },
            })
        );
        let listed = json!({ "object": "list", "data": [1], "usage": { "prompt_tokens": 5 } });
        assert_eq!(normalize(&Adapter::Gemini, &listed, "m").unwrap(), listed);
        let null_item = json!({ "embeddings": [null] });
        let thrown = normalize(&Adapter::Gemini, &null_item, "m").unwrap_err();
        assert_eq!(thrown.name, "TypeError");
        assert_eq!(
            thrown.message,
            "Cannot read properties of null (reading 'values')"
        );
    }

    #[test]
    fn gemini_body_builds_the_two_shapes() {
        let dimensions = json!("256");
        assert_eq!(
            gemini_body("gemini-embedding-001", &json!("hi"), &dimensions),
            json!({
                "model": "models/gemini-embedding-001",
                "content": { "parts": [{ "text": "hi" }] },
                "outputDimensionality": 256,
            })
        );
        assert_eq!(
            gemini_body(
                "models/gemini-embedding-001",
                &json!(["a", null]),
                &dimensions
            ),
            json!({
                "requests": [
                    {
                        "model": "models/gemini-embedding-001",
                        "content": { "parts": [{ "text": "a" }] },
                        "outputDimensionality": 256,
                    },
                    {
                        "model": "models/gemini-embedding-001",
                        "content": { "parts": [{ "text": "null" }] },
                        "outputDimensionality": 256,
                    },
                ],
            })
        );
        assert_eq!(
            gemini_body("m", &json!("hi"), &json!("abc")),
            json!({
                "model": "models/m",
                "content": { "parts": [{ "text": "hi" }] },
            })
        );
    }

    #[test]
    fn openai_body_guards_dimensions() {
        let format = json!("float");
        assert_eq!(
            openai_body("m", &json!("x"), &format, &json!(null), None),
            json!({ "model": "m", "input": "x", "encoding_format": "float" })
        );
        assert_eq!(
            openai_body("m", &json!("x"), &format, &json!([64]), None),
            json!({ "model": "m", "input": "x", "encoding_format": "float", "dimensions": 64 })
        );
        assert_eq!(
            openai_body("m", &json!("x"), &format, &json!({}), None),
            json!({ "model": "m", "input": "x", "encoding_format": "float" })
        );
        assert_eq!(
            openai_body("m", &json!("x"), &format, &json!("0x10"), None),
            json!({ "model": "m", "input": "x", "encoding_format": "float", "dimensions": 16 })
        );
        assert_eq!(
            openai_body("m", &json!("x"), &json!(1), &json!(1.5), Some("query")),
            json!({
                "model": "m",
                "input": "x",
                "encoding_format": 1,
                "dimensions": 1.5,
                "input_type": "query",
            })
        );
    }
}
