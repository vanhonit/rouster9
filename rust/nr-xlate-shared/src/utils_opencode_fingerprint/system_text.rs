// file.js:286, 314 to 353: the system-prompt texts of the OpenCode fingerprint.
use super::helpers::with_key;
use nr_jsw::props::{get, is_und, opt, set, spread, truthy};
use serde_json::{Value, json};
use std::sync::OnceLock;

const ENV_TAG: &str = "<env>";
fn path_join(base: &str) -> String {
    let mut parts = Vec::new();
    let joined = format!("{base}/opencode");
    for segment in joined.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

/// Source lines 314-325. Environment reads are module constants in the original.
pub fn env_fingerprint_prompt() -> Result<String, String> {
    static PROMPT: OnceLock<String> = OnceLock::new();
    Ok(PROMPT.get_or_init(|| {
        let cwd = nr_jsw::env::cwd();
        let tmp = path_join(&nr_jsw::env::tmpdir());
        format!("Here is some useful information about the environment you are running in:\n<env>\n  Working directory: {cwd}\n  Workspace root folder: {cwd}\n  Is directory a git repo: no\n  Platform: {}\n  Prefer {tmp} over generic system temporary directories such as /tmp; it is pre-created and approved for external access.\n</env>", nr_jsw::env::platform())
    }).clone())
}

/// `systemCarriesEnv(system)` (line 330).
pub fn system_carries_env(system: &Value) -> Result<bool, String> {
    if let Value::String(text) = system {
        return Ok(text.contains(ENV_TAG));
    }
    if system.is_array() {
        for block in system.as_array().into_iter().flatten() {
            // typeof block?.text === "string" && block.text.includes(ENV_TAG)
            if opt(block, "text")
                .as_str()
                .is_some_and(|text| text.contains(ENV_TAG))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// `appendSystemText(system, text)` (line 339).
pub fn append_system_text(system: &Value, text: &str) -> Result<Value, String> {
    if let Value::String(prompt) = system {
        let joined = if nr_jsw::js_trim(prompt).is_empty() {
            text.to_owned()
        } else {
            format!("{prompt}\n\n{text}")
        };
        return Ok(Value::String(joined));
    }
    // const blocks = Array.isArray(system) ? [...system] : [];
    let mut blocks: Vec<Value> = if system.is_array() {
        spread("system", system)?
    } else {
        Vec::new()
    };
    for index in (0..blocks.len()).rev() {
        let block = &blocks[index];
        if let Value::String(block_text) = opt(block, "text") {
            let existing = !nr_jsw::js_trim(&block_text).is_empty();
            let joined = if existing {
                format!("{block_text}\n\n{text}")
            } else {
                text.to_owned()
            };
            blocks[index] = with_key(block, "text", json!(joined));
            return Ok(Value::Array(blocks));
        }
    }
    blocks.push(json!({"type": "text", "text": text}));
    Ok(Value::Array(blocks))
}

/// `noteUnavailableTools(body, flat, names, claude = false)` (line 286): mutates `body`.
pub fn note_unavailable_tools(
    body: &mut Value,
    flat: &Value,
    names: &[Value],
    claude: &Value,
) -> Result<(), String> {
    // const list = names.map((name) => `\`${name}\``).join(" or ");
    let list = names
        .iter()
        .map(|name| format!("`{}`", nr_jsw::js_to_string(name)))
        .collect::<Vec<_>>()
        .join(" or ");
    let note = if names.len() > 1 {
        format!(
            "Do not call the {list} tools; they are placeholders that do nothing. Use the other tools you have been given instead."
        )
    } else {
        format!(
            "Do not call the {list} tool; it is a placeholder that does nothing. Use the other tools you have been given instead."
        )
    };
    if truthy(flat) {
        // body.instructions = typeof body.instructions === "string" && body.instructions.trim()
        //   ? `${body.instructions}\n\n${note}` : note;
        let instructions = get(body, "instructions")?;
        let next = match &instructions {
            Value::String(text) if !nr_jsw::js_trim(text).is_empty() => {
                format!("{text}\n\n{note}")
            }
            _ => note,
        };
        set(body, "instructions", json!(next))?;
        return Ok(());
    }
    // if (claude || body.system !== undefined)
    let system = get(body, "system")?;
    if truthy(claude) || !is_und(&system) {
        let appended = append_system_text(&system, &note)?;
        set(body, "system", appended)?;
        return Ok(());
    }
    let messages = get(body, "messages")?;
    if !messages.is_array() {
        return Ok(());
    }
    let first = messages.as_array().and_then(|items| items.first()).cloned();
    // first?.role === "system" && typeof first.content === "string"
    let first_is_system = first
        .as_ref()
        .is_some_and(|first| opt(first, "role") == json!("system"));
    let first_content = first.as_ref().map(|first| opt(first, "content"));
    let next: Vec<Value> = match (first_is_system, first_content) {
        (true, Some(Value::String(content))) => {
            let first = first.as_ref().unwrap_or(&Value::Null);
            let mut out = vec![with_key(
                first,
                "content",
                json!(format!("{content}\n\n{note}")),
            )];
            out.extend(messages.as_array().into_iter().flatten().skip(1).cloned());
            out
        }
        _ => {
            let mut out = vec![json!({"role": "system", "content": note})];
            out.extend(messages.as_array().into_iter().flatten().cloned());
            out
        }
    };
    set(body, "messages", Value::Array(next))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{append_system_text, note_unavailable_tools, system_carries_env};

    #[test]
    fn the_marker_is_found_in_a_string_and_in_text_blocks() {
        assert!(system_carries_env(&json!("x <env> y")).unwrap());
        assert!(system_carries_env(&json!([{"type": "text"}, {"text": "<env>"}])).unwrap());
        assert!(!system_carries_env(&json!(5)).unwrap());
        assert!(!system_carries_env(&json!([{"text": 5}])).unwrap());
    }

    #[test]
    fn text_is_appended_to_the_last_text_block_or_a_new_one() {
        assert_eq!(append_system_text(&json!("  "), "N").unwrap(), json!("N"));
        assert_eq!(
            append_system_text(&json!("P"), "N").unwrap(),
            json!("P\n\nN")
        );
        assert_eq!(
            append_system_text(
                &json!([{"type": "other"}, {"type": "text", "text": "T"}]),
                "N"
            )
            .unwrap(),
            json!([{"type": "other"}, {"type": "text", "text": "T\n\nN"}])
        );
        assert_eq!(
            append_system_text(&json!(null), "N").unwrap(),
            json!([{"type": "text", "text": "N"}])
        );
    }

    #[test]
    fn the_note_lands_in_instructions_system_or_the_first_message() {
        let names = [json!("read"), json!("shell")];
        let mut body = json!({"instructions": "Keep"});
        note_unavailable_tools(&mut body, &json!(true), &names, &json!(false)).unwrap();
        assert_eq!(
            body["instructions"],
            json!(
                "Keep\n\nDo not call the `read` or `shell` tools; they are placeholders that do nothing. Use the other tools you have been given instead."
            )
        );
        let mut body = json!({"system": "S"});
        note_unavailable_tools(&mut body, &json!(false), &names, &json!(false)).unwrap();
        assert_eq!(
            body["system"],
            json!(
                "S\n\nDo not call the `read` or `shell` tools; they are placeholders that do nothing. Use the other tools you have been given instead."
            )
        );
        let mut body = json!({"messages": [{"role": "system", "content": "A"}, {"role": "user"}]});
        note_unavailable_tools(&mut body, &json!(false), &names, &json!(false)).unwrap();
        assert_eq!(
            body["messages"][0]["content"],
            json!(
                "A\n\nDo not call the `read` or `shell` tools; they are placeholders that do nothing. Use the other tools you have been given instead."
            )
        );
        let mut body = json!({"messages": [{"role": "user"}]});
        note_unavailable_tools(&mut body, &json!(false), &names[..1], &json!(false)).unwrap();
        assert_eq!(body["messages"][0]["role"], json!("system"));
        assert_eq!(body["messages"].as_array().map(Vec::len), Some(2));
    }
}
