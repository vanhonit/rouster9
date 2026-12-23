//! `/api/keys`, `/api/combos` and `/api/providers` without Node (src/app/api/{keys,combos,providers}
//! /route.js and their `[id]/route.js`). Standalone only: in hybrid mode Node keeps answering them. The standalone
//! guard has already asked for the dashboard login. Proof: rust/testkit/manage-diff.mjs.
//!
//! Stricter than the original, which stores what it is given: a name must be a non-empty string
//! and `models` a list of strings, because the chat path can use nothing else. Provider keys are
//! taken only for providers the chat gate serves, without proxies or a custom address.
use std::sync::Arc;

use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use nr_db::js;
use nr_db::repos::{key_access::validate_key_access_input, key_limits};
use serde_json::{Map, Value, json};

use crate::db::Database;
use crate::original::{self, Original};

const MAX_BODY: usize = 1024 * 1024;
/// src/shared/constants/apiKeys.js:3-4
const NAME_MAX: usize = 100;
const NOTE_MAX: usize = 500;

/// A refusal of the request, or `Failed` for what the original's `catch` answers.
pub(super) enum Refusal {
    Status(u16, String),
    Conflict(Value),
    Failed,
}

pub(super) type Answer = Result<(u16, Value), Refusal>;

pub(super) fn bad(message: impl Into<String>) -> Refusal {
    Refusal::Status(400, message.into())
}

pub(super) fn missing(message: &str) -> Refusal {
    Refusal::Status(404, message.to_owned())
}

pub(super) fn call(database: &Database, name: &str, args: &[Value]) -> Result<Value, Refusal> {
    match database.call(name, args) {
        Some(Ok(value)) => Ok(value),
        Some(Err(error)) => {
            eprintln!("[API] {name}: {error}");
            Err(Refusal::Failed)
        }
        None => Err(Refusal::Failed),
    }
}

/// `await request.json()`, then a property read: null and undefined throw there.
pub(super) fn object(body: &[u8]) -> Result<Value, Refusal> {
    let body: Value = serde_json::from_slice(body).map_err(|_| Refusal::Failed)?;
    if body.is_null() {
        return Err(Refusal::Failed);
    }
    Ok(body)
}

fn required_name(body: &Value) -> Result<&str, Refusal> {
    let name = body["name"].as_str().filter(|name| !name.is_empty());
    name.ok_or_else(|| bad("Name is required"))
}

/// `value.trim()` with its length checked in UTF-16 units, as JavaScript counts.
fn trimmed(value: &str, field: &str, max: usize) -> Result<String, Refusal> {
    let value = js::trim(value);
    if value.encode_utf16().count() > max {
        return Err(bad(format!("{field} must be {max} characters or fewer")));
    }
    Ok(value.to_owned())
}

fn list_keys(database: &Database) -> Answer {
    let mut keys = call(database, "getApiKeys", &[])?;
    for key in keys.as_array_mut().into_iter().flatten() {
        let limit = &key["limit"];
        let usage = if js::truthy(limit) {
            let args = [key["key"].clone(), limit["reset"].clone()];
            call(database, "getApiKeyPeriodUsage", &args)?
        } else {
            Value::Null
        };
        let status = key_limits::key_limit_status(key, &usage, js_now());
        js::set(key, "limitStatus", status);
    }
    Ok((200, json!({"keys": keys})))
}

fn create_key(database: &Database, body: &[u8]) -> Answer {
    let body = object(body)?;
    let name = required_name(&body)?;
    let limits = key_limits::validate_key_limit_input(&body).map_err(bad)?;
    let machine = nr_paths::MachineIdentity::new(nr_paths::Host::current(), &database.data_dir())
        .get_consistent_machine_id(None)
        .map_err(|_| Refusal::Failed)?;
    let args = [json!(name), json!(machine), Value::Object(limits)];
    let key = call(database, "createApiKey", &args)?;
    let answer = json!({
        "key": key["key"], "name": key["name"], "id": key["id"], "machineId": key["machineId"],
    });
    Ok((201, answer))
}

fn get_key(database: &Database, id: &Value) -> Answer {
    let key = call(database, "getApiKeyById", std::slice::from_ref(id))?;
    if key.is_null() {
        return Err(missing("Key not found"));
    }
    Ok((200, json!({"key": key})))
}

