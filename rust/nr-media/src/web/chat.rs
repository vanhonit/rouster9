//! Port of `open-sse/handlers/search/chatSearch.js`: a chat that searches the web by itself, in the
//! shape of `/v1/search`.

use nr_jsw::truthy;
use serde_json::{Value, json};

use super::{
    Refusal, antigravity_user_agent, first, list, of, or_empty, provider, results, token_of,
};
use crate::net::{Net, Request};

const REQUEST_TIMEOUT_MS: u64 = 15_000;
const DEFAULT_MAX_RESULTS: f64 = 10.0;
/// How much text around a grounded sentence is kept, in UTF-16 units.
const CONTEXT_BEFORE: usize = 150;
const CONTEXT_AFTER: usize = 250;

/// `{ text, citations, tokens }`.
struct Found {
    text: Value,
    citations: Vec<Value>,
    tokens: Value,
}

fn body(id: &str, query: &str, model: &str, credentials: &Value) -> Option<Value> {
    let messages = json!([{"role": "user", "content": query}]);
    let search = json!([{"type": "web_search"}]);
    let contents = json!([{"role": "user", "parts": [{"text": query}]}]);
    Some(match id {
        "gemini" => json!({"contents": contents, "tools": [{"google_search": {}}]}),
        "antigravity" => json!({
            "project": credentials["projectId"], "model": model, "userAgent": "antigravity",
            "requestType": "search",
            "request": {"contents": contents, "tools": [{"googleSearch": {}}],
                "generationConfig": {"temperature": 1, "maxOutputTokens": 8192}}}),
        // The models made for searching take no tool.
        "openai" if model.to_lowercase().contains("search") => {
            json!({"model": model, "messages": messages})
        }
        "openai" | "minimax" => json!({"model": model, "messages": messages, "tools": search}),
        "xai" => json!({"model": model, "input": messages, "tools": search}),
        "kimi" => json!({"model": model, "messages": messages, "tools": [
            {"type": "builtin_function", "function": {"name": "$web_search"}}]}),
        "perplexity" => json!({"model": model, "messages": messages}),
        "perplexity-agent" => json!({"model": model, "input": query, "tools": search}),
        _ => return None,
    })
}

/// `handleChatSearch`.
pub(super) async fn search<N: Net>(
    id: &str,
    query: &str,
    max_results: &Value,
    credentials: &Value,
    net: &N,
) -> Result<Value, Refusal> {
    let started = net.now_ms();
    let config = &provider(id)["searchViaChat"];
    let model = config["defaultModel"].as_str().unwrap_or_default();
    let Some(body) = body(id, query, model, credentials) else {
        return Err((400, format!("Unsupported chat-search provider: {id}")));
    };
    let Some(token) = token_of(credentials, &["apiKey", "accessToken"]) else {
        let message = "Missing credentials (apiKey or accessToken)";
        return Err((401, message.to_owned()));
    };
    if id == "antigravity" && !truthy(&credentials["projectId"]) {
        let message = "Antigravity account has no projectId — reconnect the account";
        return Err((401, message.to_owned()));
    }
    let limit = max_results.as_f64().filter(|limit| *limit > 0.0);
    let limit = limit.unwrap_or(DEFAULT_MAX_RESULTS).floor() as usize;
    let url = config["endpoint"].as_str().unwrap_or_default();
    let url = url.replacen("{model}", model, 1);
    if url.is_empty() {
        // OpenAI has no address for this in the registry; the original fails the same way.
        return Err((502, "Network error: Failed to parse URL from ".to_owned()));
    }
    let mut headers = vec![("Content-Type", "application/json".to_owned())];
    if id == "gemini" {
        headers.push(("x-goog-api-key", token.to_owned()));
    } else {
        headers.push(("Authorization", format!("Bearer {token}")));
    }
    if id == "antigravity" {
        headers.push(("User-Agent", antigravity_user_agent().to_owned()));
    }
    let request = Request::post(url, super::headers(headers), nr_jsw::stringify(&body));
    let asked = net.now_ms();
    let answer = super::within(net, REQUEST_TIMEOUT_MS, net.fetch(request)).await;
    let mut reply = answer.map_err(|error| {
        if super::timed_out(&error) {
            (504, "Upstream timeout".to_owned())
        } else {
            (502, format!("Network error: {}", error.message))
        }
    })?;
    let latency = net.now_ms() - asked;
    let status = reply.status;
    let data = reply.text().await.ok();
    let Some(data) = data.and_then(|text| nr_jsw::parse(&text)) else {
        return Err((502, format!("Invalid upstream response (status {status})")));
    };
    if !reply.ok() {
        let fallback = json!(format!("Upstream HTTP {status}"));
        let error = &data["error"];
        let message = first(&[&error["message"], error, &data["message"], &fallback]);
        let message = message
            .as_str()
            .map_or_else(|| nr_jsw::stringify(&message), str::to_owned);
        return Err((status, message));
    }
    let found = extract(id, &data);
    let now = results::iso(net.now_ms());
    let citations = found.citations.iter().take(limit).enumerate();
    let rows: Vec<Value> = citations
        .map(|(at, cited)| row(id, cited, at, &now))
        .collect();
    Ok(json!({
        "provider": id,
        "query": query,
        "results": rows,
        "answer": {"source": id, "text": or_empty(found.text), "model": model},
        "usage": {"queries_used": 1, "search_cost_usd": 0, "llm_tokens": found.tokens},
        "metrics": {"response_time_ms": nr_jsw::number(net.now_ms() - started),
            "upstream_latency_ms": nr_jsw::number(latency), "total_results_available": null},
        "errors": [],
    }))
}

