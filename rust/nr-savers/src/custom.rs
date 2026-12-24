//! The user's own prompt with its example conversation: `open-sse/rtk/customPrompt.js`.
use nr_jsw as js;
use nr_xlate_consts::{CLAUDE_BLOCK, OPENAI_BLOCK, RESPONSES_ITEM, ROLE, formats};
use serde_json::{Value, json};

use crate::inject::inject_system_prompt;
use crate::util::{given, list, set, text};

const GEMINI_MODEL: &str = "model";

/// How a format writes one message.
#[derive(Clone, Copy)]
enum Shape {
    Chat,
    CommandCode,
    Gemini,
    Responses,
}

impl Shape {
    fn message(self, role: &str, words: &str) -> Value {
        match self {
            Self::Chat => json!({"role": role, "content": words}),
            Self::CommandCode => {
                json!({"role": role, "content": [{"type": OPENAI_BLOCK::TEXT, "text": words}]})
            }
            Self::Gemini => json!({"role": role, "parts": [{"text": words}]}),
            Self::Responses => {
                let kind = if role == ROLE::USER {
                    RESPONSES_ITEM::INPUT_TEXT
                } else {
                    RESPONSES_ITEM::OUTPUT_TEXT
                };
                let content = json!([{"type": kind, "text": words}]);
                json!({"type": RESPONSES_ITEM::MESSAGE, "role": role, "content": content})
            }
        }
    }

    fn assistant(self) -> &'static str {
        match self {
            Self::Gemini => GEMINI_MODEL,
            _ => ROLE::ASSISTANT,
        }
    }
}

/// `pairs` is a list of `{user, assistant}`. Answers whether anything was put in.
pub fn inject_custom_prompt(body: &mut Value, format: &str, prompt: &Value, pairs: &Value) -> bool {
    let prompt = prompt.as_str().unwrap_or_default();
    let has_prompt = !js::trim(prompt).is_empty();
    let system = if has_prompt { prompt } else { "" };
    let applied = put_pairs(body, format, pairs, system).unwrap_or(false);
    if !has_prompt {
        return applied;
    }
    // Kiro got the prompt together with the first example.
    if applied && is_kiro(body) {
        return true;
    }
    if format == formats::COMMANDCODE && given(body, "params").is_some() {
        inject_system_prompt(&mut body["params"], formats::CLAUDE, prompt);
    } else {
        inject_system_prompt(body, format, prompt);
    }
    true
}

fn is_kiro(body: &Value) -> bool {
    let current = body.pointer("/conversationState/currentMessage/userInputMessage");
    current.is_some_and(nr_jsw::truthy)
}

/// `None` where the original throws and goes on without the examples.
fn put_pairs(body: &mut Value, format: &str, pairs: &Value, system: &str) -> Option<bool> {
    let pairs = pairs.as_array().filter(|pairs| !pairs.is_empty())?;
    let pairs: Option<Vec<_>> = pairs
        .iter()
        .map(|pair| Some((text(pair, "user")?, text(pair, "assistant")?)))
        .collect();
    let pairs = pairs?;
    if given(body, "previous_response_id").is_some() || given(body, "conversation").is_some() {
        return Some(false);
    }
    if is_kiro(body) {
        return put_kiro(body, &pairs, system);
    }
    let is_list = |value: &Value, key: &str| value.get(key).is_some_and(Value::is_array);
    let wrapped = body
        .get("request")
        .is_some_and(|inner| is_list(inner, "contents"));
    if wrapped {
        return prepend(&mut body["request"], "contents", &pairs, Shape::Gemini);
    }
    if is_list(body, "contents") {
        return prepend(body, "contents", &pairs, Shape::Gemini);
    }
    let params = body.get("params");
    if format == formats::COMMANDCODE && params.is_some_and(|params| is_list(params, "messages")) {
        return prepend(&mut body["params"], "messages", &pairs, Shape::CommandCode);
    }
    if is_list(body, "messages") {
        return prepend(body, "messages", &pairs, Shape::Chat);
    }
    if is_list(body, "input") || text(body, "input").is_some() {
        return prepend(body, "input", &pairs, Shape::Responses);
    }
    Some(false)
}

