//! `GET /api/usage/history`, `POST /api/usage/{id}/claude-reset` and
//! `GET|POST /api/usage/{id}/codex-reset-credits`
//! (src/app/api/usage/{history,[connectionId]/claude-reset,[connectionId]/codex-reset-credits}).
//! Standalone only, behind the dashboard login.
//!
//! Both POSTs spend something that does not come back. Nothing here repeats one, except the single
//! Codex retry of the original after a refused login, with the same redeem id.
use std::time::Duration;

use axum::extract::Request;
use axum::response::Response;
use nr_db::js;
use nr_executors::AbortController;
use nr_executors::transport::{Transport, UpstreamRequest, read_body};
use serde_json::{Map, Value, json};
use tokio::runtime::Handle;

use super::nr_chat_handler::{DirectTransport, owns_logins, uuid_v4};
use super::nr_manage::{call, finish, serve};
use super::nr_quota::{EXPIRED, claude_headers, finite, first, known, renewed, reset_time};
use crate::db::Database;

const TIMEOUT: Duration = Duration::from_secs(30);
const MODEL_LOCK_PREFIX: &str = "modelLock_";
const MAYBE_SPENT: &str =
    "No answer in time. The reset may already be spent: check the quota before you try again.";

type Reply = (u16, Value);

fn failed(error: impl Into<String>) -> Reply {
    (500, json!({"error": error.into()}))
}

struct Call<'a> {
    method: &'a str,
    url: &'a str,
    headers: Vec<(String, String)>,
    body: Option<Value>,
}

/// One request to the provider. A connection with a proxy is refused by the transport.
fn send(handle: &Handle, connection: &Value, what: Call) -> Result<(u16, String), String> {
    let spends = what.method == "POST";
    let request = UpstreamRequest {
        method: what.method.into(),
        url: what.url.into(),
        headers: what.headers,
        body: what.body.map(|body| js::stringify(&body)),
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
    match answer {
        Ok(Ok((status, bytes))) => Ok((status, String::from_utf8_lossy(&bytes).into_owned())),
        Ok(Err(error)) => Err(error.message),
        Err(_) if spends => Err(MAYBE_SPENT.into()),
        Err(_) => Err("no answer in time".into()),
    }
}

fn success(status: u16) -> bool {
    (200..300).contains(&status)
}

/// `result.status >= 400 && result.status < 500 ? result.status : other`
fn client_error_or(status: u16, other: u16) -> u16 {
    if (400..500).contains(&status) {
        status
    } else {
        other
    }
}

fn usage_url(provider: &str, name: &str) -> Result<String, String> {
    let entry = nr_xlate_shared::providers_registry::provider(provider);
    let url = entry["usage"][name].as_str();
    url.map(str::to_owned)
        .ok_or_else(|| format!("no {provider} {name}"))
}

/// The spent reset frees the limits now; the saved locks would hold requests until the old time.
fn clear_locks(database: &Database, connection: &Value) {
    let mut update = Map::from_iter([("testStatus".to_owned(), json!("active"))]);
    let keys = connection.as_object().into_iter().flat_map(Map::keys);
    for key in keys.filter(|key| key.starts_with(MODEL_LOCK_PREFIX)) {
        update.insert(key.clone(), Value::Null);
    }
    let args = [connection["id"].clone(), Value::Object(update)];
    if call(database, "updateProviderConnection", &args).is_err() {
        eprintln!("[Usage reset] the local locks were not cleared");
    }
}

fn valid_grant(id: &str) -> bool {
    let allowed = |byte: u8| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
    };
    (1..=40).contains(&id.len()) && id.bytes().all(allowed)
}