/// `toResult`.
fn row(id: &str, cited: &Value, index: usize, now: &str) -> Value {
    json!({
        "title": or_empty(cited["title"].clone()),
        "url": cited["url"],
        "snippet": or_empty(cited["snippet"].clone()),
        "position": index + 1,
        "score": null,
        "published_at": null,
        "favicon_url": null,
        "content": of(cited, &["content"]),
        "metadata": {},
        "citation": {"provider": id, "retrieved_at": now, "rank": index + 1},
        "provider_raw": null,
    })
}

/// `normalizeCitation`: an address or an object that has one.
fn citation(value: &Value) -> Option<Value> {
    match value {
        Value::String(url) if !url.is_empty() => Some(json!({"url": url})),
        Value::Object(_) if truthy(&value["url"]) => Some(value.clone()),
        _ => None,
    }
}

fn citations(value: &Value) -> Vec<Value> {
    list(value).iter().filter_map(citation).collect()
}

/// `{ url, title, snippet }` of a search result inside an answer.
fn hit(item: &Value, snippets: &[&str]) -> Option<Value> {
    let url = of(item, &["url", "link"]);
    truthy(&url).then(|| {
        json!({"url": url, "title": or_empty(item["title"].clone()),
            "snippet": or_empty(of(item, snippets))})
    })
}

/// The results inside the arguments of the tool calls.
fn from_calls(message: &Value, lists: &[&str], snippets: &[&str]) -> Vec<Value> {
    let mut out = Vec::new();
    for call in list(&message["tool_calls"]) {
        let arguments = &call["function"]["arguments"];
        let parsed = match arguments {
            Value::String(text) => nr_jsw::parse(text).unwrap_or(Value::Null),
            other => other.clone(),
        };
        let items = of(&parsed, lists);
        out.extend(list(&items).iter().filter_map(|item| hit(item, snippets)));
    }
    out
}

fn extract(id: &str, data: &Value) -> Found {
    let message = &data["choices"][0]["message"];
    let tokens = &data["usage"]["total_tokens"];
    let (text, citations) = match id {
        "gemini" | "antigravity" => return grounded(id, data),
        "xai" | "perplexity-agent" => blocks(data, id == "perplexity-agent"),
        "openai" => {
            let notes = list(&message["annotations"]).iter();
            let notes = notes
                .map(|note| &note["url_citation"])
                .filter(|cited| truthy(cited));
            let noted: Vec<Value> = notes
                .map(|cited| json!({"url": cited["url"], "title": cited["title"]}))
                .collect();
            let cited = if noted.is_empty() {
                citations(&data["citations"])
            } else {
                noted
            };
            (message["content"].clone(), cited)
        }
        "kimi" => {
            let lists = ["search_results", "results", "references"];
            let cited = from_calls(message, &lists, &["snippet", "summary"]);
            (message["content"].clone(), cited)
        }
        "minimax" => {
            let direct = list(&data["web_search_results"]).iter();
            let direct = direct.filter_map(|item| hit(item, &["snippet", "summary"]));
            let mut cited: Vec<Value> = direct.collect();
            if cited.is_empty() {
                cited = from_calls(message, &["results", "search_results"], &["snippet"]);
            }
            (message["content"].clone(), cited)
        }
        _ => (message["content"].clone(), citations(&data["citations"])),
    };
    let tokens = first(&[tokens, &json!(0)]);
    Found {
        text,
        citations,
        tokens,
    }
}

/// The `output` list of a Responses answer; `results` also reads the hits of a search block.
fn blocks(data: &Value, results: bool) -> (Value, Vec<Value>) {
    let mut text = String::new();
    let mut cited = Vec::new();
    for item in list(&data["output"]) {
        for part in list(&item["content"]) {
            text.push_str(part["text"].as_str().unwrap_or_default());
            for note in list(&part["annotations"]) {
                let own = truthy(&note["url"]);
                cited.extend(citation(if own { note } else { &note["url_citation"] }));
            }
        }
        if results {
            cited.extend(
                list(&item["results"])
                    .iter()
                    .filter_map(|hit_| hit(hit_, &["snippet"])),
            );
        }
    }
    if cited.is_empty() {
        cited = citations(&data["citations"]);
    }
    (json!(text), cited)
}

