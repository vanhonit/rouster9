//! The client of a Headroom proxy, which shortens the messages of a request:
//! `open-sse/rtk/headroom.js`.
use std::sync::LazyLock;

use nr_jsw::{self as js, truthy};
use nr_xlate_consts::{RESPONSES_ITEM, ROLE, formats};
use nr_xlate_shared::request_openai_responses as responses;
use regex::Regex;
use serde_json::{Value, json};
use url::Url;

use crate::project::{self, Projection};
use crate::util::{given, list, number_or_zero, set, text, to_fixed};

const DEFAULT_TIMEOUT_MS: f64 = 3000.0;
const SHRINK_RATIO: f64 = 0.05;

pub struct FetchFailure {
    pub code: Option<String>,
    pub message: String,
}

/// Sends one JSON request and answers the status and the text.
pub trait HeadroomFetch {
    fn post_json(
        &mut self,
        url: &str,
        body: String,
        timeout_ms: f64,
    ) -> Result<(u16, String), FetchFailure>;
}

pub struct HeadroomOptions {
    pub enabled: bool,
    pub url: String,
    pub model: Value,
    pub format: String,
    pub compress_user_messages: bool,
    /// The setting as it is saved.
    pub timeout_ms: Value,
}

/// One compression; an error is the reason for leaving the request as it is.
struct Run<'a> {
    options: &'a HeadroomOptions,
    fetch: &'a mut dyn HeadroomFetch,
    diagnostics: &'a mut Value,
}

/// Shortens the messages in `body`. Answers what the proxy said, or null when nothing changed;
/// `diagnostics` then holds the reason.
pub fn compress_with_headroom(
    body: &mut Value,
    options: &HeadroomOptions,
    fetch: &mut dyn HeadroomFetch,
    diagnostics: &mut Value,
) -> Value {
    let refused = if !options.enabled {
        Some("disabled")
    } else if options.url.is_empty() {
        Some("missing proxy URL")
    } else if !truthy(body) {
        Some("missing request body")
    } else {
        None
    };
    if let Some(reason) = refused {
        set(diagnostics, "reason", json!(reason));
        return Value::Null;
    }
    set(diagnostics, "before", sizes(body));
    let mut run = Run {
        options,
        fetch,
        diagnostics,
    };
    match run.compress(body) {
        Ok(stats) => {
            set(diagnostics, "after", sizes(body));
            stats
        }
        Err(reason) => {
            set(diagnostics, "reason", json!(reason));
            Value::Null
        }
    }
}

