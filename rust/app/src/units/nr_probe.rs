//! Account and key tests, live model lists, model tests, custom providers and custom models:
//! `src/app/api/{providers/[id]/{test,models},providers/{validate,test-batch},provider-nodes/**,
//! models/{test,custom}}/route.js`. Standalone only, behind the dashboard login.
//!
//! What each built-in provider is asked, and how its status is judged, is recorded from the original
//! into `provider_probes.json` by rust/testkit/provider-probes.mjs. Proof: dashboard-diff.mjs for
//! custom providers, the tests in nr_chat_handler.rs for logins.
//!
//! Stricter than the original: only custom providers the chat path can use are created, and a test
//! this server could not run is reported without marking the account as broken.
use std::net::{IpAddr, Ipv4Addr};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::http::Uri;
use axum::response::Response;
use nr_catalog::Catalog;
use nr_db::js;
use nr_executors::AbortController;
use nr_executors::transport::{Transport, UpstreamRequest, read_body};
use serde_json::{Map, Value, json};
use tokio::runtime::Handle;

use super::nr_chat_handler::{DirectTransport, owns_logins, uuid_v4};
use super::nr_manage::{Answer, Refusal, bad, call, finish, js_now, missing, object, serve};
use super::nr_quota::renewed;
use crate::db::Database;
use crate::original::Original;

#[path = "nr_model_discovery.rs"]
pub(super) mod nr_model_discovery;

const KEY: &str = "KEYPLACEHOLDER";
const TEST_TIMEOUT: Duration = Duration::from_secs(15);
const NODE_TIMEOUT: Duration = Duration::from_secs(10);
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const TIMED_OUT: &str = "The operation was aborted due to timeout";
const COMPATIBLE: &str = "openai-compatible-";

static PROBES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("provider_probes.json")).unwrap_or_default()
});

/// What a request needs besides the database.
struct Context<'a> {
    database: &'a Database,
    handle: Handle,
    logins: bool,
    local: bool,
}

enum Fail {
    /// This server cannot send the request; nothing is known about the account.
    Refused(String),
    Network(String),
}

fn unsupported(what: &str) -> Refusal {
    Refusal::Status(
        501,
        format!("{what} is not supported by the Rust server yet"),
    )
}

fn usable_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_graphic())
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

/// `value.replace(/\/$/, "")`
fn without_slash(url: &str) -> &str {
    url.strip_suffix('/').unwrap_or(url)
}

fn is_ok(status: u16) -> bool {
    (200..300).contains(&status)
}

fn send(
    handle: &Handle,
    [method, url]: [&str; 2],
    headers: Vec<(String, String)>,
    body: Option<String>,
    proxy: &Value,
    limit: Duration,
) -> Result<(u16, String), Fail> {
    let request = UpstreamRequest {
        method: method.into(),
        url: url.into(),
        headers,
        body,
        signal: AbortController::new().signal(),
        proxy_options: proxy.clone(),
        direct_fetch: false,
    };
    let mut transport = DirectTransport::new().map_err(Fail::Refused)?;
    transport.supports(&request).map_err(Fail::Refused)?;
    let answer = handle.block_on(tokio::time::timeout(limit, async {
        let mut response = transport.fetch(request).await?;
        let bytes = read_body(&mut response).await?;
        Ok::<_, nr_executors::ExecError>((response.status, bytes))
    }));
    match answer {
        Ok(Ok((status, bytes))) => Ok((status, String::from_utf8_lossy(&bytes).into_owned())),
        Ok(Err(error)) => Err(Fail::Network(error.message)),
        Err(_) => Err(Fail::Network(TIMED_OUT.into())),
    }
}

/// One recorded request with the real key in it.
fn send_probe(
    handle: &Handle,
    probe: &Value,
    key: &str,
    proxy: &Value,
    limit: Duration,
) -> Result<(u16, String), Fail> {
    let filled = |text: &str| text.replace(KEY, key);
    let headers = probe["headers"].as_array().into_iter().flatten();
    let headers = headers.map(|pair| {
        let [name, value] = [0, 1].map(|at| pair[at].as_str().unwrap_or_default());
        (name.to_owned(), filled(value))
    });
    let url = filled(text(probe, "url"));
    let body = probe["body"].as_str().map(filled);
    let method = text(probe, "method");
    send(
        handle,
        [method, &url],
        headers.collect(),
        body,
        proxy,
        limit,
    )
}

/// The recorded status that stands for this one.
fn recorded(answers: &Value, status: u16) -> u16 {
    match status {
        _ if answers.get(status.to_string()).is_some() => status,
        200..=299 => 200,
        500.. => 500,
        _ => 418,
    }
}

/// The error of a recorded judgement, null for a key that works.
fn judged(probe: &Value, status: u16) -> Value {
    let answer = &probe["answers"][recorded(&probe["answers"], status).to_string()];
    answer.as_str().map_or(Value::Null, |error| {
        json!(error.replace("{status}", &status.to_string()))
    })
}

