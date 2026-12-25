//! `POST /v1/images/generations` (src/sse/handlers/imageGeneration.js): the client's key, then one
//! model or the members of a combo. The accounts are the loop of `nr_media`.
use std::sync::Arc;

use axum::body::{Body, Bytes, to_bytes};
use axum::http::header::CONTENT_TYPE;
use axum::response::Response;
use futures_util::StreamExt as _;
use nr_chat_handler::combo::{ComboRun, Observed, Step, peek_deadline};
use serde_json::{Map, Value, json};

use super::super::nr_chat_handler::response_from_handler;
use super::super::nr_console_log as console;
use super::{Caller, MAX_BODY, Stop, Work, error, now_ms, on_db, refused, with_accounts};
use crate::original;

/// `NO_AUTH_PROVIDERS`: programs that need no account. None of them is ported.
const NO_AUTH_PROVIDERS: [&str; 3] = ["sdwebui", "comfyui", "veoaifree-web"];

/// What the client asks for outside the body.
pub(super) struct ImageOptions {
    /// `accept: text/event-stream`: progress while the image is made.
    pub stream: bool,
    /// `?response_format=binary`: the image itself instead of JSON.
    pub binary: bool,
    /// `x-connection-id`: the account to try first.
    pub connection: Option<String>,
}

impl ImageOptions {
    fn new(caller: &Caller) -> Self {
        let header = |name: &str| caller.headers[name].as_str().unwrap_or("");
        let format = reqwest::Url::parse(&caller.url).ok().and_then(|url| {
            let mut pairs = url.query_pairs();
            let found = pairs.find(|(name, _)| name == "response_format");
            found.map(|(_, value)| value.into_owned())
        });
        let connection = header("x-connection-id");
        Self {
            stream: header("accept").contains("text/event-stream"),
            binary: format.as_deref() == Some("binary"),
            connection: (!connection.is_empty()).then(|| connection.to_owned()),
        }
    }
}

/// `handleImageGeneration`.
pub(super) async fn generate(caller: &Caller, bytes: &[u8]) -> Result<Response, Stop> {
    let Ok(body) = serde_json::from_slice::<Value>(bytes) else {
        return Ok(error(400, "Invalid JSON body"));
    };
    if body.is_null() {
        return Err(Stop::Failed("the request body is null".to_owned()));
    }
    caller.check_key().await?;
    if !nr_jsw::truthy(&body["model"]) {
        return Ok(error(400, "Missing model"));
    }
    if !nr_jsw::truthy(&body["prompt"]) {
        return Ok(error(400, "Missing required field: prompt"));
    }
    let Some(requested) = body["model"].as_str() else {
        return Err(Stop::Failed("the model is not text".to_owned()));
    };
    let options = ImageOptions::new(caller);
    match allowed_combo(caller, requested).await? {
        Some((models, settings)) => {
            combo(caller, &body, requested, models, &settings, &options).await
        }
        None => single(caller, &body, requested, &options).await,
    }
}

/// `enforceKeyAccess` for the name the client asked for, then `getComboModels`.
async fn allowed_combo(
    caller: &Caller,
    requested: &str,
) -> Result<Option<(Vec<String>, Value)>, Stop> {
    let (headers, url) = (caller.headers.clone(), caller.url.clone());
    let asked = requested.to_owned();
    let found = on_db(&caller.database, move |db| {
        let now = now_ms() as i64;
        let mut access = nr_chat_seams::get_key_access_context(db, &headers, &url, now)?;
        let denied = nr_chat_seams::enforce_key_access(db, access.as_mut(), &json!(asked))?;
        if let Some(denied) = denied {
            return Ok(Err(denied));
        }
        let Some(models) = nr_chat_seams::get_combo_models(db, &asked)? else {
            return Ok(Ok(None));
        };
        let models = serde_json::from_value(models).map_err(|error| error.to_string())?;
        Ok(Ok(Some((models, nr_chat_seams::get_settings(db)?))))
    })
    .await?;
    found.map_err(|denied| refused(&denied).into())
}

/// `handleSingleModelImage`.
async fn single(
    caller: &Caller,
    body: &Value,
    requested: &str,
    options: &ImageOptions,
) -> Result<Response, Stop> {
    let asked = requested.to_owned();
    let info = on_db(&caller.database, move |db| {
        nr_chat_seams::get_model_info(db, &asked)
    })
    .await?;
    let provider = info["provider"].as_str().unwrap_or("");
    let model = info["model"].as_str().unwrap_or("");
    if provider.is_empty() {
        return Ok(error(400, "Invalid model format"));
    }
    if NO_AUTH_PROVIDERS.contains(&provider) {
        return Ok(original::port_gap(&format!("images of {provider}")));
    }
    with_accounts(caller, &Work::Image(options), body, provider, model).await
}

