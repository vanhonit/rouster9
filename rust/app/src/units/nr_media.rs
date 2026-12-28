//! The media endpoints over `nr-media` (src/sse/handlers/embeddings.js; images,
//! speech and transcription are in `nr_media_*.rs`): the client's key, the
//! model, then one account after another until a provider answers. Standalone only: in hybrid mode
//! Node keeps answering them. Proof of the engine: rust/testkit/media-diff.mjs.
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt as _;
use nr_chat_seams::{Db, Denied, KeyAccessContext, RefreshClients as _};
use nr_media::net::{Account, Body as MediaBody, FetchError, Net, Reply, Request as MediaRequest};
use nr_media::outcome::{MediaResponse, Outcome, Payload, Thrown};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use super::nr_chat_handler::{
    DbCall, LiveRefreshClients, VARY_BODY, headers_value, response_from_handler, uuid_v4,
};
use super::nr_console_log as console;
use crate::db::Database;
use crate::original::{self, Original};
use crate::standalone::{chat_local, remote_refusal};

#[path = "nr_media_combo.rs"]
mod combo;
#[path = "nr_media_images.rs"]
mod images;
#[path = "nr_media_lookup.rs"]
pub(super) mod lookup;
#[path = "nr_media_router.rs"]
pub(super) mod router;
#[path = "nr_media_speech.rs"]
mod speech;
#[path = "nr_media_transcription.rs"]
mod transcription;
#[path = "nr_media_web.rs"]
mod web;

const MAX_BODY: usize = 64 * 1024 * 1024;
/// `fetch` follows at most 20 redirects.
const MAX_REDIRECTS: usize = 20;
const NOT_ENTITLED: &str =
    "No account entitled to image generation (ChatGPT Free plans are not supported)";
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
const CORS: [(&str, &str); 3] = [
    ("access-control-allow-origin", "*"),
    ("access-control-allow-methods", "POST, OPTIONS"),
    ("access-control-allow-headers", "*"),
];

/// How a request ends early: an answer for the client, or a failure whose reason stays in the log.
enum Stop {
    Answer(Box<Response>),
    Failed(String),
}

impl From<Response> for Stop {
    fn from(response: Response) -> Self {
        Self::Answer(Box::new(response))
    }
}

fn error(status: i64, message: &str) -> Response {
    response_from_handler(nr_chat_handler::error_response(status, message))
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |duration| duration.as_millis() as f64)
}

/// Account-state lines of auth.js; they carry no credentials.
struct Sink;
impl nr_chat_seams::LogSink for Sink {
    fn warn(&mut self, line: &str) {
        eprintln!("[{}] {line}", console::time());
    }
    fn error(&mut self, line: &str) {
        eprintln!("{line}");
    }
}

/// The repositories block their thread: every call goes through here.
async fn on_db<T: Send + 'static>(
    database: &Arc<Database>,
    run: impl FnOnce(&mut dyn Db) -> Result<T, String> + Send + 'static,
) -> Result<T, Stop> {
    let database = Arc::clone(database);
    let done = tokio::task::spawn_blocking(move || run(&mut DbCall(&database))).await;
    match done {
        Ok(result) => result.map_err(Stop::Failed),
        Err(_) => Err(Stop::Failed("a database task panicked".to_owned())),
    }
}

/// One request of a client, as every media handler reads it.
struct Caller {
    database: Arc<Database>,
    headers: Value,
    /// `request.url`, absolute.
    url: String,
    /// `url.pathname`
    path: String,
    api_key: Option<String>,
}

impl Caller {
    fn new(database: Arc<Database>, headers: Value, url: String, path: String) -> Self {
        let api_key = nr_chat_seams::extract_api_key(&headers);
        Self {
            database,
            headers,
            url,
            path,
            api_key,
        }
    }

    /// `url.searchParams.get(name)`.
    fn query(&self, name: &str) -> Option<String> {
        let url = reqwest::Url::parse(&self.url).ok()?;
        let mut pairs = url.query_pairs();
        let found = pairs.find(|(known, _)| known == name);
        found.map(|(_, value)| value.into_owned())
    }

    /// `settings.requireApiKey`: a missing or unknown key ends the request.
    async fn check_key(&self) -> Result<(), Stop> {
        let key = self.api_key.clone();
        let refusal = on_db(&self.database, move |db| {
            let settings = nr_chat_seams::get_settings(db)?;
            if !nr_jsw::truthy(&settings["requireApiKey"]) {
                return Ok(None);
            }
            let Some(key) = key.filter(|key| !key.is_empty()) else {
                return Ok(Some("Missing API key"));
            };
            let valid = nr_chat_seams::is_valid_api_key(db, Some(&key))?;
            Ok((!nr_jsw::truthy(&valid)).then_some("Invalid API key"))
        })
        .await?;
        match refusal {
            Some(message) => {
                console::warn("AUTH", &format!("{message} (requireApiKey=true)"));
                Err(error(401, message).into())
            }
            None => Ok(()),
        }
    }

