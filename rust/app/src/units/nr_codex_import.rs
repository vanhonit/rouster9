//! `POST /api/oauth/codex/{import-token,bulk-import}`
//! (src/app/api/oauth/codex/{import-token,bulk-import}/route.js). Standalone only, behind the
//! dashboard login.
//!
//! The claims of a token are read without a signature check, as in the original: they are labels
//! of the account, never a permission. No answer, log line or error repeats a token.
use axum::extract::Request;
use axum::response::Response;
use nr_auth::codex_login::jwt_payload;
use nr_db::js;
use serde_json::{Map, Value, json};

use super::nr_chat_handler::owns_logins;
use super::nr_manage::{Answer, Refusal, bad, call, finish, js_now, object, serve_up_to};
use super::nr_quota::first;
use crate::db::Database;

const MAX_IMPORT: usize = 4 * 1024 * 1024;
const OPENAI_AUTH: &str = "https://api.openai.com/auth";
const OPENAI_PROFILE: &str = "https://api.openai.com/profile";
/// The caller never chooses these.
const SERVER_FIELDS: [&str; 5] = ["id", "provider", "authType", "createdAt", "updatedAt"];

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

/// A ChatGPT access token without a refresh token.
fn import_token(database: &Database, body: &[u8]) -> Answer {
    let body = object(body)?;
    let token = text(&body, "accessToken").trim();
    if token.is_empty() {
        return Err(bad("Access token is required"));
    }
    let claims = jwt_payload(&json!(token));
    let auth = &claims[OPENAI_AUTH];
    let email = first(&[
        &claims[OPENAI_PROFILE]["email"],
        &claims["email"],
        &claims["preferred_username"],
    ]);
    let mut specific = Map::from_iter([("authMethod".to_owned(), json!("access_token"))]);
    // Without an email the original also reads the plain claim names.
    let plain = |name: &str| {
        if email.is_null() {
            claims[name].clone()
        } else {
            Value::Null
        }
    };
    for (name, value) in [
        (
            "chatgptAccountId",
            first(&[&auth["chatgpt_account_id"], &plain("account_id")]),
        ),
        (
            "chatgptPlanType",
            first(&[&auth["chatgpt_plan_type"], &plain("plan_type")]),
        ),
        ("jwtExp", first(&[&claims["exp"]])),
    ] {
        if !value.is_null() {
            specific.insert(name.to_owned(), value);
        }
    }
    let name = first(&[&body["name"], &email, &json!("ChatGPT Access Token")]);
    let row = json!({
        "provider": "codex",
        "authType": "access_token",
        "accessToken": token,
        "name": name,
        "email": email,
        "providerSpecificData": specific,
        "testStatus": "active",
    });
    let saved = call(database, "createProviderConnection", &[row])?;
    let connection = json!({
        "id": saved["id"],
        "provider": saved["provider"],
        "email": saved["email"],
        "name": saved["name"],
        "workspace": specific.get("chatgptAccountId"),
        "plan": specific.get("chatgptPlanType"),
    });
    Ok((200, json!({"success": true, "connection": connection})))
}