/// Whether a key works: null or the error. Some providers are asked a second way when the first
/// answer proves nothing.
fn check_key(handle: &Handle, probe: &Value, key: &str, proxy: &Value) -> Result<Value, Fail> {
    let first = send_probe(handle, probe, key, proxy, TEST_TIMEOUT);
    let then = &probe["then"];
    let unclear = |status: u16| {
        let listed = probe["unclear"].as_array().into_iter().flatten();
        let mut listed = listed.filter_map(Value::as_u64).map(|status| status as u16);
        let stands_for = match status {
            200..=299 => 200,
            500.. => 500,
            _ => 418,
        };
        let known = probe["answers"].get(status.to_string()).is_some();
        !known && listed.any(|one| one == status || one == stands_for)
    };
    let again = match &first {
        Ok((status, _)) => unclear(*status),
        Err(Fail::Network(_)) => true,
        Err(Fail::Refused(_)) => false,
    };
    if again && then.is_object() {
        let (status, _) = send_probe(handle, then, key, proxy, TEST_TIMEOUT)?;
        return Ok(judged(then, status));
    }
    first.map(|(status, _)| judged(probe, status))
}

/// `GET {base}/models` of a custom provider.
fn ask_node(
    handle: &Handle,
    base: &str,
    key: &str,
    proxy: &Value,
    limit: Duration,
) -> Result<(u16, String), Fail> {
    let headers = vec![
        ("Content-Type".to_owned(), "application/json".to_owned()),
        ("Authorization".to_owned(), format!("Bearer {key}")),
    ];
    let url = format!("{}/models", without_slash(base));
    send(handle, ["GET", &url], headers, None, proxy, limit)
}

struct Tested {
    error: Value,
    refreshed: bool,
    /// False when the account itself was not tested.
    proven: bool,
}

impl Tested {
    fn new(error: Value) -> Self {
        Self {
            error,
            refreshed: false,
            proven: true,
        }
    }

    fn unknown(error: String) -> Self {
        Self {
            error: json!(error),
            refreshed: false,
            proven: false,
        }
    }

    fn from(answer: Result<Value, Fail>) -> Self {
        match answer {
            Ok(error) => Self::new(error),
            Err(Fail::Network(error)) => Self::new(json!(error)),
            Err(Fail::Refused(error)) => Self::unknown(error),
        }
    }
}

/// `testOAuthConnection` for the logins this server has. The token is renewed only through the path
/// chat uses, which saves it and never spends a refresh token twice.
fn test_login(context: &Context<'_>, row: &Value, probe: &Value) -> Tested {
    let old = text(row, "accessToken");
    if old.is_empty() {
        return Tested::new(json!("No access token"));
    }
    if !context.logins {
        return Tested::unknown("Account logins need NR_RUST_LOGINS=1".into());
    }
    let renew = |force| renewed(context.database, &context.handle, row, force);
    let Ok(mut fresh) = renew(false) else {
        return Tested::new(json!("Token expired and refresh failed"));
    };
    let proxy = &row["providerSpecificData"];
    let ask = |row: &Value| {
        let token = text(row, "accessToken");
        send_probe(&context.handle, probe, token, proxy, TEST_TIMEOUT).map(|(status, _)| status)
    };
    let mut status = ask(&fresh);
    let renewable = js::truthy(&row["refreshToken"]) && text(&fresh, "accessToken") == old;
    if matches!(status, Ok(401)) && renewable {
        match renew(true) {
            Ok(row) => fresh = row,
            Err(_) => return Tested::new(json!("Token invalid or revoked")),
        }
        status = ask(&fresh);
    }
    let mut tested = Tested::from(status.map(|status| judged(probe, status)));
    tested.refreshed = text(&fresh, "accessToken") != old;
    tested
}

/// `testSingleConnection`: the test, saved on the account.
fn test_connection(context: &Context<'_>, row: &Value) -> Result<Tested, Refusal> {
    let provider = text(row, "provider");
    let probe = &PROBES[provider]["test"];
    let (key, specific) = (text(row, "apiKey"), &row["providerSpecificData"]);
    let tested = if row["authType"] != "apikey" {
        if PROBES[provider].is_object() && probe.is_object() {
            test_login(context, row, probe)
        } else {
            Tested::unknown(format!("The Rust server cannot test {provider} logins yet"))
        }
    } else if !usable_key(key) {
        Tested::new(json!("Invalid API key"))
    } else if provider.starts_with(COMPATIBLE) {
        let base = text(specific, "baseUrl");
        if base.is_empty() {
            Tested::new(json!("Missing base URL"))
        } else {
            let answer = ask_node(&context.handle, base, key, specific, TEST_TIMEOUT);
            Tested::from(answer.map(|(status, _)| {
                let wrong = json!("Invalid API key or base URL");
                if is_ok(status) { Value::Null } else { wrong }
            }))
        }
    } else if probe.is_object() {
        Tested::from(check_key(&context.handle, probe, key, specific))
    } else {
        // The original marks the account as broken here although nothing was tested.
        Tested::unknown("Provider test not supported".into())
    };
    if tested.proven {
        let valid = tested.error.is_null();
        let update = json!({
            "testStatus": if valid { "active" } else { "error" },
            "lastError": tested.error,
            "lastErrorAt": (!valid).then(|| js::iso_string(js_now())),
        });
        let args = [row["id"].clone(), update];
        call(context.database, "updateProviderConnection", &args)?;
    }
    Ok(tested)
}

fn connection(database: &Database, id: &str) -> Result<Value, Refusal> {
    let row = call(database, "getProviderConnectionById", &[json!(id)])?;
    if js::truthy(&row) {
        Ok(row)
    } else {
        Err(missing("Connection not found"))
    }
}

