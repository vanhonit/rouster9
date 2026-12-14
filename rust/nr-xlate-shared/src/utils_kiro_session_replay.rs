//! Rust port of `open-sse/utils/kiroSessionReplay.js`.

#![forbid(unsafe_code)]

use serde_json::Value;
use std::cell::RefCell;

mod pinned;

const MAX_SESSION_STARTS: usize = 5000;
const SESSION_TTL_MS: f64 = 2.0 * 60.0 * 60.0 * 1000.0;
const SESSION_CLEANUP_INTERVAL_MS: f64 = 30.0 * 60.0 * 1000.0;

#[derive(Clone)]
struct SessionEntry {
    session_start: Value,
    model_id: Value,
    system_prompt: Value,
    last_used: f64,
}

thread_local! {
    static SESSION_START_STORE: RefCell<Vec<(String, SessionEntry)>> = const { RefCell::new(Vec::new()) };
}

fn undefined() -> Value {
    serde_json::json!({"$undefined": true})
}

fn is_undefined(value: &Value) -> bool {
    value == &undefined()
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|number| number != 0.0),
        Value::String(value) => !value.is_empty(),
        value if is_undefined(value) => false,
        _ => true,
    }
}

fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        value if is_undefined(value) => "undefined".to_string(),
        Value::Array(_) => "".to_string(),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn clone_json(value: &Value) -> Value {
    match value {
        Value::Object(object) => Value::Object(
            object
                .iter()
                .filter(|(_, value)| !is_undefined(value))
                .map(|(key, value)| (key.clone(), clone_json(value)))
                .collect(),
        ),
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| {
                    if is_undefined(value) {
                        Value::Null
                    } else {
                        clone_json(value)
                    }
                })
                .collect(),
        ),
        value => value.clone(),
    }
}

fn prop<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|object| object.get(key))
}

fn prop_or_undefined(value: &Value, key: &str) -> Value {
    prop(value, key).cloned().unwrap_or_else(undefined)
}

fn set_prop(value: &mut Value, key: &str, new_value: Value) {
    if let Some(object) = value.as_object_mut() {
        object.insert(key.to_string(), new_value);
    }
}

fn string_or_default(value: Value, default: &str) -> Value {
    if is_undefined(&value) {
        Value::String(default.to_string())
    } else {
        value
    }
}

fn session_key(connection_id: &Value, conversation_id: &Value) -> String {
    let connection = if truthy(connection_id) {
        js_string(connection_id)
    } else {
        String::new()
    };
    let conversation = if truthy(conversation_id) {
        js_string(conversation_id)
    } else {
        String::new()
    };
    format!("{connection}:{conversation}")
}

fn ensure_user_message_model_id(message: &mut Value, model_id: &Value) {
    let user_input = prop(message, "userInputMessage").cloned();
    if let Some(mut user_input) = user_input {
        let current = prop_or_undefined(&user_input, "modelId");
        if !truthy(&current) && truthy(model_id) {
            set_prop(&mut user_input, "modelId", model_id.clone());
            set_prop(message, "userInputMessage", user_input);
        }
    }
}

fn ensure_history_model_ids(history: &mut Value, model_id: &Value) {
    if let Some(items) = history.as_array_mut() {
        for item in items {
            ensure_user_message_model_id(item, model_id);
        }
    }
}

fn prefix_user_message(mut message: Value, content_prefix: &Value, model_id: &Value) -> Value {
    if message.is_null() || is_undefined(&message) || !message.is_object() {
        message = serde_json::json!({"userInputMessage": {"content": ""}});
    }
    if prop(&message, "userInputMessage").is_none()
        || prop(&message, "userInputMessage").is_some_and(Value::is_null)
    {
        set_prop(
            &mut message,
            "userInputMessage",
            serde_json::json!({"content": ""}),
        );
    }
    ensure_user_message_model_id(&mut message, model_id);
    if truthy(content_prefix) {
        let mut user_input = prop(&message, "userInputMessage")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({"content": ""}));
        let content = prop_or_undefined(&user_input, "content");
        let content = if truthy(&content) {
            format!("{}\n\n{}", js_string(content_prefix), js_string(&content))
        } else {
            js_string(content_prefix)
        };
        set_prop(&mut user_input, "content", Value::String(content));
        set_prop(&mut message, "userInputMessage", user_input);
    }
    message
}

fn find_first_user_index(history: &Value) -> Option<usize> {
    history
        .as_array()?
        .iter()
        .position(|item| prop(item, "userInputMessage").is_some_and(|value| !value.is_null()))
}

fn has_tool_results(message: &Value) -> bool {
    prop(message, "userInputMessage")
        .and_then(|value| prop(value, "userInputMessageContext"))
        .and_then(|value| prop(value, "toolResults"))
        .and_then(Value::as_array)
        .is_some_and(|values| !values.is_empty())
}

fn can_replace_session_start(history: &Value, first_user_index: Option<usize>) -> bool {
    first_user_index == Some(0)
        && history
            .as_array()
            .and_then(|items| items.first())
            .is_some_and(|item| !has_tool_results(item))
}

/// `rememberSessionStart` (kiroSessionReplay.js:53): the oldest entry goes when the store is
/// full, then `Map.set`: a key already present keeps its place and takes the new entry (a second
/// push would leave the OLD entry first in line for the lookup).
fn remember_session_start(key: String, entry: SessionEntry) {
    SESSION_START_STORE.with(|store| {
        let mut store = store.borrow_mut();
        if store.len() >= MAX_SESSION_STARTS {
            store.remove(0);
        }
        match store.iter_mut().find(|(stored_key, _)| stored_key == &key) {
            Some((_, stored)) => *stored = entry,
            None => store.push((key, entry)),
        }
    });
}

