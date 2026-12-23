//! `GET /api/usage/{connectionId}`: what is left of an account's quota
//! (src/app/api/usage/[connectionId]/route.js and open-sse/services/usage/{codex,glm,deepseek}.js).
//! Standalone only, behind the dashboard login. Proof: the cases of
//! rust/testkit/quota-cases.mjs, answered by the original's code, and the tests below.
//!
//! An account login is renewed only through `check_and_refresh_token`, like the chat path: it takes
//! the newest saved token and lets one renewal run at a time. A second way to spend a Codex
//! refresh token would end the login.
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use nr_db::js;
use nr_executors::AbortController;
use nr_executors::transport::{Transport, UpstreamRequest, read_body};
use serde_json::{Map, Value, json};
use tokio::runtime::Handle;

use super::nr_chat_handler::{DbCall, DirectTransport, LiveRefreshClients, owns_logins};
use super::nr_dashboard::provider_ui;
use super::nr_manage::js_now;
use crate::db::Database;
use crate::original::{self, Original};

const TIMEOUT: Duration = Duration::from_secs(30);
const DEEPSEEK_URL: &str = "https://api.deepseek.com/user/balance";
/// `AUTH_EXPIRED_PATTERNS`
const EXPIRED: [&str; 5] = [
    "expired",
    "authentication",
    "unauthorized",
    "401",
    "re-authorize",
];

/// `a || b || ...`, null when none is truthy.
fn first(values: &[&Value]) -> Value {
    let found = values.iter().find(|value| js::truthy(value));
    found.map_or(Value::Null, |value| (*value).clone())
}

/// `a ?? b ?? ...`
fn known(values: &[&Value]) -> Value {
    let found = values.iter().find(|value| !value.is_null());
    found.map_or(Value::Null, |value| (*value).clone())
}

/// `toFiniteNumber(value, 0)`
fn finite(value: &Value) -> f64 {
    let number = match value {
        Value::Number(number) => number.as_f64().unwrap_or(0.0),
        Value::String(text) if !js::trim(text).is_empty() => js::to_number(value),
        _ => 0.0,
    };
    if number.is_finite() { number } else { 0.0 }
}

/// `parseResetTime`: seconds, milliseconds or a date text.
fn reset_time(value: &Value) -> Value {
    let from_number = |number: f64| {
        let ms = if number < 1e12 {
            number * 1000.0
        } else {
            number
        };
        (ms.abs() <= 8.64e15).then(|| js::iso_string(ms as i64))
    };
    let time = match value {
        _ if !js::truthy(value) => None,
        Value::Number(number) => number.as_f64().and_then(from_number),
        Value::String(text) if text.bytes().all(|byte| byte.is_ascii_digit()) => {
            text.parse().ok().and_then(from_number)
        }
        Value::String(text) => {
            let utc = json!(text.replace("+00:00", "Z"));
            nr_chat_seams::js_date_get_time(&utc).map(|ms| js::iso_string(ms as i64))
        }
        _ => None,
    };
    time.map_or(Value::Null, Value::String)
}

fn codex_window(window: &Value) -> Value {
    let used =
        finite(&known(&[&window["used_percent"], &window["percent_used"]])).clamp(0.0, 100.0);
    let reset = known(&[
        &window["reset_at"],
        &window["resets_at"],
        &window["resetAt"],
    ]);
    json!({
        "used": js::number(used), "total": 100, "remaining": js::number(100.0 - used),
        "resetAt": reset_time(&reset), "unlimited": false,
    })
}

/// `getCodexRateLimitBody`
fn codex_body(snapshot: &Value) -> &Value {
    let body = &snapshot["rate_limit"];
    if body.is_object() || body.is_array() {
        body
    } else {
        snapshot
    }
}

/// `appendCodexQuotaWindows`
fn codex_windows(quotas: &mut Map<String, Value>, prefix: &str, snapshot: &Value) {
    if !snapshot.is_object() {
        return;
    }
    let body = codex_body(snapshot);
    for (name, long, short) in [
        ("session", "primary_window", "primary"),
        ("weekly", "secondary_window", "secondary"),
    ] {
        let window = first(&[&body[long], &body[short], &snapshot[long], &snapshot[short]]);
        if js::truthy(&window) {
            quotas.insert(format!("{prefix}{name}"), codex_window(&window));
        }
    }
}

