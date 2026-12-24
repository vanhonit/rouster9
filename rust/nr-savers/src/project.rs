//! The texts of a request that Headroom may shorten, as OpenAI messages, and the way back.
//! Only these texts are replaced: documents, signed thinking, tool calls and ids stay as they are.
use nr_jsw as js;
use nr_xlate_consts::{CLAUDE_BLOCK, OPENAI_BLOCK, RESPONSES_ITEM, ROLE, formats};
use serde_json::{Value, json};

use crate::util::{given, length, list, set, text};

const MAX_DEPTH: usize = 8;
const TOOL_CALL: &str = "tool-call";
const TOOL_RESULT: &str = "tool-result";

/// Where a text is in the body.
#[derive(Clone)]
enum Step {
    Key(&'static str),
    At(usize),
}
type Place = Vec<Step>;

#[derive(Default)]
pub struct Projection {
    pub messages: Vec<Value>,
    /// The place of each message; none for one that is only context.
    places: Vec<Option<Place>>,
}

fn join(place: &[Step], steps: &[Step]) -> Place {
    [place, steps].concat()
}

fn find<'a>(body: &'a mut Value, place: &[Step]) -> Option<&'a mut Value> {
    place.iter().try_fold(body, |value, step| match step {
        Step::Key(key) => value.get_mut(*key),
        Step::At(at) => value.get_mut(*at),
    })
}

impl Projection {
    /// Adds `value` when it is text; `extra` holds fields of the message, missing ones as `None`.
    fn add(
        &mut self,
        role: Option<&Value>,
        value: Option<&Value>,
        place: Place,
        extra: &[(&str, Option<Value>)],
    ) {
        let Some(words) = value.filter(|value| value.is_string()) else {
            return;
        };
        let mut message = json!({});
        if let Some(role) = role {
            set(&mut message, "role", role.clone());
        }
        set(&mut message, "content", words.clone());
        for (key, value) in extra {
            if let Some(value) = value {
                set(&mut message, key, value.clone());
            }
        }
        self.messages.push(message);
        self.places.push(Some(place));
    }

    fn add_calls(&mut self, calls: Vec<Value>) {
        let message = json!({"role": ROLE::ASSISTANT, "content": "", "tool_calls": calls});
        self.messages.push(message);
        self.places.push(None);
    }

    /// Takes over the shortened messages, all or none of them. `Err` is the reason for none.
    pub fn apply(&self, body: &mut Value, answer: &Value, label: &str) -> Result<(), String> {
        let answer = answer.as_array().map_or(&[][..], Vec::as_slice);
        if answer.len() != self.messages.len() {
            return Err(format!(
                "proxy response did not match {label} message count"
            ));
        }
        let mut new = Vec::new();
        for (expected, actual) in self.messages.iter().zip(answer) {
            let same = |key: &str| actual.get(key) == expected.get(key);
            if !nr_jsw::truthy(actual) || !same("role") || !same("tool_call_id") {
                return Err(format!(
                    "proxy response did not preserve {label} message order"
                ));
            }
            let words = words_of(actual);
            new.push(words.ok_or_else(|| format!("proxy response missing {label} text content"))?);
        }
        for (place, words) in self.places.iter().zip(new) {
            put(body, place.as_ref(), words);
        }
        Ok(())
    }

    /// The same for tool answers, which only ever get shorter.
    pub fn apply_tool_outputs(&self, body: &mut Value, answer: &Value) -> Result<(), String> {
        let answer = answer.as_array().map_or(&[][..], Vec::as_slice);
        if answer.len() != self.messages.len() {
            return Err("proxy response did not match tool-output count".into());
        }
        let mut new = Vec::new();
        for (expected, actual) in self.messages.iter().zip(answer) {
            let words = text(actual, "content").filter(|_| {
                text(actual, "role") == Some(ROLE::TOOL)
                    && actual.get("tool_call_id") == expected.get("tool_call_id")
            });
            new.push(
                words.ok_or(
                    "proxy response did not preserve tool-output IDs, order, roles or text",
                )?,
            );
        }
        for ((place, old), words) in self.places.iter().zip(&self.messages).zip(new) {
            let old = text(old, "content").unwrap_or_default();
            if !js::trim(words).is_empty() && length(words) < length(old) {
                put(body, place.as_ref(), words.to_owned());
            }
        }
        Ok(())
    }
}