fn update_key(database: &Database, id: &Value, body: &[u8]) -> Answer {
    let body = object(body)?;
    get_key(database, id)?;
    let mut data = Map::new();
    if js::has_own(&body, "isActive") {
        data.insert("isActive".into(), body["isActive"].clone());
    }
    if js::has_own(&body, "name") {
        let name = body["name"].as_str().filter(|n| !js::trim(n).is_empty());
        let name = name.ok_or_else(|| bad("Name is required"))?;
        data.insert("name".into(), json!(trimmed(name, "Name", NAME_MAX)?));
    }
    if js::has_own(&body, "note") {
        let note = match &body["note"] {
            Value::Null => String::new(),
            Value::String(note) => trimmed(note, "Note", NOTE_MAX)?,
            _ => return Err(bad("Note must be a string")),
        };
        let note = (!note.is_empty()).then_some(note);
        data.insert("note".into(), json!(note));
    }
    if js::has_own(&body, "access") {
        let access = validate_key_access_input(&body["access"]).map_err(bad)?;
        data.insert("access".into(), access);
    }
    data.extend(key_limits::validate_key_limit_input(&body).map_err(bad)?);
    let key = call(database, "updateApiKey", &[id.clone(), Value::Object(data)])?;
    Ok((200, json!({"key": key})))
}

fn delete_key(database: &Database, id: &Value) -> Answer {
    if call(database, "deleteApiKey", std::slice::from_ref(id))? != json!(true) {
        return Err(missing("Key not found"));
    }
    Ok((200, json!({"message": "Key deleted successfully"})))
}

/// `VALID_NAME_REGEX`, then the name is free or belongs to `own`.
fn check_combo_name(database: &Database, name: &str, own: Option<&Value>) -> Result<(), Refusal> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
    if !name.chars().all(allowed) {
        return Err(bad("Name can only contain letters, numbers, -, _ and ."));
    }
    let existing = call(database, "getComboByName", &[json!(name)])?;
    if !existing.is_null() && own != Some(&existing["id"]) {
        return Err(bad("Combo name already exists"));
    }
    Ok(())
}

fn combo_models(models: &Value) -> Result<Value, Refusal> {
    let strings = |list: &Vec<Value>| list.iter().all(Value::is_string);
    match models {
        Value::Null => Ok(json!([])),
        Value::Array(list) if strings(list) => Ok(models.clone()),
        _ => Err(bad("models must be a list of model names")),
    }
}

fn create_combo(database: &Database, body: &[u8]) -> Answer {
    let body = object(body)?;
    let name = required_name(&body)?;
    check_combo_name(database, name, None)?;
    let models = combo_models(&body["models"])?;
    let combo = json!({"name": name, "models": models, "kind": body["kind"]});
    Ok((201, call(database, "createCombo", &[combo])?))
}

fn get_combo(database: &Database, id: &Value) -> Result<Value, Refusal> {
    let combo = call(database, "getComboById", std::slice::from_ref(id))?;
    if combo.is_null() {
        return Err(missing("Combo not found"));
    }
    Ok(combo)
}

fn update_combo(database: &Database, id: &Value, body: &[u8]) -> Answer {
    let body = object(body)?;
    let mut data = Map::new();
    if js::has_own(&body, "name") {
        let name = required_name(&body)?;
        check_combo_name(database, name, Some(id))?;
        data.insert("name".into(), json!(name));
    }
    if js::has_own(&body, "models") {
        data.insert("models".into(), combo_models(&body["models"])?);
    }
    if js::has_own(&body, "kind") {
        data.insert("kind".into(), body["kind"].clone());
    }
    let previous = get_combo(database, id)?;
    let combo = call(database, "updateCombo", &[id.clone(), Value::Object(data)])?;
    for name in [&previous["name"], &combo["name"]] {
        nr_chat_handler::combo::reset_rotation(name.as_str().unwrap_or_default());
    }
    Ok((200, combo))
}

fn delete_combo(database: &Database, id: &Value) -> Answer {
    let previous = get_combo(database, id)?;
    call(database, "deleteCombo", std::slice::from_ref(id))?;
    nr_chat_handler::combo::reset_rotation(previous["name"].as_str().unwrap_or_default());
    Ok((200, json!({"success": true})))
}