fn test_one(context: &Context<'_>, id: &str) -> Answer {
    let tested = test_connection(context, &connection(context.database, id)?)?;
    let answer = json!({
        "valid": tested.error.is_null(), "error": tested.error, "refreshed": tested.refreshed,
    });
    Ok((200, answer))
}

/// providers/test-batch/route.js
fn test_batch(context: &Context<'_>, body: &[u8]) -> Answer {
    let body = object(body)?;
    let (mode, provider) = (text(&body, "mode"), &body["providerId"]);
    if mode.is_empty() {
        return Err(bad("mode is required"));
    }
    let one = mode == "provider" && js::truthy(provider);
    if !one && !["oauth", "free", "apikey", "compatible", "all"].contains(&mode) {
        return Err(bad(
            "Invalid mode. Use: provider, oauth, free, apikey, compatible, all",
        ));
    }
    let filter = [json!({"isActive": true})];
    let rows = call(context.database, "getProviderConnections", &filter)?;
    let mut results = Vec::new();
    for row in rows.as_array().into_iter().flatten() {
        let id = text(row, "provider");
        let chosen = match mode {
            "provider" => row["provider"] == *provider,
            "all" => true,
            "compatible" => id.starts_with(COMPATIBLE) || id.starts_with("anthropic-compatible-"),
            // No login this server has belongs to the free group.
            _ => row["authType"] == mode,
        };
        if !chosen {
            continue;
        }
        let start = Instant::now();
        let tested = test_connection(context, row)?;
        let names = [&row["name"], &row["email"], &row["provider"]];
        results.push(json!({
            "provider": id, "connectionId": row["id"],
            "connectionName": names.into_iter().find(|name| js::truthy(name)),
            "authType": row["authType"], "valid": tested.error.is_null(),
            "latencyMs": start.elapsed().as_millis() as u64, "error": tested.error,
            "diagnosis": null, "statusCode": null, "testedAt": js::iso_string(js_now()),
        }));
    }
    let passed = results.iter().filter(|row| row["valid"] == true).count();
    let summary = json!({
        "total": results.len(), "passed": passed, "failed": results.len() - passed,
    });
    let provider = if js::truthy(provider) {
        provider.clone()
    } else {
        Value::Null
    };
    let tested_at = js::iso_string(js_now());
    // The original writes the two last fields the other way round for an empty list.
    let answer = if results.is_empty() {
        json!({"mode": mode, "providerId": provider, "results": results, "summary": summary, "testedAt": tested_at})
    } else {
        json!({"mode": mode, "providerId": provider, "results": results, "testedAt": tested_at, "summary": summary})
    };
    Ok((200, answer))
}

fn node(database: &Database, id: &str) -> Result<Value, Refusal> {
    let node = call(database, "getProviderNodeById", &[json!(id)])?;
    if node.is_null() {
        return Err(missing("OpenAI Compatible node not found"));
    }
    Ok(node)
}

/// providers/validate/route.js: a key that is not saved yet.
fn validate_key(context: &Context<'_>, body: &[u8]) -> Answer {
    let body = object(body)?;
    let provider = nr_chat_seams::resolve_provider_id(js::trim(text(&body, "provider")));
    let key = text(&body, "apiKey");
    if provider.is_empty() || key.is_empty() {
        return Err(bad("Provider and API key required"));
    }
    let told = |error: Value| Ok((200, json!({"valid": error.is_null(), "error": error})));
    if !usable_key(key) {
        return told(json!("Invalid API key"));
    }
    let none = Value::Null;
    let answer = if provider.starts_with(COMPATIBLE) {
        let node = node(context.database, &provider)?;
        let answer = ask_node(
            &context.handle,
            text(&node, "baseUrl"),
            key,
            &none,
            TEST_TIMEOUT,
        );
        answer.map(|(status, _)| {
            if is_ok(status) {
                Value::Null
            } else {
                json!("Invalid API key")
            }
        })
    } else {
        let probe = &PROBES[provider.as_str()]["validate"];
        if !probe.is_object() {
            return Err(unsupported(&format!("Checking a {provider} key")));
        }
        check_key(&context.handle, probe, key, &none)
    };
    match answer {
        Ok(error) => told(error),
        Err(Fail::Network(error) | Fail::Refused(error)) => told(json!(error)),
    }
}

/// `withModelCapabilities`: fills what the provider left out.
fn with_capabilities(provider: &str, models: &[Value]) -> Result<Vec<Value>, Refusal> {
    let catalog = Catalog::load().map_err(|error| {
        eprintln!("[API] model catalog: {error}");
        Refusal::Failed
    })?;
    let filled = models.iter().map(|model| {
        let ids = [&model["id"], &model["slug"], &model["model"]];
        let Some(id) = ids
            .into_iter()
            .find_map(|id| id.as_str().filter(|id| !id.is_empty()))
        else {
            return model.clone();
        };
        let caps = catalog.get_capabilities_for_model(Some(provider), Some(id), Some(provider));
        let mut model = model.clone();
        for (field, name) in [
            ("contextLength", "contextWindow"),
            ("isVL", "vision"),
            ("isReasoning", "reasoning"),
        ] {
            if model[field].is_null()
                && let Some(value) = caps.get(name)
            {
                js::set(&mut model, field, value.clone());
            }
        }
        let levels = catalog.thinking_levels_for(Some(provider), Some(id));
        if let Some(levels) = levels.filter(|levels| !levels.is_empty()) {
            js::set(&mut model, "thinking_levels", json!(levels));
        }
        model
    });
    Ok(filled.collect())
}

