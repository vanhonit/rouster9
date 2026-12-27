//! Port of `open-sse/handlers/search/index.js`: one search on one account.

use std::sync::LazyLock;

use nr_jsw::{to_number, truthy};
use regex::Regex;
use serde_json::{Map, Value, json};
use unicode_normalization::UnicodeNormalization as _;

use super::request::{self, Params, least};
use super::{Refusal, chat, cut, done, is_space, json_response, provider, results, token_of};
use crate::net::Net;
use crate::outcome::Outcome;

const GLOBAL_TIMEOUT_MS: f64 = 15_000.0;
/// What the transport says about an address inside this machine or its network.
const BLOCKED: &str = "Blocked URL: internal host";
/// `maxRedirects` of `fetchPublic`.
const MAX_REDIRECTS: u64 = 5;

static CONTROL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[\x00-\x08\x0B\x0C\x0E-\x1F\x7F]").ok());

/// `sanitizeQuery`.
fn clean(query: &str) -> Result<String, String> {
    if CONTROL.as_ref().is_some_and(|bad| bad.is_match(query)) {
        return Err("Query contains invalid control characters".to_owned());
    }
    let normal: String = query.nfkc().collect();
    let words = normal.split(is_space).filter(|word| !word.is_empty());
    let clean = words.collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return Err("Query is empty after normalization".to_owned());
    }
    Ok(clean)
}

fn failed(status: u16, message: String) -> Outcome {
    let body = json!({"error": {"message": message, "code": status}});
    Outcome::Failed {
        status,
        response: json_response(status, &body),
        error: message,
        resets_at_ms: None,
    }
}

/// `handleSearchCore`. No provider has both a search service and a searching chat, so the
/// original's failover from one to the other cannot happen; the generator checks that.
pub async fn handle<N: Net>(body: &Value, id: &str, credentials: &Value, net: &N) -> Outcome {
    let query = match clean(body["query"].as_str().unwrap_or_default()) {
        Ok(query) => query,
        Err(message) => return failed(400, message),
    };
    let known = provider(id);
    let found = if truthy(&known["searchConfig"]) {
        dedicated(body, &query, id, &known["searchConfig"], credentials, net).await
    } else if truthy(&known["searchViaChat"]) {
        chat::search(id, &query, &body["max_results"], credentials, net).await
    } else {
        Err((400, format!("Provider {id} does not support web search")))
    };
    match found {
        Ok(data) => done(&data),
        Err((status, message)) => failed(status, message),
    }
}

/// `list.slice(start, end)` with JavaScript's bounds.
fn slice(list: Vec<Value>, start: f64, end: f64) -> Vec<Value> {
    let count = list.len();
    let bound = |at: f64| {
        let at = if at.is_nan() { 0.0 } else { at.trunc() };
        let at = if at < 0.0 { at + count as f64 } else { at };
        at.clamp(0.0, count as f64) as usize
    };
    let (start, end) = (bound(start), bound(end));
    list.into_iter().take(end).skip(start).collect()
}

fn number_or(value: &Value, default: f64) -> f64 {
    if truthy(value) {
        to_number(value)
    } else {
        default
    }
}