impl Run<'_> {
    fn compress(&mut self, body: &mut Value) -> Result<Value, String> {
        let format = self.options.format.as_str();
        if let Some(outputs) = project::tool_outputs(body, format) {
            if outputs.messages.is_empty() {
                return Err("no eligible plain-text tool output".into());
            }
            let data = self.call(json!(outputs.messages))?;
            outputs.apply_tool_outputs(body, &data["messages"])?;
            return Ok(data);
        }
        match format {
            formats::CLAUDE => {
                let found = project::claude(body);
                let found = found.ok_or("Claude request has no eligible text content")?;
                self.replace(body, &found, "Claude")
            }
            formats::OPENAI_RESPONSES => self.compress_responses(body),
            formats::KIRO => {
                let found = project::kiro(body);
                let found = found.ok_or("Kiro request did not project to messages[]")?;
                self.replace(body, &found, "Kiro")
            }
            formats::COMMANDCODE => {
                let found = project::command_code(body);
                let found = found.ok_or("CommandCode request did not project to messages[]")?;
                self.replace(body, &found, "CommandCode")
            }
            _ => self.compress_openai(body),
        }
    }

    fn replace(
        &mut self,
        body: &mut Value,
        found: &Projection,
        label: &str,
    ) -> Result<Value, String> {
        let data = self.call(json!(found.messages))?;
        found.apply(body, &data["messages"], label)?;
        Ok(data)
    }

    fn compress_openai(&mut self, body: &mut Value) -> Result<Value, String> {
        let is_list = |key: &&str| body.get(*key).is_some_and(Value::is_array);
        let Some(key) = ["messages", "input"].into_iter().find(is_list) else {
            let format = Some(self.options.format.as_str()).filter(|format| !format.is_empty());
            let format = format.unwrap_or("unknown");
            return Err(format!("unsupported {format} request shape"));
        };
        let data = self.call(body[key].clone())?;
        set(body, key, data["messages"].clone());
        Ok(data)
    }

    /// The proxy reads only chat messages, so the input is translated there and back.
    fn compress_responses(&mut self, body: &mut Value) -> Result<Value, String> {
        let unexpected = |error: String| {
            let error = error
                .split_once(": ")
                .map_or(error.as_str(), |(_, text)| text);
            format!("unexpected error: {error}")
        };
        let model = &self.options.model;
        let stream = Value::Bool(false);
        let mut chat = responses::openai_responses_to_open_ai_request(
            model.clone(),
            body.clone(),
            stream.clone(),
            nr_jsw::undefined(),
        )
        .map_err(unexpected)?;
        if !chat.get("messages").is_some_and(Value::is_array) {
            return Err("openai-responses request did not translate to messages[]".into());
        }
        let data = self.call(chat["messages"].clone())?;
        // The original throws here; the translator would leave the message out.
        if list(&data, "messages").iter().any(Value::is_null) {
            let error = "Cannot read properties of null (reading 'role')";
            return Err(unexpected(error.to_owned()));
        }
        // Without its input the request is built again from the messages.
        js::delete(&mut chat, "input");
        set(&mut chat, "messages", data["messages"].clone());
        let new = responses::openai_to_open_ai_responses_request(
            model.clone(),
            chat,
            stream,
            nr_jsw::undefined(),
        )
        .map_err(unexpected)?;
        if let Some(input) = new.get("input").filter(|input| input.is_array()) {
            set(body, "input", input.clone());
        }
        Ok(data)
    }

    fn call(&mut self, messages: Value) -> Result<Value, String> {
        let endpoint = compress_endpoint(&self.options.url);
        set(self.diagnostics, "endpoint", json!(masked(&endpoint)));
        let mut payload = json!({"messages": messages});
        if !nr_jsw::is_undefined(&self.options.model) {
            set(&mut payload, "model", self.options.model.clone());
        }
        if self.options.compress_user_messages {
            set(
                &mut payload,
                "config",
                json!({"compress_user_messages": true}),
            );
        }
        let limit = self.options.timeout_ms.as_f64();
        let limit = limit
            .filter(|limit| *limit > 0.0)
            .unwrap_or(DEFAULT_TIMEOUT_MS);
        let answer = self
            .fetch
            .post_json(&endpoint, js::stringify(&payload), limit);
        let (status, answer) = answer.map_err(|failure| {
            let message = scrubbed(&failure.message);
            let code = failure
                .code
                .map_or(String::new(), |code| format!("{code}: "));
            format!("request failed: {code}{message}")
        })?;
        if !(200..300).contains(&status) {
            return Err(format!("proxy returned HTTP {status}"));
        }
        let data: Value =
            serde_json::from_str(&answer).map_err(|error| format!("unexpected error: {error}"))?;
        if !data.get("messages").is_some_and(Value::is_array) {
            return Err("proxy response missing messages[]".into());
        }
        Ok(data)
    }
}

/// `buildCompressEndpoint`. A setting that is no address still gives one, which then fails.
fn compress_endpoint(url: &str) -> String {
    if let Ok(mut parsed) = Url::parse(url) {
        if !parsed.cannot_be_a_base() {
            let path = parsed.path();
            let path = format!("{}/v1/compress", path.strip_suffix('/').unwrap_or(path));
            parsed.set_path(&path);
        }
        parsed.set_fragment(None);
        return parsed.into();
    }
    let raw = url.split('#').next().unwrap_or_default();
    let mut parts = raw.split('?');
    let base = parts.next().unwrap_or_default();
    let endpoint = format!("{}/v1/compress", base.strip_suffix('/').unwrap_or(base));
    match parts.next().filter(|query| !query.is_empty()) {
        Some(query) => format!("{endpoint}?{query}"),
        None => endpoint,
    }
}