/// `parseOpenAIStyleModels`
fn model_rows(data: &Value) -> Vec<Value> {
    let lists = [data, &data["data"], &data["models"], &data["results"]];
    let list = lists.into_iter().find_map(Value::as_array);
    list.cloned().unwrap_or_default()
}

/// `appendCodexReviewModels`
fn with_reviews(models: Vec<Value>) -> Vec<Value> {
    let mut rows = Vec::new();
    for mut model in models {
        let first = |names: &[&str]| {
            let mut found = names.iter().map(|name| text(&model, name));
            found.find(|value| !value.is_empty()).map(str::to_owned)
        };
        let Some(id) = first(&["id", "slug", "model", "name"]) else {
            continue;
        };
        let name = first(&["display_name", "displayName", "name"]).unwrap_or_else(|| id.clone());
        let chat = model["type"] != "image" && !id.to_lowercase().contains("embed");
        js::set(&mut model, "id", json!(id));
        js::set(&mut model, "name", json!(name));
        rows.push(model.clone());
        if chat && !id.ends_with("-review") {
            js::set(&mut model, "id", json!(format!("{id}-review")));
            js::set(&mut model, "name", json!(format!("{name} Review")));
            js::set(&mut model, "upstreamModelId", json!(id));
            js::set(&mut model, "quotaFamily", json!("review"));
            rows.push(model);
        }
    }
    rows
}

/// The live list of a login; a failure is a warning and the page keeps its built-in list.
fn login_models(context: &Context<'_>, row: &Value, probe: &Value) -> Result<Vec<Value>, String> {
    let label = "Failed to fetch Codex models";
    let ask = |row: &Value| {
        let (token, proxy) = (text(row, "accessToken"), &row["providerSpecificData"]);
        send_probe(&context.handle, probe, token, proxy, LIST_TIMEOUT).map_err(
            |error| match error {
                Fail::Refused(error) | Fail::Network(error) => format!("{label}: {error}"),
            },
        )
    };
    let renew = |force| {
        let fresh = renewed(context.database, &context.handle, row, force);
        fresh.map_err(|error| format!("{label}: {error}"))
    };
    let fresh = renew(false)?;
    let mut answer = ask(&fresh)?;
    let same = fresh["accessToken"] == row["accessToken"];
    if [401, 403].contains(&answer.0) && js::truthy(&row["refreshToken"]) && same {
        answer = ask(&renew(true)?)?;
    }
    let (status, body) = answer;
    if !is_ok(status) {
        return Err(format!("{label}: {status} {body}"));
    }
    let data = js::parse(&body).ok_or_else(|| format!("{label}: the answer is not JSON"))?;
    Ok(with_reviews(model_rows(&data)))
}

/// providers/[id]/models/route.js
fn list_models(context: &Context<'_>, id: &str) -> Answer {
    let row = connection(context.database, id)?;
    let provider = text(&row, "provider");
    let answered = |models: &[Value], warning: Option<String>| {
        let models = with_capabilities(provider, models)?;
        let mut body = json!({"provider": provider, "connectionId": row["id"], "models": models});
        if let Some(warning) = warning {
            js::set(&mut body, "warning", json!(warning));
        }
        Ok((200, body))
    };
    let (key, specific) = (text(&row, "apiKey"), &row["providerSpecificData"]);
    let probe = &PROBES[provider]["models"];
    let answer = if provider.starts_with(COMPATIBLE) {
        let base = text(specific, "baseUrl");
        if base.is_empty() {
            return Err(bad("No base URL configured for OpenAI compatible provider"));
        }
        ask_node(&context.handle, base, key, specific, LIST_TIMEOUT)
    } else if probe == "none" {
        let message = format!("Provider {provider} does not support models listing");
        return Err(bad(message));
    } else if !probe.is_object() {
        return Err(unsupported(&format!("The live model list of {provider}")));
    } else if row["authType"] != "apikey" {
        if !js::truthy(&row["accessToken"]) {
            return Err(Refusal::Status(401, "No valid token found".into()));
        }
        if !context.logins {
            return Err(unsupported("An account login without NR_RUST_LOGINS=1"));
        }
        return match login_models(context, &row, probe) {
            Ok(models) => answered(&models, None),
            Err(warning) => answered(&[], Some(warning)),
        };
    } else if !usable_key(key) {
        return Err(Refusal::Status(401, "No valid token found".into()));
    } else {
        send_probe(&context.handle, probe, key, specific, LIST_TIMEOUT)
    };
    let (status, body) = answer.map_err(|error| {
        let (Fail::Refused(error) | Fail::Network(error)) = error;
        eprintln!("[API] models of {provider}: {error}");
        Refusal::Failed
    })?;
    if !is_ok(status) {
        let message = format!("Failed to fetch models: {status}");
        return Err(Refusal::Status(status, message));
    }
    let data = js::parse(&body).ok_or(Refusal::Failed)?;
    answered(&model_rows(&data), None)
}

/// `String(value).slice(0, max)`, null when there is nothing to say.
fn cut(value: &Value, max: usize) -> String {
    js::to_string(value).chars().take(max).collect()
}