/// `toProviderConnectionResponse` (src/lib/providerConnectionResponse.js): no credential leaves.
pub(super) fn public_connection(mut connection: Value) -> Value {
    if let Some(row) = connection.as_object_mut() {
        for secret in ["apiKey", "accessToken", "refreshToken", "idToken"] {
            row.shift_remove(secret);
        }
        let specific = row.get_mut("providerSpecificData");
        if let Some(specific) = specific.and_then(Value::as_object_mut) {
            for secret in ["sessionToken", "opendesignControlKey", "dpopJwk"] {
                specific.shift_remove(secret);
            }
        }
    }
    connection
}

fn list_providers(database: &Database) -> Answer {
    let rows = call(database, "getProviderConnections", &[])?;
    let rows = rows.as_array().cloned().unwrap_or_default();
    let rows: Vec<Value> = rows.into_iter().map(public_connection).collect();
    Ok((200, json!({"connections": rows})))
}

/// providers/route.js:82-206 for one API key. An alias (`ds`) is accepted as well as an id.
fn create_provider(database: &Database, body: &[u8]) -> Answer {
    let body = object(body)?;
    let provider = js::trim(body["provider"].as_str().unwrap_or_default());
    let provider = nr_chat_seams::resolve_provider_id(provider);
    let custom = provider.starts_with("openai-compatible-");
    if !custom && !super::nr_chat_handler::takes_api_key(&provider) {
        return Err(bad("Invalid provider"));
    }
    for field in [
        "connectionProxyEnabled",
        "connectionProxyUrl",
        "proxyPoolId",
        "providerSpecificData",
    ] {
        // The data of a custom provider comes from its own row below.
        if js::truthy(&body[field]) && !(custom && field == "providerSpecificData") {
            return Err(bad(format!(
                "{field} is not supported by the Rust server yet"
            )));
        }
    }
    let secret = body["apiKey"].as_str().filter(|key| !key.is_empty());
    let secret = secret.ok_or_else(|| bad("API Key is required"))?;
    // It travels in a header.
    if !secret.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(bad(
            "API Key has a space or a character that no key contains",
        ));
    }
    let name = [&body["name"], &body["displayName"]]
        .into_iter()
        .find_map(|name| name.as_str().filter(|name| !name.is_empty()));
    let mut specific = json!({});
    if custom {
        if name.is_none() {
            return Err(bad("Name is required"));
        }
        let node = call(database, "getProviderNodeById", &[json!(provider)])?;
        if node.is_null() {
            return Err(missing("OpenAI Compatible node not found"));
        }
        specific = json!({
            "prefix": node["prefix"], "apiType": node["apiType"], "baseUrl": node["baseUrl"],
            "nodeName": node["name"],
        });
    }
    js::set(&mut specific, "connectionProxyEnabled", json!(false));
    js::set(&mut specific, "connectionProxyUrl", json!(""));
    js::set(&mut specific, "connectionNoProxy", json!(""));
    let overwrite = body["allowOverwrite"] == true || body["overwrite"] == true;
    let priority = body["priority"].as_u64().filter(|priority| *priority > 0);
    let row = json!({
        "provider": provider,
        "authType": "apikey",
        "name": name.unwrap_or(&provider),
        "apiKey": secret,
        "priority": priority.unwrap_or(1),
        "globalPriority": body["globalPriority"],
        "defaultModel": body["defaultModel"],
        "providerSpecificData": specific,
        "isActive": true,
        "testStatus": "unknown",
        "allowOverwrite": overwrite,
    });
    match database.call("createProviderConnection", &[row]) {
        Some(Ok(saved)) => Ok((201, json!({"connection": public_connection(saved)}))),
        Some(Err(error)) if error.code() == Some("PROVIDER_NAME_CONFLICT") => {
            Err(Refusal::Conflict(json!({
                "error": error.message(),
                "code": "PROVIDER_NAME_CONFLICT",
                "existingId": error.property("existingId"),
                "existingName": error.property("existingName"),
            })))
        }
        _ => Err(Refusal::Failed),
    }
}

