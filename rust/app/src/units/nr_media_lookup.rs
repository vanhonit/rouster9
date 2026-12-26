//! What an agent asks before it uses a media endpoint: `GET /v1/models/info` and
//! `GET /v1/audio/voices`. Standalone only, like the rest of `nr_media`.
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use nr_media::voices::{self, Voice};
use serde_json::{Value, json};

use super::super::nr_chat_handler::VARY_BODY;
use super::super::nr_programs as programs;
use super::{LiveNet, Stop, now_ms};
use crate::original::{self, Original};
use crate::standalone::{chat_local, remote_refusal};

const VOICES_KEPT_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
const SAY_LIMIT: Duration = Duration::from_secs(15);
/// The voices the original lists, in its order. The first three need an account.
const SERVICES: [&str; 5] = [
    "elevenlabs",
    "deepgram",
    "inworld",
    "edge-tts",
    "local-device",
];

type Kept = Mutex<Option<(Arc<Vec<Voice>>, f64)>>;
static EDGE: Kept = Mutex::new(None);
static MAC: Kept = Mutex::new(None);

fn answer(status: StatusCode, body: &Value) -> Response {
    let headers = [
        ("access-control-allow-origin", "*"),
        ("content-type", "application/json"),
        ("vary", VARY_BODY),
    ];
    (status, headers, nr_jsw::stringify(body)).into_response()
}

fn refuse(status: StatusCode, message: &str, kind: &str) -> Response {
    let body = json!({"error": {"message": message, "type": kind}});
    answer(status, &body)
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
        let headers = [
            ("access-control-allow-origin", "*"),
            ("access-control-allow-methods", "GET, OPTIONS"),
        ];
        return headers.into_response();
    }
    let url = reqwest::Url::parse(&format!("http://localhost{}", req.uri()));
    let query = |name: &str| {
        let url = url.as_ref().ok()?;
        let mut pairs = url.query_pairs();
        let found = pairs.find(|(known, _)| known == name)?;
        Some(found.1.into_owned()).filter(|value| !value.is_empty())
    };
    if req.uri().path() == "/v1/models/info" {
        return info(query("id"), query("kind"));
    }
    list_voices(query("provider"), query("lang")).await
}

fn info(id: Option<String>, kind: Option<String>) -> Response {
    let Some(id) = id else {
        let message = "Missing required query param: id (e.g. ?id=openai/dall-e-3)";
        return refuse(StatusCode::BAD_REQUEST, message, "invalid_request_error");
    };
    match nr_media::model_info::lookup(&id, kind.as_deref()) {
        Some(info) => answer(StatusCode::OK, &info),
        None => {
            let message = format!("Model not found: {id}");
            refuse(StatusCode::NOT_FOUND, &message, "not_found")
        }
    }
}

async fn list_voices(provider: Option<String>, lang: Option<String>) -> Response {
    let provider = provider.unwrap_or_default();
    if !SERVICES.contains(&provider.as_str()) {
        let message = format!("provider must be one of: {}", SERVICES.join(", "));
        return refuse(StatusCode::BAD_REQUEST, &message, "invalid_request_error");
    }
    let voices = match provider.as_str() {
        "edge-tts" => edge().await,
        "local-device" => Ok(of_this_mac().await),
        _ => return original::port_gap(&format!("voices of {provider}")),
    };
    let voices = match voices {
        Ok(voices) => voices,
        Err(message) => return refuse(StatusCode::BAD_GATEWAY, &message, "server_error"),
    };
    let known = nr_media::data::provider(&provider)["appAlias"].as_str();
    let alias = known.unwrap_or(&provider);
    let data = voices::list(&voices, alias, lang.as_deref());
    answer(StatusCode::OK, &json!({"object": "list", "data": data}))
}

fn kept(slot: &Kept, limit_ms: f64) -> Option<Arc<Vec<Voice>>> {
    let slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    let (voices, at) = slot.as_ref()?;
    (now_ms() - at < limit_ms).then(|| Arc::clone(voices))
}

fn keep(slot: &Kept, voices: Vec<Voice>) -> Arc<Vec<Voice>> {
    let voices = Arc::new(voices);
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    *slot = Some((Arc::clone(&voices), now_ms()));
    voices
}

async fn edge() -> Result<Arc<Vec<Voice>>, String> {
    if let Some(voices) = kept(&EDGE, VOICES_KEPT_MS) {
        return Ok(voices);
    }
    let net = LiveNet::new().map_err(|stop| match stop {
        Stop::Failed(reason) => reason,
        Stop::Answer(_) => "Failed".to_owned(),
    })?;
    Ok(keep(&EDGE, voices::edge(&net).await?))
}

/// An empty list when `say` is missing or fails, as in the original; only a success is kept.
async fn of_this_mac() -> Arc<Vec<Voice>> {
    if let Some(voices) = kept(&MAC, f64::INFINITY) {
        return voices;
    }
    let output = tokio::task::spawn_blocking(|| {
        let mut command = programs::command(&programs::find("say")?);
        command.args(["-v", "?"]);
        programs::output(command, None, SAY_LIMIT).ok().flatten()
    })
    .await;
    match output.ok().flatten() {
        Some(output) => keep(&MAC, voices::of_this_mac(&output)),
        None => Arc::default(),
    }
}
