//! Web search and web fetch: ports of `open-sse/handlers/search/` and `open-sse/handlers/fetch/`.

pub mod chat;
pub mod fetch;
mod request;
mod results;
pub mod search;

use std::pin::pin;
use std::sync::LazyLock;

use futures_util::future::{Either, select};
use nr_jsw::truthy;
use serde_json::Value;

use crate::errors::client_headers;
use crate::net::{FetchError, Net, Reply};
use crate::outcome::{MediaResponse, Outcome, Payload};

static DATA: LazyLock<Value> = LazyLock::new(|| {
    // A broken artifact is a build mistake: `the_artifact_parses` catches it.
    serde_json::from_str(include_str!("../data/web.json")).unwrap_or(Value::Null)
});

/// `AI_PROVIDERS[id]` with `noAuth`, `credentialFallback`, `searchConfig`, `fetchConfig` and
/// `searchViaChat`; `Value::Null` for an unknown provider.
pub fn provider(id: &str) -> &'static Value {
    &DATA["providers"][id]
}

fn antigravity_user_agent() -> &'static str {
    DATA["antigravityUserAgent"].as_str().unwrap_or_default()
}

/// Status and message of a failed attempt.
type Refusal = (u16, String);

/// `a || b || c`: the first truthy value, else the last.
fn first(values: &[&Value]) -> Value {
    let found = values.iter().find(|value| truthy(value));
    found
        .or(values.last())
        .map_or(Value::Null, |value| (*value).clone())
}

/// `item[key] || item[other] || null`.
fn of(item: &Value, keys: &[&str]) -> Value {
    let found = keys.iter().map(|key| &item[*key]);
    found
        .into_iter()
        .find(|value| truthy(value))
        .cloned()
        .unwrap_or(Value::Null)
}

/// `value || ""`.
fn or_empty(value: Value) -> Value {
    if truthy(&value) {
        value
    } else {
        Value::String(String::new())
    }
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// `text.length`.
fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `text.slice(0, max)`.
fn cut(text: &str, max: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().take(max).collect();
    String::from_utf16_lossy(&units)
}

/// JavaScript's `\s`.
fn is_space(character: char) -> bool {
    character == '\u{feff}' || (character.is_whitespace() && character != '\u{85}')
}

/// `sanitizeHeaders`: a header holds Latin-1 only.
fn headers(pairs: Vec<(&str, String)>) -> Vec<(String, String)> {
    let clean = |value: String| {
        let kept: String = value.chars().filter(|c| u32::from(*c) <= 0xff).collect();
        kept.trim_matches(is_space).to_owned()
    };
    let pairs = pairs.into_iter();
    pairs
        .map(|(name, value)| (name.to_owned(), clean(value)))
        .collect()
}

/// A fetch with an `AbortController`: the limit counts until the headers arrive, as in the original.
async fn within<N: Net>(
    net: &N,
    limit_ms: u64,
    fetch: impl Future<Output = Result<Reply, FetchError>>,
) -> Result<Reply, FetchError> {
    let (fetch, limit) = (pin!(fetch), pin!(net.sleep(limit_ms)));
    match select(fetch, limit).await {
        Either::Left((answer, _)) => answer,
        Either::Right(_) => Err(FetchError {
            name: "AbortError".to_owned(),
            message: "This operation was aborted".to_owned(),
            ..FetchError::default()
        }),
    }
}

/// `AbortController` or the transport's own limit: the provider took too long.
fn timed_out(error: &FetchError) -> bool {
    matches!(error.name.as_str(), "AbortError" | "TimeoutError")
}

fn json_response(status: u16, body: &Value) -> MediaResponse {
    MediaResponse {
        status,
        headers: client_headers(),
        body: Payload::Bytes(nr_jsw::stringify(body).into_bytes()),
    }
}

fn done(data: &Value) -> Outcome {
    Outcome::Done {
        response: json_response(200, data),
        usage: None,
    }
}

/// The key or token of an account.
fn token_of<'a>(credentials: &'a Value, names: &[&str]) -> Option<&'a str> {
    let values = names.iter().filter_map(|name| credentials[*name].as_str());
    values.into_iter().find(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_artifact_parses() {
        assert!(truthy(&provider("tavily")["searchConfig"]["baseUrl"]));
        assert!(provider("nobody").is_null());
        assert!(antigravity_user_agent().contains('/'));
    }

    #[test]
    fn text_is_cut_as_javascript_does() {
        assert_eq!(cut("a😀b", 3), "a😀");
        assert_eq!(length("a😀b"), 4);
    }
}