/// `getCodexReviewRateLimit` and `getCodexSparkRateLimit`
fn codex_extra(data: &Value, fields: [&str; 2], limit_ids: [&str; 3], word: &str) -> Value {
    let direct = first(&[&data[fields[0]], &data[fields[1]]]);
    if js::truthy(&direct) {
        return direct;
    }
    let by_id = &data["rate_limits_by_limit_id"];
    if by_id.is_object() {
        return first(&limit_ids.map(|id| &by_id[id]));
    }
    let entries = data["additional_rate_limits"]
        .as_array()
        .into_iter()
        .flatten();
    let mut entries = entries.filter(|entry| {
        let id = first(&[
            &entry["limit_name"],
            &entry["metered_feature"],
            &entry["id"],
        ]);
        js::truthy(&id) && js::to_lower(&js::to_string(&id)).contains(word)
    });
    entries.next().cloned().unwrap_or_default()
}

fn codex(status: u16, text: &str) -> Result<Value, String> {
    if !(200..300).contains(&status) {
        let message = format!("Codex connected. Usage API temporarily unavailable ({status}).");
        return Ok(json!({"message": message}));
    }
    let data = js::parse(text).filter(|data| !data.is_null());
    let data = data.ok_or("Failed to fetch Codex usage: the answer is not JSON")?;
    let by_id = &data["rate_limits_by_limit_id"]["codex"];
    let normal = first(&[&data["rate_limit"], &data["rate_limits"], by_id]);
    let normal = if normal.is_null() { json!({}) } else { normal };
    let review = codex_extra(
        &data,
        ["code_review_rate_limit", "review_rate_limit"],
        ["code_review", "codex_review", "review"],
        "review",
    );
    let spark = codex_extra(
        &data,
        ["spark_rate_limit", "gpt_5_3_codex_spark_rate_limit"],
        ["gpt-5.3-codex-spark", "gpt_5_3_codex_spark", "spark"],
        "spark",
    );
    let mut quotas = Map::new();
    codex_windows(&mut quotas, "", &normal);
    codex_windows(&mut quotas, "review_", &review);
    codex_windows(&mut quotas, "spark_", &spark);
    let reached = |snapshot: &Value| {
        let reached = first(&[&codex_body(snapshot)["limit_reached"]]);
        if reached.is_null() {
            json!(false)
        } else {
            reached
        }
    };
    let plan = first(&[
        &data["plan_type"],
        &data["summary"]["plan"],
        &json!("unknown"),
    ]);
    let credits = finite(&data["rate_limit_reset_credits"]["available_count"]).max(0.0);
    Ok(json!({
        "plan": plan,
        "limitReached": reached(&normal),
        "reviewLimitReached": reached(&review),
        "sparkLimitReached": reached(&spark),
        "resetCredits": {"availableCount": js::number(credits)},
        "quotas": quotas,
    }))
}

/// `Number(value) || 0`
fn number(value: &Value) -> f64 {
    let number = match value {
        Value::Number(_) | Value::String(_) => js::to_number(value),
        Value::Bool(true) => 1.0,
        _ => 0.0,
    };
    if number.is_nan() { 0.0 } else { number }
}

fn glm(status: u16, text: &str) -> Value {
    if status == 401 {
        return json!({"message": "GLM API key invalid or expired."});
    }
    if !(200..300).contains(&status) {
        return json!({"message": format!("GLM quota API error ({status}).")});
    }
    let Some(answer) = js::parse(text) else {
        return json!({"message": "GLM error: the answer is not JSON"});
    };
    let data = &answer["data"];
    let mut quotas = Map::new();
    for limit in data["limits"].as_array().into_iter().flatten() {
        let kind = limit["type"].as_str().unwrap_or_default();
        if kind != "TOKENS_LIMIT" && kind != "CREDIT_LIMIT" {
            continue;
        }
        let count = limit
            .get("number")
            .map_or("undefined".into(), js::to_string);
        let unit = limit["unit"].as_f64();
        let key = if unit == Some(3.0) {
            format!("Session ({count}h)")
        } else if unit == Some(6.0) {
            "Weekly (7d)".to_owned()
        } else if kind == "TOKENS_LIMIT" {
            "Tokens".to_owned()
        } else {
            format!("Limit ({count})")
        };
        let used = number(&limit["percentage"]);
        let left = js::number((100.0 - used).max(0.0));
        let reset = number(&limit["nextResetTime"]);
        let reset = (reset > 0.0).then(|| js::iso_string(reset as i64));
        quotas.insert(
            key,
            json!({
                "used": js::number(used), "total": 100, "remaining": left,
                "remainingPercentage": left, "resetAt": reset, "unlimited": false,
            }),
        );
    }
    let level = data["level"].as_str().unwrap_or_default();
    let mut letters = level.chars();
    let plan = letters.next().map_or("Unknown".to_owned(), |letter| {
        format!(
            "{}{}",
            letter.to_uppercase(),
            letters.as_str().to_lowercase()
        )
    });
    json!({"plan": plan, "quotas": quotas})
}