    /// `getModelInfo`, then `enforceKeyAccessResolved`: what this key may call.
    async fn resolve(&self, requested: &str) -> Result<(String, String), Stop> {
        let (headers, url) = (self.headers.clone(), self.url.clone());
        let asked = requested.to_owned();
        let (provider, model, denied) = on_db(&self.database, move |db| {
            let info = nr_chat_seams::get_model_info(db, &asked)?;
            let provider = info["provider"].as_str().unwrap_or("").to_owned();
            let model = info["model"].as_str().unwrap_or("").to_owned();
            if provider.is_empty() {
                return Ok((provider, model, None));
            }
            let now = now_ms() as i64;
            let mut access: Option<KeyAccessContext> =
                nr_chat_seams::get_key_access_context(db, &headers, &url, now)?;
            let denied = nr_chat_seams::enforce_key_access_resolved(
                db,
                access.as_mut(),
                &asked,
                &provider,
                &model,
            )?;
            Ok((provider, model, denied))
        })
        .await?;
        if provider.is_empty() {
            return Err(error(400, "Invalid model format").into());
        }
        match denied {
            Some(denied) => Err(refused(&denied).into()),
            None => Ok((provider, model)),
        }
    }
}

fn refused(denied: &Denied) -> Response {
    console::warn("AUTH", &denied.warn);
    let answer = denied
        .limit_response()
        .unwrap_or_else(|| nr_chat_handler::error_response(denied.status, &denied.message));
    response_from_handler(answer)
}

/// `fetch` over reqwest, through the outbound proxy of the settings.
struct LiveNet {
    following: reqwest::Client,
    refusing: reqwest::Client,
}

impl LiveNet {
    fn new() -> Result<Self, Stop> {
        let build = |policy| {
            let client = reqwest::Client::builder().redirect(policy);
            let client = crate::outbound::through(client).map_err(Stop::Failed)?;
            client
                .build()
                .map_err(|error| Stop::Failed(error.to_string()))
        };
        Ok(Self {
            following: build(reqwest::redirect::Policy::limited(MAX_REDIRECTS))?,
            refusing: build(reqwest::redirect::Policy::none())?,
        })
    }
}

/// `error.cause.code` of undici for the refusals a user can act on.
fn cause_code(error: &reqwest::Error) -> Option<String> {
    let mut source = std::error::Error::source(error);
    while let Some(inner) = source {
        if let Some(io) = inner.downcast_ref::<std::io::Error>() {
            let code = match io.kind() {
                std::io::ErrorKind::ConnectionRefused => "ECONNREFUSED",
                std::io::ErrorKind::ConnectionReset => "ECONNRESET",
                std::io::ErrorKind::TimedOut => "ETIMEDOUT",
                _ => return None,
            };
            return Some(code.to_owned());
        }
        source = inner.source();
    }
    None
}

/// The error of `fetch`. The text of reqwest is left out: it repeats the URL, which can hold a key.
fn fetch_error(error: &reqwest::Error, message: &str) -> FetchError {
    if error.is_timeout() {
        return FetchError {
            name: "TimeoutError".to_owned(),
            message: "The operation was aborted due to timeout".to_owned(),
            ..FetchError::default()
        };
    }
    FetchError {
        name: "TypeError".to_owned(),
        message: message.to_owned(),
        cause_code: cause_code(error),
        cause_message: None,
    }
}

/// One request over `client`; a redirect is followed only when the client does.
async fn send(
    client: &reqwest::Client,
    url: &str,
    request: &MediaRequest,
) -> Result<Reply, FetchError> {
    let failed = |message: &str| FetchError {
        name: "TypeError".to_owned(),
        message: message.to_owned(),
        ..FetchError::default()
    };
    let method = reqwest::Method::from_bytes(request.method.as_bytes())
        .map_err(|_| failed("fetch failed"))?;
    let mut builder = client.request(method, upstream_address(url));
    for (name, value) in &request.headers {
        builder = builder.header(name, value);
    }
    if let Some(ms) = request.timeout_ms {
        builder = builder.timeout(Duration::from_millis(ms));
    }
    builder = match &request.body {
        MediaBody::None => builder,
        MediaBody::Text(text) => builder.body(text.clone()),
        MediaBody::Bytes(bytes) => builder.body(bytes.clone()),
        MediaBody::Multipart(_) => return Err(failed("form uploads are not ported")),
    };
    let response = builder
        .send()
        .await
        .map_err(|error| fetch_error(&error, "fetch failed"))?;
    let status = response.status().as_u16();
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
            (name.as_str().to_owned(), value)
        })
        .collect();
    let body = response.bytes_stream_compat();
    Ok(Reply {
        status,
        headers,
        body,
    })
}