/// Puts the examples after the system messages, unless they are there already.
fn prepend(body: &mut Value, key: &str, pairs: &[(&str, &str)], shape: Shape) -> Option<bool> {
    let mut items = match body.get(key)? {
        Value::String(words) => vec![Shape::Responses.message(ROLE::USER, words)],
        Value::Array(items) => items.clone(),
        _ => return None,
    };
    let is_system = |item: &Value| matches!(text(item, "role"), Some(role) if role == ROLE::SYSTEM || role == ROLE::DEVELOPER);
    let start = items.iter().take_while(|item| is_system(item)).count();
    if items
        .get(start)
        .is_none_or(|first| !nr_jsw::truthy(first) || is_tool_answer(first))
    {
        return Some(false);
    }
    let examples: Vec<Value> = pairs
        .iter()
        .flat_map(|(user, reply)| {
            [
                shape.message(ROLE::USER, user),
                shape.message(shape.assistant(), reply),
            ]
        })
        .collect();
    let same = |(at, example): (usize, &Value)| {
        items.get(start + at).is_some_and(|item| {
            item.get("role") == example.get("role") && words_of(item) == words_of(example)
        })
    };
    if examples.iter().enumerate().all(same) {
        return Some(false);
    }
    items.splice(start..start, examples);
    set(body, key, Value::Array(items));
    Some(true)
}

/// An answer to a tool call must stay right after that call.
fn is_tool_answer(item: &Value) -> bool {
    let kind = text(item, "type");
    let first = |key: &str| item.get(key).and_then(|parts| parts.get(0));
    text(item, "role") == Some(ROLE::TOOL)
        || kind == Some(RESPONSES_ITEM::FUNCTION_CALL_OUTPUT)
        || kind == Some(RESPONSES_ITEM::CUSTOM_TOOL_CALL_OUTPUT)
        || first("parts").is_some_and(|part| given(part, "functionResponse").is_some())
        || first("content").and_then(|part| text(part, "type")) == Some(CLAUDE_BLOCK::TOOL_RESULT)
}

/// The text of a message that holds nothing else.
fn words_of(message: &Value) -> Option<&Value> {
    let content = message.get("content").filter(|content| !content.is_null());
    match content.or_else(|| message.get("parts"))? {
        Value::Array(parts) if parts.len() == 1 => parts[0].get("text"),
        content @ Value::String(_) => Some(content),
        _ => None,
    }
}

/// Kiro has no system field: the prompt opens the first example.
fn put_kiro(body: &mut Value, pairs: &[(&str, &str)], system: &str) -> Option<bool> {
    let state = body.get_mut("conversationState")?;
    let model = state
        .pointer("/currentMessage/userInputMessage/modelId")
        .cloned();
    let mut examples = Vec::new();
    for (at, (user, reply)) in pairs.iter().enumerate() {
        let user = if at == 0 && !system.is_empty() {
            format!("{system}\n\n{user}")
        } else {
            (*user).to_owned()
        };
        let mut message = json!({"content": user});
        if let Some(model) = &model {
            set(&mut message, "modelId", model.clone());
        }
        examples.push(json!({"userInputMessage": message}));
        examples.push(json!({"assistantResponseMessage": {"content": reply}}));
    }
    let content = |turn: &Value| {
        ["userInputMessage", "assistantResponseMessage"]
            .iter()
            .find_map(|key| turn.get(*key)?.get("content").cloned())
    };
    let history = list(state, "history");
    let same = |(at, example): (usize, &Value)| {
        let key = if at % 2 == 0 {
            "userInputMessage"
        } else {
            "assistantResponseMessage"
        };
        let there = history
            .get(at)
            .and_then(|turn| turn.get(key)?.get("content"));
        there.is_some() && there == content(example).as_ref()
    };
    if !examples.iter().enumerate().all(same) {
        // A history that is no list cannot be continued.
        if given(state, "history").is_some_and(|history| !history.is_array()) {
            return None;
        }
        examples.extend(history.iter().cloned());
        set(state, "history", Value::Array(examples));
    }
    Some(true)
}