fn deepseek(status: u16, text: &str) -> Value {
    let told = |message: String| json!({"plan": "DeepSeek", "message": message});
    if status == 401 || status == 403 {
        return told("DeepSeek authentication failed. Check the API key.".into());
    }
    if !(200..300).contains(&status) {
        let detail: String = text.chars().take(120).collect();
        let colon = if detail.is_empty() { "" } else { ": " };
        return told(format!(
            "DeepSeek balance API error ({status}){colon}{detail}"
        ));
    }
    let data = js::parse(text).filter(|data| data.is_object() || data.is_array());
    let Some(data) = data else {
        return json!({"message": "DeepSeek balance response was not JSON."});
    };
    let mut quotas = Map::new();
    for item in data["balance_infos"].as_array().into_iter().flatten() {
        let currency = item["currency"].as_str().unwrap_or_default().to_uppercase();
        if currency.is_empty() {
            continue;
        }
        let total = finite(&known(&[&item["total_balance"], &item["totalBalance"]])).max(0.0);
        quotas.insert(
            format!("Balance ({currency})"),
            json!({
                "used": 0, "total": js::number(total),
                "remainingPercentage": if total > 0.0 { 100 } else { 0 },
                "resetAt": null, "unlimited": false, "isCreditBalance": true, "currency": currency,
            }),
        );
    }
    if quotas.is_empty() {
        return told("DeepSeek connected. No balance data returned.".into());
    }
    let available = data["is_available"] == true || data["isAvailable"] == true;
    let plan = if available {
        "DeepSeek"
    } else {
        "DeepSeek (Insufficient Balance)"
    };
    json!({"plan": plan, "quotas": quotas})
}

fn answer_of(provider: &str, status: u16, text: &str) -> Result<Value, String> {
    match provider {
        "codex" => codex(status, text),
        "deepseek" => Ok(deepseek(status, text)),
        _ => Ok(glm(status, text)),
    }
}

/// One read of the provider's quota address. A connection with a proxy is refused by the
/// transport, so its key never goes out over another way than the user chose.
fn read(handle: &Handle, connection: &Value) -> Result<Value, String> {
    let provider = connection["provider"].as_str().unwrap_or_default();
    let token = match provider {
        "codex" => connection["accessToken"].clone(),
        "deepseek" => connection["apiKey"].clone(),
        _ => first(&[&connection["apiKey"], &connection["accessToken"]]),
    };
    let Some(token) = token.as_str().filter(|token| !token.trim().is_empty()) else {
        return Ok(json!({"message": format!("No key or login is saved for {provider}.")}));
    };
    let url = if provider == "deepseek" {
        DEEPSEEK_URL.to_owned()
    } else {
        let entry = nr_xlate_shared::providers_registry::provider(provider);
        let url = entry["usage"]["url"].as_str().ok_or("no quota address")?;
        url.to_owned()
    };
    let request = UpstreamRequest {
        method: "GET".into(),
        url,
        headers: vec![
            ("Authorization".into(), format!("Bearer {token}")),
            ("Accept".into(), "application/json".into()),
        ],
        body: None,
        signal: AbortController::new().signal(),
        proxy_options: connection["providerSpecificData"].clone(),
        direct_fetch: false,
    };
    let mut transport = DirectTransport::new()?;
    transport.supports(&request)?;
    let answer = handle.block_on(tokio::time::timeout(TIMEOUT, async {
        let mut response = transport.fetch(request).await?;
        let bytes = read_body(&mut response).await?;
        Ok::<_, nr_executors::ExecError>((response.status, bytes))
    }));
    let failed = match answer {
        Ok(Ok((status, bytes))) => {
            return answer_of(provider, status, &String::from_utf8_lossy(&bytes));
        }
        Ok(Err(error)) => error.message,
        Err(_) => "no answer in time".to_owned(),
    };
    match provider {
        "codex" => Err(format!("Failed to fetch Codex usage: {failed}")),
        "deepseek" => Ok(json!({"message": format!("DeepSeek error: {failed}")})),
        _ => Ok(json!({"message": format!("GLM error: {failed}")})),
    }
}

/// The refresh clients of the chat path; `dead` when the login server refused the token for good.
struct Watched {
    clients: LiveRefreshClients,
    dead: bool,
}

impl nr_chat_seams::RefreshClients for Watched {
    fn refresh_provider_credentials(
        &mut self,
        provider: &str,
        credentials: &Value,
    ) -> Result<Option<Value>, String> {
        let answer = self
            .clients
            .refresh_provider_credentials(provider, credentials)?;
        self.dead = answer
            .as_ref()
            .is_some_and(|answer| js::truthy(&answer["error"]));
        Ok(answer)
    }

    fn refresh_copilot_token(&mut self, token: &Value) -> Option<Value> {
        self.clients.refresh_copilot_token(token)
    }
}