/// A source of an Antigravity answer with the sentences it stands for.
struct Source {
    url: String,
    title: String,
    snippets: Vec<String>,
    contexts: Vec<String>,
}

fn add(set: &mut Vec<String>, text: &str) {
    if !text.is_empty() && !set.iter().any(|known| known == text) {
        set.push(text.to_owned());
    }
}

/// Gemini's answer; Antigravity wraps it in `response` and names the grounded sentences.
fn grounded(id: &str, data: &Value) -> Found {
    let wrapped = id == "antigravity" && truthy(&data["response"]);
    let data = if wrapped { &data["response"] } else { data };
    let candidate = &data["candidates"][0];
    let parts = list(&candidate["content"]["parts"]).iter();
    let text: String = parts.filter_map(|part| part["text"].as_str()).collect();
    let grounding = &candidate["groundingMetadata"];
    let chunks = list(&grounding["groundingChunks"])
        .iter()
        .map(|chunk| &chunk["web"]);
    let tokens = first(&[&data["usageMetadata"]["totalTokenCount"], &json!(0)]);
    let citations = if id == "gemini" {
        let cited = chunks.filter_map(|web| {
            let url = of(web, &["uri", "url"]);
            truthy(&url).then(|| json!({"url": url, "title": or_empty(web["title"].clone())}))
        });
        cited.collect()
    } else {
        sources(&text, chunks, list(&grounding["groundingSupports"]))
    };
    Found {
        text: json!(text),
        citations,
        tokens,
    }
}

fn sources<'a>(
    text: &str,
    chunks: impl Iterator<Item = &'a Value>,
    supports: &[Value],
) -> Vec<Value> {
    // The same source comes back in several chunks: it stays one citation.
    let mut found: Vec<Source> = Vec::new();
    let mut by_index = Vec::new();
    for web in chunks {
        let url = of(web, &["uri", "url"]);
        let Some(url) = url.as_str() else {
            by_index.push(None);
            continue;
        };
        let known = found.iter().position(|source| source.url == url);
        by_index.push(Some(known.unwrap_or(found.len())));
        if known.is_none() {
            found.push(Source {
                url: url.to_owned(),
                title: web["title"].as_str().unwrap_or_default().to_owned(),
                snippets: Vec::new(),
                contexts: Vec::new(),
            });
        }
    }
    for support in supports {
        let segment = &support["segment"];
        let sentence = segment["text"].as_str().unwrap_or_default();
        let wide = widen(text, segment);
        let wide = if wide.is_empty() { sentence } else { &wide };
        for index in list(&support["groundingChunkIndices"]) {
            let index = index.as_u64().and_then(|index| usize::try_from(index).ok());
            let source = index.and_then(|index| by_index.get(index).copied().flatten());
            if let Some(source) = source.and_then(|source| found.get_mut(source)) {
                add(&mut source.snippets, sentence);
                add(&mut source.contexts, wide);
            }
        }
    }
    let cited = found.into_iter().map(|source| {
        let or = |text: String, other: &str| {
            if text.is_empty() {
                other.to_owned()
            } else {
                text
            }
        };
        let snippet = or(nr_jsw::js_trim(&source.snippets.join(" | ")), &source.title);
        let content = or(nr_jsw::js_trim(&source.contexts.join("\n\n")), &snippet);
        json!({"url": source.url, "title": source.title, "snippet": snippet, "content": content})
    });
    cited.collect()
}

/// `expandSegment`: a grounded sentence with the text around it, cut at whole words.
fn widen(text: &str, segment: &Value) -> String {
    let index = |name: &str| segment[name].as_f64().filter(|at| at.fract() == 0.0);
    let (Some(from), Some(to)) = (index("startIndex"), index("endIndex")) else {
        return String::new();
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    let start = (from - CONTEXT_BEFORE as f64).max(0.0) as usize;
    let end = (to + CONTEXT_AFTER as f64).clamp(0.0, units.len() as f64) as usize;
    let part = units.get(start..end).unwrap_or_default();
    let mut out = nr_jsw::js_trim(&String::from_utf16_lossy(part));
    if start > 0 {
        out = format!("...{}", out.trim_start_matches(|c| !super::is_space(c)));
    }
    if end < units.len() {
        out = format!("{}...", out.trim_end_matches(|c| !super::is_space(c)));
    }
    nr_jsw::js_trim(&out)
}
