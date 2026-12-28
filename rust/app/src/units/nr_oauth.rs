//! The Codex browser sign-in without Node: `authorize`, `poll-status` and `stop-proxy` of
//! src/app/api/oauth/[provider]/[action]/route.js, and the callback server of
//! src/lib/oauth/utils/server.js:195-300 on the port OpenAI has registered for this client.
//!
//! Unlike the original, the PKCE verifier never leaves this process: `authorize` opens the callback
//! server itself, so there is no `start-proxy` call that carries it. Only the process that owns the
//! logins may sign in (`owns_logins`): a refresh token belongs to one process.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use nr_auth::codex_login::{account, exchange_form};
use nr_auth::oauth::{ExchangeParameters, OAuthConfig, OAuthSessions};
use nr_xlate_shared::providers_registry::provider_oauth_entry;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::db::Database;
use crate::original::{self, Original};
use crate::standalone::chat_local;

/// `CODEX_PROXY_TIMEOUT_MS`.
const CALLBACK_OPEN: Duration = Duration::from_secs(300);
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_ANSWER: usize = 1024 * 1024;
/// The state value proves which sign-in a callback belongs to; no cookie reaches the callback.
const OWNER: &str = "codex-sign-in";

enum Outcome {
    Pending,
    Exchanging,
    Done { id: Value, email: Value },
    Failed(String),
}

struct Attempt {
    outcome: Outcome,
    started: Instant,
    database: Arc<Database>,
}

#[derive(Default)]
struct Attempts {
    by_state: HashMap<String, Attempt>,
    /// When the callback server closes; `None` while it is not running.
    open_until: Option<Instant>,
}

pub(super) struct SignIn {
    config: OAuthConfig,
    port: u16,
    /// Where the code is exchanged: `config.token_url`, a fake server in tests.
    token_url: String,
    sessions: OAuthSessions,
    attempts: Mutex<Attempts>,
    wake: Notify,
}