/// `consumeClaudeResetGrant`
fn spend_claude(handle: &Handle, connection: &Value, grant: &Value) -> Result<Value, String> {
    let token = connection["accessToken"].as_str().unwrap_or_default();
    if token.is_empty() {
        return Err("No Claude access token available. Please re-authorize the connection.".into());
    }
    let grant = grant.as_str().filter(|grant| valid_grant(grant));
    let grant = grant.ok_or("Invalid reset grant id.")?;
    let mut headers = claude_headers(token);
    headers.push(("Content-Type".into(), "application/json".into()));

    let profile = Call {
        method: "GET",
        url: &usage_url("claude", "profileUrl")?,
        headers: headers.clone(),
        body: None,
    };
    let (status, text) = send(handle, connection, profile)?;
    let profile = js::parse(&text).unwrap_or(Value::Null);
    let organization = profile["organization"]["uuid"].as_str().unwrap_or_default();
    if !success(status) || organization.is_empty() {
        return Err(format!("Cannot resolve Claude organization ({status})."));
    }
    let spend = Call {
        method: "POST",
        url: &usage_url("claude", "resetUrl")?.replace("{org_id}", organization),
        headers,
        body: Some(json!({
            "program": "cedar_ember",
            "grant_id": grant,
            "request_id": uuid_v4(),
        })),
    };
    let (status, text) = send(handle, connection, spend)?;
    let data = js::parse(&text).unwrap_or(Value::Null);
    Ok(json!({
        "ok": success(status) && data["result"] == "reset",
        "status": status,
        "result": first(&[&data["result"]]),
        "reason": first(&[&data["reason"]]),
        "resetsLeft": data["resets_left"],
        "message": first(&[&data["error"]["message"]]),
    }))
}

fn claude_reset(database: &Database, handle: &Handle, row: &Value, body: &[u8]) -> Reply {
    if row["provider"] != "claude" || row["authType"] != "oauth" {
        let error = "Limit reset is only available for Claude OAuth connections.";
        return (400, json!({"error": error}));
    }
    let body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let spent = renewed(database, handle, row, false).and_then(|row| {
        let result = spend_claude(handle, &row, &body["grantId"])?;
        Ok((row, result))
    });
    let (row, mut result) = match spent {
        Ok(spent) => spent,
        Err(error) => return failed(error),
    };
    if result["ok"] == true {
        clear_locks(database, &row);
        return (200, result);
    }
    if result["message"].is_null() {
        let why = first(&[&result["reason"], &result["result"], &json!("unknown")]);
        result["message"] = json!(format!("Reset not applied: {}", js::to_string(&why)));
    }
    let status = result["status"].as_u64().unwrap_or_default() as u16;
    (client_error_or(status, 409), result)
}

fn codex_headers(token: &str) -> Vec<(String, String)> {
    vec![
        ("Authorization".into(), format!("Bearer {token}")),
        ("Accept".into(), "application/json".into()),
    ]
}

fn codex_token(connection: &Value) -> Result<&str, String> {
    let token = connection["accessToken"].as_str().unwrap_or_default();
    if token.is_empty() {
        return Err("No Codex access token available. Please re-authorize the connection.".into());
    }
    Ok(token)
}

/// `getCodexRateLimitResetCredits`
fn read_credits(handle: &Handle, connection: &Value) -> Result<Value, String> {
    let mut headers = codex_headers(codex_token(connection)?);
    headers.push(("OpenAI-Beta".into(), "codex-1".into()));
    headers.push(("originator".into(), "codex_cli_rs".into()));
    let specific = &connection["providerSpecificData"];
    let account = first(&[
        &specific["workspaceId"],
        &specific["accountId"],
        &specific["chatgptAccountId"],
    ]);
    if let Some(account) = account.as_str() {
        headers.push(("ChatGPT-Account-ID".into(), account.to_owned()));
    }
    let read = Call {
        method: "GET",
        url: &usage_url("codex", "resetCreditsUrl")?,
        headers,
        body: None,
    };
    let (status, text) = send(handle, connection, read)?;
    let data = js::parse(&text).unwrap_or(Value::Null);
    if !success(status) {
        return Err(
            match first(&[&data["message"], &data["error"], &data["detail"]]) {
                Value::Null => format!("Codex reset credits API unavailable ({status})."),
                Value::String(text) => text,
                value => match value["message"].as_str() {
                    Some(text) => text.to_owned(),
                    None => js::stringify(&value),
                },
            },
        );
    }
    let credits = data["credits"].as_array().into_iter().flatten();
    let credits: Vec<Value> = credits
        .map(|credit| {
            let status = first(&[&credit["status"], &json!("unknown")]);
            json!({
                "status": js::to_string(&status),
                "grantedAt": reset_time(&known(&[&credit["granted_at"], &credit["grantedAt"]])),
                "expiresAt": reset_time(&known(&[&credit["expires_at"], &credit["expiresAt"]])),
            })
        })
        .collect();
    let available = finite(&known(&[&data["available_count"], &data["availableCount"]]));
    Ok(json!({"availableCount": js::number(available.max(0.0)), "credits": credits}))
}