/// How `pingModelByKind` reads the answer of a chat: (ok, error, note).
fn read_ping(status: u16, raw: &str, model: &str) -> (bool, Value, Option<&'static str>) {
    let fail = |error: String| (false, json!(error), None);
    let provider = model.split('/').next().unwrap_or_default();
    let provider = nr_chat_seams::resolve_provider_id(provider);
    let parsed = js::parse(raw).unwrap_or_default();
    let parsed = nr_xlate_shared::shared_cline_envelope::unwrap_cline_envelope(parsed, provider)
        .unwrap_or_default();
    let error = [&parsed["error"]["message"], &parsed["error"]];
    let message = [&parsed["msg"], &parsed["message"]];
    let first = |values: &[&Value]| {
        values
            .iter()
            .find(|value| js::truthy(value))
            .copied()
            .cloned()
    };
    if !is_ok(status) {
        let raw = json!(raw);
        let detail = first(&[error[0], message[0], message[1], error[1], &raw]);
        let detail = detail.map_or(String::new(), |detail| format!(": {}", cut(&detail, 500)));
        return fail(format!("HTTP {status}{detail}"));
    }
    let told = &parsed["status"];
    let bad_status = !told.is_null() && !["200", "0"].contains(&js::to_string(told).as_str());
    if let Some(message) = first(&message).filter(|_| bad_status) {
        let told = js::to_string(told);
        return fail(format!("Provider status {told}: {}", cut(&message, 240)));
    }
    if let Some(error) = first(&error) {
        return fail(cut(&error, 240));
    }
    let choice = &parsed["choices"][0];
    if choice.is_null() {
        return fail("Provider returned no completion choices for this model".into());
    }
    let answer = &choice["message"];
    let fields = [
        "reasoning",
        "reasoning_content",
        "thinking",
        "thinking_content",
    ];
    let thought = fields.iter().any(|field| js::truthy(&answer[*field]));
    let silent = js::trim(text(answer, "content")).is_empty();
    let note = choice["finish_reason"] == "length" && silent && thought;
    let note = note.then_some("reasoning-only response (length-limited)");
    (true, Value::Null, note)
}

/// models/test/route.js: a short chat through this server's own chat address, so everything a
/// client meets (key, combo, account choice, translation) is tested.
fn test_model(context: &Context<'_>, body: &[u8]) -> Answer {
    let body = object(body)?;
    let model = text(&body, "model");
    if model.is_empty() {
        return Err(bad("Model required"));
    }
    if js::truthy(&body["kind"]) && body["kind"] != "llm" {
        return Err(unsupported("Testing a model that is not a chat model"));
    }
    let keys = call(context.database, "getApiKeys", &[])?;
    let active = |key: &&Value| key["isActive"] != false && js::truthy(&key["key"]);
    let keys: Vec<&Value> = keys
        .as_array()
        .into_iter()
        .flatten()
        .filter(active)
        .collect();
    let open = keys.iter().find(|key| key["access"]["restricted"] != true);
    let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
    if let Some(key) = open.or(keys.first()) {
        headers.push((
            "Authorization".into(),
            format!("Bearer {}", text(key, "key")),
        ));
    }
    let host = nr_paths::Host::current();
    if let Some(token) = crate::guard_inputs::cli_token(&host, &context.database.data_dir()) {
        headers.push(("x-9r-cli-token".into(), token));
    }
    let port = std::env::var(crate::startup::PORT).ok();
    let port = port.and_then(|port| port.parse().ok());
    let port: u16 = port.unwrap_or(crate::startup::DEFAULT_PORT);
    let chat = json!({
        "model": model, "max_tokens": 1024, "stream": false,
        "messages": [{"role": "user", "content": "hi"}],
    });
    let url = format!("http://127.0.0.1:{port}/v1/chat/completions");
    let start = Instant::now();
    let answer = send(
        &context.handle,
        ["POST", &url],
        headers,
        Some(chat.to_string()),
        &Value::Null,
        TEST_TIMEOUT,
    );
    let latency = start.elapsed().as_millis() as u64;
    let (status, raw) = match answer {
        Ok(answer) => answer,
        Err(Fail::Refused(error) | Fail::Network(error)) => {
            return Ok((500, json!({"ok": false, "error": error})));
        }
    };
    let (ok, error, note) = read_ping(status, &raw, model);
    let mut answer = json!({"ok": ok, "latencyMs": latency, "error": error, "status": status});
    if let Some(note) = note {
        js::set(&mut answer, "note", json!(note));
    }
    Ok((200, answer))
}

/// How many models of one account are tested at a time. The original starts them all at once.
const TESTS_AT_ONCE: usize = 4;