static USER_INFO: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"//[^/@\s]+@").ok());
static QUERY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(https?://[^\s?#]+)[?#][^\s)]*").ok());

/// The endpoint for the log, without the login and the query: both may hold a secret.
fn masked(endpoint: &str) -> String {
    if let Ok(mut parsed) = Url::parse(endpoint) {
        // Both fail only for an address that has no login.
        let _ = parsed.set_username("");
        let _ = parsed.set_password(None);
        parsed.set_query(None);
        parsed.set_fragment(None);
        return parsed.into();
    }
    let Some(user_info) = USER_INFO.as_ref() else {
        return String::new();
    };
    let clean = user_info.replace(endpoint, "//");
    clean
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn scrubbed(message: &str) -> String {
    let (Some(user_info), Some(query)) = (USER_INFO.as_ref(), QUERY.as_ref()) else {
        return String::new();
    };
    let clean = user_info.replace_all(message, "//");
    query.replace_all(&clean, "$1").into_owned()
}

fn bytes(value: Option<&Value>) -> usize {
    value.map_or(0, |value| js::stringify(value).len())
}

/// `captureSizeSnapshot`
fn sizes(body: &Value) -> Value {
    let at = |path: &str| body.pointer(path).filter(|value| value.is_array());
    let messages = [
        "/messages",
        "/input",
        "/params/messages",
        "/request/contents",
        "/contents",
    ]
    .into_iter()
    .find_map(at)
    .cloned()
    .or_else(|| Some(json!(project::kiro(body)?.messages)));
    let tools = [Some(body), body.get("params"), body.get("request")];
    let tools = tools
        .into_iter()
        .flatten()
        .find_map(|part| given(part, "tools"));
    let history = messages.as_ref().and_then(Value::as_array);
    let history = history.map_or(Vec::new(), |messages| {
        messages
            .iter()
            .filter(|message| is_tool_history(message))
            .cloned()
            .collect()
    });
    json!({
        "bodyBytes": bytes(Some(body)),
        "messageBytes": bytes(messages.as_ref()),
        "toolSchemaBytes": tools.map_or(2, |tools| bytes(Some(tools))),
        "toolHistoryBytes": bytes(Some(&json!(history))),
    })
}

fn is_tool_history(message: &Value) -> bool {
    let calls = message.get("tool_calls").map(nr_jsw::props::length);
    let is_block = |part: &Value| {
        let kinds = ["tool_use", "tool_result", "tool-call", "tool-result"];
        text(part, "type").is_some_and(|kind| kinds.contains(&kind))
    };
    matches!(text(message, "role"), Some(role) if role == ROLE::TOOL || role == "function")
        || calls.is_some_and(|length| truthy(&length))
        || text(message, "type") == Some(RESPONSES_ITEM::FUNCTION_CALL_OUTPUT)
        || list(message, "parts").iter().any(|part| {
            given(part, "functionResponse").is_some() || given(part, "functionCall").is_some()
        })
        || list(message, "content").iter().any(is_block)
}

pub fn format_headroom_log(stats: &Value) -> Option<String> {
    if !truthy(stats) {
        return None;
    }
    let [before, after, delta] =
        ["tokens_before", "tokens_after", "tokens_saved"].map(|key| number_or_zero(stats, key));
    let share = if before > 0.0 {
        to_fixed(delta / before * 100.0, 1)
    } else {
        "0".into()
    };
    let number = js::number_to_string;
    let after = if after == 0.0 {
        String::new()
    } else {
        format!(" after={}", number(after))
    };
    let (delta, before) = (number(delta), number(before));
    Some(format!(
        "reported token delta={delta} before={before}{after} ({share}%)"
    ))
}

pub fn format_headroom_size_log(diagnostics: &Value) -> String {
    let (Some(before), Some(after)) = (given(diagnostics, "before"), given(diagnostics, "after"))
    else {
        return String::new();
    };
    let [old, new] = [before, after].map(|size| number_or_zero(size, "bodyBytes"));
    let effective = if old > 0.0 {
        (old - new) / old * 100.0
    } else {
        0.0
    };
    let change = |name: &str, key: &str| {
        let [old, new] =
            [before, after].map(|size| js::number_to_string(number_or_zero(size, key)));
        format!("{name}={old}B→{new}B")
    };
    let changes = [
        change("body", "bodyBytes"),
        change("messages", "messageBytes"),
        change("tools", "toolSchemaBytes"),
        change("toolHistory", "toolHistoryBytes"),
    ];
    format!(
        "{} effective={}%",
        changes.join(" "),
        to_fixed(effective, 1)
    )
}

/// Whether the proxy reports savings that the request does not show.
pub fn is_headroom_phantom_savings(stats: &Value, diagnostics: &Value) -> bool {
    let size = |when: &str, key: &str| {
        diagnostics
            .get(when)
            .map_or(0.0, |size| number_or_zero(size, key))
    };
    number_or_zero(stats, "tokens_saved") > 0.0
        && ["bodyBytes", "messageBytes"].iter().all(|key| {
            let (before, after) = (size("before", key), size("after", key));
            before > 0.0 && after > 0.0 && after >= before * (1.0 - SHRINK_RATIO)
        })
}