/// What `consumeCodexRateLimitResetCredit` read from the answer.
struct Spent {
    status: u16,
    windows: f64,
    raw: Value,
}

impl Spent {
    fn ok(&self) -> bool {
        success(self.status) && (self.raw["code"] == "reset" || self.windows > 0.0)
    }

    /// `isAuthExpiredResult`
    fn login_refused(&self) -> bool {
        let raw = &self.raw;
        [&raw["message"], &raw["code"], &raw["detail"], &raw["error"]]
            .into_iter()
            .filter(|value| value.is_string() || value.is_number())
            .any(|value| expired(&js::to_string(value)))
    }

    /// `getResponseForConsumeResult`
    fn reply(&self, redeem: &str) -> Reply {
        let windows = js::number(self.windows);
        if self.ok() {
            let answer = json!({
                "code": first(&[&self.raw["code"]]),
                "reset": true,
                "windows_reset": windows,
                "redeemRequestId": redeem,
                "credit": first(&[&self.raw["credit"]]),
            });
            return (200, answer);
        }
        if success(self.status) && self.raw["code"] == "no_credit" {
            let answer = json!({
                "code": "no_credit",
                "reset": false,
                "windows_reset": windows,
                "message": "No Codex reset credits available.",
            });
            return (409, answer);
        }
        let unexpected = "Codex reset credit consume returned an unexpected response.";
        let answer = json!({
            "code": first(&[&self.raw["code"], &json!("unknown_response")]),
            "reset": false,
            "windows_reset": windows,
            "message": first(&[&self.raw["message"], &json!(unexpected)]),
        });
        (client_error_or(self.status, 502), answer)
    }
}

fn expired(message: &str) -> bool {
    let message = message.to_lowercase();
    EXPIRED.iter().any(|word| message.contains(word))
}

fn spend_codex(handle: &Handle, connection: &Value, redeem: &str) -> Result<Spent, String> {
    let mut headers = codex_headers(codex_token(connection)?);
    headers.push(("Content-Type".into(), "application/json".into()));
    let spend = Call {
        method: "POST",
        url: &usage_url("codex", "resetCreditsConsumeUrl")?,
        headers,
        body: Some(json!({"redeem_request_id": redeem})),
    };
    let failure = |error: String| format!("Failed to consume Codex reset credit: {error}");
    let (status, text) = send(handle, connection, spend).map_err(failure)?;
    let raw = if text.is_empty() {
        Value::Null
    } else {
        js::parse(&text).ok_or_else(|| failure("the answer was not JSON".into()))?
    };
    Ok(Spent {
        status,
        windows: finite(&raw["windows_reset"]),
        raw,
    })
}

