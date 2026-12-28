//! System One, the small models that decide instead of chat: `handleSystemoneCore`
//! (open-sse/handlers/systemoneCore.js) as the smart combo router asks it
//! (src/sse/services/systemoneRouter.js). Proof: rust/testkit/media-diff.mjs, kind `router`.
use std::sync::LazyLock;

use nr_jsw::{js_trim, truthy};
use nr_xlate_shared::services_systemone_router as router;
use serde_json::{Value, json};

use crate::net::{Net, Request};

/// Written by rust/tools/generate-model-info.mjs.
static DATA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/systemone.json")).expect("systemone.json")
});

/// `DEFAULT_SYSTEMONE_TIMEOUT_MS`: the whole call, body included.
pub const ROUTER_TIMEOUT_MS: u64 = 8000;
const BASE62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const INSTRUCTIONS: &str =
    "Which of these configured models is the most appropriate for this request?";

/// The model that routes; `own` is what the combo's settings name.
pub fn router_model(own: &Value) -> String {
    let own = own.as_str().map(js_trim).filter(|name| !name.is_empty());
    own.unwrap_or_else(|| DATA["defaultRouter"].as_str().unwrap_or("").to_owned())
}

/// What the router is asked: the last words of the user and the names of the members. `None` when
/// there is nothing to decide.
pub fn question(body: &Value, models: &[String]) -> Result<Option<Value>, String> {
    if models.len() <= 1 {
        return Ok(None);
    }
    let state = router::extract_prompt_state(body.clone(), nr_jsw::undefined())?;
    // Half of an emoji at the cut: Rust text cannot hold it.
    let state = match nr_xlate_shared::js::string_units(&state) {
        Some(units) => String::from_utf16_lossy(&units),
        None => String::new(),
    };
    let criteria = router::build_choice_criteria(json!(models))?;
    if state.is_empty() || criteria.as_object().is_none_or(|names| names.is_empty()) {
        return Ok(None);
    }
    Ok(Some(json!({
        "state": state,
        "questions": {"route": {
            "type": "choice",
            "instructions": INSTRUCTIONS,
            "criteria": criteria,
        }},
    })))
}

/// The router's decision as `{choice, confidence, probabilities}`, or why there is none. The
/// reason never holds an address or a key.
pub async fn decide<N: Net>(
    question: &Value,
    provider: &str,
    model: &str,
    credentials: &Value,
    net: &N,
) -> Result<Value, String> {
    let config = &DATA["providers"][provider];
    if config.is_null() {
        return Err(format!(
            "Provider '{provider}' does not support System One."
        ));
    }
    let known = &config["models"][model];
    if known["payloadShape"] == "fields" {
        return Err(format!("{model} extracts fields, it cannot choose"));
    }
    let specific = &credentials["providerSpecificData"];
    let mut url = address(specific["baseUrl"].as_str(), config);
    if url.contains("{accountId}") {
        let account = specific["accountId"].as_str().filter(|id| !id.is_empty());
        let account = account.ok_or_else(|| {
            format!("Provider '{provider}' requires accountId in providerSpecificData.")
        })?;
        url = url.replacen("{accountId}", account, 1);
    }
    let url = url.replace("{model}", model);

    let mut headers = vec![("Content-Type".to_owned(), "application/json".to_owned())];
    let token = [&credentials["apiKey"], &credentials["accessToken"]];
    if let Some(token) = token.into_iter().find(|token| truthy(token)) {
        let token = nr_jsw::js_to_string(token);
        headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
    }
    for (name, value) in config["headers"].as_object().into_iter().flatten() {
        headers.push((name.clone(), nr_jsw::js_to_string(value)));
    }
    if provider == "opencode" || provider == "opencode-zen" {
        headers.push(("x-opencode-session".to_owned(), session_id(net)));
    }
    // The order of the original: `{ model, state, questions }`.
    let upstream = known["upstreamModelId"].as_str().unwrap_or(model);
    let body = json!({
        "model": upstream,
        "state": question["state"],
        "questions": question["questions"],
    });
    let request = Request::post(url, headers, nr_jsw::stringify(&body));
    let mut reply = net.fetch(request).await.map_err(|error| error.message)?;
    if !reply.ok() {
        return Err(format!("status {}", reply.status));
    }
    let text = reply.text().await.map_err(|error| error.message)?;
    let answer =
        nr_jsw::parse(&text).ok_or_else(|| format!("Invalid JSON response from {provider}"))?;
    // Cloudflare wraps the answer.
    let inner = &answer["result"];
    let wrapped = truthy(&inner["answers"]) && !truthy(&answer["answers"]);
    let answer = if wrapped { inner } else { &answer };
    let route = router::parse_system_one_route_answer(answer.clone())?;
    if route.is_null() {
        return Err("response missing valid route choice".to_owned());
    }
    Ok(route)
}

/// `buildSystemoneUrl`: a saved host is joined with `path`, which it may already end with.
fn address(saved: Option<&str>, config: &Value) -> String {
    let saved = saved.map(js_trim).filter(|base| !base.is_empty());
    let Some(base) = saved else {
        return config["baseUrl"].as_str().unwrap_or("").to_owned();
    };
    let Some(path) = config["path"].as_str() else {
        return base;
    };
    let (host, path) = (base.trim_end_matches('/'), path.trim_end_matches('/'));
    if host.ends_with(path) {
        return host.to_owned();
    }
    let (prefix, _) = path.rsplit_once('/').unwrap_or_default();
    if !prefix.is_empty() && host.ends_with(prefix) {
        return format!("{host}{}", &path[prefix.len()..]);
    }
    format!("{host}{path}")
}

/// `generateSessionId` (open-sse/executors/opencode-zen.js:54): the service reads the time in it.
fn session_id<N: Net>(net: &N) -> String {
    let time = !((net.now_ms() as u64) * 0x1000 + 1) & 0xffff_ffff_ffff;
    let uuid = net.uuid().replace('-', "");
    // Two bytes of a version 4 id are not random.
    let bytes = (0..16).filter(|at| ![6, 8].contains(at));
    let bytes = bytes.filter_map(|at| u8::from_str_radix(uuid.get(at * 2..at * 2 + 2)?, 16).ok());
    let random: String = bytes
        .map(|byte| char::from(BASE62[usize::from(byte) % 62]))
        .collect();
    format!("ses_{time:012x}{random}")
}
