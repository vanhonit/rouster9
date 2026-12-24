//! Puts an instruction into the system prompt of a request, wherever its format keeps it:
//! `open-sse/rtk/systemInject.js`, `caveman.js` and `ponytail.js`.
use std::sync::LazyLock;

use nr_jsw::truthy;
use nr_xlate_consts::{CLAUDE_BLOCK, OPENAI_BLOCK, RESPONSES_ITEM, ROLE, config, formats};
use serde_json::{Value, json};

use crate::util::{given, list, set, text};

const SEP: &str = "\n\n";
/// Made by `generate-prompts.mjs` from the original modules.
static PROMPTS: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("prompts.json")).unwrap_or_default());

pub fn inject_caveman(body: &mut Value, format: &str, level: &str) {
    inject_system_prompt(
        body,
        format,
        text(&PROMPTS["caveman"], level).unwrap_or_default(),
    );
}

pub fn inject_ponytail(body: &mut Value, format: &str, level: &str) {
    inject_system_prompt(
        body,
        format,
        text(&PROMPTS["ponytail"], level).unwrap_or_default(),
    );
}

pub fn inject_system_prompt(body: &mut Value, format: &str, prompt: &str) {
    if prompt.is_empty() || !body.is_object() {
        return;
    }
    if is_kiro(body) || format == formats::KIRO {
        return into_kiro(body, prompt);
    }
    // Claude and Gemini bodies also have messages[] or contents[], but refuse a system role in
    // them: the format decides before the shape.
    match format {
        formats::CLAUDE => return into_claude(body, prompt),
        formats::GEMINI | formats::GEMINI_CLI | formats::VERTEX | formats::ANTIGRAVITY => {
            return into_gemini(body, prompt);
        }
        _ => {}
    }
    if let Some(current) = text(body, "instructions") {
        let new = appended(current, prompt);
        set(body, "instructions", Value::String(new));
    } else if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
        into_messages(messages, prompt, false);
    } else if let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) {
        into_messages(input, prompt, true);
    }
}

fn is_kiro(body: &Value) -> bool {
    let Some(state) = body.get("conversationState") else {
        return false;
    };
    let is_turn = |item: &Value| {
        given(item, "userInputMessage").is_some()
            || given(item, "assistantResponseMessage").is_some()
    };
    list(state, "history").iter().any(is_turn)
        || state
            .get("currentMessage")
            .is_some_and(|current| given(current, "userInputMessage").is_some())
}

/// Whether the prompt is there as a paragraph block of its own, not inside other text.
fn has_prompt(text: &str, prompt: &str) -> bool {
    text == prompt || text.split(SEP).any(|part| part == prompt)
}

fn appended(current: &str, prompt: &str) -> String {
    if current.is_empty() {
        prompt.to_owned()
    } else if has_prompt(current, prompt) {
        current.to_owned()
    } else {
        format!("{current}{SEP}{prompt}")
    }
}

/// Chat messages, or the message items of a Responses input.
fn into_messages(messages: &mut Vec<Value>, prompt: &str, responses: bool) {
    let is_system = |message: &Value| {
        let role = text(message, "role");
        (role == Some(ROLE::SYSTEM) || role == Some(ROLE::DEVELOPER))
            && (!responses || text(message, "type") == Some(RESPONSES_ITEM::MESSAGE))
    };
    if messages
        .iter()
        .any(|message| is_system(message) && holds_prompt(message, prompt))
    {
        return;
    }
    let kind = if responses {
        RESPONSES_ITEM::INPUT_TEXT
    } else {
        OPENAI_BLOCK::TEXT
    };
    let block = json!({"type": kind, "text": prompt});
    let Some(message) = messages.iter_mut().find(|message| is_system(message)) else {
        let new = if responses {
            json!({"type": RESPONSES_ITEM::MESSAGE, "role": ROLE::SYSTEM, "content": [block]})
        } else {
            json!({"role": ROLE::SYSTEM, "content": prompt})
        };
        messages.insert(0, new);
        return;
    };
    let new = match message.get_mut("content") {
        Some(Value::Array(blocks)) => return blocks.push(block),
        Some(Value::String(current)) => Value::String(appended(current, prompt)),
        _ if responses => json!([block]),
        _ => json!(prompt),
    };
    set(message, "content", new);
}

fn holds_prompt(message: &Value, prompt: &str) -> bool {
    text(message, "content").is_some_and(|content| has_prompt(content, prompt))
        || list(message, "content")
            .iter()
            .filter_map(|part| text(part, "text"))
            .any(|part| has_prompt(part, prompt))
}

fn into_claude(body: &mut Value, prompt: &str) {
    let new = match body.get_mut("system") {
        Some(Value::Array(blocks)) => return into_claude_blocks(blocks, prompt),
        Some(Value::String(current)) => appended(current, prompt),
        _ => prompt.to_owned(),
    };
    set(body, "system", Value::String(new));
}

/// Before the last cached block, so the cache still covers the prompt. But an account login is
/// refused unless the Claude Code identity comes first, so nothing goes in front of that.
fn into_claude_blocks(blocks: &mut Vec<Value>, prompt: &str) {
    if blocks
        .iter()
        .any(|block| text(block, "text") == Some(prompt))
    {
        return;
    }
    let cached = blocks
        .iter()
        .rposition(|block| given(block, "cache_control").is_some());
    let mut at = cached.unwrap_or(blocks.len());
    let there = blocks.get(at).and_then(|block| text(block, "text"));
    if there.is_some_and(|text| text.starts_with(config::CLAUDE_SYSTEM_PROMPT)) {
        at += 1;
    }
    blocks.insert(at, json!({"type": CLAUDE_BLOCK::TEXT, "text": prompt}));
}

fn into_gemini(body: &mut Value, prompt: &str) {
    // Antigravity wraps the Gemini request.
    let wrapped = body
        .get("request")
        .is_some_and(|inner| inner.is_object() || inner.is_array());
    let target = if wrapped { &mut body["request"] } else { body };
    let key = if target.get("system_instruction").is_some() {
        "system_instruction"
    } else {
        "systemInstruction"
    };
    let parts = target
        .get_mut(key)
        .and_then(|system| system.get_mut("parts"));
    if let Some(parts) = parts.and_then(Value::as_array_mut) {
        if !parts.iter().any(|part| text(part, "text") == Some(prompt)) {
            parts.push(json!({"text": prompt}));
        }
        return;
    }
    set(target, key, json!({"parts": [{"text": prompt}]}));
}

/// Kiro refuses a system prompt field, so the text goes into the first user turn.
fn into_kiro(body: &mut Value, prompt: &str) {
    let Some(state) = body.get_mut("conversationState") else {
        return;
    };
    let in_history = list(state, "history")
        .iter()
        .position(|item| given(item, "userInputMessage").is_some());
    let turn = match in_history {
        Some(at) => &mut state["history"][at],
        None => match state.get_mut("currentMessage") {
            Some(current) => current,
            None => return,
        },
    };
    let Some(message) = turn
        .get_mut("userInputMessage")
        .filter(|found| truthy(found))
    else {
        return;
    };
    let new = appended(text(message, "content").unwrap_or_default(), prompt);
    if text(message, "content") != Some(&new) {
        set(message, "content", Value::String(new));
    }
}