fn codex_credits(database: &Database, handle: &Handle, row: &Value, method: &str) -> Reply {
    if row["provider"] != "codex" {
        let error = "Codex reset credits are only available for Codex connections.";
        return (400, json!({"error": error}));
    }
    let login = row["authType"] == "oauth";
    if !login && row["authType"] != "access_token" {
        let error = "Codex reset credits require an OAuth or access-token connection.";
        return (400, json!({"error": error}));
    }
    let mut row = row.clone();
    if login {
        row = match renewed(database, handle, &row, false) {
            Ok(row) => row,
            Err(error) => {
                let error = format!("Credential refresh failed: {error}");
                return (401, json!({"error": error}));
            }
        };
    }
    let renewable = login && js::truthy(&row["refreshToken"]);
    if method == "GET" {
        let mut credits = read_credits(handle, &row);
        if renewable && credits.as_ref().is_err_and(|error| expired(error)) {
            credits = renewed(database, handle, &row, true)
                .and_then(|fresh| read_credits(handle, &fresh));
        }
        return credits.map_or_else(failed, |credits| (200, credits));
    }
    // Made here, so a client cannot replay one; the retry below keeps it.
    let redeem = uuid_v4();
    let mut spent = match spend_codex(handle, &row, &redeem) {
        Ok(spent) => spent,
        Err(error) => return failed(error),
    };
    if renewable && spent.login_refused() {
        let retry = renewed(database, handle, &row, true).and_then(|fresh| {
            row = fresh;
            spend_codex(handle, &row, &redeem)
        });
        match retry {
            Ok(again) => spent = again,
            // The first answer was a refusal; a retry without an answer may have been spent.
            Err(error) if error.contains(MAYBE_SPENT) => return failed(error),
            Err(error) => eprintln!("[Codex Reset Credits] retry failed: {error}"),
        }
    }
    if spent.ok() {
        clear_locks(database, &row);
    }
    spent.reply(&redeem)
}

fn run(
    database: &Database,
    handle: &Handle,
    (method, path): (&str, &str),
    body: &[u8],
    logins: bool,
) -> Reply {
    let rest = path.trim_start_matches("/api/usage/");
    let Some((id, action)) = rest.split_once('/') else {
        // The original answers the same numbers as /api/usage/stats without a period.
        let stats = call(database, "getUsageStats", &[]);
        return finish(stats.map(|stats| (200, stats)), "fetch usage stats");
    };
    let row = match call(database, "getProviderConnectionById", &[json!(id)]) {
        Ok(row) if js::truthy(&row) => row,
        Ok(_) => return (404, json!({"error": "Connection not found"})),
        Err(_) => return failed("The database could not be read"),
    };
    if row["authType"] == "oauth" && !logins {
        return failed("Account logins need NR_RUST_LOGINS=1");
    }
    if action == "claude-reset" {
        claude_reset(database, handle, &row, body)
    } else {
        codex_credits(database, handle, &row, method)
    }
}

pub async fn handle(req: Request) -> Response {
    // `serve` sends the request on when this is not the standalone server.
    let logins = owns_logins(true, std::env::var("NR_RUST_LOGINS").ok().as_deref());
    answer(req, logins).await
}