/// providers/[id]/test-models/route.js: every model of an account, each with a real short chat.
/// The first runs alone, so an old login is renewed once before the others start.
fn test_models(context: &Context<'_>, id: &str) -> Answer {
    let row = connection(context.database, id)?;
    let provider = text(&row, "provider");
    let catalog = Catalog::load().map_err(|_| Refusal::Failed)?;
    let known = catalog.provider_by_id(provider);
    let alias = known.map_or(provider, |known| known.primary_alias());
    let mut models: Vec<Value> = known
        .into_iter()
        .flat_map(|known| &known.models)
        .map(|model| json!({"id": model.id, "name": model.name, "kind": model.kind}))
        .collect();
    if models.is_empty()
        && provider.starts_with(COMPATIBLE)
        && let Ok((200, live)) = list_models(context, id)
    {
        models = live["models"].as_array().cloned().unwrap_or_default();
        // A listed entry without a name cannot be asked for.
        models.retain(|model| js::truthy(&model["id"]) || js::truthy(&model["name"]));
    }
    let test = |model: &Value| {
        let id = [&model["id"], &model["name"]];
        let id = id.into_iter().find(|id| js::truthy(id));
        let id = id.map_or_else(String::new, js::to_string);
        let kind = [&model["kind"], &model["type"]];
        let kind = kind.into_iter().find(|kind| js::truthy(kind));
        let ask = json!({"model": format!("{alias}/{id}"), "kind": kind});
        let mut result = match test_model(context, ask.to_string().as_bytes()) {
            Ok((_, result)) => result,
            Err(Refusal::Status(_, error)) => json!({"ok": false, "error": error}),
            Err(_) => json!({"ok": false, "error": "Test failed"}),
        };
        let name = Some(text(model, "name")).filter(|name| !name.is_empty());
        js::set(&mut result, "name", json!(name.unwrap_or(&id)));
        js::set(&mut result, "modelId", json!(id));
        result
    };
    let Some((first, rest)) = models.split_first() else {
        return Err(bad("No models configured for this provider"));
    };
    let mut results = vec![test(first)];
    for group in rest.chunks(TESTS_AT_ONCE) {
        let test = &test;
        let tested: Vec<Value> = std::thread::scope(|scope| {
            let running: Vec<_> = group
                .iter()
                .map(|model| {
                    scope.spawn(move || {
                        // A plain thread has no runtime, and the request timer needs one.
                        let _runtime = context.handle.enter();
                        test(model)
                    })
                })
                .collect();
            let broken = || json!({"ok": false, "error": "Test failed"});
            running
                .into_iter()
                .map(|test| test.join().unwrap_or_else(|_| broken()))
                .collect()
        });
        results.extend(tested);
    }
    let answer = json!({"provider": provider, "connectionId": id, "results": results});
    Ok((200, answer))
}

/// models/custom/route.js `POST`
fn add_model(context: &Context<'_>, body: &[u8]) -> Answer {
    let body = object(body)?;
    let (alias, id) = (text(&body, "providerAlias"), text(&body, "id"));
    if alias.is_empty() || id.is_empty() {
        return Err(bad("providerAlias and id required"));
    }
    let kind = Some(text(&body, "type")).filter(|kind| !kind.is_empty());
    let kind = kind.unwrap_or("llm");
    let mut model = json!({"providerAlias": alias, "id": id, "type": kind});
    if let Some(name) = body.get("name") {
        js::set(&mut model, "name", name.clone());
    }
    let caps = ["vision", "reasoning"].into_iter();
    let caps =
        caps.filter_map(|name| Some((name.to_owned(), json!(body["caps"][name].as_bool()?))));
    let caps: Map<String, Value> = caps.collect();
    if !caps.is_empty() {
        js::set(&mut model, "caps", Value::Object(caps));
    }
    if kind == "stt" && js::trim(text(&body, "transport")) == "gemini-live" {
        js::set(&mut model, "transport", json!("gemini-live"));
    }
    let upstream = js::trim(text(&body, "upstreamModelId"));
    let short = (1..=256).contains(&upstream.encode_utf16().count());
    if short && !upstream.contains(['\r', '\n', '\0']) {
        js::set(&mut model, "upstreamModelId", json!(upstream));
    }
    let added = call(context.database, "addCustomModel", &[model])?;
    Ok((200, json!({"success": true, "added": added})))
}

/// Name, prefix and address of a custom provider, trimmed.
fn node_fields(body: &Value, default_url: &str) -> Result<[String; 3], Refusal> {
    let field = |name: &str, label: &str| {
        let value = js::trim(text(body, name));
        if value.is_empty() {
            Err(bad(format!("{label} is required")))
        } else {
            Ok(value.to_owned())
        }
    };
    let (name, prefix) = (field("name", "Name")?, field("prefix", "Prefix")?);
    if !["chat", "responses"].contains(&text(body, "apiType")) {
        return Err(bad("Invalid OpenAI compatible API type"));
    }
    if text(body, "apiType") == "responses" {
        return Err(unsupported("A custom provider with the Responses API"));
    }
    let url = match text(body, "baseUrl") {
        "" if !default_url.is_empty() => default_url.to_owned(),
        _ => field("baseUrl", "Base URL")?,
    };
    // A chat to anything else could only fail.
    let web = reqwest::Url::parse(&url).is_ok_and(|url| ["http", "https"].contains(&url.scheme()));
    if !web {
        return Err(bad("Invalid URL format"));
    }
    Ok([name, prefix, url])
}

/// provider-nodes/route.js `POST`
fn create_node(context: &Context<'_>, body: &[u8]) -> Answer {
    let body = object(body)?;
    let kind = Some(&body["type"]).filter(|kind| js::truthy(kind));
    if kind.is_some_and(|kind| kind != "openai-compatible") {
        return Err(unsupported(
            "A custom provider that is not OpenAI compatible",
        ));
    }
    let [name, prefix, url] = node_fields(&body, "https://api.openai.com/v1")?;
    let node = json!({
        "id": format!("{COMPATIBLE}chat-{}", uuid_v4()), "type": "openai-compatible",
        "prefix": prefix, "apiType": "chat", "baseUrl": url, "name": name,
    });
    let node = call(context.database, "createProviderNode", &[node])?;
    Ok((201, json!({"node": node})))
}