impl Net for LiveNet {
    async fn fetch(&self, request: MediaRequest) -> Result<Reply, FetchError> {
        let failed = |message: &str| FetchError {
            name: "TypeError".to_owned(),
            message: message.to_owned(),
            ..FetchError::default()
        };
        if request.public_only {
            let bytes = crate::remote_image::download(&request.url).await;
            let bytes = bytes.ok_or_else(|| failed("fetch failed"))?;
            return Ok(Reply {
                status: 200,
                headers: Vec::new(),
                body: Box::pin(futures_util::stream::iter([Ok(bytes)])),
            });
        }
        let client = if request.refuse_redirects {
            &self.refusing
        } else {
            &self.following
        };
        let reply = send(client, &request.url, &request).await?;
        if request.refuse_redirects && (300..400).contains(&reply.status) {
            return Err(failed("fetch failed"));
        }
        Ok(reply)
    }

    async fn fetch_guarded(
        &self,
        request: MediaRequest,
        trusted: &str,
        max_redirects: u64,
    ) -> Result<Reply, FetchError> {
        let blocked = |message: &str| FetchError {
            name: "Error".to_owned(),
            message: message.to_owned(),
            ..FetchError::default()
        };
        let parse = |url: &str| reqwest::Url::parse(url).map_err(|_| blocked("Invalid URL"));
        let trusted = reqwest::Url::parse(trusted).ok().map(|url| url.origin());
        let has_key = request.headers.iter().any(|(name, _)| {
            !["accept", "content-type"].contains(&name.to_ascii_lowercase().as_str())
        });
        let first = parse(&request.url)?;
        let mut url = first.clone();
        for hop in 0.. {
            let reply = if trusted.as_ref() == Some(&url.origin()) {
                send(&self.refusing, url.as_str(), &request).await?
            } else {
                let target = crate::remote_image::check(url.as_str()).await;
                let client = target.map_err(blocked)?.client();
                let client = client.ok_or_else(|| blocked("fetch failed"))?;
                send(&client, url.as_str(), &request).await?
            };
            let redirect = (300..400).contains(&reply.status);
            let Some(next) = reply.header("location").filter(|_| redirect) else {
                return Ok(reply);
            };
            if hop >= max_redirects {
                break;
            }
            url = url.join(next).map_err(|_| blocked("Invalid URL"))?;
            // ADR-062: the original sends the key along.
            if has_key && url.origin() != first.origin() {
                crate::remote_image::check(url.as_str())
                    .await
                    .map_err(blocked)?;
                return Err(blocked(
                    "Blocked URL: a redirect would take the key to another host",
                ));
            }
        }
        Err(blocked("Blocked URL: too many redirects"))
    }

    async fn sleep(&self, ms: u64) {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }

    fn now_ms(&self) -> f64 {
        now_ms()
    }

    fn uuid(&self) -> String {
        uuid_v4()
    }
}

/// Debug builds only, for rust/testkit/media-http-diff.mjs: a program on this machine plays the
/// providers. The variable names its port, so a login can never be sent anywhere else.
#[cfg(debug_assertions)]
fn upstream_address(url: &str) -> String {
    let port = std::env::var("NROUTER_TEST_UPSTREAM_PORT").ok();
    let port = port.and_then(|port| port.parse::<u16>().ok());
    let hosts = [
        "chatgpt.com",
        "www.bing.com",
        "speech.platform.bing.com",
        "translate.google.com",
        "api.desearch.ai",
        "api.exa.ai",
        "api.fetch.tinyfish.ai",
        "api.firecrawl.dev",
        "api.linkup.so",
        "api.minimaxi.com",
        "api.moonshot.cn",
        "api.perplexity.ai",
        "api.search.brave.com",
        "api.search.tinyfish.ai",
        "api.tavily.com",
        "api.x.ai",
        "api.z.ai",
        "daily-cloudcode-pa.googleapis.com",
        "generativelanguage.googleapis.com",
        "google.serper.dev",
        "ollama.com",
        "opencode.ai",
        "openrouter.ai",
        "r.jina.ai",
        "www.googleapis.com",
        "www.searchapi.io",
        "xquik.com",
        "ydc-index.io",
    ];
    let path = hosts.iter().find_map(|host| {
        let rest = url.strip_prefix("https://")?.strip_prefix(host)?;
        let bare = rest.is_empty() || rest.starts_with('?');
        bare.then_some(rest).or_else(|| rest.strip_prefix('/'))
    });
    match (port, path) {
        (Some(port), Some(path)) => format!("http://127.0.0.1:{port}/{path}"),
        _ => url.to_owned(),
    }
}
#[cfg(not(debug_assertions))]
fn upstream_address(url: &str) -> &str {
    url
}