fn put(body: &mut Value, place: Option<&Place>, words: String) {
    if let Some(target) = place.and_then(|place| find(body, place)) {
        *target = Value::String(words);
    }
}

fn words_of(message: &Value) -> Option<String> {
    let parts = match message.get("content")? {
        Value::String(words) => return Some(words.clone()),
        Value::Array(parts) => parts,
        _ => return None,
    };
    let words = parts
        .iter()
        .filter_map(|part| part.as_str().or_else(|| text(part, "text")));
    let words: Vec<_> = words.collect();
    (!words.is_empty()).then(|| words.join("\n"))
}

/// A Responses input with more than messages: a round trip through chat messages would lose items.
pub fn has_tool_items(body: &Value) -> bool {
    list(body, "input").iter().any(|item| {
        item.is_object() && text(item, "type").is_some_and(|kind| kind != RESPONSES_ITEM::MESSAGE)
    })
}

/// Only the plain tool answers of a Responses or Gemini request; `None` for the other formats.
pub fn tool_outputs(body: &Value, format: &str) -> Option<Projection> {
    let mut found = Projection::default();
    if format == formats::OPENAI_RESPONSES && has_tool_items(body) {
        for (at, item) in list(body, "input").iter().enumerate() {
            if text(item, "type") == Some(RESPONSES_ITEM::FUNCTION_CALL_OUTPUT) {
                let place = vec![Step::Key("input"), Step::At(at), Step::Key("output")];
                found.visit(item.get("output"), place, 0);
            }
        }
        return Some(found);
    }
    let gemini = [
        formats::GEMINI,
        formats::GEMINI_CLI,
        formats::ANTIGRAVITY,
        formats::VERTEX,
    ];
    if !gemini.contains(&format) {
        return None;
    }
    let inner = body
        .get("request")
        .filter(|request| given(request, "contents").is_some());
    let mut root = Vec::new();
    if inner.is_some() {
        root.push(Step::Key("request"));
    }
    root.push(Step::Key("contents"));
    let contents = inner.unwrap_or(body).get("contents")?.as_array()?;
    for (at, content) in contents.iter().enumerate() {
        for (part_at, part) in list(content, "parts").iter().enumerate() {
            let Some(answer) = given(part, "functionResponse") else {
                continue;
            };
            let steps = [
                Step::At(at),
                Step::Key("parts"),
                Step::At(part_at),
                Step::Key("functionResponse"),
                Step::Key("response"),
            ];
            found.visit(answer.get("response"), join(&root, &steps), 0);
        }
    }
    Some(found)
}

impl Projection {
    fn visit(&mut self, value: Option<&Value>, place: Place, depth: usize) {
        let Some(value) = value.filter(|_| depth <= MAX_DEPTH) else {
            return;
        };
        match value {
            Value::String(words) => {
                // JSON must stay JSON.
                let is_json = serde_json::from_str::<serde::de::IgnoredAny>(words).is_ok();
                if js::trim(words).is_empty() || is_json {
                    return;
                }
                let id = json!(format!("headroom-tool-{}", self.messages.len()));
                let extra = [("tool_call_id", Some(id)), ("content", Some(json!(words)))];
                self.add(Some(&json!(ROLE::TOOL)), Some(value), place, &extra[..1]);
                // The original names the id before the text.
                if let Some(message) = self.messages.last_mut() {
                    *message = json!({
                        "role": ROLE::TOOL, "tool_call_id": message["tool_call_id"],
                        "content": words,
                    });
                }
            }
            Value::Array(items) => {
                for (at, item) in items.iter().enumerate() {
                    self.visit(Some(item), join(&place, &[Step::At(at)]), depth + 1);
                }
            }
            Value::Object(_) => {
                let kind = given(value, "type");
                let is_text =
                    |kind: &Value| kind == OPENAI_BLOCK::TEXT || kind == RESPONSES_ITEM::INPUT_TEXT;
                if kind.is_some_and(|kind| !is_text(kind)) {
                    return;
                }
                for key in ["result", "output", "content", "text"] {
                    self.visit(value.get(key), join(&place, &[Step::Key(key)]), depth + 1);
                }
            }
            _ => {}
        }
    }

