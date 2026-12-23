//! Backup, proxy test and tunnel status: src/app/api/{settings/database,settings/proxy-test,
//! tunnel/status}/route.js. Standalone only, behind the dashboard login.
//! Proof: rust/testkit/dashboard-diff.mjs and proxy-check.mjs.
//!
//! Stricter than the original: nothing replaces the password (there, any value of the CLI token
//! header does), an import that is no backup is refused instead of emptying the database, and
//! what the database held before an import is kept in `before-import.json`.
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::response::Response;
use nr_auth::dashboard_session::verify_password;
use nr_db::js;
use serde_json::{Value, json};
use tokio::runtime::Handle;

use super::nr_manage::{Answer, Refusal, bad, call, finish, missing, object, serve_up_to};
use super::{nr_cli_tools, nr_probe};
use crate::db::Database;
use crate::outbound;

const MAX_BACKUP: usize = 64 * 1024 * 1024;
const TEST_URL: &str = "https://google.com/";

struct Context<'a> {
    database: &'a Database,
    handle: &'a Handle,
    local: bool,
    password: &'a str,
}

fn prove(context: &Context<'_>, password: &str) -> Result<(), Refusal> {
    let settings = call(context.database, "getSettings", &[])?;
    let initial = std::env::var("INITIAL_PASSWORD").ok();
    let hash = settings["password"].as_str();
    match verify_password(Some(password), hash, initial.as_deref()) {
        Ok(true) => Ok(()),
        _ => Err(Refusal::Status(401, "Invalid password".into())),
    }
}

fn export(context: &Context<'_>) -> Answer {
    prove(context, context.password)?;
    Ok((200, call(context.database, "exportDb", &[])?))
}

fn import(context: &Context<'_>, body: &[u8]) -> Answer {
    let mut payload = object(body).map_err(|_| bad("The file is not JSON"))?;
    let password = payload["password"].as_str().unwrap_or_default().to_owned();
    prove(context, &password)?;
    js::delete(&mut payload, "password");
    if !payload["settings"].is_object() || !payload["providerConnections"].is_array() {
        return Err(bad("Invalid database payload"));
    }
    let before = call(context.database, "exportDb", &[])?;
    let copy = std::path::Path::new(&context.database.data_dir()).join("before-import.json");
    nr_cli_tools::write(&copy, &js::stringify(&before))?;
    match context.database.call("importDb", &[payload]) {
        Some(Ok(_)) => {}
        Some(Err(error)) => return Err(bad(error.message())),
        None => return Err(Refusal::Failed),
    }
    match call(context.database, "getSettings", &[]) {
        Ok(settings) => outbound::apply(&settings),
        Err(_) => outbound::block(),
    }
    nr_chat_handler::combo::reset_rotations();
    Ok((200, json!({"success": true})))
}

/// `testProxyUrl`: one `HEAD` request over the proxy.
fn test_proxy(context: &Context<'_>, body: &[u8]) -> Answer {
    let body = object(body)?;
    let text = |name: &str| js::trim(body[name].as_str().unwrap_or_default());
    let fail = |status: u16, error: &str| Ok((status, json!({"ok": false, "error": error})));
    if text("proxyUrl").is_empty() {
        return fail(400, "proxyUrl is required");
    }
    let proxy = match outbound::proxy_url(text("proxyUrl")) {
        Ok(proxy) => proxy,
        Err(error) => return fail(400, &error),
    };
    let target = Some(text("testUrl"))
        .filter(|url| !url.is_empty())
        .unwrap_or(TEST_URL);
    let url = reqwest::Url::parse(target).ok();
    let Some(url) = url.filter(|url| ["http", "https"].contains(&url.scheme())) else {
        return fail(400, "The test URL must start with http:// or https://");
    };
    if !context.local && !(nr_probe::is_public(&proxy) && nr_probe::is_public(&url)) {
        return fail(400, "URL not allowed");
    }
    let limit = js::to_number(&body["timeoutMs"]);
    let limit = if limit > 0.0 {
        limit.min(30_000.0)
    } else {
        8_000.0
    };
    let client = outbound::over(reqwest::Client::builder(), proxy, "");
    let client = client.and_then(|client| {
        let client = client.timeout(Duration::from_millis(limit as u64)).build();
        client.map_err(|_| "the proxy URL cannot be used".to_owned())
    });
    let client = match client {
        Ok(client) => client,
        Err(error) => return fail(400, &error),
    };
    let start = Instant::now();
    let request = client.head(url).header("User-Agent", "9Router").send();
    let status = match context.handle.block_on(request) {
        Ok(answer) => answer.status(),
        Err(error) if error.is_timeout() => return fail(500, "Proxy test timed out"),
        Err(error) if error.is_connect() => {
            return fail(
                500,
                "The proxy could not be reached, or it refused the connection",
            );
        }
        Err(_) => return fail(500, "The request over the proxy failed"),
    };
    if !status.is_success() {
        return fail(status.as_u16(), "Proxy test failed");
    }
    let answer = json!({
        "ok": true, "status": status.as_u16(),
        "statusText": status.canonical_reason().unwrap_or_default(), "url": target,
        "elapsedMs": start.elapsed().as_millis() as u64,
    });
    Ok((200, answer))
}

/// This server runs no tunnel, so none is on, whatever an imported setting says.
fn tunnel_status() -> Answer {
    let answer = json!({
        "tunnel": {
            "enabled": false, "settingsEnabled": false, "tunnelUrl": "", "shortId": "",
            "publicUrl": "", "running": false,
        },
        "tailscale": {
            "enabled": false, "settingsEnabled": false, "tunnelUrl": "", "running": false,
            "loggedIn": false,
        },
        "download": {"downloading": false, "progress": 0},
    });
    Ok((200, answer))
}

pub async fn handle(req: Request) -> Response {
    let password = req.headers().get("x-9r-password");
    let password = password.and_then(|value| value.to_str().ok());
    let password = password.unwrap_or_default().to_owned();
    let local = crate::standalone::chat_local(&req);
    let handle = Handle::current();
    serve_up_to(req, MAX_BACKUP, move |database, method, uri, body| {
        let context = Context {
            database,
            handle: &handle,
            local,
            password: &password,
        };
        let (answer, failure): (Answer, _) = match (method, uri.path()) {
            ("GET", "/api/settings/database") => (export(&context), "export database"),
            ("POST", "/api/settings/database") => (import(&context, body), "import database"),
            ("POST", "/api/settings/proxy-test") => (test_proxy(&context, body), "test the proxy"),
            ("GET", "/api/tunnel/status") => (tunnel_status(), ""),
            _ => (Err(missing("Not found")), ""),
        };
        finish(answer, failure)
    })
    .await
}