/// `handleComboChat` as the image handler calls it: without a session and a smart router, so
/// every strategy but `round-robin` tries the members in their order.
async fn combo(
    caller: &Caller,
    body: &Value,
    name: &str,
    models: Vec<String>,
    settings: &Value,
    options: &ImageOptions,
) -> Result<Response, Stop> {
    let own = &settings["comboStrategies"][name]["fallbackStrategy"];
    let chosen = if nr_jsw::truthy(own) {
        own
    } else {
        &settings["comboStrategy"]
    };
    let strategy = if chosen == "round-robin" {
        "round-robin"
    } else {
        "fallback"
    };
    let count = models.len();
    console::info(
        "IMAGE",
        &format!("Combo \"{name}\" with {count} models (strategy: {strategy})"),
    );
    let sticky = &settings["comboStickyRoundRobinLimit"];
    let date = nr_chat_seams::js_date_get_time;
    let mut run =
        ComboRun::new(body, models, name, strategy, sticky, date).map_err(Stop::Failed)?;
    let mut answers: Vec<Option<Response>> = Vec::new();
    loop {
        match run.next_step(now_ms()) {
            Step::Wait(ms) => tokio::time::sleep(std::time::Duration::from_millis(ms)).await,
            Step::Call(model) => {
                let turn = answers.len() + 1;
                console::info("COMBO", &format!("Trying model {turn}/{count}: {model}"));
                let result = single(caller, body, &model, options).await;
                answers.push(observe(&mut run, result).await.map_err(Stop::Failed)?);
            }
            Step::Answer(answer) => return Ok(response_from_handler(answer)),
            Step::Member(index) => {
                let chosen = answers.swap_remove(index);
                return chosen.ok_or_else(|| Stop::Failed("the member has no answer".to_owned()));
            }
        }
    }
}

/// Tells the combo what a member answered and gives the answer back, unread for the client.
async fn observe(
    run: &mut ComboRun,
    result: Result<Response, Stop>,
) -> Result<Option<Response>, String> {
    let response = match result {
        Ok(response) => response,
        Err(Stop::Answer(response)) => *response,
        Err(Stop::Failed(reason)) => {
            console::warn("COMBO", &format!("the member failed: {reason}"));
            run.observe(&Observed::Thrown("Internal error"), now_ms())?;
            return Ok(None);
        }
    };
    let (parts, body) = response.into_parts();
    let kind = parts.headers.get(CONTENT_TYPE);
    let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or("");
    if parts.status.is_success() && kind.to_ascii_lowercase().contains("text/event-stream") {
        let (has_content, body) = peek_image(body).await;
        run.observe(
            &Observed::Stream {
                has_content,
                finish_reason: &Value::Null,
            },
            now_ms(),
        )?;
        return Ok(Some(Response::from_parts(parts, body)));
    }
    let bytes = to_bytes(body, MAX_BODY)
        .await
        .map_err(|error| error.to_string())?;
    let mut headers = Map::new();
    for (name, value) in &parts.headers {
        headers.insert(name.to_string(), json!(value.to_str().unwrap_or("")));
    }
    run.observe(
        &Observed::Answer {
            status: i64::from(parts.status.as_u16()),
            status_text: "",
            headers: &Value::Object(headers),
            body: &String::from_utf8_lossy(&bytes),
        },
        now_ms(),
    )?;
    Ok(Some(Response::from_parts(parts, Body::from(bytes))))
}

/// Reads until the first image, the end or the deadline, and gives back a body that starts from the
/// beginning. A deliberate difference from the original (ADR-061): it looks for chat text here,
/// finds none in a finished image, and has the next member make the image again.
async fn peek_image(body: Body) -> (bool, Body) {
    let mut stream = body.into_data_stream().fuse();
    let mut head: Vec<Result<Bytes, axum::Error>> = Vec::new();
    let mut text = Vec::new();
    let deadline = tokio::time::Instant::now() + peek_deadline();
    let has_image = loop {
        match tokio::time::timeout_at(deadline, stream.next()).await {
            // A slow image is never thrown away.
            Err(_) => break true,
            Ok(None) => break false,
            Ok(Some(chunk)) => {
                let broken = chunk.is_err();
                if let Ok(bytes) = &chunk {
                    text.extend_from_slice(bytes);
                }
                head.push(chunk);
                if shows_image(&text) {
                    break true;
                }
                if broken {
                    break false;
                }
            }
        }
    };
    let body = Body::from_stream(futures_util::stream::iter(head).chain(stream));
    (has_image, body)
}

