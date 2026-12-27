//! Port of `open-sse/handlers/fetch/index.js`: the text of one page, read by a service.
//! The caller checks that the page is on the public internet.

use std::sync::LazyLock;

use nr_jsw::{to_number, truthy};
use regex::Regex;
use serde_json::{Value, json};

use super::{cut, done, first, length, list, of, or_empty, provider, token_of};
use crate::errors::{build_error_body, create_error_result};
use crate::net::{Net, Reply, Request};
use crate::outcome::Outcome;

const JINA_URL: &str = "https://r.jina.ai/";
const DEFAULT_TIMEOUT_MS: u64 = 15_000;

static JINA_TITLE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?mi)^\s*Title:\s*(.+)$").ok());
static HEADING: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^\s*#\s+(.+)$").ok());

/// What a service answered about the page.
#[derive(Default)]
struct Page {
    text: String,
    title: Value,
    links: Value,
    metadata: Option<Value>,
}

/// A status and the error, which some services answer as an object.
type Failure = (u16, Value);

fn failure(status: u16, message: impl Into<String>) -> Failure {
    (status, Value::String(message.into()))
}

/// `truncate(text, max)`.
fn truncate(text: &Value, max: &Value) -> String {
    let text = text.as_str().unwrap_or_default();
    let limit = if truthy(max) { to_number(max) } else { 0.0 };
    if limit > 0.0 && length(text) as f64 > limit {
        cut(text, limit as usize)
    } else {
        text.to_owned()
    }
}

/// `parseJinaTitle`.
fn jina_title(text: &str) -> Value {
    let find = |pattern: &Option<Regex>| {
        let found = pattern.as_ref()?.captures(text)?;
        Some(nr_jsw::js_trim(&found[1]))
    };
    json!(find(&JINA_TITLE).or_else(|| find(&HEADING)))
}

/// `readJsonOrText`; the first is `undefined` as `Null` when the answer is not JSON.
async fn read(reply: &mut Reply) -> Result<(Value, String), Failure> {
    let json = reply
        .header("content-type")
        .is_some_and(|kind| kind.contains("application/json"));
    match reply.text().await {
        Ok(text) if json => Ok((nr_jsw::parse(&text).unwrap_or(Value::Null), String::new())),
        Ok(text) => Ok((Value::Null, text)),
        Err(_) if json => Ok((Value::Null, String::new())),
        Err(error) => Err(failure(502, error.message)),
    }
}

/// `handleFetchCore`; `body` is the client's request.
pub async fn handle<N: Net>(body: &Value, id: &str, credentials: &Value, net: &N) -> Outcome {
    match fetch(body, id, credentials, net).await {
        Ok(data) => done(&data),
        Err((status, Value::String(message))) if message.is_empty() => {
            create_error_result(status, "Fetch failed")
        }
        Err((status, Value::String(message))) => create_error_result(status, &message),
        Err((status, error)) => {
            let mut body = build_error_body(status, "");
            let text = nr_jsw::stringify(&error);
            body["error"]["message"] = error;
            Outcome::Failed {
                status,
                error: text,
                resets_at_ms: None,
                response: super::json_response(status, &body),
            }
        }
    }
}

async fn fetch<N: Net>(
    body: &Value,
    id: &str,
    credentials: &Value,
    net: &N,
) -> Result<Value, Failure> {
    let config = &provider(id)["fetchConfig"];
    let url = body["url"].as_str().unwrap_or_default();
    let format = first(&[&body["format"], &json!("markdown")]);
    let formats = list(&config["formats"]);
    if !formats.is_empty() && !formats.contains(&format) {
        let names: Vec<&str> = formats.iter().filter_map(Value::as_str).collect();
        let message = format!(
            "Unsupported format for {id}. Supported: {}",
            names.join(", ")
        );
        return Err(failure(400, message));
    }
    let format = format.as_str().unwrap_or_default();
    let started = net.now_ms();
    let key = token_of(credentials, &["apiKey", "key", "token"]).unwrap_or_default();
    let request = ask(id, config, url, format, key)
        .ok_or_else(|| failure(400, format!("Unsupported provider: {id}")))?;
    let limit = config["timeoutMs"].as_u64().unwrap_or(DEFAULT_TIMEOUT_MS);
    let asked = net.now_ms();
    let answer = super::within(net, limit, net.fetch(request)).await;
    let mut reply = answer.map_err(|error| {
        let status = if super::timed_out(&error) { 504 } else { 502 };
        failure(status, error.message)
    })?;
    let latency = net.now_ms() - asked;
    let page = page(id, format, &body["max_characters"], &mut reply).await?;
    let none = || json!({"author": null, "published_at": null, "language": null});
    let mut data = json!({
        "provider": id,
        "url": url,
        "title": first(&[&page.title, &Value::Null]),
        "content": {"format": format, "text": page.text, "length": length(&page.text)},
        "metadata": page.metadata.unwrap_or_else(none),
        "usage": {"fetch_cost_usd": config["costPerQuery"]},
        "metrics": {"response_time_ms": nr_jsw::number(net.now_ms() - started),
            "upstream_latency_ms": nr_jsw::number(latency)},
    });
    if page.links.is_array() {
        data["links"] = page.links;
    }
    Ok(data)
}