impl SignIn {
    fn new(port: Option<u16>, token_url: Option<String>) -> Result<Arc<Self>, String> {
        let entry = provider_oauth_entry("codex");
        let registered = entry["fixedPort"].as_u64().and_then(|p| p.try_into().ok());
        let port = port.or(registered).ok_or("codex has no callback port")?;
        let path = entry["callbackPath"].as_str().unwrap_or("/callback");
        let redirect = format!("http://localhost:{port}{path}");
        let config = OAuthConfig::from_registry("codex", &entry, &redirect)?;
        Ok(Arc::new(Self {
            token_url: token_url.unwrap_or_else(|| config.token_url.clone()),
            config,
            port,
            sessions: OAuthSessions::new(),
            attempts: Mutex::default(),
            wake: Notify::new(),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Attempts> {
        self.attempts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn begin(self: &Arc<Self>, database: Arc<Database>) -> Result<Value, String> {
        self.open_callback().await?;
        let url = self.sessions.begin(&self.config, OWNER)?;
        let state = reqwest::Url::parse(&url)
            .ok()
            .and_then(|url| query(&url, "state"))
            .ok_or("the sign-in link has no state")?;
        let mut attempts = self.lock();
        attempts
            .by_state
            .retain(|_, attempt| attempt.started.elapsed() < CALLBACK_OPEN * 2);
        attempts.by_state.insert(
            state.clone(),
            Attempt {
                outcome: Outcome::Pending,
                started: Instant::now(),
                database,
            },
        );
        Ok(json!({
            "authUrl": url,
            "state": state,
            "redirectUri": self.config.redirect_uri,
            "flowType": "authorization_code_pkce",
            "fixedPort": self.port,
            "serverSide": true,
        }))
    }

    /// Opens the callback server, or keeps the running one open for five more minutes.
    async fn open_callback(self: &Arc<Self>) -> Result<(), String> {
        for _ in 0..10 {
            if self.try_open()? {
                return Ok(());
            }
            // The last sign-in's server is closing at this moment.
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(format!(
            "port {} is in use; close the program that uses it, for example another Codex or Rouster9 sign-in",
            self.port
        ))
    }

    fn try_open(self: &Arc<Self>) -> Result<bool, String> {
        let mut attempts = self.lock();
        if attempts.open_until.is_none() {
            let listener = match std::net::TcpListener::bind(("127.0.0.1", self.port)) {
                Ok(listener) => listener,
                Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => return Ok(false),
                Err(error) => return Err(error.to_string()),
            };
            let listener = listener
                .set_nonblocking(true)
                .and_then(|()| tokio::net::TcpListener::from_std(listener))
                .map_err(|error| error.to_string())?;
            let app = axum::Router::new()
                .fallback(callback)
                .with_state(Arc::clone(self));
            let closing = Arc::clone(self);
            tokio::spawn(async move {
                let server = axum::serve(listener, app)
                    .with_graceful_shutdown(async move { closing.wait_until_closed().await });
                if let Err(error) = server.await {
                    eprintln!("[OAUTH] codex callback server: {error}");
                }
            });
        }
        attempts.open_until = Some(Instant::now() + CALLBACK_OPEN);
        Ok(true)
    }

    async fn wait_until_closed(&self) {
        loop {
            let until = {
                let mut attempts = self.lock();
                match attempts.open_until {
                    Some(until) if until > Instant::now() => until,
                    _ => {
                        attempts.open_until = None;
                        return;
                    }
                }
            };
            tokio::select! {
                () = tokio::time::sleep_until(until) => {}
                () = self.wake.notified() => {}
            }
        }
    }

    /// Takes a waiting sign-in: a second callback with the same state finds nothing.
    fn claim(&self, state: &str) -> Option<Arc<Database>> {
        let mut attempts = self.lock();
        let attempt = attempts.by_state.get_mut(state)?;
        if !matches!(attempt.outcome, Outcome::Pending) {
            return None;
        }
        attempt.outcome = Outcome::Exchanging;
        Some(Arc::clone(&attempt.database))
    }

    fn finish(&self, state: &str, outcome: Outcome) {
        let mut attempts = self.lock();
        if let Some(attempt) = attempts.by_state.get_mut(state) {
            attempt.outcome = outcome;
        }
        let waiting = attempts
            .by_state
            .values()
            .any(|attempt| matches!(attempt.outcome, Outcome::Pending | Outcome::Exchanging));
        if !waiting && attempts.open_until.is_some() {
            attempts.open_until = Some(Instant::now());
            self.wake.notify_one();
        }
    }

    /// The status the page polls; a finished sign-in is reported once, as in the original.
    fn poll(&self, state: &str) -> Value {
        let mut attempts = self.lock();
        let (status, finished) = match attempts.by_state.get(state).map(|a| &a.outcome) {
            None => (json!({"status": "unknown"}), false),
            Some(Outcome::Pending | Outcome::Exchanging) => (json!({"status": "pending"}), false),
            Some(Outcome::Done { id, email }) => (
                json!({"status": "done", "connectionId": id, "email": email}),
                true,
            ),
            Some(Outcome::Failed(error)) => (json!({"status": "error", "error": error}), true),
        };
        if finished {
            attempts.by_state.remove(state);
        }
        status
    }

    fn stop(&self) {
        let mut attempts = self.lock();
        attempts
            .by_state
            .retain(|_, attempt| !matches!(attempt.outcome, Outcome::Pending));
        if attempts.open_until.is_some() {
            attempts.open_until = Some(Instant::now());
            self.wake.notify_one();
        }
    }

    /// Exchanges the code and saves the account. Returns its id and email.
    async fn save_account(
        &self,
        database: Arc<Database>,
        state: &str,
        code: &str,
    ) -> Result<(Value, Value), String> {
        let parameters = self.sessions.complete(&self.config, OWNER, state, code)?;
        let tokens = self.exchange(&parameters).await?;
        let row = account(&tokens, now_ms(), nr_db::js::iso_string)?;
        let saved = tokio::task::spawn_blocking(move || {
            match database.call("createProviderConnection", &[row]) {
                Some(Ok(saved)) => Ok(saved),
                _ => Err("the account could not be saved".to_owned()),
            }
        })
        .await
        .map_err(|_| "the account could not be saved")??;
        Ok((saved["id"].clone(), saved["email"].clone()))
    }

    /// codex.js:25-47. Redirects are not followed: the request carries the code and its verifier.
    async fn exchange(&self, parameters: &ExchangeParameters) -> Result<Value, String> {
        const FAILED: &str = "the OpenAI login server could not be reached";
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(EXCHANGE_TIMEOUT);
        let client = crate::outbound::through(client)?;
        let client = client.build().map_err(|_| FAILED)?;
        let mut answer = client
            .post(&self.token_url)
            .header("content-type", "application/x-www-form-urlencoded")
            .header("accept", "application/json")
            .body(exchange_form(parameters))
            .send()
            .await
            .map_err(|_| FAILED)?;
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(|_| FAILED)? {
            if body.len() + chunk.len() > MAX_ANSWER {
                return Err("the login server sent too much data".into());
            }
            body.extend_from_slice(&chunk);
        }
        let parsed: Option<Value> = serde_json::from_slice(&body).ok();
        if answer.status().is_success() {
            return parsed.ok_or_else(|| "the login server did not answer with JSON".to_owned());
        }
        // Only a plain error code is repeated: the rest of the answer may hold secrets.
        let parsed = parsed.unwrap_or(Value::Null);
        let code = parsed["error"]
            .as_str()
            .or_else(|| parsed["error"]["code"].as_str());
        let code =
            code.filter(|c| c.len() < 64 && c.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
        Err(format!(
            "Token exchange failed: {} {}",
            answer.status().as_u16(),
            code.unwrap_or("")
        ))
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as i64)
}

fn query(url: &reqwest::Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

/// `isLoopbackOrigin`: the redirect is a navigation without an Origin; another site's script is not.
fn foreign_origin(req: &Request) -> bool {
    let Some(origin) = req.headers().get(header::ORIGIN) else {
        return false;
    };
    let url = origin
        .to_str()
        .ok()
        .and_then(|o| reqwest::Url::parse(o).ok());
    !url.is_some_and(|url| {
        url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
    })
}

/// The page OpenAI sends the browser back to.
async fn callback(State(sign_in): State<Arc<SignIn>>, req: Request) -> Response {
    if !["/callback", "/auth/callback"].contains(&req.uri().path()) {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    if foreign_origin(&req) {
        return (StatusCode::FORBIDDEN, "Forbidden").into_response();
    }
    let url = reqwest::Url::parse(&format!("http://localhost{}", req.uri())).ok();
    let read = |name: &str| url.as_ref().and_then(|url| query(url, name));
    let state = read("state").unwrap_or_default();
    let Some(database) = sign_in.claim(&state) else {
        let message = "This sign-in expired or was already used. Start it again.";
        return page(StatusCode::BAD_REQUEST, false, message);
    };
    let refused = read("error").map(|error| read("error_description").unwrap_or(error));
    let code = read("code").filter(|code| !code.is_empty());
    // On its own task: closing the browser tab must not lose a login that was already issued.
    let task = tokio::spawn(async move {
        let result = match (refused, code) {
            (Some(error), _) => Err(error),
            (None, None) => Err("No authorization code received".to_owned()),
            (None, Some(code)) => sign_in.save_account(database, &state, &code).await,
        };
        let error = result.as_ref().err().cloned();
        sign_in.finish(
            &state,
            match result {
                Ok((id, email)) => Outcome::Done { id, email },
                Err(error) => Outcome::Failed(error),
            },
        );
        error
    });
    match task.await {
        Ok(None) => page(StatusCode::OK, true, "You can close this window."),
        Ok(Some(error)) => page(StatusCode::OK, false, &error),
        Err(_) => page(StatusCode::OK, false, "Internal error"),
    }
}

fn page(status: StatusCode, success: bool, message: &str) -> Response {
    let mut safe = String::new();
    for c in message.chars().take(500) {
        match c {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '"' => safe.push_str("&quot;"),
            '\'' => safe.push_str("&#39;"),
            c => safe.push(c),
        }
    }
    let title = if success {
        "Authentication Successful"
    } else {
        "Authentication Failed"
    };
    let html = format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>{title}</title></head>\
         <body style=\"font-family:system-ui;text-align:center;padding:4rem\">\
         <h1>{title}</h1><p>{safe}</p></body></html>"
    );
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'",
        ),
        // The address of this page holds the authorization code.
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    (status, headers, html).into_response()
}

fn answer(status: StatusCode, body: &Value) -> Response {
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    (status, headers, Body::from(body.to_string())).into_response()
}

fn refuse(status: StatusCode, message: &str) -> Response {
    answer(status, &json!({"error": message}))
}

pub async fn handle(route: &str, _params: HashMap<String, String>, req: Request) -> Response {
    static SIGN_IN: OnceLock<Result<Arc<SignIn>, String>> = OnceLock::new();
    let original = req.extensions().get::<Original>().cloned();
    let standalone = original.as_ref().is_some_and(Original::is_standalone);
    if let Some(original) = original.filter(|_| !standalone) {
        return original::proxy(State(original), req).await;
    }
    let switch = std::env::var("NR_RUST_LOGINS").ok();
    if !standalone || switch.as_deref() != Some("1") {
        let message = "Rust does not own the account logins: start it with NR_RUST_LOGINS=1, and only when no Node 9router uses a copy of this data folder";
        return refuse(StatusCode::CONFLICT, message);
    }
    match SIGN_IN.get_or_init(|| SignIn::new(None, None)) {
        Ok(sign_in) => serve(route, sign_in, req).await,
        Err(error) => refuse(StatusCode::INTERNAL_SERVER_ERROR, error),
    }
}

/// The standalone guard has already asked for the dashboard login. The browser must also run on
/// this machine, because OpenAI sends it back to `localhost`.
async fn serve(route: &str, sign_in: &Arc<SignIn>, req: Request) -> Response {
    if !chat_local(&req) {
        return refuse(
            StatusCode::FORBIDDEN,
            "Sign in on the computer that runs Rouster9",
        );
    }
    match route {
        "GET /api/oauth/codex/authorize" => {
            let database = req.extensions().get::<Option<Arc<Database>>>();
            let Some(database) = database.cloned().flatten() else {
                return refuse(StatusCode::SERVICE_UNAVAILABLE, "Database unavailable");
            };
            match sign_in.begin(database).await {
                Ok(started) => answer(StatusCode::OK, &started),
                Err(error) => refuse(StatusCode::INTERNAL_SERVER_ERROR, &error),
            }
        }
        "GET /api/oauth/codex/poll-status" => {
            let url = reqwest::Url::parse(&format!("http://localhost{}", req.uri())).ok();
            match url.and_then(|url| query(&url, "state")) {
                Some(state) => answer(StatusCode::OK, &sign_in.poll(&state)),
                None => refuse(StatusCode::BAD_REQUEST, "Missing state"),
            }
        }
        _ => {
            sign_in.stop();
            answer(StatusCode::OK, &json!({"success": true}))
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    type Seen = Arc<Mutex<Vec<String>>>;

    /// A fake login server: every exchange gets `status` and `body`.
    async fn login_server(status: u16, body: Value) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let log = Arc::clone(&seen);
        let app = axum::Router::new().fallback(move |form: String| {
            log.lock().unwrap().push(form);
            let answer = (StatusCode::from_u16(status).unwrap(), axum::Json(body));
            async move { answer }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/oauth/token", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, seen)
    }

    fn sign_in(token_url: String) -> Arc<SignIn> {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        SignIn::new(Some(port), Some(token_url)).unwrap()
    }

    pub fn fresh_login() -> Value {
        json!({"access_token": "signed-in-at", "refresh_token": "signed-in-rt", "expires_in": 3600})
    }

    async fn call(
        sign_in: &Arc<SignIn>,
        database: &Arc<Database>,
        action: &str,
        ip: &str,
    ) -> (u16, Value) {
        let path = format!("/api/oauth/codex/{action}");
        let mut request = Request::builder()
            .uri(&path)
            .header("host", "localhost")
            .body(Body::empty())
            .unwrap();
        request.extensions_mut().insert(crate::peer::PeerContext {
            tcp_peer: format!("{ip}:5000").parse().unwrap(),
            effective_client_ip: ip.to_owned(),
            via_proxy: false,
        });
        request.extensions_mut().insert(Some(Arc::clone(database)));
        let route = format!("GET {}", path.split('?').next().unwrap());
        let response = serve(&route, sign_in, request).await;
        let status = response.status().as_u16();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX);
        (
            status,
            serde_json::from_slice(&body.await.unwrap()).unwrap(),
        )
    }

    async fn browser(sign_in: &SignIn, query: &str, origin: Option<&str>) -> (u16, String) {
        let url = format!("http://127.0.0.1:{}/auth/callback?{query}", sign_in.port);
        let mut request = reqwest::Client::new().get(url);
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        let response = request.send().await.unwrap();
        (response.status().as_u16(), response.text().await.unwrap())
    }

    /// A whole sign-in against a fake login server; the saved account's id.
    pub async fn connect(database: &Arc<Database>) -> String {
        let (token_url, _) = login_server(200, fresh_login()).await;
        let sign_in = sign_in(token_url);
        let (_, started) = call(&sign_in, database, "authorize", "127.0.0.1").await;
        let state = started["state"].as_str().unwrap();
        let (_, html) = browser(&sign_in, &format!("code=c&state={state}"), None).await;
        assert!(html.contains("Successful"), "{html}");
        let poll = format!("poll-status?state={state}");
        let (_, done) = call(&sign_in, database, &poll, "127.0.0.1").await;
        done["connectionId"].as_str().unwrap().to_owned()
    }

    fn database(temp: &tempfile::TempDir) -> Arc<Database> {
        Arc::new(Database::start_in(Some(temp.path().to_string_lossy().into_owned())).unwrap())
    }

    fn accounts(database: &Database) -> Vec<Value> {
        let rows = database.call("getProviderConnections", &[json!({"provider": "codex"})]);
        rows.unwrap().unwrap().as_array().unwrap().clone()
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_browser_sign_in_saves_one_account_and_closes_the_port() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let db = database(&temp);
        let (token_url, seen) = login_server(200, fresh_login()).await;
        let sign_in = sign_in(token_url);
        assert_eq!(call(&sign_in, &db, "authorize", "203.0.113.7").await.0, 403);

        let (status, started) = call(&sign_in, &db, "authorize", "127.0.0.1").await;
        assert_eq!(status, 200);
        assert!(!started.to_string().to_lowercase().contains("verifier"));
        let state = started["state"].as_str().unwrap();
        let poll = format!("poll-status?state={state}");
        let pending = call(&sign_in, &db, &poll, "127.0.0.1").await.1;
        assert_eq!(pending, json!({"status": "pending"}));

        // Neither a wrong state nor another site's script uses up the sign-in.
        assert_eq!(browser(&sign_in, "code=c&state=wrong", None).await.0, 400);
        let good = format!("code=the-code&state={state}");
        let foreign = browser(&sign_in, &good, Some("https://evil.example")).await;
        assert_eq!(foreign.0, 403);
        assert!(seen.lock().unwrap().is_empty());

        // The browser may load the page twice; the code is sent once.
        let (one, two) = tokio::join!(
            browser(&sign_in, &good, None),
            browser(&sign_in, &good, None)
        );
        let good_pages = [&one, &two]
            .iter()
            .filter(|p| p.1.contains("Successful"))
            .count();
        assert_eq!(good_pages, 1, "{one:?} {two:?}");
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 1);
            assert!(seen[0].contains("code=the-code"), "{}", seen[0]);
        }

        let rows = accounts(&db);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["accessToken"], "signed-in-at");
        assert_eq!(rows[0]["refreshToken"], "signed-in-rt");
        assert_eq!(rows[0]["authType"], "oauth");
        let done = call(&sign_in, &db, &poll, "127.0.0.1").await.1;
        assert_eq!(done["status"], "done");
        assert_eq!(done["connectionId"], rows[0]["id"]);
        assert!(!done.to_string().contains("signed-in"), "{done}");
        let again = call(&sign_in, &db, &poll, "127.0.0.1").await.1;
        assert_eq!(again["status"], "unknown");

        // The port is free again, and a new sign-in can open it at once.
        let next = call(&sign_in, &db, "authorize", "127.0.0.1").await;
        assert_eq!(next.0, 200, "{}", next.1);
        assert_eq!(call(&sign_in, &db, "stop-proxy", "127.0.0.1").await.0, 200);
        tokio::time::sleep(Duration::from_millis(300)).await;
        std::net::TcpListener::bind(("127.0.0.1", sign_in.port)).expect("the port is closed");
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_sign_in_saves_nothing_and_repeats_no_secret() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let db = database(&temp);
        let refusal = json!({"error": "invalid_grant", "error_description": "secret-detail"});
        for (status, body, query, expected) in [
            (400, refusal, "code=c", "invalid_grant"),
            (200, json!({}), "code=c", "no access token"),
            (200, fresh_login(), "", "No authorization code"),
            (
                200,
                fresh_login(),
                "error=x&error_description=%3Cb%3Eno",
                "&lt;b&gt;no",
            ),
        ] {
            let (token_url, _) = login_server(status, body).await;
            let sign_in = sign_in(token_url);
            let (_, started) = call(&sign_in, &db, "authorize", "127.0.0.1").await;
            let state = started["state"].as_str().unwrap();
            let (_, html) = browser(&sign_in, &format!("{query}&state={state}"), None).await;
            assert!(html.contains("Failed") && html.contains(expected), "{html}");
            assert!(!html.contains("secret-detail"), "{html}");
            let poll = format!("poll-status?state={state}");
            let failed = call(&sign_in, &db, &poll, "127.0.0.1").await.1;
            assert_eq!(failed["status"], "error");
        }
        assert!(accounts(&db).is_empty());
        // Another program holds the port: said clearly, nothing hangs.
        let busy = sign_in("http://127.0.0.1:9/".to_owned());
        let _holder = std::net::TcpListener::bind(("127.0.0.1", busy.port)).unwrap();
        let (status, body) = call(&busy, &db, "authorize", "127.0.0.1").await;
        assert_eq!(status, 500);
        assert!(body["error"].as_str().unwrap().contains("in use"), "{body}");
        nr_db::runtime::reset();
    }
}