fn delete_provider(database: &Database, id: &Value) -> Answer {
    if call(
        database,
        "deleteProviderConnection",
        std::slice::from_ref(id),
    )? != json!(true)
    {
        return Err(missing("Connection not found"));
    }
    Ok((200, json!({"message": "Connection deleted successfully"})))
}

pub(super) fn js_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as i64)
}

/// Runs one request; `failure` is the text of the original's `catch`.
fn run(database: &Database, method: &str, path: &str, body: &[u8]) -> (u16, Value) {
    let rest = path.trim_start_matches("/api/");
    let (kind, id) = rest.split_once('/').unwrap_or((rest, ""));
    let (one, many) = if kind == "keys" {
        ("key", "keys")
    } else {
        ("combo", "combos")
    };
    let single = !id.is_empty();
    let id = json!(id);
    let (answer, failure) = match (kind, method, single) {
        // They only name Claude and Cursor accounts, which this server cannot use: every combo
        // they made would fail.
        ("combos", "GET" | "POST", true) if id == "presets" => {
            let message =
                "The presets need a Claude or Cursor account, which the Rust server cannot use yet";
            (Err(Refusal::Status(501, message.into())), String::new())
        }
        ("keys", "GET", false) => (list_keys(database), format!("fetch {many}")),
        ("keys", "POST", false) => (create_key(database, body), format!("create {one}")),
        ("keys", "GET", true) => (get_key(database, &id), format!("fetch {one}")),
        ("keys", "PUT", true) => (update_key(database, &id, body), format!("update {one}")),
        ("keys", "DELETE", true) => (delete_key(database, &id), format!("delete {one}")),
        ("combos", "GET", false) => (
            call(database, "getCombos", &[]).map(|combos| (200, json!({"combos": combos}))),
            format!("fetch {many}"),
        ),
        ("combos", "POST", false) => (create_combo(database, body), format!("create {one}")),
        ("combos", "GET", true) => (
            get_combo(database, &id).map(|combo| (200, combo)),
            format!("fetch {one}"),
        ),
        ("combos", "PUT", true) => (update_combo(database, &id, body), format!("update {one}")),
        ("combos", "DELETE", true) => (delete_combo(database, &id), format!("delete {one}")),
        ("providers", "GET", false) => (list_providers(database), "fetch providers".into()),
        ("providers", "POST", false) => (create_provider(database, body), "create provider".into()),
        ("providers", "DELETE", true) => {
            (delete_provider(database, &id), "delete connection".into())
        }
        _ => (Err(missing("Not found")), String::new()),
    };
    finish(answer, &failure)
}

/// The status and body of an answer; `failure` is the text of the original's `catch`.
pub(super) fn finish(answer: Answer, failure: &str) -> (u16, Value) {
    match answer {
        Ok(answer) => answer,
        Err(Refusal::Status(status, message)) => (status, json!({"error": message})),
        Err(Refusal::Conflict(body)) => (409, body),
        Err(Refusal::Failed) => (500, json!({"error": format!("Failed to {failure}")})),
    }
}

pub async fn handle(req: Request) -> Response {
    serve(req, |database, method, uri, body| {
        run(database, method, uri.path(), body)
    })
    .await
}

/// Reads the request and answers it with `run`, off the async threads.
pub(super) async fn serve(
    req: Request,
    run: impl Fn(&Database, &str, &Uri, &[u8]) -> (u16, Value) + Send + 'static,
) -> Response {
    serve_up_to(req, MAX_BODY, run).await
}

/// [`serve`] with another limit for the body.
pub(super) async fn serve_up_to(
    req: Request,
    limit: usize,
    run: impl Fn(&Database, &str, &Uri, &[u8]) -> (u16, Value) + Send + 'static,
) -> Response {
    let original = req.extensions().get::<Original>().cloned();
    if let Some(original) = original.filter(|original| !original.is_standalone()) {
        return original::proxy(State(original), req).await;
    }
    let database = req.extensions().get::<Option<Arc<Database>>>();
    let Some(database) = database.cloned().flatten() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let (method, uri) = (req.method().to_string(), req.uri().clone());
    let Ok(body) = to_bytes(req.into_body(), limit).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let task = tokio::task::spawn_blocking(move || run(&database, &method, &uri, &body));
    let Ok((status, body)) = task.await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    // The answers hold keys: no cache may keep them.
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, headers, js::stringify(&body)).into_response()
}