/// The events of `nr_media::images` that carry an image.
fn shows_image(text: &[u8]) -> bool {
    text.split(|byte| *byte == b'\n')
        .any(|line| line == b"event: partial_image" || line == b"event: done")
}

/// The `Arc`s a client stream keeps while it runs.
pub(super) async fn run<N, A>(
    options: &ImageOptions,
    (provider, model): (&str, &str),
    body: &Value,
    credentials: &mut Value,
    net: &Arc<N>,
    account: &Arc<A>,
) -> Result<nr_media::outcome::Outcome, nr_media::outcome::Thrown>
where
    N: nr_media::net::Net + Send + 'static,
    A: nr_media::net::Account + Send + 'static,
{
    let call = nr_media::images::ImageCall {
        body,
        provider,
        model,
        stream_to_client: options.stream,
        binary_output: options.binary,
    };
    nr_media::images::handle(call, credentials, net, account).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    async fn post(db: &Arc<Database>, body: Value) -> (u16, Value) {
        let path = "/v1/images/generations".to_owned();
        let url = format!("http://127.0.0.1:20440{path}");
        let caller = Caller::new(Arc::clone(db), json!({}), url, path);
        let result = generate(&caller, body.to_string().as_bytes()).await;
        let response = super::super::finish(result);
        let status = response.status().as_u16();
        let bytes = to_bytes(response.into_body(), MAX_BODY).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    fn events(parts: &[&'static str]) -> Body {
        let parts: Vec<_> = parts
            .iter()
            .map(|part| Ok::<_, axum::Error>(*part))
            .collect();
        Body::from_stream(futures_util::stream::iter(parts))
    }

    #[tokio::test]
    async fn only_an_image_ends_the_search_of_a_combo() {
        let progress = "event: progress\ndata: {}\n\n";
        for (last, expected) in [
            (["event: done\n", "data: {}\n\n"], true),
            (["event: do", "ne\ndata: {}\n\n"], true),
            (["event: partial_image\n", "data: {}\n\n"], true),
            (
                ["event: error\n", "data: {\"message\":\"event: done\"}\n\n"],
                false,
            ),
            (["", ""], false),
        ] {
            let (has_image, body) = peek_image(events(&[progress, last[0], last[1]])).await;
            assert_eq!(has_image, expected, "{last:?}");
            let whole = to_bytes(body, MAX_BODY).await.unwrap();
            assert_eq!(whole, [progress, last[0], last[1]].concat());
        }
    }

    #[tokio::test]
    async fn a_first_picture_is_passed_on_before_the_stream_ends() {
        let first = Ok::<_, axum::Error>("event: partial_image\ndata: {}\n\n");
        let silent = futures_util::stream::iter([first]).chain(futures_util::stream::pending());
        let wait = std::time::Duration::from_secs(5);
        let peeked = tokio::time::timeout(wait, peek_image(Body::from_stream(silent))).await;
        assert!(peeked.expect("no waiting for the end").0);
    }

    /// No request leaves: the only accounts are a free plan and a provider without a port.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_cannot_make_an_image_says_so() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_string_lossy().into_owned();
        let db = Arc::new(Database::start_in(Some(dir)).unwrap());
        db.call("updateSettings", &[json!({"requireApiKey": false})])
            .unwrap()
            .unwrap();
        for args in [
            json!({"provider": "codex", "authType": "oauth", "name": "free", "accessToken": "fake",
                "isActive": true, "providerSpecificData": {"chatgptPlanType": "free"}}),
            json!({"provider": "openai", "authType": "apikey", "name": "paid", "apiKey": "fake",
                "isActive": true}),
        ] {
            db.call("createProviderConnection", &[args])
                .unwrap()
                .unwrap();
        }
        let ask = |model: &str| json!({"model": model, "prompt": "a cat"});
        for (model, status, expected) in [
            (
                "cx/gpt-image-2.5",
                403,
                "ChatGPT Free plans are not supported",
            ),
            ("openai/gpt-image-1", 501, "images openai"),
            ("sdwebui/any", 501, "images of sdwebui"),
        ] {
            let (answered, body) = post(&db, ask(model)).await;
            let message = body["error"]["message"].as_str().unwrap();
            assert_eq!(answered, status, "{body}");
            assert!(message.contains(expected), "{message}");
        }
    }
}