fn known_node(context: &Context<'_>, id: &str) -> Result<Value, Refusal> {
    let node = call(context.database, "getProviderNodeById", &[json!(id)])?;
    if node.is_null() {
        return Err(missing("Provider node not found"));
    }
    Ok(node)
}

/// provider-nodes/[id]/route.js `PUT`: the accounts of the provider follow its new address.
fn update_node(context: &Context<'_>, id: &str, body: &[u8]) -> Answer {
    let body = object(body)?;
    let node = known_node(context, id)?;
    if node["type"] != "openai-compatible" {
        return Err(unsupported(
            "A custom provider that is not OpenAI compatible",
        ));
    }
    let [name, prefix, url] = node_fields(&body, "")?;
    let update = json!({"name": name, "prefix": prefix, "baseUrl": url, "apiType": "chat"});
    let updated = call(context.database, "updateProviderNode", &[json!(id), update])?;
    let filter = [json!({"provider": id})];
    let rows = call(context.database, "getProviderConnections", &filter)?;
    for row in rows.as_array().into_iter().flatten() {
        let own = json!({
            "prefix": prefix, "apiType": "chat", "baseUrl": url, "nodeName": updated["name"],
        });
        let specific = js::spread(&row["providerSpecificData"], &own);
        let args = [row["id"].clone(), json!({"providerSpecificData": specific})];
        call(context.database, "updateProviderConnection", &args)?;
    }
    Ok((200, json!({"node": updated})))
}

fn delete_node(context: &Context<'_>, id: &str) -> Answer {
    known_node(context, id)?;
    for name in ["deleteProviderConnectionsByProvider", "deleteProviderNode"] {
        call(context.database, name, &[json!(id)])?;
    }
    Ok((200, json!({"success": true})))
}

fn is_private_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 0
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || (a == 100 && (64..128).contains(&b))
}

/// `assertPublicUrl` (src/shared/utils/ssrfGuard.js)
pub(super) fn is_public(url: &reqwest::Url) -> bool {
    let host = url.host_str().unwrap_or_default().to_lowercase();
    let host = host.trim_end_matches('.');
    let names = ["localhost", "ip6-localhost", "ip6-loopback", ""];
    let suffixes = [".internal", ".local", ".localhost"];
    if names.contains(&host) || suffixes.iter().any(|suffix| host.ends_with(suffix)) {
        return false;
    }
    match host.trim_matches(['[', ']']).parse() {
        Ok(IpAddr::V4(ip)) => !is_private_v4(ip),
        Ok(IpAddr::V6(ip)) => {
            let part = ip.segments();
            // `::ffff:a.b.c.d`, `64:ff9b::a.b.c.d` and `::a.b.c.d`, with `::` and `::1` in the last.
            let holds_v4 = matches!(
                part[..6],
                [0, 0, 0, 0, 0, 0 | 0xffff] | [0x64, 0xff9b, 0, 0, 0, 0]
            );
            let [.., a, b, c, d] = ip.octets();
            let private = (part[0] & 0xffc0) == 0xfe80 || (part[0] & 0xfe00) == 0xfc00;
            !(private || holds_v4 && is_private_v4(Ipv4Addr::new(a, b, c, d)))
        }
        Err(_) => true,
    }
}

/// provider-nodes/validate/route.js for the OpenAI compatible kind.
fn validate_node(context: &Context<'_>, body: &[u8]) -> Answer {
    let body = object(body)?;
    let (base, key) = (text(&body, "baseUrl"), text(&body, "apiKey"));
    if base.is_empty() || key.is_empty() {
        return Err(bad("Base URL and API key required"));
    }
    let url = reqwest::Url::parse(base).map_err(|_| bad("Invalid URL format"))?;
    if !context.local && !is_public(&url) {
        return Err(bad("URL not allowed"));
    }
    if js::truthy(&body["type"]) && body["type"] != "openai-compatible" {
        return Err(unsupported(
            "A custom provider that is not OpenAI compatible",
        ));
    }
    let refused = |error: &str| Ok((200, json!({"valid": false, "error": error})));
    if !usable_key(key) {
        return refused("API key unauthorized");
    }
    let broken = |error: Fail| {
        let message = match error {
            Fail::Refused(error) => error,
            Fail::Network(error) if error == TIMED_OUT => {
                "Request timeout (>10s) - provider node not responding".into()
            }
            Fail::Network(_) => {
                "Network connection failed - check URL and network connectivity".into()
            }
        };
        Ok((500, json!({"valid": false, "error": message})))
    };
    let status = match ask_node(&context.handle, base, key, &Value::Null, NODE_TIMEOUT) {
        Ok((status, _)) => status,
        Err(error) => return broken(error),
    };
    if is_ok(status) {
        return Ok((200, json!({"valid": true})));
    }
    if status == 401 || status == 403 {
        return refused("API key unauthorized");
    }
    let model = text(&body, "modelId");
    if model.is_empty() {
        return match status {
            404 => refused("/models endpoint not found - try chat validation with model ID"),
            500.. => refused("Server error - try again later"),
            _ => refused(&format!("Unexpected response ({status})")),
        };
    }
    let chat = json!({
        "model": model, "messages": [{"role": "user", "content": "ping"}], "max_tokens": 1,
    });
    let headers = vec![
        ("Authorization".to_owned(), format!("Bearer {key}")),
        ("Content-Type".to_owned(), "application/json".to_owned()),
    ];
    let url = format!("{}/chat/completions", without_slash(base));
    let sent = send(
        &context.handle,
        ["POST", &url],
        headers,
        Some(chat.to_string()),
        &Value::Null,
        NODE_TIMEOUT,
    );
    let error = match sent {
        Ok((status, _)) if is_ok(status) => {
            return Ok((200, json!({"valid": true, "method": "chat"})));
        }
        Ok((401 | 403, _)) => "API key unauthorized".to_owned(),
        Ok((400, _)) => "Invalid model or bad request".to_owned(),
        Ok((404, _)) => "Chat endpoint not found".to_owned(),
        Ok((500.., _)) => "Server error - try again later".to_owned(),
        Ok((status, _)) => format!("Chat request failed ({status})"),
        Err(error) => return broken(error),
    };
    Ok((
        200,
        json!({"valid": false, "error": error, "method": "chat"}),
    ))
}

