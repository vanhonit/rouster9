//! `/v1/search` and `/v1/web/fetch` (src/sse/handlers/search.js and fetch.js): the provider is the
//! model. A failure locks an account for this job only, so its chats go on.
use std::sync::Arc;

use axum::response::Response;
use nr_media::net::Account as _;
use nr_media::outcome::Outcome;
use nr_media::web;
use serde_json::{Value, json};

use super::super::nr_console_log as console;
use super::combo::{self, Kind};
use super::{
    Caller, LiveAccount, LiveNet, Sink, Stop, all_limited, answer, error, next_account, now_ms,
    on_db,
};
use crate::remote_image;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Task {
    Search,
    Fetch,
}

impl Task {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Search => "SEARCH",
            Self::Fetch => "FETCH",
        }
    }

    /// The name under which a failure of this job is remembered on the account.
    fn lock(self, provider: &str) -> String {
        match self {
            Self::Search => format!("websearch:{provider}"),
            Self::Fetch => format!("webfetch:{provider}"),
        }
    }

    async fn run(self, body: &Value, id: &str, credentials: &Value, net: &LiveNet) -> Outcome {
        match self {
            Self::Search => web::search::handle(body, id, credentials, net).await,
            Self::Fetch => web::fetch::handle(body, id, credentials, net).await,
        }
    }
}

pub(super) async fn handle(caller: &Caller, bytes: &[u8], task: Task) -> Result<Response, Stop> {
    let Ok(mut body) = serde_json::from_slice::<Value>(bytes) else {
        console::warn(task.label(), "Invalid JSON body");
        return Ok(error(400, "Invalid JSON body"));
    };
    if body.is_null() {
        return Err(Stop::Failed("the request body is null".to_owned()));
    }
    caller.check_key().await?;
    let names = [&body["provider"], &body["model"]];
    let asked = names.into_iter().find(|name| nr_jsw::truthy(name));
    let Some(asked) = asked.and_then(Value::as_str).map(str::to_owned) else {
        let message = "Missing required field: provider (or model)";
        return Ok(error(400, message));
    };
    match task {
        Task::Search => {
            let query = nr_jsw::js_trim(body["query"].as_str().unwrap_or_default());
            if query.is_empty() {
                return Ok(error(400, "Missing required field: query"));
            }
            body["query"] = json!(query);
        }
        Task::Fetch => {
            let url = body["url"].as_str().unwrap_or_default();
            if url.is_empty() {
                return Ok(error(400, "Missing required field: url"));
            }
            // The service reads the page, not this machine; the original refuses private ones too.
            match remote_image::check(url).await {
                Ok(_) => {}
                Err(remote_image::INVALID) => return Ok(error(400, "Invalid URL format")),
                Err(reason) => {
                    console::warn("FETCH", "Blocked URL");
                    return Ok(error(400, reason));
                }
            }
        }
    }
    combo::serve(caller, &body, &asked, &Kind::Web(task)).await
}

/// `handleSingleProviderSearch` and `handleSingleProviderFetch`.
pub(super) async fn single(
    caller: &Caller,
    body: &Value,
    requested: &str,
    task: Task,
) -> Result<Response, Stop> {
    let provider = nr_chat_seams::resolve_provider_id(requested);
    let known = web::provider(&provider);
    if known.is_null() {
        return Ok(error(400, &format!("Unknown provider: {requested}")));
    }
    let (can, what) = match task {
        Task::Search => {
            let chat = nr_jsw::truthy(&known["searchViaChat"]);
            (chat || nr_jsw::truthy(&known["searchConfig"]), "search")
        }
        Task::Fetch => (nr_jsw::truthy(&known["fetchConfig"]), "fetch"),
    };
    if !can {
        let message = format!("Provider {provider} does not support web {what}");
        return Ok(error(400, &message));
    }
    console::info("ROUTING", &format!("Provider: {provider}"));
    let net = LiveNet::new()?;
    if nr_jsw::truthy(&known["noAuth"]) {
        let outcome = task.run(body, &provider, &Value::Null, &net).await;
        return Ok(match outcome {
            Outcome::Done { response, .. } | Outcome::Failed { response, .. } => answer(response),
        });
    }
    let fallback = match task {
        Task::Search => known["credentialFallback"].as_str(),
        Task::Fetch => None,
    };
    with_accounts(caller, body, &provider, fallback, task, &net).await
}

/// One account after another. `fallback` names the chat provider whose key also searches.
async fn with_accounts(
    caller: &Caller,
    body: &Value,
    provider: &str,
    fallback: Option<&str>,
    task: Task,
    net: &LiveNet,
) -> Result<Response, Stop> {
    let lock = task.lock(provider);
    let mut excluded: Vec<Value> = Vec::new();
    let mut last: Option<(u16, String)> = None;
    loop {
        let mut owner = provider;
        let (mut selected, mut used) =
            next_account(&caller.database, provider, &lock, &excluded, None).await?;
        if let Some(other) = fallback.filter(|_| selected.is_null()) {
            (selected, used) =
                next_account(&caller.database, other, &lock, &excluded, None).await?;
            owner = other;
        }
        if nr_jsw::truthy(&selected["allRateLimited"]) {
            return Ok(all_limited(&selected, provider, last.as_ref()));
        }
        if selected.is_null() {
            let Some((status, message)) = last else {
                let message = format!("No credentials for provider: {provider}");
                return Ok(error(400, &message));
            };
            return Ok(error(i64::from(status), &message));
        }
        let name = selected["connectionName"].as_str().unwrap_or("").to_owned();
        console::info("AUTH", &format!("Using {owner} account: {name}"));
        let id = selected["connectionId"].clone();
        let outcome = task.run(body, provider, &used, net).await;
        let (status, message, response) = match outcome {
            Outcome::Done { response, .. } => {
                // The original clears the error of the account only after a fetch.
                if task == Task::Fetch {
                    let account = LiveAccount {
                        database: Arc::clone(&caller.database),
                        provider: provider.to_owned(),
                        model: lock,
                        selected,
                        api_key: caller.api_key.clone(),
                        endpoint: caller.path.clone(),
                    };
                    account.succeeded().await;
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
        let args = (id.clone(), message.clone(), json!(owner), json!(lock));
        let marked = on_db(&caller.database, move |db| {
            let (id, message, owner, lock) = args;
            nr_chat_seams::mark_account_unavailable(
                db,
                &mut Sink,
                &id,
                &json!(status),
                &json!(message),
                &owner,
                &lock,
                &nr_jsw::undefined(),
                now_ms(),
            )
        })
        .await?;
        if !nr_jsw::truthy(&marked["shouldFallback"]) {
            return Ok(answer(response));
        }
        let line = format!("Account {name} unavailable ({status}), trying fallback");
        console::warn("AUTH", &line);
        excluded.push(id);
        last = Some((status, message));
    }
}