/// Port of `applyKiroSessionReplay` (`open-sse/utils/kiroSessionReplay.js:65`).
pub fn apply_kiro_session_replay(arg0: Value) -> Result<Value, String> {
    let argument = arg0;
    if argument.is_null() {
        return Err("TypeError: Cannot destructure property 'conversationId' of '(intermediate value)(intermediate value)(intermediate value)' as it is null.".to_string());
    }
    let object = argument.as_object();
    let conversation_id = object
        .map(|value| prop_or_undefined(&Value::Object(value.clone()), "conversationId"))
        .unwrap_or_else(undefined);
    let connection_id = object
        .map(|value| prop_or_undefined(&Value::Object(value.clone()), "connectionId"))
        .unwrap_or_else(undefined);
    let model_id = object
        .map(|value| prop_or_undefined(&Value::Object(value.clone()), "modelId"))
        .unwrap_or_else(undefined);
    let system_prompt = object
        .map(|value| prop_or_undefined(&Value::Object(value.clone()), "systemPrompt"))
        .map(|value| string_or_default(value, ""))
        .unwrap_or_else(|| Value::String(String::new()));
    let content_prefix = object
        .map(|value| prop_or_undefined(&Value::Object(value.clone()), "contentPrefix"))
        .map(|value| string_or_default(value, ""))
        .unwrap_or_else(|| Value::String(String::new()));
    let current_content_prefix = object
        .map(|value| prop_or_undefined(&Value::Object(value.clone()), "currentContentPrefix"))
        .map(|value| string_or_default(value, ""))
        .unwrap_or_else(|| Value::String(String::new()));
    let history = object
        .map(|value| prop_or_undefined(&Value::Object(value.clone()), "history"))
        .map(|value| string_or_default(value, ""))
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let history = if is_undefined(&history) {
        Value::Array(Vec::new())
    } else {
        history
    };
    let current_message = object
        .map(|value| prop_or_undefined(&Value::Object(value.clone()), "currentMessage"))
        .unwrap_or_else(undefined);
    let mut base_history = clone_json(&history);
    if !truthy(&base_history) {
        base_history = Value::Array(Vec::new());
    }
    let mut base_current = clone_json(&current_message);
    if !truthy(&base_current) {
        base_current = serde_json::json!({"userInputMessage": {"content": ""}});
    }
    let key = session_key(&connection_id, &conversation_id);
    let existing = if truthy(&conversation_id) {
        SESSION_START_STORE.with(|store| {
            store
                .borrow()
                .iter()
                .find(|(stored_key, _)| stored_key == &key)
                .map(|(_, entry)| entry.clone())
        })
    } else {
        None
    };
    if let Some(entry) =
        existing.filter(|entry| entry.model_id == model_id && entry.system_prompt == system_prompt)
    {
        SESSION_START_STORE.with(|store| {
            if let Some((_, stored)) = store
                .borrow_mut()
                .iter_mut()
                .find(|(stored_key, _)| stored_key == &key)
            {
                stored.last_used = pinned::now_ms();
            }
        });
        let first_user_index = find_first_user_index(&base_history);
        let mut session_start = clone_json(&entry.session_start);
        ensure_user_message_model_id(&mut session_start, &model_id);
        if can_replace_session_start(&base_history, first_user_index) {
            if let Some(items) = base_history.as_array_mut() {
                items[0] = session_start;
            }
        } else if let Some(items) = base_history.as_array_mut() {
            items.insert(0, session_start);
            if items.len() == 1 {
                items.push(serde_json::json!({"assistantResponseMessage": {"content": "..."}}));
            }
        }
        ensure_history_model_ids(&mut base_history, &model_id);
        return Ok(serde_json::json!({
            "history": base_history,
            "currentMessage": prefix_user_message(base_current, &current_content_prefix, &model_id),
            "replayed": true
        }));
    }
    let first_user_index = find_first_user_index(&base_history);
    let (session_start, next_current) =
        if can_replace_session_start(&base_history, first_user_index) {
            let index = first_user_index.unwrap_or(0);
            let original = base_history
                .as_array()
                .and_then(|items| items.get(index))
                .cloned()
                .unwrap_or_else(undefined);
            let session_start =
                prefix_user_message(clone_json(&original), &content_prefix, &model_id);
            if let Some(items) = base_history.as_array_mut() {
                items[index] = clone_json(&session_start);
            }
            let next_current =
                prefix_user_message(base_current, &current_content_prefix, &model_id);
            (session_start, next_current)
        } else if first_user_index.is_some() {
            let session_start = prefix_user_message(
                serde_json::json!({"userInputMessage": {"content": "", "modelId": model_id}}),
                &content_prefix,
                &model_id,
            );
            if let Some(items) = base_history.as_array_mut() {
                items.insert(0, clone_json(&session_start));
            }
            let next_current =
                prefix_user_message(base_current, &current_content_prefix, &model_id);
            (session_start, next_current)
        } else {
            let session_start =
                prefix_user_message(base_current.clone(), &content_prefix, &model_id);
            let next_current = clone_json(&session_start);
            (session_start, next_current)
        };
    if truthy(&conversation_id) {
        remember_session_start(
            key,
            SessionEntry {
                session_start: clone_json(&session_start),
                model_id: model_id.clone(),
                system_prompt,
                last_used: pinned::now_ms(),
            },
        );
    }
    ensure_history_model_ids(&mut base_history, &model_id);
    let _ = (SESSION_TTL_MS, SESSION_CLEANUP_INTERVAL_MS);
    Ok(serde_json::json!({
        "history": base_history,
        "currentMessage": next_current,
        "replayed": false
    }))
}