/// `tryDedicatedProvider`.
async fn dedicated<N: Net>(
    body: &Value,
    query: &str,
    id: &str,
    config: &Value,
    credentials: &Value,
    net: &N,
) -> Result<Value, Refusal> {
    let started = net.now_ms();
    let token = token_of(credentials, &["apiKey", "accessToken"]).unwrap_or_default();
    if config["authType"] != "none" && token.is_empty() {
        return Err((401, format!("No credentials for provider: {id}")));
    }
    let search_type = [&body["search_type"], &config["searchTypes"][0]];
    let search_type = search_type.into_iter().find(|value| truthy(value));
    let search_type = search_type.map_or_else(|| "web".to_owned(), nr_jsw::to_string);
    let wanted = number_or(
        &body["max_results"],
        number_or(&config["defaultMaxResults"], 5.0),
    );
    let most = number_or(&config["maxMaxResults"], 100.0);
    let max_results = least(wanted, most);
    let params = Params {
        query,
        search_type: &search_type,
        max_results,
        token,
        body,
        account: &credentials["providerSpecificData"],
        now_ms: started,
    };
    let request = request::build(id, config, &params).map_err(|message| (400, message))?;
    let limit = number_or(&config["timeoutMs"], 10_000.0).min(GLOBAL_TIMEOUT_MS) as u64;
    let hide = |text: &str| {
        if token.is_empty() {
            text.to_owned()
        } else {
            text.replace(token, "[redacted]")
        }
    };
    // Only the address of the settings may be on this machine or its network.
    let overridden = params.is_overridden(id);
    let own = config["baseUrl"].as_str().filter(|_| !overridden);
    let own = own.unwrap_or_default();
    let redirects = config["maxRedirects"].as_u64().unwrap_or(MAX_REDIRECTS);
    let answer = super::within(net, limit, net.fetch_guarded(request, own, redirects)).await;
    let mut reply = answer.map_err(|error| {
        if overridden && error.message == BLOCKED {
            return (400, error.message);
        }
        let timeout = super::timed_out(&error);
        let (status, what) = if timeout {
            (504, "timeout")
        } else {
            (502, "error")
        };
        (status, format!("{id} {what}: {}", hide(&error.message)))
    })?;
    let text = reply.text().await;
    if !reply.ok() {
        let detail = cut(&hide(&text.unwrap_or_default()), 200);
        let status = reply.status;
        return Err((status, format!("{id} returned {status}: {detail}")));
    }
    let broken = |message: &str| (502, format!("{id} error: {}", hide(message)));
    let text = text.map_err(|error| broken(&error.message))?;
    let data = nr_jsw::parse(&text).ok_or_else(|| broken("the answer is not valid JSON"))?;
    let now = results::iso(net.now_ms());
    let found = results::normalize(id, &data, &search_type, &now);
    let found = found.map_err(|message| broken(&message))?;
    // TinyFish has pages of ten: an offset inside a page is applied here.
    let offset = body["offset"]
        .as_f64()
        .filter(|at| at.fract() == 0.0 && *at > 0.0);
    let skip = if id == "tinyfish" {
        offset.unwrap_or(0.0) % 10.0
    } else {
        0.0
    };
    let list = slice(found.results, skip, skip + max_results);
    let duration = nr_jsw::number(net.now_ms() - started);
    let mut usage = json!({"queries_used": 1, "search_cost_usd": config["costPerQuery"]});
    if let Some(credits) = config["creditsPerResult"].as_f64() {
        usage["provider_credits_used"] = nr_jsw::number(list.len() as f64 * credits);
    }
    let mut out = Map::new();
    let mut put = |name: &str, value: Value| out.insert(name.to_owned(), value);
    put("provider", json!(id));
    put("query", json!(query));
    put("results", Value::Array(list));
    put("answer", Value::Null);
    put("usage", usage);
    if let Some(pagination) = found.pagination {
        put("pagination", pagination);
    }
    put(
        "metrics",
        json!({"response_time_ms": duration, "upstream_latency_ms": duration,
            "total_results_available": found.total}),
    );
    put("errors", json!([]));
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_is_cleaned() {
        assert_eq!(clean(" ａ \n\u{feff} b ").as_deref(), Ok("a b"));
        assert!(clean("a\u{7}b").is_err());
        assert!(clean("\u{a0}").is_err());
    }

    #[test]
    fn a_list_is_cut_as_javascript_does() {
        let cut = |start, end| slice(vec![json!(0), json!(1), json!(2)], start, end).len();
        assert_eq!(cut(0.0, 2.7), 2);
        assert_eq!(cut(0.0, -1.0), 2);
        assert_eq!(cut(2.0, 9.0), 1);
        assert_eq!(cut(0.0, f64::NAN), 0);
    }
}
