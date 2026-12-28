//! Authorized Claude browser OAuth. The dashboard handles the loopback callback;
//! the PKCE verifier stays in this process. No Claude chat admission is implied.
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::body::to_bytes;
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use nr_auth::oauth::{ExchangeParameters, OAuthConfig, OAuthSessions};
use nr_xlate_shared::providers_registry::provider_oauth_entry;
use serde_json::{Value, json};

use crate::{db::Database, guard_inputs, standalone::chat_local};

const LIMIT: usize = 1024 * 1024;
static SESSIONS: OnceLock<OAuthSessions> = OnceLock::new();

fn config(port: u16, client_id: String) -> Result<OAuthConfig, String> {
    let entry = provider_oauth_entry("claude");
    let scopes = entry["scopes"]
        .as_array()
        .ok_or("Claude scopes unavailable")?;
    let scopes = scopes
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or("Invalid scope"));
    Ok(OAuthConfig {
        provider: "claude".into(),
        client_id,
        authorization_url: entry["authorizeUrl"]
            .as_str()
            .ok_or("Missing authorization URL")?
            .into(),
        token_url: entry["tokenUrl"]
            .as_str()
            .ok_or("Missing token URL")?
            .into(),
        redirect_uri: format!("http://localhost:{port}/callback"),
        scopes: scopes.collect::<Result<Vec<_>, _>>()?,
        extra_params: vec![("code".into(), "true".into())],
    })
}

fn reply(status: StatusCode, value: Value) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        value.to_string(),
    )
        .into_response()
}
fn fail(status: StatusCode, message: &str) -> Response {
    reply(status, json!({"error": message}))
}
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}
fn session(req: &Request, database: &Database) -> Option<String> {
    let cookies = guard_inputs::parse_cookies(req.headers().get(header::COOKIE)?.to_str().ok()?);
    let token = cookies.get("auth_token")?;
    let secret = guard_inputs::jwt_secret(&database.data_dir())?;
    let claims = nr_auth::dashboard_session::get_dashboard_auth_session(
        &secret,
        Some(token),
        (now_ms() / 1000) as u64,
    )?;
    (claims.values.get("authenticated") == Some(&Value::Bool(true))).then(|| token.clone())
}

fn split_code<'a>(code: &'a str, state: &str) -> Option<&'a str> {
    let code = match code.split_once('#') {
        Some((code, embedded)) if embedded == state => code,
        Some(_) => return None,
        None => code,
    };
    (!code.is_empty() && !state.is_empty()).then_some(code)
}

