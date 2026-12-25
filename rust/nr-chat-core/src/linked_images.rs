//! A deliberate difference from the original. `claude-to-openai.js` keeps an image only when it is
//! embedded, so an image a Claude client sends as a link vanishes without an error. Here the link
//! reaches the provider, as it does for OpenAI clients.
//!
//! The translator is proved against recorded answers of the original and stays as it is: [`hide`]
//! writes the link in the embedded form it accepts, [`show`] and [`restore`] undo that.

use serde_json::{Value, json};

const MARK: &str = "x-9router-link";
/// What `encodeDataUri(MARK, link)` answers, before the link.
const PREFIX: &str = "data:x-9router-link;base64,";

/// Before the translation. Answers whether there is something to undo afterwards.
pub fn hide(source: &Value, target: &Value, body: &mut Value) -> bool {
    // The routes that do not pass through claude-to-openai.
    if source != "claude" || target == "claude" || target == "kiro" {
        return false;
    }
    let messages = body.get_mut("messages").and_then(Value::as_array_mut);
    let mut found = false;
    for message in messages.into_iter().flatten() {
        for block in blocks(message) {
            found |= hide_block(block);
            if block["type"] == "tool_result" {
                for inner in blocks(block) {
                    found |= hide_block(inner);
                }
            }
        }
    }
    found
}

/// The blocks of `content`; a client may send a single one without its array.
fn blocks(holder: &mut Value) -> &mut [Value] {
    match holder.get_mut("content") {
        Some(Value::Array(blocks)) => blocks,
        Some(block @ Value::Object(_)) => std::slice::from_mut(block),
        _ => &mut [],
    }
}

fn hide_block(block: &mut Value) -> bool {
    if block["type"] != "image" || block["source"]["type"] != "url" {
        return false;
    }
    let link = block["source"]["url"].as_str().unwrap_or("");
    if !link.starts_with("http://") && !link.starts_with("https://") {
        return false;
    }
    block["source"] = json!({"type": "base64", "media_type": MARK, "data": link});
    true
}

/// The links of the translated request.
pub fn show(translated: &mut Value) {
    match translated {
        Value::String(text) => {
            if let Some(link) = text.strip_prefix(PREFIX) {
                *text = link.to_owned();
            }
        }
        Value::Array(items) => items.iter_mut().for_each(show),
        Value::Object(fields) => fields.values_mut().for_each(show),
        _ => {}
    }
}

/// The client's own body, which the request details keep.
pub fn restore(body: &mut Value) {
    match body {
        Value::Array(items) => items.iter_mut().for_each(restore),
        Value::Object(fields) => {
            if fields.get("media_type").is_some_and(|kind| kind == MARK) {
                let link = fields.remove("data");
                *body = json!({"type": "url", "url": link});
            } else {
                fields.values_mut().for_each(restore);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "https://pictures.example/a.png";

    fn image(url: &str) -> Value {
        json!({"type": "image", "source": {"type": "url", "url": url}})
    }

    fn body(content: Value) -> Value {
        json!({"messages": [{"role": "user", "content": content}]})
    }

    fn translate(body: &mut Value, target: &str) -> Value {
        nr_xlate_shared::translator_index::translate_request_tracked(
            json!("claude"),
            json!(target),
            json!("model"),
            body,
            Some(true),
            &mut Some(json!({})),
            Some(json!("openai")),
            Some(nr_jsw::undefined()),
            Some(json!([])),
            Some(json!("connection")),
            Some(Value::Null),
        )
        .map(|(translated, _)| translated)
        .expect("a translated request")
    }

    #[test]
    fn a_link_reaches_the_provider_and_the_body_is_unchanged() {
        let tool = json!({"type": "tool_result", "tool_use_id": "t1", "content": [image(LINK)]});
        for content in [json!([image(LINK)]), image(LINK), json!([tool])] {
            for target in ["openai", "openai-responses"] {
                let mut sent = body(content.clone());
                assert!(hide(&json!("claude"), &json!(target), &mut sent));
                let mut translated = translate(&mut sent, target);
                show(&mut translated);
                restore(&mut sent);
                let text = translated.to_string();
                assert_eq!(text.matches(LINK).count(), 1, "{target}: {text}");
                assert!(!text.contains(MARK), "{target}: {text}");
                assert!(!sent.to_string().contains(MARK), "{sent}");
                assert!(
                    sent.to_string().contains(&image(LINK).to_string()),
                    "{sent}"
                );
            }
        }
    }

    #[test]
    fn everything_else_is_left_alone() {
        let embedded =
            json!({"type": "image", "source": {"type": "base64", "media_type": "a", "data": "b"}});
        for content in [
            json!("text"),
            json!([embedded]),
            json!([image("file:///etc/hosts")]),
            json!([{"type": "text", "text": LINK}]),
            Value::Null,
        ] {
            let mut sent = body(content);
            let before = sent.clone();
            assert!(!hide(&json!("claude"), &json!("openai"), &mut sent));
            assert_eq!(sent, before);
        }
        for (source, target) in [
            ("claude", "claude"),
            ("claude", "kiro"),
            ("openai", "openai"),
        ] {
            let mut sent = body(json!([image(LINK)]));
            assert!(!hide(&json!(source), &json!(target), &mut sent));
        }
        assert!(!hide(&json!("claude"), &json!("openai"), &mut json!({})));
    }
}