    /// Text, or the text blocks of a list.
    fn add_content(
        &mut self,
        role: Option<&Value>,
        content: Option<&Value>,
        place: Place,
        extra: &[(&str, Option<Value>)],
    ) {
        let Some(Value::Array(blocks)) = content else {
            return self.add(role, content, place, extra);
        };
        for (at, block) in blocks.iter().enumerate() {
            if text(block, "type") == Some(CLAUDE_BLOCK::TEXT) {
                let place = join(&place, &[Step::At(at), Step::Key("text")]);
                self.add(role, block.get("text"), place, extra);
            }
        }
    }
}

/// `{id, type, function: {name, arguments}}` without the fields that are missing.
fn tool_call(id: Option<&Value>, name: Option<&Value>, input: &Value) -> Value {
    let mut call = json!({});
    if let Some(id) = id {
        set(&mut call, "id", id.clone());
    }
    let mut function = json!({});
    if let Some(name) = name {
        set(&mut function, "name", name.clone());
    }
    set(&mut function, "arguments", json!(js::stringify(input)));
    set(&mut call, "type", json!(OPENAI_BLOCK::FUNCTION));
    set(&mut call, "function", function);
    call
}

pub fn claude(body: &Value) -> Option<Projection> {
    let messages = body.get("messages")?.as_array()?;
    let mut found = Projection::default();
    let system = vec![Step::Key("system")];
    found.add_content(Some(&json!(ROLE::SYSTEM)), body.get("system"), system, &[]);
    for (at, message) in messages.iter().enumerate() {
        let place = [Step::Key("messages"), Step::At(at), Step::Key("content")];
        let blocks = list(message, "content");
        let is = |block: &Value, kind: &str| text(block, "type") == Some(kind);
        let calls: Vec<_> = blocks
            .iter()
            .filter(|block| is(block, CLAUDE_BLOCK::TOOL_USE))
            .map(|block| {
                let input = given(block, "input").cloned().unwrap_or_else(|| json!({}));
                tool_call(block.get("id"), block.get("name"), &input)
            })
            .collect();
        if text(message, "role") == Some(ROLE::ASSISTANT) && !calls.is_empty() {
            found.add_calls(calls);
        }
        let content = message.get("content");
        found.add_content(message.get("role"), content, place.to_vec(), &[]);
        for (block_at, block) in blocks.iter().enumerate() {
            if is(block, CLAUDE_BLOCK::TOOL_RESULT) {
                let place = join(&place, &[Step::At(block_at), Step::Key("content")]);
                let extra = [("tool_call_id", block.get("tool_use_id").cloned())];
                let role = json!(ROLE::TOOL);
                found.add_content(Some(&role), block.get("content"), place, &extra);
            }
        }
    }
    found.places.iter().any(Option::is_some).then_some(found)
}

pub fn kiro(body: &Value) -> Option<Projection> {
    let state = body
        .get("conversationState")
        .filter(|state| state.is_object())?;
    let mut found = Projection::default();
    let root = Step::Key("conversationState");
    for (at, item) in list(state, "history").iter().enumerate() {
        found.add_turn(item, &[root.clone(), Step::Key("history"), Step::At(at)]);
    }
    if let Some(current) = given(state, "currentMessage") {
        found.add_turn(current, &[root, Step::Key("currentMessage")]);
    }
    (!found.messages.is_empty()).then_some(found)
}

