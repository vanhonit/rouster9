//! OAuth token refresh: `refreshProviderCredentials` (services/oauthCredentialManager.js), with
//! `refreshCodexToken` (services/tokenRefresh/providers.js:258) and `dedupRefresh` (dedup.js).
//!
//! A Codex refresh token is single use: spending one twice revokes the whole login. Two guards keep
//! that from happening inside one process: one refresh at a time per connection, and one per token
//! value, whose answer is kept for ten seconds. They do NOT cover a second process: while the Node
//! server runs on the same database, only Node may refresh.
//!
//! No token, and no text of the login server, is ever logged.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use nr_jsw::props::opt;
use nr_jsw::{is_undefined, to_string, truthy};
use nr_xlate_shared::providers_registry::{provider, provider_oauth_entry};
use nr_xlate_shared::services_oauth_credential_manager::merge_refreshed_credentials;
use serde_json::{Map, Value, json};
use tokio::sync::watch;

use crate::abort::AbortController;
use crate::error::{ExecError, ExecFailure};
use crate::hooks::Hooks;
use crate::transport::{Transport, UpstreamRequest, read_body};

const TAG: &str = "TOKEN_REFRESH";
/// `REFRESH_RESULT_TTL_MS` (dedup.js:1).
const RESULT_TTL_MS: f64 = 10_000.0;
/// The headers timeout of Node's fetch: a silent login server must not hold the account forever.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
/// The login server's words for a token that will never work again (providers.js:248-253).
const PERMANENT_MARKERS: [&str; 4] = [
    "refresh_token_expired",
    "refresh_token_reused",
    "refresh_token_invalidated",
    "invalid_grant",
];

type Answer = watch::Receiver<Option<Value>>;

/// The refreshes that run now, by connection and by token.
static FLIGHTS: LazyLock<Mutex<HashMap<String, Answer>>> = LazyLock::new(Mutex::default);
/// The answers of the last seconds by token, each with the time it expires.
static RECENT: LazyLock<Mutex<HashMap<String, (Value, f64)>>> = LazyLock::new(Mutex::default);

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The one caller that does the work for `key`. Dropping it, also when its request is cancelled,
/// frees the key; a waiter that got no answer then takes the lead itself.
struct Lead {
    key: String,
    answer: watch::Sender<Option<Value>>,
}

impl Lead {
    fn finish(self, value: &Value) {
        self.answer.send_replace(Some(value.clone()));
    }
}

impl Drop for Lead {
    fn drop(&mut self) {
        lock(&FLIGHTS).remove(&self.key);
    }
}

enum Turn {
    Lead(Lead),
    Wait(Answer),
}

fn take_turn(key: &str) -> Turn {
    let mut flights = lock(&FLIGHTS);
    if let Some(answer) = flights.get(key) {
        return Turn::Wait(answer.clone());
    }
    let (answer, waiting) = watch::channel(None);
    flights.insert(key.to_owned(), waiting);
    Turn::Lead(Lead {
        key: key.to_owned(),
        answer,
    })
}

/// The leader's answer, or `None` when it stopped without one.
async fn wait_for(mut answer: Answer) -> Option<Value> {
    let value = answer.wait_for(Option::is_some).await.ok()?;
    value.clone()
}

/// `getRefreshLockKey(provider, credentials)`.
fn connection_key(provider: &str, credentials: &Value) -> String {
    let named = ["connectionId", "id", "email", "name"]
        .iter()
        .map(|key| opt(credentials, key))
        .find(truthy);
    let id = named.map_or_else(
        || {
            let token = opt(credentials, "refreshToken");
            let token: Vec<char> = token.as_str().unwrap_or("default").chars().collect();
            token[token.len().saturating_sub(16)..].iter().collect()
        },
        |value| to_string(&value),
    );
    format!("connection:{provider}:{id}")
}