/// The row one item of a bulk import becomes.
fn account_row(raw: &Value, now: i64) -> Result<Value, &'static str> {
    let mut item = raw.as_object().cloned().ok_or("Item is not an object")?;
    for field in SERVER_FIELDS {
        item.shift_remove(field);
    }
    let has = |item: &Map<String, Value>, name: &str| item.get(name).is_some_and(js::truthy);
    if !has(&item, "accessToken") || !item["accessToken"].is_string() {
        return Err("Missing accessToken");
    }
    let given = item.get("providerSpecificData").and_then(Value::as_object);
    let mut specific = given.cloned().unwrap_or_default();
    let token = first(&[&raw["idToken"], &raw["accessToken"]]);
    let claims = jwt_payload(&token);
    let auth = &claims[OPENAI_AUTH];
    if !has(&item, "email") && js::truthy(&claims["email"]) {
        item.insert("email".into(), claims["email"].clone());
    }
    for (name, value) in [
        (
            "chatgptAccountId",
            first(&[&auth["chatgpt_account_id"], &claims["account_id"]]),
        ),
        (
            "chatgptPlanType",
            first(&[&auth["chatgpt_plan_type"], &claims["plan_type"]]),
        ),
    ] {
        if !has(&specific, name) && !value.is_null() {
            specific.insert(name.to_owned(), value);
        }
    }
    if !specific.is_empty() {
        item.insert("providerSpecificData".into(), Value::Object(specific));
    }
    let life = raw["expiresIn"].as_f64().filter(|life| *life > 0.0);
    if let Some(life) = life.filter(|_| !has(&item, "expiresAt")) {
        let at = now as f64 + life * 1000.0;
        if at > 8.64e15 {
            return Err("Invalid time value");
        }
        item.insert("expiresAt".into(), json!(js::iso_string(at as i64)));
    }
    item.entry("testStatus").or_insert(json!("active"));
    item.entry("isActive").or_insert(json!(true));
    if !has(&item, "lastRefreshAt") {
        item.insert("lastRefreshAt".into(), json!(js::iso_string(now)));
    }
    item.insert("provider".into(), json!("codex"));
    item.insert("authType".into(), json!("oauth"));
    Ok(Value::Object(item))
}

fn bulk_import(database: &Database, body: &[u8], logins: bool) -> Answer {
    // An imported refresh token is single use: only the server that owns the logins may take it.
    if !logins {
        let error = "Account logins need NR_RUST_LOGINS=1";
        return Err(Refusal::Status(501, error.into()));
    }
    let body: Value = serde_json::from_slice(body).map_err(|_| bad("Invalid JSON body"))?;
    let accounts = match &body {
        Value::Array(accounts) => accounts.clone(),
        Value::Object(fields) => match fields.get("accounts") {
            Some(Value::Array(accounts)) => accounts.clone(),
            _ => vec![body.clone()],
        },
        _ => Vec::new(),
    };
    if accounts.is_empty() {
        return Err(bad("No accounts provided"));
    }
    let mut results = Vec::with_capacity(accounts.len());
    let mut success = 0;
    // One after another: each save reads the highest priority of the others.
    for (index, raw) in accounts.iter().enumerate() {
        let saved = account_row(raw, js_now()).and_then(|row| {
            call(database, "createProviderConnection", &[row])
                .map_err(|_| "The account could not be saved")
        });
        results.push(match saved {
            Ok(saved) => {
                success += 1;
                json!({"index": index, "ok": true, "id": saved["id"]})
            }
            Err(error) => json!({"index": index, "ok": false, "error": error}),
        });
    }
    let failed = results.len() - success;
    let answer = json!({"success": success, "failed": failed, "results": results});
    Ok((200, answer))
}

pub async fn handle(req: Request) -> Response {
    // `serve_up_to` sends the request on when this is not the standalone server.
    let logins = owns_logins(true, std::env::var("NR_RUST_LOGINS").ok().as_deref());
    answer(req, logins).await
}