async fn exchange(url: &str, p: &ExchangeParameters, state: &str) -> Result<Value, String> {
    let client = crate::outbound::through(
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30)),
    )?
    .build()
    .map_err(|_| "Claude exchange unavailable")?;
    let payload = json!({"code":p.code,"state":state,"grant_type":"authorization_code","client_id":p.client_id,"redirect_uri":p.redirect_uri,"code_verifier":p.code_verifier});
    let mut response = client
        .post(url)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json")
        .body(payload.to_string())
        .send()
        .await
        .map_err(|_| "Claude exchange unavailable")?;
    if !response.status().is_success() {
        return Err(format!(
            "Claude token exchange failed ({})",
            response.status().as_u16()
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Claude exchange unavailable")?
    {
        if bytes.len() + chunk.len() > LIMIT {
            return Err("Claude token response too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Claude token server returned invalid JSON".into())
}

fn token_row(tokens: &Value) -> Option<Value> {
    let access = tokens["access_token"].as_str().filter(|s| !s.is_empty())?;
    let refresh = tokens["refresh_token"].as_str().filter(|s| !s.is_empty())?;
    let seconds = tokens["expires_in"]
        .as_i64()
        .filter(|s| *s > 0 && *s <= 365 * 86400)?;
    let mut row = json!({"accessToken":access,"refreshToken":refresh,"expiresIn":seconds,"expiresAt":nr_db::js::iso_string(now_ms()+seconds*1000),"testStatus":"active"});
    if let Some(scope) = tokens["scope"].as_str() {
        row["scope"] = json!(scope);
    }
    Some(row)
}
fn save(database: &Database, mut row: Value, reconnect: Option<&str>) -> Option<Value> {
    let saved = if let Some(id) = reconnect {
        let existing = database
            .call("getProviderConnectionById", &[json!(id)])?
            .ok()?;
        if existing["provider"] != "claude" || existing["authType"] != "oauth" {
            return None;
        }
        database
            .call("updateProviderConnection", &[json!(id), row])?
            .ok()?
    } else {
        row["provider"] = json!("claude");
        row["authType"] = json!("oauth");
        database.call("createProviderConnection", &[row])?.ok()?
    };
    saved["id"].as_str()?;
    Some(
        json!({"success":true,"connection":{"id":saved["id"],"provider":"claude","email":saved["email"],"displayName":saved["displayName"]}}),
    )
}

pub async fn handle(req: Request) -> Response {
    if std::env::var("NR_RUST_LOGINS").as_deref() != Ok("1") {
        return fail(
            StatusCode::CONFLICT,
            "Claude login requires NR_RUST_LOGINS=1 and exclusive ownership of the data folder",
        );
    }
    if !chat_local(&req) {
        return fail(
            StatusCode::FORBIDDEN,
            "Sign in on the computer running Rouster9",
        );
    }
    let Some(database) = req
        .extensions()
        .get::<Option<Arc<Database>>>()
        .cloned()
        .flatten()
    else {
        return fail(StatusCode::SERVICE_UNAVAILABLE, "Database unavailable");
    };
    let Some(owner) = session(&req, &database) else {
        return fail(StatusCode::UNAUTHORIZED, "Dashboard login required");
    };
    let entry = provider_oauth_entry("claude");
    let Some(client_id) = std::env::var("NR_CLAUDE_OAUTH_CLIENT_ID")
        .ok()
        .filter(|id| !id.trim().is_empty())
        .or_else(|| entry["clientId"].as_str().map(str::to_owned))
    else {
        return fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "Claude OAuth client ID unavailable",
        );
    };
    let port = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .filter(|p| *p != 0)
        .unwrap_or(20128);
    let Ok(config) = config(port, client_id) else {
        return fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "Claude OAuth configuration unavailable",
        );
    };
    let sessions = SESSIONS.get_or_init(OAuthSessions::new);
    if req.method() == axum::http::Method::GET {
        let Ok(url) = sessions.begin(&config, &owner) else {
            return fail(StatusCode::BAD_REQUEST, "Could not start Claude login");
        };
        let state = reqwest::Url::parse(&url).ok().and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k == "state")
                .map(|(_, v)| v.into_owned())
        });
        return reply(
            StatusCode::OK,
            json!({"authUrl":url,"state":state,"redirectUri":config.redirect_uri,"flowType":"authorization_code_pkce"}),
        );
    }
    let Ok(bytes) = to_bytes(req.into_body(), 64 * 1024).await else {
        return fail(StatusCode::BAD_REQUEST, "Invalid request");
    };
    let Ok(input) = serde_json::from_slice::<Value>(&bytes) else {
        return fail(StatusCode::BAD_REQUEST, "Invalid request");
    };
    let (Some(state), Some(code)) = (input["state"].as_str(), input["code"].as_str()) else {
        return fail(StatusCode::BAD_REQUEST, "Missing code or state");
    };
    let Some(code) = split_code(code, state) else {
        return fail(StatusCode::BAD_REQUEST, "Invalid OAuth code or state");
    };
    if input["redirectUri"].as_str() != Some(config.redirect_uri.as_str()) {
        return fail(StatusCode::BAD_REQUEST, "Invalid redirect URI");
    }
    let Ok(parameters) = sessions.complete(&config, &owner, state, code) else {
        return fail(StatusCode::BAD_REQUEST, "Invalid or expired OAuth state");
    };
    let reconnect = input["reconnectConnectionId"].as_str().map(str::to_owned);
    let state = state.to_owned();
    let task = tokio::spawn(async move {
        let tokens = exchange(&config.token_url, &parameters, &state).await?;
        let row = token_row(&tokens).ok_or("Invalid Claude token response")?;
        tokio::task::spawn_blocking(move || save(&database, row, reconnect.as_deref()))
            .await
            .map_err(|_| "Could not save Claude connection")?
            .ok_or_else(|| "Could not save Claude connection".to_owned())
    });
    match task.await {
        Ok(Ok(saved)) => reply(StatusCode::OK, saved),
        Ok(Err(error)) => fail(StatusCode::BAD_GATEWAY, &error),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "Claude login failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_config_and_pkce() {
        let config = config(20128, "authorized-test-client".into()).unwrap();
        let sessions = OAuthSessions::new();
        let url = sessions.begin(&config, "test-session").unwrap();
        let url = reqwest::Url::parse(&url).unwrap();
        let state = url
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        assert!(url.query_pairs().any(|(k, v)| k == "code" && v == "true"));
        assert!(
            sessions
                .complete(&config, "test-session", &state, "fake-code")
                .is_ok()
        );
        assert!(
            sessions
                .complete(&config, "test-session", &state, "fake-code")
                .is_err()
        );
    }
    #[test]
    fn state_and_token_validation() {
        assert_eq!(split_code("code#one", "two"), None);
        assert_eq!(split_code("code#one", "one"), Some("code"));
        assert!(token_row(&json!({"access_token":"fake"})).is_none());
        assert!(
            token_row(
                &json!({"access_token":"fake","refresh_token":"fake-refresh","expires_in":3600})
            )
            .is_some()
        );
    }
    #[tokio::test]
    async fn mock_exchange() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().fallback(|body: String| async move {
            let value: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(value["state"], "fake-state");
            assert_eq!(value["code_verifier"], "fake-verifier");
            axum::Json(
                json!({"access_token":"fake","refresh_token":"fake-refresh","expires_in":3600}),
            )
        });
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let p = ExchangeParameters {
            token_url: url.clone(),
            client_id: "fake-client".into(),
            code: "fake-code".into(),
            redirect_uri: "http://localhost:20128/callback".into(),
            code_verifier: "fake-verifier".into(),
        };
        let answer = exchange(&url, &p, "fake-state").await.unwrap();
        assert!(token_row(&answer).is_some());
        server.abort();
    }
}