/// `refreshProviderCredentials(provider, credentials, log)`: the merged credentials, `null` when
/// nothing was refreshed, or `{error, code}` when the account needs a new login.
pub async fn refresh_provider_credentials(
    provider: &str,
    credentials: &Value,
    hooks: &mut dyn Hooks,
    transport: &mut dyn Transport,
) -> Result<Value, ExecFailure> {
    if provider != "codex" && provider != "claude" {
        return Err(ExecFailure::Unsupported(format!(
            "token refresh for {provider} is not ported"
        )));
    }
    if !truthy(credentials) {
        return Ok(Value::Null);
    }
    let key = connection_key(provider, credentials);
    loop {
        let lead = match take_turn(&key) {
            Turn::Lead(lead) => lead,
            Turn::Wait(answer) => match wait_for(answer).await {
                Some(value) => return Ok(value),
                None => continue,
            },
        };
        let token = opt(credentials, "refreshToken");
        let refreshed = if truthy(&token) {
            refresh_once(provider, &token, hooks, transport).await?
        } else {
            Value::Null
        };
        // The clock is read for a refresh without an answer too: `nowMs = Date.now()`.
        let now = json!(hooks.now_ms());
        let merged = merge_refreshed_credentials(
            json!(provider),
            credentials.clone(),
            refreshed,
            Some(now),
        )?;
        lead.finish(&merged);
        return Ok(merged);
    }
}

/// Standard OAuth refresh exchange, without client identity emulation.
async fn refresh_claude_token(
    token: &Value,
    hooks: &mut dyn Hooks,
    transport: &mut dyn Transport,
) -> Result<Value, ExecFailure> {
    let request = claude_login_request(token);
    transport
        .supports(&request)
        .map_err(ExecFailure::Unsupported)?;
    let answer = tokio::time::timeout(LOGIN_TIMEOUT, ask(request, transport))
        .await
        .unwrap_or_else(|_| Err(ExecError::type_error("fetch failed")));
    let (status, text) = match answer {
        Ok(answer) => answer,
        Err(_) => {
            hooks.log("error", TAG, "Error refreshing token for claude");
            return Ok(Value::Null);
        }
    };
    if !(200..300).contains(&status) {
        hooks.log("error", TAG, "Failed to refresh token for claude");
        return Ok(Value::Null);
    }
    let Some(tokens) = nr_jsw::parse(&text).filter(|tokens| !tokens.is_null()) else {
        hooks.log("error", TAG, "Error refreshing token for claude");
        return Ok(Value::Null);
    };
    hooks.log("info", TAG, "Successfully refreshed token for claude");
    let rotated = opt(&tokens, "refresh_token");
    let mut fresh = Map::new();
    for (key, value) in [
        ("accessToken", opt(&tokens, "access_token")),
        (
            "refreshToken",
            if truthy(&rotated) {
                rotated
            } else {
                token.clone()
            },
        ),
        ("expiresIn", opt(&tokens, "expires_in")),
    ] {
        if !is_undefined(&value) {
            fresh.insert(key.to_owned(), value);
        }
    }
    Ok(Value::Object(fresh))
}

fn claude_login_request(token: &Value) -> UpstreamRequest {
    let body = json!({
        "grant_type": "refresh_token",
        "refresh_token": token,
        "client_id": opt(&provider_oauth_entry("claude"), "clientId"),
    });
    let json_type = "application/json".to_owned();
    UpstreamRequest {
        method: "POST".to_owned(),
        url: to_string(&opt(&provider_oauth_entry("claude"), "tokenUrl")),
        headers: vec![
            ("Content-Type".to_owned(), json_type.clone()),
            ("Accept".to_owned(), json_type),
        ],
        body: Some(nr_jsw::stringify(&body)),
        signal: AbortController::new().signal(),
        proxy_options: Value::Null,
        direct_fetch: false,
    }
}

/// Share refresh results by provider and token, even across connection IDs.
async fn refresh_once(
    provider: &str,
    token: &Value,
    hooks: &mut dyn Hooks,
    transport: &mut dyn Transport,
) -> Result<Value, ExecFailure> {
    let key = format!("token:{provider}:{}", to_string(token));
    loop {
        let lead = match take_turn(&key) {
            Turn::Lead(lead) => lead,
            Turn::Wait(answer) => {
                hooks.log(
                    "info",
                    TAG,
                    &format!("Reusing in-flight refresh for {provider}"),
                );
                match wait_for(answer).await {
                    Some(value) => return Ok(value),
                    None => continue,
                }
            }
        };
        // The lead is taken first: an answer is filed before its flight ends, so it is seen here.
        let recent = lock(&RECENT).get(&key).cloned();
        if let Some((value, expires_at)) = recent
            && expires_at > hooks.now_ms()
        {
            hooks.log(
                "info",
                TAG,
                &format!("Reusing recent refresh result for {provider}"),
            );
            lead.finish(&value);
            return Ok(value);
        }
        let value = if provider == "claude" {
            refresh_claude_token(token, hooks, transport).await?
        } else {
            refresh_codex_token(token, hooks, transport).await?
        };
        let now = hooks.now_ms();
        let mut recent = lock(&RECENT);
        recent.retain(|_, (_, expires_at)| *expires_at > now);
        recent.insert(key, (value.clone(), now + RESULT_TTL_MS));
        drop(recent);
        lead.finish(&value);
        return Ok(value);
    }
}