pub(super) async fn answer(req: Request, logins: bool) -> Response {
    let handle = Handle::current();
    serve(req, move |database, method, uri, body| {
        run(database, &handle, (method, uri.path()), body, logins)
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::super::nr_chat_handler::nr_chat_live::tests_redirect::TARGET;
    use super::*;

    type Seen = Arc<Mutex<Vec<(String, String)>>>;

    const PROFILE: &str = "/api/oauth/profile";
    const RESET: &str = "/api/organizations/org-1/reset_rate_limits";
    const CREDITS: &str = "/backend-api/wham/rate-limit-reset-credits";
    const CONSUME: &str = "/backend-api/wham/rate-limit-reset-credits/consume";
    const LOGIN: &str = "/oauth/token";

    /// A fake provider: `replies` maps a path to its answers in order; the last one repeats.
    async fn provider(replies: Value) -> Seen {
        let seen: Seen = Arc::default();
        let log = Arc::clone(&seen);
        let app = axum::Router::new().fallback(move |req: Request| {
            let (log, replies) = (Arc::clone(&log), replies.clone());
            async move {
                let path = req.uri().path().to_owned();
                let body = axum::body::to_bytes(req.into_body(), 1 << 16).await;
                let body = String::from_utf8(body.unwrap().to_vec()).unwrap();
                let mut log = log.lock().unwrap();
                let turn = log.iter().filter(|(known, _)| *known == path).count();
                log.push((path.clone(), body));
                let answers = replies[&path].as_array().cloned().unwrap_or_default();
                let answer = answers.get(turn).or(answers.last()).cloned();
                let answer = answer.unwrap_or_else(|| json!([404, {}]));
                let status = answer[0].as_u64().unwrap() as u16;
                let status = axum::http::StatusCode::from_u16(status).unwrap();
                (status, axum::Json(answer[1].clone()))
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        *TARGET.lock().unwrap() = Some(format!("http://{address}"));
        seen
    }

    fn account(temp: &tempfile::TempDir, provider: &str) -> (Arc<Database>, String) {
        let folder = temp.path().to_string_lossy().into_owned();
        let db = Arc::new(Database::start_in(Some(folder)).unwrap());
        let row = json!({
            "provider": provider,
            "authType": "oauth",
            "isActive": true,
            "accessToken": "fake-at",
            "refreshToken": format!("fake-rt-{provider}-extra"),
            "expiresAt": "2099-01-01T00:00:00.000Z",
            // Codex renews a login without this time before its first use.
            "lastRefreshAt": js::iso_string(super::super::nr_manage::js_now()),
        });
        let row = db.call("createProviderConnection", &[row]).unwrap();
        let id = row.unwrap()["id"].as_str().unwrap().to_owned();
        let lock = json!({"modelLock_m": "2099-01-01T00:00:00.000Z", "testStatus": "unavailable"});
        let saved = db.call("updateProviderConnection", &[json!(id), lock]);
        saved.unwrap().unwrap();
        assert!(locked(&db, &id));
        (db, id)
    }

    fn locked(db: &Database, id: &str) -> bool {
        let row = db.call("getProviderConnectionById", &[json!(id)]).unwrap();
        js::truthy(&row.unwrap()["modelLock_m"])
    }

    async fn ask(db: &Arc<Database>, method: &str, path: &str, body: &str) -> (u16, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("/api/usage/{path}"))
            .body(axum::body::Body::from(body.to_owned()))
            .unwrap();
        request.extensions_mut().insert(Some(Arc::clone(db)));
        let response = answer(request, true).await;
        let status = response.status().as_u16();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await;
        (status, serde_json::from_slice(&bytes.unwrap()).unwrap())
    }

    fn sent(seen: &Seen, path: &str) -> Vec<String> {
        let seen = seen.lock().unwrap();
        let hits = seen.iter().filter(|(known, _)| known == path);
        hits.map(|(_, body)| body.clone()).collect()
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_claude_reset_is_sent_once_and_clears_the_locks_only_when_it_worked() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (db, id) = account(&temp, "claude");
        let seen = provider(json!({
            PROFILE: [[200, {"organization": {"uuid": "org-1"}}]],
            RESET: [
                [200, {"result": "refused", "reason": "cooldown"}],
                [200, {"result": "reset", "resets_left": 1}],
            ],
        }))
        .await;
        let path = format!("{id}/claude-reset");
        let (status, body) = ask(&db, "POST", &path, r#"{"grantId":"../x"}"#).await;
        assert_eq!((status, sent(&seen, RESET).len()), (500, 0), "{body}");

        let (status, body) = ask(&db, "POST", &path, r#"{"grantId":"g1"}"#).await;
        assert_eq!(status, 409, "{body}");
        assert_eq!(body["message"], "Reset not applied: cooldown");
        assert!(locked(&db, &id));

        let (status, body) = ask(&db, "POST", &path, r#"{"grantId":"g1"}"#).await;
        assert_eq!((status, &body["resetsLeft"]), (200, &json!(1)), "{body}");
        assert!(!locked(&db, &id));
        let posts = sent(&seen, RESET);
        assert_eq!(posts.len(), 2);
        let post: Value = serde_json::from_str(&posts[1]).unwrap();
        assert_eq!(post["program"], "cedar_ember");
        assert_eq!(post["grant_id"], "g1");

        assert_eq!(ask(&db, "POST", "none/claude-reset", "{}").await.0, 404);
        let wrong = format!("{id}/codex-reset-credits");
        assert_eq!(ask(&db, "POST", &wrong, "").await.0, 400);
        let (status, stats) = ask(&db, "GET", "history", "").await;
        assert_eq!((status, &stats["totalRequests"]), (200, &json!(0)));
        *TARGET.lock().unwrap() = None;
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_codex_credit_is_retried_only_after_a_refused_login_with_the_same_id() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (db, id) = account(&temp, "codex");
        let login =
            json!({"access_token": "fake-at-2", "refresh_token": "fake-rt-2", "expires_in": 86400});
        let credit = json!({"status": "available", "granted_at": 1_700_000_000});
        let seen = provider(json!({
            LOGIN: [[200, login]],
            CREDITS: [[200, {"available_count": 1, "credits": [credit]}]],
            CONSUME: [
                [401, {"detail": "Token expired"}],
                [200, {"code": "reset", "windows_reset": 2}],
                [500, {"message": "server error"}],
            ],
        }))
        .await;
        let path = format!("{id}/codex-reset-credits");
        let (status, body) = ask(&db, "GET", &path, "").await;
        assert_eq!(
            (status, &body["availableCount"]),
            (200, &json!(1)),
            "{body}"
        );
        assert_eq!(body["credits"][0]["grantedAt"], "2023-11-14T22:13:20.000Z");
        assert!(sent(&seen, CONSUME).is_empty());

        let (status, body) = ask(&db, "POST", &path, "").await;
        assert_eq!((status, &body["reset"]), (200, &json!(true)), "{body}");
        let posts = sent(&seen, CONSUME);
        assert_eq!((posts.len(), sent(&seen, LOGIN).len()), (2, 1));
        assert_eq!(posts[0], posts[1], "the retry keeps the redeem id");
        assert!(!locked(&db, &id));

        // A server error is no proof that nothing was spent: it is not sent again.
        let (status, body) = ask(&db, "POST", &path, "").await;
        assert_eq!((status, &body["reset"]), (502, &json!(false)), "{body}");
        let posts = sent(&seen, CONSUME);
        assert_eq!(posts.len(), 3);
        assert_ne!(posts[1], posts[2], "a new request has a new redeem id");
        *TARGET.lock().unwrap() = None;
        nr_db::runtime::reset();
    }

    fn spent(status: u16, raw: Value) -> Spent {
        let windows = finite(&raw["windows_reset"]);
        Spent {
            status,
            windows,
            raw,
        }
    }

    #[test]
    fn grant_ids_follow_the_original_pattern() {
        assert!(valid_grant("grant_1-a"));
        for bad in ["", "Grant", "a/b", "a b", &"a".repeat(41)] {
            assert!(!valid_grant(bad), "{bad}");
        }
    }

    #[test]
    fn codex_answers_keep_the_status_rules_of_the_original() {
        let done = spent(200, json!({"code": "reset", "windows_reset": 2}));
        let (status, body) = done.reply("id");
        assert_eq!((status, &body["windows_reset"]), (200, &json!(2)));
        assert_eq!(body["redeemRequestId"], "id");
        for (status, raw, want) in [
            (200, json!({"code": "no_credit"}), 409),
            (200, json!({}), 502),
            (429, json!({"message": "slow down"}), 429),
            (503, Value::Null, 502),
        ] {
            assert_eq!(spent(status, raw).reply("id").0, want);
        }
    }

    #[test]
    fn only_a_refused_login_allows_the_retry() {
        assert!(spent(401, json!({"detail": "Token expired"})).login_refused());
        assert!(!spent(500, json!({"message": "server error"})).login_refused());
        assert!(!spent(200, json!({"code": "no_credit"})).login_refused());
    }
}