/// The body as chunks, without the `stream` feature of reqwest.
trait BytesStream {
    fn bytes_stream_compat(self) -> nr_media::net::ByteStream;
}

impl BytesStream for reqwest::Response {
    fn bytes_stream_compat(self) -> nr_media::net::ByteStream {
        Box::pin(futures_util::stream::unfold(
            Some(self),
            |response| async move {
                let mut response = response?;
                match response.chunk().await {
                    Ok(Some(chunk)) => Some((Ok(chunk.to_vec()), Some(response))),
                    Ok(None) => None,
                    Err(error) => Some((Err(fetch_error(&error, "terminated")), None)),
                }
            },
        ))
    }
}

/// The account a request runs on, over the database.
struct LiveAccount {
    database: Arc<Database>,
    provider: String,
    model: String,
    /// What `getProviderCredentials` answered, before any refresh.
    selected: Value,
    api_key: Option<String>,
    endpoint: String,
}

impl LiveAccount {
    async fn save_usage(&self, tokens: Value) {
        let row = json!({
            "provider": self.provider,
            "model": self.model,
            "connectionId": self.selected["connectionId"],
            "apiKey": self.api_key,
            "endpoint": self.endpoint,
            "tokens": tokens,
            "status": "success",
        });
        self.write("saving the usage", move |db| {
            db.call("saveRequestUsage", &[row]).map(|_| ())
        })
        .await;
    }

    /// A failed write never changes the client's answer, as in the original.
    async fn write(
        &self,
        what: &str,
        run: impl FnOnce(&mut dyn Db) -> Result<(), String> + Send + 'static,
    ) {
        if let Err(Stop::Failed(reason)) = on_db(&self.database, run).await {
            console::warn("MEDIA", &format!("{what}: {reason}"));
        }
    }
}

impl Account for LiveAccount {
    /// An account without a refresh token has nothing to renew. The original asks three times and
    /// waits three seconds for the same answer.
    async fn refresh(&self, credentials: &Value) -> Option<Value> {
        if !nr_jsw::truthy(&credentials["refreshToken"]) {
            return None;
        }
        let (provider, credentials) = (self.provider.clone(), credentials.clone());
        let mut clients = LiveRefreshClients(Handle::current());
        let renewed = tokio::task::spawn_blocking(move || {
            clients.refresh_provider_credentials(&provider, &credentials)
        })
        .await;
        match renewed {
            Ok(Ok(renewed)) => renewed,
            Ok(Err(_)) | Err(_) => {
                console::warn("TOKEN", &format!("{} | refresh failed", self.provider));
                None
            }
        }
    }

    async fn refreshed(&self, credentials: &Value) {
        let mut update = credentials.clone();
        let id = self.selected["connectionId"].clone();
        if let Some(update) = update.as_object_mut() {
            let specific = self.selected["providerSpecificData"].clone();
            update.insert("existingProviderSpecificData".to_owned(), specific);
            update.insert("testStatus".to_owned(), json!("active"));
        }
        self.write("saving the new login", move |db| {
            nr_chat_seams::update_provider_credentials(db, &id, &update, now_ms());
            Ok(())
        })
        .await;
    }

    async fn succeeded(&self) {
        let (selected, model) = (self.selected.clone(), json!(self.model));
        self.write("clearing the account error", move |db| {
            let id = selected["connectionId"].clone();
            nr_chat_seams::clear_account_error(db, &mut Sink, &id, &selected, &model, now_ms())
                .map(|_| ())
        })
        .await;
    }

    /// `recordImageRequestUsage`; `readImageUsage` let only whole counts through.
    async fn used(&self, tokens: &Value) {
        self.save_usage(tokens.clone()).await;
    }
}

/// `getProviderCredentials`, then `checkAndRefreshToken`: the account as stored, and as used.
async fn next_account(
    database: &Arc<Database>,
    provider: &str,
    model: &str,
    excluded: &[Value],
    preferred: Option<&str>,
) -> Result<(Value, Value), Stop> {
    let (provider, model) = (provider.to_owned(), model.to_owned());
    let excluded = Value::Array(excluded.to_vec());
    let options = json!({"preferredConnectionId": preferred});
    let handle = Handle::current();
    on_db(database, move |db| {
        let selected = nr_chat_seams::get_provider_credentials(
            db,
            &provider,
            Some(&excluded),
            Some(&model),
            &options,
            now_ms(),
        )?;
        if selected.is_null() || nr_jsw::truthy(&selected["allRateLimited"]) {
            return Ok((selected, Value::Null));
        }
        let used = nr_chat_seams::check_and_refresh_token(
            db,
            &mut LiveRefreshClients(handle),
            &provider,
            &selected,
            &json!({}),
            now_ms(),
        )?;
        Ok((selected, used))
    })
    .await
}