impl Projection {
    fn add_turn(&mut self, item: &Value, place: &[Step]) {
        if let Some(user) = given(item, "userInputMessage") {
            let place = join(place, &[Step::Key("userInputMessage")]);
            return self.add_user_turn(user, &place);
        }
        let Some(assistant) = given(item, "assistantResponseMessage") else {
            return;
        };
        let calls: Vec<_> = list(assistant, "toolUses")
            .iter()
            .filter(|call| given(call, "toolUseId").is_some() || given(call, "name").is_some())
            .map(|call| {
                let name = given(call, "name").cloned().unwrap_or_else(|| json!(""));
                let input = given(call, "input").cloned().unwrap_or_else(|| json!({}));
                tool_call(call.get("toolUseId"), Some(&name), &input)
            })
            .collect();
        let steps = [Step::Key("assistantResponseMessage"), Step::Key("content")];
        let extra = [("tool_calls", (!calls.is_empty()).then(|| json!(calls)))];
        let role = json!(ROLE::ASSISTANT);
        self.add(
            Some(&role),
            assistant.get("content"),
            join(place, &steps),
            &extra,
        );
    }

    fn add_user_turn(&mut self, user: &Value, place: &[Step]) {
        for (role, key) in [(ROLE::SYSTEM, "systemInstruction"), (ROLE::USER, "content")] {
            let place = join(place, &[Step::Key(key)]);
            self.add(Some(&json!(role)), user.get(key), place, &[]);
        }
        let Some(context) = user.get("userInputMessageContext") else {
            return;
        };
        for (at, result) in list(context, "toolResults").iter().enumerate() {
            let extra = [("tool_call_id", given(result, "toolUseId").cloned())];
            for (part_at, part) in list(result, "content").iter().enumerate() {
                let steps = [
                    Step::Key("userInputMessageContext"),
                    Step::Key("toolResults"),
                    Step::At(at),
                    Step::Key("content"),
                    Step::At(part_at),
                    Step::Key("text"),
                ];
                let role = json!(ROLE::TOOL);
                self.add(Some(&role), part.get("text"), join(place, &steps), &extra);
            }
        }
    }
}

pub fn command_code(body: &Value) -> Option<Projection> {
    let params = body.get("params")?;
    let messages = params.get("messages")?.as_array()?;
    let mut found = Projection::default();
    let root = Step::Key("params");
    let system = vec![root.clone(), Step::Key("system")];
    found.add(
        Some(&json!(ROLE::SYSTEM)),
        params.get("system"),
        system,
        &[],
    );
    for (at, message) in messages.iter().enumerate() {
        let parts = list(message, "content");
        let calls: Vec<_> = parts
            .iter()
            .filter(|part| text(part, "type") == Some(TOOL_CALL))
            .map(|part| {
                let input = part.get("input").filter(|input| !input.is_null());
                let input = input.cloned().unwrap_or_else(|| json!({}));
                tool_call(part.get("toolCallId"), part.get("toolName"), &input)
            })
            .collect();
        if text(message, "role") == Some(ROLE::ASSISTANT) && !calls.is_empty() {
            found.add_calls(calls);
        }
        for (part_at, part) in parts.iter().enumerate() {
            let place = [
                root.clone(),
                Step::Key("messages"),
                Step::At(at),
                Step::Key("content"),
                Step::At(part_at),
            ];
            if text(part, "type") == Some(OPENAI_BLOCK::TEXT) {
                let place = join(&place, &[Step::Key("text")]);
                found.add(message.get("role"), part.get("text"), place, &[]);
                continue;
            }
            let output = part
                .get("output")
                .filter(|output| text(output, "type") == Some(OPENAI_BLOCK::TEXT));
            if let Some(output) = output.filter(|_| text(part, "type") == Some(TOOL_RESULT)) {
                let place = join(&place, &[Step::Key("output"), Step::Key("value")]);
                let extra = [
                    ("tool_call_id", part.get("toolCallId").cloned()),
                    ("name", part.get("toolName").cloned()),
                ];
                found.add(Some(&json!(ROLE::TOOL)), output.get("value"), place, &extra);
            }
        }
    }
    (!found.messages.is_empty()).then_some(found)
}
