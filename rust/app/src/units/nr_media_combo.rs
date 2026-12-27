//! What images and speech share: the name a client asked for is one model or a combo.
use axum::body::{Body, to_bytes};
use axum::http::header::CONTENT_TYPE;
use axum::response::Response;
use nr_chat_handler::combo::{ComboRun, Observed, Step};
use serde_json::{Map, Value, json};

use super::super::nr_chat_handler::response_from_handler;
use super::super::nr_console_log as console;
use super::images::{self, ImageOptions, peek_image};
use super::web::{self, Task};
use super::{Caller, MAX_BODY, Stop, error, now_ms, on_db, refused, speech};

/// What one model is asked to make.
pub(super) enum Kind<'a> {
    Image(&'a ImageOptions),
    /// The `response_format`.
    Speech(&'a str),
    /// The requested name is a provider, not a model.
    Web(Task),
}

impl Kind<'_> {
    fn label(&self) -> &'static str {
        match self {
            Self::Image(_) => "IMAGE",
            Self::Speech(_) => "TTS",
            Self::Web(task) => task.label(),
        }
    }

    /// `handleSingleModel` of the handler.
    async fn single(
        &self,
        caller: &Caller,
        body: &Value,
        requested: &str,
    ) -> Result<Response, Stop> {
        if let Self::Web(task) = self {
            return web::single(caller, body, requested, *task).await;
        }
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
        match self {
            Self::Image(options) => images::single(caller, body, provider, model, options).await,
            Self::Speech(format) => speech::single(body, provider, model, format).await,
            Self::Web(task) => web::single(caller, body, requested, *task).await,
        }
    }
}

/// The key's rights, then the combo or the model.
pub(super) async fn serve(
    caller: &Caller,
    body: &Value,
    requested: &str,
    kind: &Kind<'_>,
) -> Result<Response, Stop> {
    let by_provider = matches!(kind, Kind::Web(_));
    match allowed_combo(caller, requested, by_provider).await? {
        Some((models, settings)) => combo(caller, body, requested, models, &settings, kind).await,
        None => kind.single(caller, body, requested).await,
    }
}

/// `enforceKeyAccess` or `enforceKeyAccessProvider` for the name the client asked for, then
/// `getComboModels`.
async fn allowed_combo(
    caller: &Caller,
    requested: &str,
    by_provider: bool,
) -> Result<Option<(Vec<String>, Value)>, Stop> {
    let (headers, url) = (caller.headers.clone(), caller.url.clone());
    let asked = requested.to_owned();
    let found = on_db(&caller.database, move |db| {
        let now = now_ms() as i64;
        let mut access = nr_chat_seams::get_key_access_context(db, &headers, &url, now)?;
        let models = nr_chat_seams::get_combo_models(db, &asked)?;
        let denied = if by_provider {
            let combo = models.is_some();
            nr_chat_seams::enforce_key_access_provider(db, access.as_mut(), &asked, combo)?
        } else {
            nr_chat_seams::enforce_key_access(db, access.as_mut(), &json!(asked))?
        };
        if let Some(denied) = denied {
            return Ok(Err(denied));
        }
        let Some(models) = models else {
            return Ok(Ok(None));
        };
        let models = serde_json::from_value(models).map_err(|error| error.to_string())?;
        Ok(Ok(Some((models, nr_chat_seams::get_settings(db)?))))
    })
    .await?;
    found.map_err(|denied| refused(&denied).into())
}

/// `handleComboChat` as the media handlers call it: without a session and a smart router, so
/// every strategy but `round-robin` tries the members in their order.
async fn combo(
    caller: &Caller,
    body: &Value,
    name: &str,
    models: Vec<String>,
    settings: &Value,
    kind: &Kind<'_>,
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
        kind.label(),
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
                let result = kind.single(caller, body, &model).await;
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