/// `refreshAndUpdateCredentials`: the connection with a token that works.
pub(super) fn renewed(
    database: &Database,
    handle: &Handle,
    row: &Value,
    force: bool,
) -> Result<Value, String> {
    let mut clients = Watched {
        clients: LiveRefreshClients(handle.clone()),
        dead: false,
    };
    let fresh = nr_chat_seams::check_and_refresh_token(
        &mut DbCall(database),
        &mut clients,
        row["provider"].as_str().unwrap_or_default(),
        row,
        &json!({"force": force}),
        js_now() as f64,
    )?;
    if clients.dead {
        return Err("Refresh token invalid or reused. Please re-authorize the connection.".into());
    }
    Ok(fresh)
}

fn is_expired(usage: &Value) -> bool {
    let message = usage["message"].as_str().unwrap_or_default().to_lowercase();
    EXPIRED.iter().any(|word| message.contains(word))
}

fn run(database: &Database, handle: &Handle, id: &str, logins: bool) -> (u16, Value) {
    let failed = |error: String| (500, json!({"error": error}));
    let row = match database.call("getProviderConnectionById", &[json!(id)]) {
        Some(Ok(row)) if js::truthy(&row) => row,
        Some(Ok(_)) => return (404, json!({"error": "Connection not found"})),
        _ => return failed("The database could not be read".into()),
    };
    let provider = row["provider"].as_str().unwrap_or_default().to_owned();
    let login = row["authType"] == "oauth";
    let key = row["authType"] == "apikey" || row["authType"] == "api_key";
    if !login && !(key && provider_ui(&provider)["usage"] == true) {
        return (
            200,
            json!({"message": "Usage not available for this connection"}),
        );
    }
    let ported = match provider.as_str() {
        "codex" => login,
        "glm" | "glm-cn" | "deepseek" => key,
        _ => false,
    };
    if !ported {
        let message = format!("The Rust server cannot read the quota of {provider} yet.");
        return (200, json!({"message": message}));
    }
    if !login {
        return read(handle, &row).map_or_else(failed, |usage| (200, usage));
    }
    if !logins {
        return failed("Account logins need NR_RUST_LOGINS=1".into());
    }
    let row = match renewed(database, handle, &row, false) {
        Ok(row) => row,
        Err(error) => {
            return (
                401,
                json!({"error": format!("Credential refresh failed: {error}")}),
            );
        }
    };
    let mut usage = read(handle, &row);
    if usage.as_ref().is_ok_and(is_expired) && js::truthy(&row["refreshToken"]) {
        match renewed(database, handle, &row, true) {
            Ok(row) => usage = read(handle, &row),
            Err(error) => eprintln!("[Usage] {provider}: force refresh failed: {error}"),
        }
    }
    usage.map_or_else(failed, |usage| (200, usage))
}

pub async fn handle(req: Request) -> Response {
    let original = req.extensions().get::<Original>().cloned();
    let standalone = original.as_ref().is_some_and(Original::is_standalone);
    if let Some(original) = original.filter(|_| !standalone) {
        return original::proxy(State(original), req).await;
    }
    let switch = std::env::var("NR_RUST_LOGINS").ok();
    answer(req, owns_logins(standalone, switch.as_deref())).await
}

async fn answer(req: Request, logins: bool) -> Response {
    let database = req.extensions().get::<Option<Arc<Database>>>();
    let Some(database) = database.cloned().flatten() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let id = req
        .uri()
        .path()
        .trim_start_matches("/api/usage/")
        .to_owned();
    let handle = Handle::current();
    let task = tokio::task::spawn_blocking(move || run(&database, &handle, &id, logins));
    let Ok((status, body)) = task.await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, headers, js::stringify(&body)).into_response()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// `GET /api/usage/{id}` as the router passes it on.
    pub async fn get(database: &Arc<Database>, id: &str, logins: bool) -> (u16, Value) {
        let uri = format!("/api/usage/{id}");
        let mut request = Request::builder()
            .uri(uri)
            .body(axum::body::Body::empty())
            .unwrap();
        request.extensions_mut().insert(Some(Arc::clone(database)));
        let response = answer(request, logins).await;
        let status = response.status().as_u16();
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    #[test]
    fn quotas_read_like_the_original() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("nr_quota_cases.json")).unwrap();
        assert!(cases.len() > 40);
        for case in cases {
            let provider = case["provider"].as_str().unwrap();
            let text = case["text"].as_str().unwrap();
            let answer = answer_of(provider, case["status"].as_u64().unwrap() as u16, text);
            let want = case["answer"].as_str().unwrap();
            assert_eq!(js::stringify(&answer.unwrap()), want, "{provider} {text}");
        }
    }
}
