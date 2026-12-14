use nr_xlate_consts::{CLAUDE_BLOCK, OPENAI_BLOCK, RESPONSES_ITEM, ROLE, formats};
use serde_json::{Value, json};

const SEP: &str = "\n\n";

fn role_is(value: &Value, role: &str) -> bool {
    value.get("role").and_then(Value::as_str) == Some(role)
}

fn system_or_developer(value: &Value) -> bool {
    role_is(value, ROLE::SYSTEM) || role_is(value, ROLE::DEVELOPER)
}

fn has_prompt(value: &str, prompt: &str) -> bool {
    value == prompt || value.split(SEP).any(|part| part == prompt)
}

fn dedup_string_append(current: &str, prompt: &str) -> String {
    if current.is_empty() {
        prompt.to_owned()
    } else if has_prompt(current, prompt) {
        current.to_owned()
    } else {
        format!("{current}{SEP}{prompt}")
    }
}

fn is_kiro_body(body: &Value) -> bool {
    let Some(state) = body.get("conversationState").and_then(Value::as_object) else {
        return false;
    };
    let history_turn = state
        .get("history")
        .and_then(Value::as_array)
        .is_some_and(|history| {
            history.iter().any(|item| {
                item.as_object().is_some_and(|item| {
                    item.contains_key("userInputMessage")
                        || item.contains_key("assistantResponseMessage")
                })
            })
        });
    history_turn
        || state
            .get("currentMessage")
            .and_then(Value::as_object)
            .is_some_and(|message| message.contains_key("userInputMessage"))
}

fn set(object: &mut Value, key: &str, value: Value) {
    if let Some(object) = object.as_object_mut() {
        object.insert(key.to_owned(), value);
    }
}

fn inject_instructions_system(body: &mut Value, prompt: &str) {
    let Some(current) = body.get("instructions").and_then(Value::as_str) else {
        return;
    };
    if has_prompt(current, prompt) {
        return;
    }
    set(
        body,
        "instructions",
        Value::String(dedup_string_append(current, prompt)),
    );
}

fn content_has_prompt(content: &Value, prompt: &str) -> bool {
    if let Some(text) = content.as_str() {
        return has_prompt(text, prompt);
    }
    content.as_array().is_some_and(|parts| {
        parts.iter().any(|part| {
            part.get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| has_prompt(text, prompt))
        })
    })
}

fn contains_prompt_in_messages(messages: &[Value], prompt: &str) -> bool {
    messages.iter().any(|message| {
        system_or_developer(message)
            && content_has_prompt(message.get("content").unwrap_or(&Value::Null), prompt)
    })
}

fn append_to_chat_message(message: &mut Value, prompt: &str) {
    let Some(content) = message.get("content").cloned() else {
        set(message, "content", Value::String(prompt.to_owned()));
        return;
    };
    if let Some(text) = content.as_str() {
        let next = dedup_string_append(text, prompt);
        if next != text {
            set(message, "content", Value::String(next));
        }
    } else if content.is_array() {
        if content.as_array().is_some_and(|parts| {
            parts
                .iter()
                .any(|part| part.get("text").and_then(Value::as_str) == Some(prompt))
        }) {
            return;
        }
        if let Some(parts) = message.get_mut("content").and_then(Value::as_array_mut) {
            parts.push(json!({"type": OPENAI_BLOCK::TEXT, "text": prompt}));
        }
    } else {
        set(message, "content", Value::String(prompt.to_owned()));
    }
}

fn inject_chat_system(body: &mut Value, prompt: &str) {
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    if contains_prompt_in_messages(messages, prompt) {
        return;
    }
    if let Some(index) = messages.iter().position(system_or_developer) {
        append_to_chat_message(&mut messages[index], prompt);
    } else {
        messages.insert(0, json!({"role": ROLE::SYSTEM, "content": prompt}));
    }
}