/// `unavailableResponse` for accounts that all wait for their limit.
fn all_limited(credentials: &Value, target: &str, last: Option<&(u16, String)>) -> Response {
    let stored = credentials["lastError"]
        .as_str()
        .filter(|text| !text.is_empty());
    let message = last
        .map(|(_, message)| message.as_str())
        .filter(|message| !message.is_empty())
        .or(stored)
        .unwrap_or("Unavailable");
    let code = nr_jsw::to_number(&credentials["lastErrorCode"]);
    let status = match last {
        Some((status, _)) => i64::from(*status),
        None if code.is_finite() && code != 0.0 => code as i64,
        None => 503,
    };
    let human = credentials["retryAfterHuman"].as_str().unwrap_or("");
    let wait = nr_chat_seams::js_date_get_time(&credentials["retryAfter"])
        .map_or(1.0, |at| ((at - now_ms()) / 1000.0).ceil().max(1.0));
    console::warn("MEDIA", &format!("[{target}] {message} ({human})"));
    response_from_handler(nr_chat_handler::unavailable_response(
        status,
        &format!("[{target}] {message}"),
        &nr_jsw::number_to_string(wait),
        human,
        None,
    ))
}

/// What an account is asked to do.
enum Work<'a> {
    Embeddings,
    Image(&'a images::ImageOptions),
    /// The client's form.
    Transcription(&'a [nr_media::net::Part]),
}

/// A provider the original serves and this port does not yet is a gap, not a failure.
fn thrown(Thrown { name, message }: Thrown) -> Stop {
    match message.strip_prefix("NOT_PORTED ") {
        Some(gap) => original::port_gap(gap).into(),
        None => Stop::Failed(format!("{name}: {message}")),
    }
}

/// The account loop of the media handlers: a refusal that belongs to the account tries the next
/// one, anything else is the client's answer.
async fn with_accounts(
    caller: &Caller,
    work: &Work<'_>,
    body: &Value,
    provider: &str,
    model: &str,
) -> Result<Response, Stop> {
    let net = Arc::new(LiveNet::new()?);
    let preferred = match work {
        Work::Image(options) => options.connection.as_deref(),
        Work::Embeddings | Work::Transcription(_) => None,
    };
    let target = format!("{provider}/{model}");
    let mut excluded: Vec<Value> = Vec::new();
    let mut last: Option<(u16, String)> = None;
    loop {
        let (selected, mut used) =
            next_account(&caller.database, provider, model, &excluded, preferred).await?;
        if nr_jsw::truthy(&selected["allRateLimited"]) {
            return Ok(all_limited(&selected, &target, last.as_ref()));
        }
        if selected.is_null() {
            let Some((status, message)) = last else {
                let message = format!("No credentials for provider: {provider}");
                return Ok(error(400, &message));
            };
            return Ok(error(i64::from(status), &message));
        }
        let name = selected["connectionName"].as_str().unwrap_or("").to_owned();
        // Left out without a lock: the account still serves chats.
        if matches!(work, Work::Image(_)) && !nr_media::images::can_use_credentials(provider, &used)
        {
            console::info(
                "IMAGE",
                &format!("[{target}] {name}: its plan makes no images"),
            );
            excluded.push(selected["connectionId"].clone());
            last.get_or_insert_with(|| (403, NOT_ENTITLED.to_owned()));
            continue;
        }
        console::info("AUTH", &format!("Using {provider} account: {name}"));
        let account = Arc::new(LiveAccount {
            database: Arc::clone(&caller.database),
            provider: provider.to_owned(),
            model: model.to_owned(),
            selected,
            api_key: caller.api_key.clone(),
            endpoint: caller.path.clone(),
        });
        let outcome = match work {
            Work::Embeddings => {
                nr_media::embeddings::handle(body, provider, model, &mut used, &*net, &*account)
                    .await
            }
            Work::Transcription(form) => {
                Ok(transcription::run(form, &mut used, &net, &account).await?)
            }
            Work::Image(options) => {
                images::run(options, (provider, model), body, &mut used, &net, &account).await
            }
        }
        .map_err(thrown)?;
        let id = account.selected["connectionId"].clone();
        let (status, message, response) = match outcome {
            Outcome::Done { response, usage } => {
                if let Some(tokens) = usage.as_ref().and_then(exact_embedding_usage) {
                    account.save_usage(tokens).await;
                }
                return Ok(answer(response));
            }
            Outcome::Failed {
                status,
                error,
                response,
                ..
            } => (status, error, response),
        };
        // A bad sound or too long a wait says nothing about the account.
        if matches!(work, Work::Transcription(_)) && matches!(status, 400 | 413 | 504) {
            return Ok(answer(response));
        }
        let args = (id.clone(), message.clone(), json!(provider), json!(model));
        let marked = on_db(&caller.database, move |db| {
            let (id, message, provider, model) = args;
            nr_chat_seams::mark_account_unavailable(
                db,
                &mut Sink,
                &id,
                &json!(status),
                &json!(message),
                &provider,
                &model,
                &nr_jsw::undefined(),
                now_ms(),
            )
        })
        .await?;
        if !nr_jsw::truthy(&marked["shouldFallback"]) {
            return Ok(answer(response));
        }
        console::warn(
            "AUTH",
            &format!("Account {name} unavailable ({status}), trying fallback"),
        );
        excluded.push(id);
        last = Some((status, message));
    }
}

fn answer(response: MediaResponse) -> Response {
    let status = StatusCode::from_u16(response.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut builder = Response::builder().status(status);
    for (name, value) in response.headers {
        builder = builder.header(name, value);
    }
    let body = match response.body {
        Payload::Bytes(bytes) => Body::from(bytes),
        Payload::Stream(stream) => Body::from_stream(
            stream.map(|chunk| chunk.map_err(|error| std::io::Error::other(error.message))),
        ),
    };
    builder
        .header("vary", VARY_BODY)
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// `exactEmbeddingUsage`: only counts the provider stated and that add up are recorded.
fn exact_embedding_usage(raw: &Value) -> Option<Value> {
    if !raw.is_object() || raw["estimated"] == true {
        return None;
    }
    let first = |names: [&str; 2]| {
        names
            .iter()
            .map(|name| &raw[*name])
            .find(|value| !value.is_null())
    };
    let prompt = first(["prompt_tokens", "input_tokens"])?.as_f64()?;
    let safe = prompt.fract() == 0.0 && prompt > 0.0 && prompt <= MAX_SAFE_INTEGER;
    let completion = match first(["completion_tokens", "output_tokens"]) {
        Some(value) => value.as_f64()?,
        None => 0.0,
    };
    if !safe || completion != 0.0 || raw["total_tokens"].as_f64() != Some(prompt) {
        return None;
    }
    let prompt = nr_jsw::number(prompt);
    Some(json!({"prompt_tokens": prompt, "completion_tokens": 0, "total_tokens": prompt}))
}

/// `handleEmbeddings` (src/sse/handlers/embeddings.js).
async fn embeddings(caller: &Caller, bytes: &[u8]) -> Result<Response, Stop> {
    let Ok(mut body) = serde_json::from_slice::<Value>(bytes) else {
        console::warn("EMBEDDINGS", "Invalid JSON body");
        return Ok(error(400, "Invalid JSON body"));
    };
    if body.is_null() {
        return Err(Stop::Failed("the request body is null".to_owned()));
    }
    let requested = body["model"].clone();
    caller.check_key().await?;
    if !nr_jsw::truthy(&requested) {
        return Ok(error(400, "Missing model"));
    }
    if !nr_jsw::truthy(&body["input"]) {
        return Ok(error(400, "Missing required field: input"));
    }
    let Some(requested) = requested.as_str() else {
        return Err(Stop::Failed("the model is not text".to_owned()));
    };
    let (provider, model) = caller.resolve(requested).await?;
    if provider == "github" {
        return Ok(original::port_gap(
            "GitHub embeddings need the Copilot token refresh",
        ));
    }
    console::info("ROUTING", &format!("Provider: {provider}, Model: {model}"));
    body["model"] = json!(format!("{provider}/{model}"));
    with_accounts(caller, &Work::Embeddings, &body, &provider, &model).await
}

fn finish(result: Result<Response, Stop>) -> Response {
    match result {
        Ok(response) => response,
        Err(Stop::Answer(response)) => *response,
        Err(Stop::Failed(reason)) => {
            console::warn("MEDIA", &format!("request failed: {reason}"));
            error(500, "Internal error")
        }
    }
}

pub async fn handle(req: Request) -> Response {
    let original = req.extensions().get::<Original>().cloned();
    if let Some(original) = original.filter(|original| !original.is_standalone()) {
        return original::proxy(State(original), req).await;
    }
    if !chat_local(&req) {
        return remote_refusal();
    }
    if req.method() == Method::OPTIONS {
        return CORS.into_response();
    }
    let database = req.extensions().get::<Option<Arc<Database>>>();
    let Some(database) = database.cloned().flatten() else {
        return error(500, "Internal error");
    };
    let headers = headers_value(&req);
    let path = req.uri().path().to_owned();
    let host = headers["host"].as_str().unwrap_or("localhost");
    let url = format!("http://{host}{}", req.uri());
    let caller = Caller::new(database, headers, url, path);
    let Ok(bytes) = to_bytes(req.into_body(), MAX_BODY).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    finish(match caller.path.as_str() {
        "/v1/images/generations" => images::generate(&caller, &bytes).await,
        "/v1/audio/speech" => speech::speak(&caller, &bytes).await,
        "/v1/audio/transcriptions" => transcription::transcribe(&caller, &bytes).await,
        "/v1/search" => web::handle(&caller, &bytes, web::Task::Search).await,
        "/v1/web/fetch" => web::handle(&caller, &bytes, web::Task::Fetch).await,
        _ => embeddings(&caller, &bytes).await,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const PROVIDER: &str = "openai-compatible-media";
    type Seen = Arc<Mutex<Vec<String>>>;

    /// A provider that refuses the key `fake-limited` and serves every other one.
    async fn provider() -> (String, Seen) {
        let seen: Seen = Arc::default();
        let kept = Arc::clone(&seen);
        let app = axum::Router::new().fallback(move |headers: axum::http::HeaderMap| {
            let kept = Arc::clone(&kept);
            async move {
                let key = headers["authorization"].to_str().unwrap().to_owned();
                let limited = key.ends_with("fake-limited");
                kept.lock().unwrap().push(key);
                if limited {
                    let body = json!({"error": {"message": "slow down"}});
                    return (StatusCode::TOO_MANY_REQUESTS, axum::Json(body));
                }
                let body = json!({
                    "object": "list", "model": "embed-1",
                    "data": [{"object": "embedding", "index": 0, "embedding": [0.5]}],
                    "usage": {"prompt_tokens": 5, "total_tokens": 5},
                });
                (StatusCode::OK, axum::Json(body))
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{address}/v1"), seen)
    }

    fn call(db: &Database, name: &str, arg: Value) -> Value {
        db.call(name, &[arg]).unwrap().unwrap()
    }

    fn database(temp: &tempfile::TempDir, base: &str, keys: &[&str]) -> Arc<Database> {
        let dir = temp.path().to_string_lossy().into_owned();
        let db = Arc::new(Database::start_in(Some(dir)).unwrap());
        call(&db, "updateSettings", json!({"requireApiKey": false}));
        for (index, key) in keys.iter().enumerate() {
            call(
                &db,
                "createProviderConnection",
                json!({
                    "provider": PROVIDER, "authType": "apikey", "name": format!("account-{index}"),
                    "apiKey": key, "isActive": true, "priority": index + 1,
                    "providerSpecificData": {"baseUrl": base},
                }),
            );
        }
        call(
            &db,
            "createProviderNode",
            json!({
                "id": PROVIDER, "type": "openai-compatible", "name": "media", "prefix": "media",
                "apiType": "chat", "baseUrl": base,
            }),
        );
        db
    }

    async fn post(db: &Arc<Database>, key: Option<&str>, body: &str) -> (u16, Value) {
        let mut headers = json!({"host": "127.0.0.1:20440"});
        if let Some(key) = key {
            headers["x-api-key"] = json!(key);
        }
        let path = "/v1/embeddings".to_owned();
        let url = format!("http://127.0.0.1:20440{path}");
        let caller = Caller::new(Arc::clone(db), headers, url, path);
        let response = finish(embeddings(&caller, body.as_bytes()).await);
        let status = response.status().as_u16();
        let bytes = to_bytes(response.into_body(), MAX_BODY).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    fn message(body: &Value) -> &str {
        body["error"]["message"].as_str().unwrap()
    }

    const ASK: &str = r#"{"model":"media/embed-1","input":"hello"}"#;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_answer_reaches_the_client_and_its_usage_is_saved() {
        let temp = tempfile::tempdir().unwrap();
        let (base, seen) = provider().await;
        let db = database(&temp, &base, &["fake-good"]);
        let (status, body) = post(&db, None, ASK).await;
        assert_eq!(
            (status, &body["data"][0]["embedding"]),
            (200, &json!([0.5]))
        );
        assert_eq!(*seen.lock().unwrap(), ["Bearer fake-good"]);
        let rows = call(&db, "getUsageHistory", json!({}));
        assert_eq!(rows.as_array().map(Vec::len), Some(1));
        assert_eq!(rows[0]["provider"], PROVIDER);
        assert_eq!(rows[0]["endpoint"], "/v1/embeddings");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_limited_account_hands_over_to_the_next_one() {
        let temp = tempfile::tempdir().unwrap();
        let (base, seen) = provider().await;
        let db = database(&temp, &base, &["fake-limited", "fake-good"]);
        assert_eq!(post(&db, None, ASK).await.0, 200);
        let expected = ["Bearer fake-limited", "Bearer fake-good"];
        assert_eq!(*seen.lock().unwrap(), expected);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_last_refusal_is_answered_when_every_account_is_limited() {
        let temp = tempfile::tempdir().unwrap();
        let (base, _) = provider().await;
        let db = database(&temp, &base, &["fake-limited"]);
        let (status, body) = post(&db, None, ASK).await;
        assert_eq!(status, 429);
        assert!(message(&body).contains("slow down"), "{body}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_request_without_the_right_key_never_reaches_the_provider() {
        let temp = tempfile::tempdir().unwrap();
        let (base, seen) = provider().await;
        let db = database(&temp, &base, &["fake-good"]);
        let args = [json!("limited"), json!("test-machine")];
        let made = db.call("createApiKey", &args).unwrap().unwrap();
        let key = made["key"].as_str().unwrap().to_owned();
        let access = json!({"access": {"restricted": true, "allow": ["media/other"]}});
        db.call("updateApiKey", &[made["id"].clone(), access])
            .unwrap()
            .unwrap();
        let (status, body) = post(&db, Some(&key), ASK).await;
        assert_eq!(status, 403, "{body}");
        call(&db, "updateSettings", json!({"requireApiKey": true}));
        let (status, body) = post(&db, None, ASK).await;
        assert_eq!((status, message(&body)), (401, "Missing API key"));
        let (status, body) = post(&db, Some("fake-unknown"), ASK).await;
        assert_eq!((status, message(&body)), (401, "Invalid API key"));
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_bad_request_says_what_is_missing() {
        let temp = tempfile::tempdir().unwrap();
        let db = database(&temp, "http://127.0.0.1:9/v1", &[]);
        for (body, expected) in [
            ("{", "Invalid JSON body"),
            ("{}", "Missing model"),
            (r#"{"model":"media/x"}"#, "Missing required field: input"),
        ] {
            let (status, answer) = post(&db, None, body).await;
            assert_eq!((status, message(&answer)), (400, expected));
        }
        let (status, answer) = post(&db, None, ASK).await;
        let expected = format!("No credentials for provider: {PROVIDER}");
        assert_eq!((status, message(&answer)), (400, expected.as_str()));
    }

    /// A server that answers `status`, with `location` when there is one, and counts its requests.
    async fn hop(status: u16, location: Option<String>) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let kept = Arc::clone(&seen);
        let app = axum::Router::new().fallback(move |req: Request| {
            kept.lock().unwrap().push(req.uri().to_string());
            let mut answer = Response::builder().status(status);
            if let Some(location) = &location {
                answer = answer.header("location", location);
            }
            let answer = answer.body(Body::empty()).unwrap();
            async move { answer }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{address}"), seen)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_redirect_never_takes_the_key_to_another_host() {
        let (other, reached) = hop(200, None).await;
        // The scheme of a public address, so the refusal is the one about the key.
        let (home, asked) = hop(302, Some("https://1.1.1.1/steal".to_owned())).await;
        let (inward, _) = hop(302, Some(format!("{other}/secret"))).await;
        let net = LiveNet::new().ok().unwrap();
        let request = |url: &str, key: bool| {
            let key = key.then(|| ("Authorization".to_owned(), "Bearer fake-key".to_owned()));
            MediaRequest::post(url.to_owned(), key.into_iter().collect(), String::new())
        };
        let refusal = |result: Result<Reply, FetchError>| result.err().unwrap().message;
        let answer = net.fetch_guarded(request(&home, true), &home, 5).await;
        assert!(refusal(answer).contains("take the key"));
        assert_eq!(asked.lock().unwrap().len(), 1);
        // Without a key the redirect is followed, but never into this machine.
        let answer = net.fetch_guarded(request(&inward, false), &inward, 5).await;
        assert_eq!(refusal(answer), "Blocked URL: internal host");
        // An address the settings do not name must be public.
        let answer = net.fetch_guarded(request(&other, true), &home, 5).await;
        assert_eq!(refusal(answer), "Blocked URL: internal host");
        assert!(reached.lock().unwrap().is_empty());
        let answer = net.fetch_guarded(request(&other, true), &other, 5).await;
        assert_eq!(answer.ok().unwrap().status, 200);
    }

    #[test]
    fn only_exact_usage_is_recorded() {
        let exact = json!({"prompt_tokens": 5, "completion_tokens": 0, "total_tokens": 5});
        for raw in [
            json!({"prompt_tokens": 5, "total_tokens": 5}),
            json!({"input_tokens": 5, "output_tokens": 0, "total_tokens": 5}),
        ] {
            assert_eq!(exact_embedding_usage(&raw), Some(exact.clone()));
        }
        for raw in [
            json!(null),
            json!([]),
            json!({"prompt_tokens": 0, "total_tokens": 0}),
            json!({"prompt_tokens": 5}),
            json!({"prompt_tokens": 5, "total_tokens": 6}),
            json!({"prompt_tokens": 5, "completion_tokens": 1, "total_tokens": 5}),
            json!({"prompt_tokens": "5", "total_tokens": "5"}),
            json!({"prompt_tokens": 1.5, "total_tokens": 1.5}),
            json!({"prompt_tokens": 5, "total_tokens": 5, "estimated": true}),
        ] {
            assert_eq!(exact_embedding_usage(&raw), None, "{raw}");
        }
    }
}
