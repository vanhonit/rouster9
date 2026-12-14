// file.js:367
use nr_jsw::props::{get, is_und, opt, set, truthy};

use super::helpers::is_object_like;
use serde_json::{Value, json};

use super::system_text::{append_system_text, env_fingerprint_prompt, system_carries_env};

/// `applyEnvFingerprint(body, flat, { claude = false } = {})`: fail-open, answers whether the
/// marker was added.
pub fn run(body: &mut Value, flat: Value, options: Value) -> Result<Value, String> {
    // The parameter default runs before the try of the source: null throws, undefined is {}.
    if options.is_null() {
        return Err(
            "TypeError: Cannot destructure property 'claude' of '(intermediate value)(intermediate value)' as it is null."
                .into(),
        );
    }
    let options = if is_und(&options) { json!({}) } else { options };
    let claude = opt(&options, "claude");
    let claude = if is_und(&claude) {
        json!(false)
    } else {
        claude
    };
    // catch { return false; }
    Ok(json!(inner(body, &flat, &claude).unwrap_or(false)))
}

/// The body of the source between its `try` and its `catch`.
fn inner(body: &mut Value, flat: &Value, claude: &Value) -> Result<bool, String> {
    // if (!body || typeof body !== "object") return false;
    if !is_object_like(body) {
        return Ok(false);
    }
    let prompt = env_fingerprint_prompt()?;

    if truthy(flat) {
        // if (body.instructions !== undefined && typeof body.instructions !== "string") return false;
        let instructions = get(body, "instructions")?;
        if !is_und(&instructions) && !instructions.is_string() {
            return Ok(false);
        }
        if system_carries_env(&instructions)? {
            return Ok(false);
        }
        // body.instructions = (typeof body.instructions === "string" && body.instructions.trim())
        //   ? `${body.instructions}\n\n${ENV_FINGERPRINT_PROMPT}` : ENV_FINGERPRINT_PROMPT;
        let next = match &instructions {
            Value::String(text) if !nr_jsw::js_trim(text).is_empty() => {
                format!("{text}\n\n{prompt}")
            }
            _ => prompt,
        };
        set(body, "instructions", json!(next))?;
        return Ok(true);
    }

    // if (claude || body.system !== undefined)
    let system = get(body, "system")?;
    if truthy(claude) || !is_und(&system) {
        if system_carries_env(&system)? {
            return Ok(false);
        }
        let appended = append_system_text(&system, &prompt)?;
        set(body, "system", appended)?;
        return Ok(true);
    }

    // if (!Array.isArray(body.messages)) return false;
    let messages = get(body, "messages")?;
    if !messages.is_array() {
        return Ok(false);
    }
    let items = messages.as_array().cloned().unwrap_or_default();
    // const idx = body.messages.findIndex((msg) => msg?.role === "system");
    let idx = items
        .iter()
        .position(|msg| opt(msg, "role") == json!("system"));
    let Some(idx) = idx else {
        // body.messages = [{ role: "system", content: ENV_FINGERPRINT_PROMPT }, ...body.messages];
        let mut next = vec![json!({"role": "system", "content": prompt})];
        next.extend(items);
        set(body, "messages", Value::Array(next))?;
        return Ok(true);
    };
    // const target = body.messages[idx]; if (systemCarriesEnv(target.content)) return false;
    let target = items.get(idx).cloned().unwrap_or_else(nr_jsw::undefined);
    let content = get(&target, "content")?;
    if system_carries_env(&content)? {
        return Ok(false);
    }
    let content = append_system_text(&content, &prompt)?;
    // body.messages = body.messages.map((msg, i) => (i === idx ? { ...msg, content } : msg));
    let messages = get(body, "messages")?;
    let items = messages.as_array().cloned().unwrap_or_default();
    let mut next: Vec<Value> = Vec::new();
    for (index, msg) in items.iter().enumerate() {
        if index == idx {
            let mut replaced = super::helpers::spread_obj(msg);
            set(&mut replaced, "content", content.clone())?;
            next.push(replaced);
        } else {
            next.push(msg.clone());
        }
    }
    set(body, "messages", Value::Array(next))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::run;

    #[test]
    fn a_null_options_argument_throws_and_an_omitted_one_does_not() {
        let mut body = json!({});
        assert!(run(&mut body, json!(true), json!(null)).is_err());
        assert_eq!(
            run(&mut body, json!(true), nr_jsw::undefined()).unwrap(),
            json!(true)
        );
        assert!(
            body["instructions"]
                .as_str()
                .is_some_and(|t| t.contains("<env>"))
        );
    }

    #[test]
    fn a_carried_marker_or_a_foreign_instructions_value_adds_nothing() {
        let mut body = json!({"instructions": "x <env> y"});
        assert_eq!(
            run(&mut body, json!(true), nr_jsw::undefined()).unwrap(),
            json!(false)
        );
        let mut body = json!({"instructions": 5});
        assert_eq!(
            run(&mut body, json!(true), nr_jsw::undefined()).unwrap(),
            json!(false)
        );
        let mut body = json!(5);
        assert_eq!(
            run(&mut body, json!(false), nr_jsw::undefined()).unwrap(),
            json!(false)
        );
    }

    #[test]
    fn a_system_message_is_extended_in_place_and_a_missing_one_is_added_first() {
        let mut body = json!({"messages": [{"role": "system", "content": "S"}, {"role": "user"}]});
        assert_eq!(
            run(&mut body, json!(false), nr_jsw::undefined()).unwrap(),
            json!(true)
        );
        assert_eq!(body["messages"].as_array().map(Vec::len), Some(2));
        assert!(
            body["messages"][0]["content"]
                .as_str()
                .is_some_and(|t| t.starts_with("S\n\n"))
        );
        let mut body = json!({"messages": [{"role": "user"}]});
        assert_eq!(
            run(&mut body, json!(false), nr_jsw::undefined()).unwrap(),
            json!(true)
        );
        assert_eq!(body["messages"][0]["role"], json!("system"));
    }
}