fn run(context: &Context<'_>, method: &str, path: &str, body: &[u8]) -> (u16, Value) {
    // The `catch` of these four does not start with "Failed to".
    let own = |answer: Answer, message: &str| {
        let answer = answer.map_err(|error| match error {
            Refusal::Failed => Refusal::Status(500, message.to_owned()),
            other => other,
        });
        (answer, "")
    };
    let path = path.trim_start_matches("/api/");
    let (answer, failure) = match (method, path) {
        ("POST", "providers/validate") => own(validate_key(context, body), "Validation failed"),
        ("POST", "providers/test-batch") => own(test_batch(context, body), "Batch test failed"),
        ("POST", "models/test") => own(test_model(context, body), "Test failed"),
        ("POST", "models/custom") => (add_model(context, body), "add custom model"),
        ("POST", "provider-nodes") => (create_node(context, body), "create provider node"),
        ("POST", "provider-nodes/validate") => {
            own(validate_node(context, body), "Validation failed")
        }
        _ => {
            let of_node = path.strip_prefix("provider-nodes/");
            let of_account = path
                .strip_prefix("providers/")
                .and_then(|rest| rest.split_once('/'));
            match (method, of_node, of_account) {
                ("PUT", Some(id), _) => (update_node(context, id, body), "update provider node"),
                ("DELETE", Some(id), _) => (delete_node(context, id), "delete provider node"),
                ("POST", _, Some((id, "test"))) => own(test_one(context, id), "Test failed"),
                ("POST", _, Some((id, "test-models"))) => {
                    own(test_models(context, id), "Test failed")
                }
                ("GET", _, Some((id, "models"))) => (list_models(context, id), "fetch models"),
                _ => (Err(missing("Not found")), ""),
            }
        }
    };
    finish(answer, failure)
}

pub async fn handle(req: Request) -> Response {
    let original = req.extensions().get::<Original>();
    let standalone = original.is_some_and(Original::is_standalone);
    let switch = std::env::var("NR_RUST_LOGINS").ok();
    let logins = owns_logins(standalone, switch.as_deref());
    let local = crate::standalone::chat_local(&req);
    let handle = Handle::current();
    serve(req, move |database, method, uri: &Uri, body| {
        let context = Context {
            database,
            handle: handle.clone(),
            logins,
            local,
        };
        run(&context, method, uri.path(), body)
    })
    .await
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::sync::Arc;

    /// One request as the router passes it on, off the async threads.
    pub async fn ask(database: &Arc<Database>, method: &str, path: &str) -> (u16, Value) {
        let database = Arc::clone(database);
        let (method, path, handle) = (method.to_owned(), path.to_owned(), Handle::current());
        let task = tokio::task::spawn_blocking(move || {
            let context = Context {
                database: &database,
                handle,
                logins: true,
                local: true,
            };
            run(&context, &method, &path, b"{}")
        });
        task.await.unwrap()
    }

    #[test]
    fn only_public_addresses_pass_for_a_remote_caller() {
        let public = |url: &str| is_public(&reqwest::Url::parse(url).unwrap());
        for url in [
            "https://api.example.com/v1",
            "http://8.8.8.8",
            "http://[2001:4860::1]",
        ] {
            assert!(public(url), "{url}");
        }
        for url in [
            "http://localhost.:1",
            "http://a.internal",
            "http://127.1",
            "http://0x7f000001",
            "http://169.254.169.254",
            "http://10.1.1.1",
            "http://172.16.0.1",
            "http://192.168.1.1",
            "http://100.64.0.1",
            "http://0.0.0.0",
            "http://[::1]",
            "http://[::]",
            "http://[::ffff:127.0.0.1]",
            "http://[64:ff9b::7f00:1]",
            "http://[fe80::1]",
            "http://[fd00::1]",
        ] {
            assert!(!public(url), "{url}");
        }
    }

    #[test]
    fn every_recorded_probe_can_be_judged() {
        let probes = PROBES.as_object().unwrap();
        assert!(probes.len() > 60);
        for (provider, probe) in probes {
            for kind in ["test", "validate"] {
                let probe = &probe[kind];
                if probe.is_null() {
                    continue;
                }
                let last = if probe["then"].is_object() {
                    &probe["then"]
                } else {
                    probe
                };
                assert!(judged(last, 204).is_null(), "{provider} {kind}");
                assert!(judged(last, 401).is_string(), "{provider} {kind}");
                assert!(
                    last["answers"].get("418").is_some() && last["answers"].get("500").is_some()
                );
            }
        }
    }
}