fn ask(id: &str, config: &Value, url: &str, format: &str, key: &str) -> Option<Request> {
    let address = match id {
        // The registry names it without the slash, for the dashboard's key check.
        "jina-reader" => JINA_URL,
        _ => config["baseUrl"].as_str()?,
    };
    let body = match id {
        "firecrawl" => json!({"url": url, "formats": [format]}),
        "jina-reader" | "ollama" => json!({"url": url}),
        "tavily" => json!({"urls": [url], "extract_depth": "basic", "format": format}),
        "exa" => json!({"ids": [url], "text": true}),
        "tinyfish" => json!({"urls": [url], "format": format}),
        _ => return None,
    };
    let mut headers = vec![("content-type", "application/json".to_owned())];
    if id == "jina-reader" {
        headers.push(("x-respond-with", format.to_owned()));
    }
    match id {
        "tinyfish" => headers.push(("x-api-key", key.to_owned())),
        _ if key.is_empty() => {}
        "exa" => headers.push(("x-api-key", key.to_owned())),
        _ => headers.push(("authorization", format!("Bearer {key}"))),
    }
    let body = nr_jsw::stringify(&body);
    Some(Request::post(
        address.to_owned(),
        super::headers(headers),
        body,
    ))
}

async fn page(id: &str, format: &str, max: &Value, reply: &mut Reply) -> Result<Page, Failure> {
    let (ok, status) = (reply.ok(), reply.status);
    if id == "jina-reader" {
        let text = reply
            .text()
            .await
            .map_err(|error| failure(502, error.message))?;
        if !ok {
            let detail = cut(&text, 500);
            let none = detail.is_empty();
            let message = if none {
                format!("Jina error: {status}")
            } else {
                detail
            };
            return Err(failure(status, message));
        }
        return Ok(Page {
            title: jina_title(&text),
            text: truncate(&json!(text), max),
            ..Page::default()
        });
    }
    let (data, text) = read(reply).await?;
    if !ok {
        return Err((status, refusal(id, status, &data, &text)));
    }
    let hit = &data["results"][0];
    Ok(match id {
        "firecrawl" => Page {
            text: truncate(&data["data"][format], max),
            title: data["data"]["metadata"]["title"].clone(),
            ..Page::default()
        },
        "tavily" => Page {
            text: truncate(&hit["raw_content"], max),
            ..Page::default()
        },
        "exa" => Page {
            text: truncate(&hit["text"], max),
            title: hit["title"].clone(),
            ..Page::default()
        },
        "ollama" if data["content"].is_string() => Page {
            text: truncate(&data["content"], max),
            title: data["title"].clone(),
            links: data["links"].clone(),
            metadata: None,
        },
        "ollama" => {
            let message = "Ollama returned an empty or invalid web fetch response";
            return Err(failure(502, message));
        }
        _ => tinyfish(&data, max)?,
    })
}

fn refusal(id: &str, status: u16, data: &Value, text: &str) -> Value {
    let named = |name: &str| json!(format!("{name} error: {status}"));
    let error = &data["error"];
    match id {
        "firecrawl" => first(&[error, &named("Firecrawl")]),
        "tavily" => first(&[error, &named("Tavily")]),
        "exa" => first(&[error, &named("Exa")]),
        "ollama" => first(&[
            error,
            &data["message"],
            &json!(cut(text, 500)),
            &named("Ollama"),
        ]),
        _ => first(&[&error["message"], &named("TinyFish")]),
    }
}

fn tinyfish(data: &Value, max: &Value) -> Result<Page, Failure> {
    let failed = &data["errors"][0];
    if truthy(failed) {
        let status = failed["status"]
            .as_u64()
            .filter(|status| (200..=599).contains(status));
        let status = status
            .and_then(|status| u16::try_from(status).ok())
            .unwrap_or(502);
        let reason = first(&[&failed["error"], &json!("unknown error")]);
        let message = format!("TinyFish fetch failed: {}", nr_jsw::to_string(&reason));
        return Err(failure(status, message));
    }
    let page = &data["results"][0];
    if !page["text"].is_string() {
        return Err(failure(502, "TinyFish returned no extractable content"));
    }
    Ok(Page {
        text: truncate(&page["text"], max),
        title: or_empty(page["title"].clone()),
        links: page["links"].clone(),
        metadata: Some(json!({"author": of(page, &["author"]),
            "published_at": of(page, &["published_date"]), "language": of(page, &["language"])})),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_of_a_jina_page() {
        assert_eq!(jina_title("Title: A page\r\nURL: x\n# Other"), "A page");
        assert_eq!(jina_title("text\n# Heading \n"), "Heading");
        assert_eq!(jina_title("text"), Value::Null);
    }

    #[test]
    fn a_text_is_shortened_only_by_a_real_limit() {
        let text = json!("abcdef");
        for (max, expected) in [
            (json!(3), "abc"),
            (json!("2"), "ab"),
            (json!(0), "abcdef"),
            (json!(-1), "abcdef"),
            (json!("x"), "abcdef"),
            (json!(null), "abcdef"),
        ] {
            assert_eq!(truncate(&text, &max), expected, "{max}");
        }
    }
}