/// `refreshCodexToken(refreshToken, log)`: every failure is an answer, never an error. Only a
/// route the transport does not serve is one: then nothing was sent.
async fn refresh_codex_token(
    token: &Value,
    hooks: &mut dyn Hooks,
    transport: &mut dyn Transport,
) -> Result<Value, ExecFailure> {
    let request = login_request(token);
    transport
        .supports(&request)
        .map_err(ExecFailure::Unsupported)?;
    let answer = tokio::time::timeout(LOGIN_TIMEOUT, ask(request, transport))
        .await
        .unwrap_or_else(|_| Err(ExecError::type_error("fetch failed")));
    let (status, text) = match answer {
        Ok(answer) => answer,
        Err(error) => return Ok(network_error(&error.message, hooks)),
    };
    if !(200..300).contains(&status) {
        return Ok(refused(&text, status, hooks));
    }
    let Some(tokens) = nr_jsw::parse(&text).filter(|tokens| !tokens.is_null()) else {
        // Node prints a part of the text here, which can hold a token.
        return Ok(network_error("the answer is not JSON", hooks));
    };
    hooks.log("info", TAG, "Successfully refreshed Codex token");
    let rotated = opt(&tokens, "refresh_token");
    let mut fresh = Map::new();
    let fields = [
        ("accessToken", opt(&tokens, "access_token")),
        (
            "refreshToken",
            if truthy(&rotated) {
                rotated
            } else {
                token.clone()
            },
        ),
        ("idToken", opt(&tokens, "id_token")),
        ("expiresIn", opt(&tokens, "expires_in")),
    ];
    for (key, value) in fields {
        if !is_undefined(&value) {
            fresh.insert(key.to_owned(), value);
        }
    }
    Ok(Value::Object(fresh))
}

fn login_request(token: &Value) -> UpstreamRequest {
    let body = json!({
        "client_id": opt(&provider("codex"), "clientId"),
        "grant_type": "refresh_token",
        "refresh_token": token,
    });
    let json_type = "application/json".to_owned();
    UpstreamRequest {
        method: "POST".to_owned(),
        url: to_string(&opt(&provider_oauth_entry("codex"), "tokenUrl")),
        headers: vec![
            ("Content-Type".to_owned(), json_type.clone()),
            ("Accept".to_owned(), json_type),
        ],
        body: Some(nr_jsw::stringify(&body)),
        // Never aborted: a token that was sent may be spent, so its answer must be read.
        signal: AbortController::new().signal(),
        proxy_options: Value::Null,
        direct_fetch: false,
    }
}

async fn ask(
    request: UpstreamRequest,
    transport: &mut dyn Transport,
) -> Result<(u16, String), ExecError> {
    let mut response = transport.fetch(request).await?;
    let bytes = read_body(&mut response).await?;
    Ok((
        response.status,
        String::from_utf8_lossy(&bytes).into_owned(),
    ))
}

fn network_error(message: &str, hooks: &mut dyn Hooks) -> Value {
    let text = format!("Network error refreshing Codex token: {message}");
    hooks.log("error", TAG, &text);
    Value::Null
}

/// The `!response.ok` branch, with `classifyOAuthRefreshError(errorText, status)`.
fn refused(text: &str, status: u16, hooks: &mut dyn Hooks) -> Value {
    let parsed = nr_jsw::parse(text).unwrap_or(Value::Null);
    let error = opt(&parsed, "error");
    let first = |values: [Value; 3]| values.into_iter().find(truthy).unwrap_or(json!(""));
    let code = first([opt(&error, "code"), error, opt(&parsed, "error_code")]);
    let description = first([
        opt(&parsed, "error_description"),
        opt(&parsed, "message"),
        json!(text),
    ]);
    let combined = format!("{} {}", to_string(&code), to_string(&description)).to_lowercase();
    if PERMANENT_MARKERS.iter().any(|m| combined.contains(m)) {
        let text = "Codex refresh token already used or invalid. Re-auth required.";
        hooks.log("error", TAG, text);
        return json!({"error": "unrecoverable_refresh_error", "code": code});
    }
    // The status stands in the text: Node logs it, with the server's own words, as an object.
    let text = format!("Failed to refresh Codex token (status {status})");
    hooks.log("error", TAG, &text);
    Value::Null
}