async fn answer(req: Request, logins: bool) -> Response {
    serve_up_to(req, MAX_IMPORT, move |database, _method, uri, body| {
        let answer = if uri.path().ends_with("/bulk-import") {
            bulk_import(database, body, logins)
        } else {
            import_token(database, body)
        };
        finish(answer, "import the account")
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// An unsigned token with these claims, in base64url without padding.
    fn token(claims: &Value) -> String {
        const DIGITS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut encoded = String::new();
        for group in claims.to_string().as_bytes().chunks(3) {
            let byte = |at: usize| u32::from(*group.get(at).unwrap_or(&0));
            let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
            for at in 0..=group.len() {
                encoded.push(DIGITS[(bits >> (18 - 6 * at) & 63) as usize] as char);
            }
        }
        format!("fakehead.{encoded}.fakesign")
    }

    async fn send(
        db: &Arc<Database>,
        route: &str,
        body: String,
        logins: bool,
    ) -> (u16, Value, String) {
        let mut request = Request::builder()
            .method("POST")
            .uri(format!("/api/oauth/codex/{route}"))
            .body(axum::body::Body::from(body))
            .unwrap();
        request.extensions_mut().insert(Some(Arc::clone(db)));
        let response = answer(request, logins).await;
        let status = response.status().as_u16();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await;
        let text = String::from_utf8(bytes.unwrap().to_vec()).unwrap();
        (status, serde_json::from_str(&text).unwrap(), text)
    }

    fn saved(db: &Database, id: &Value) -> Value {
        let row = db.call("getProviderConnectionById", std::slice::from_ref(id));
        row.unwrap().unwrap()
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn accounts_are_imported_without_repeating_a_token() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().to_string_lossy().into_owned();
        let db = Arc::new(Database::start_in(Some(folder)).unwrap());

        let auth = json!({"chatgpt_account_id": "acc-1", "chatgpt_plan_type": "plus"});
        let jwt =
            token(&json!({"email": "a@example.com", "exp": 4_000_000_000_u64, OPENAI_AUTH: auth}));
        let body = json!({"accessToken": format!(" {jwt} ")}).to_string();
        let (status, answer, text) = send(&db, "import-token", body, false).await;
        assert_eq!(status, 200, "{text}");
        assert!(!text.contains(&jwt));
        assert_eq!(answer["connection"]["workspace"], "acc-1");
        assert_eq!(answer["connection"]["name"], "a@example.com");
        let row = saved(&db, &answer["connection"]["id"]);
        assert_eq!(row["authType"], "access_token");
        assert_eq!(row["accessToken"], json!(jwt));

        let raw = json!({"accessToken": "raw-secret-token"}).to_string();
        let (status, answer, text) = send(&db, "import-token", raw, false).await;
        assert_eq!((status, text.contains("raw-secret")), (200, false));
        assert_eq!(answer["connection"]["name"], "ChatGPT Access Token");
        assert_eq!(send(&db, "import-token", "{}".into(), false).await.0, 400);

        let jwt = token(&json!({"email": "b@example.com", "account_id": "acc-2"}));
        let bulk = json!({"accounts": [
            {"accessToken": jwt, "refreshToken": "secret-rt", "expiresIn": 3600,
             "id": "mine", "provider": "claude", "authType": "apikey"},
            {"refreshToken": "secret-rt-2"},
            "text",
        ]})
        .to_string();
        assert_eq!(send(&db, "bulk-import", bulk.clone(), false).await.0, 501);
        let (status, answer, text) = send(&db, "bulk-import", bulk, true).await;
        assert_eq!(status, 200, "{text}");
        assert_eq!(
            (&answer["success"], &answer["failed"]),
            (&json!(1), &json!(2))
        );
        assert_eq!(answer["results"][1]["error"], "Missing accessToken");
        assert_eq!(answer["results"][2]["error"], "Item is not an object");
        assert!(!text.contains("secret-rt") && !text.contains(&jwt));
        let id = &answer["results"][0]["id"];
        assert_ne!(id, "mine");
        let row = saved(&db, id);
        assert_eq!(
            (&row["provider"], &row["authType"]),
            (&json!("codex"), &json!("oauth"))
        );
        assert_eq!(row["email"], "b@example.com");
        assert_eq!(row["providerSpecificData"]["chatgptAccountId"], "acc-2");
        assert!(row["expiresAt"].is_string() && row["lastRefreshAt"].is_string());
        for (body, want) in [("[]", 400), ("7", 400), ("{", 400)] {
            assert_eq!(send(&db, "bulk-import", body.into(), true).await.0, want);
        }
        nr_db::runtime::reset();
    }
}