fn inject_responses_input_system(body: &mut Value, prompt: &str) {
    let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    let is_message =
        |item: &Value| item.get("type").and_then(Value::as_str) == Some(RESPONSES_ITEM::MESSAGE);
    if input.iter().any(|item| {
        is_message(item)
            && system_or_developer(item)
            && content_has_prompt(item.get("content").unwrap_or(&Value::Null), prompt)
    }) {
        return;
    }
    if let Some(index) = input
        .iter()
        .position(|item| is_message(item) && system_or_developer(item))
    {
        let item = &mut input[index];
        let content = item.get("content").cloned();
        if let Some(text) = content.as_ref().and_then(Value::as_str) {
            let next = dedup_string_append(text, prompt);
            if next != text {
                set(item, "content", Value::String(next));
            }
        } else if let Some(parts) = item.get_mut("content").and_then(Value::as_array_mut) {
            if !parts
                .iter()
                .any(|part| part.get("text").and_then(Value::as_str) == Some(prompt))
            {
                parts.push(json!({"type": RESPONSES_ITEM::INPUT_TEXT, "text": prompt}));
            }
        } else {
            set(
                item,
                "content",
                json!([{"type": RESPONSES_ITEM::INPUT_TEXT, "text": prompt}]),
            );
        }
    } else {
        input.insert(
            0,
            json!({"type": RESPONSES_ITEM::MESSAGE, "role": ROLE::SYSTEM,
            "content": [{"type": RESPONSES_ITEM::INPUT_TEXT, "text": prompt}]}),
        );
    }
}

fn inject_claude_system(body: &mut Value, prompt: &str) {
    let Some(system) = body.get("system").cloned() else {
        set(body, "system", Value::String(prompt.to_owned()));
        return;
    };
    if let Some(text) = system.as_str() {
        if has_prompt(text, prompt) {
            return;
        }
        set(
            body,
            "system",
            Value::String(dedup_string_append(text, prompt)),
        );
    } else if let Some(blocks) = system.as_array() {
        if blocks
            .iter()
            .any(|block| block.get("text").and_then(Value::as_str) == Some(prompt))
        {
            return;
        }
        let index = blocks
            .iter()
            .rposition(|block| block.get("cache_control").is_some());
        let Some(target) = body.get_mut("system").and_then(Value::as_array_mut) else {
            return;
        };
        let block = json!({"type": CLAUDE_BLOCK::TEXT, "text": prompt});
        if let Some(index) = index {
            target.insert(index, block);
        } else {
            target.push(block);
        }
    } else {
        set(body, "system", Value::String(prompt.to_owned()));
    }
}

fn inject_gemini_system(body: &mut Value, prompt: &str) {
    let target = if body.get("request").is_some_and(Value::is_object) {
        let Some(request) = body.get_mut("request") else {
            return;
        };
        request
    } else {
        body
    };
    let key = if target.get("system_instruction").is_some() {
        "system_instruction"
    } else {
        "systemInstruction"
    };
    if let Some(system) = target.get_mut(key)
        && let Some(parts) = system.get_mut("parts").and_then(Value::as_array_mut)
    {
        if parts
            .iter()
            .any(|part| part.get("text").and_then(Value::as_str) == Some(prompt))
        {
            return;
        }
        parts.push(json!({"text": prompt}));
        return;
    }
    set(target, key, json!({"parts": [{"text": prompt}]}));
}

fn inject_kiro_system(body: &mut Value, prompt: &str) {
    let Some(state) = body.get_mut("conversationState") else {
        return;
    };
    let history_target = state
        .get_mut("history")
        .and_then(Value::as_array_mut)
        .and_then(|history| {
            history
                .iter_mut()
                .find_map(|item| item.get_mut("userInputMessage"))
        });
    let target = if history_target.is_some() {
        history_target
    } else {
        state
            .get_mut("currentMessage")
            .and_then(|message| message.get_mut("userInputMessage"))
    };
    let Some(message) = target else { return };
    let content = message.get("content").and_then(Value::as_str).unwrap_or("");
    let next = dedup_string_append(content, prompt);
    if next != content {
        set(message, "content", Value::String(next));
    }
}

pub fn inject(body: &mut Value, format: &Value, prompt: &str) {
    if body.is_null() || prompt.is_empty() || !body.is_object() {
        return;
    }
    let format = format.as_str();
    if is_kiro_body(body) || format == Some(formats::KIRO) {
        inject_kiro_system(body, prompt);
    } else if format == Some(formats::CLAUDE) {
        inject_claude_system(body, prompt);
    } else if matches!(
        format,
        Some(formats::GEMINI | formats::GEMINI_CLI | formats::VERTEX | formats::ANTIGRAVITY)
    ) {
        inject_gemini_system(body, prompt);
    } else if body.get("instructions").and_then(Value::as_str).is_some() {
        inject_instructions_system(body, prompt);
    } else if body.get("messages").is_some_and(Value::is_array) {
        inject_chat_system(body, prompt);
    } else if body.get("input").is_some_and(Value::is_array) {
        inject_responses_input_system(body, prompt);
    }
}
