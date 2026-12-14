//! The Rust port of `open-sse/providers/visionPatterns.js`.

#![forbid(unsafe_code)]

use nr_jsw::{to_string, truthy};
use serde_json::Value;

const SEP: &str = "[-_/:.]";

// file.js:8-21
const NOT_VISION: [&str; 17] = [
    "image",
    "img",
    "stable-image",
    "gen[0-9]_image",
    "nanobanana",
    "imagine",
    "t2v",
    "i2v",
    "flux",
    "dall",
    "sdxl",
    "diffusion",
    "embed",
    "rerank",
    "guard",
    "moderation",
    "tts|stt|whisper|voice|speech|audio",
];

// file.js:26-34
const VISION_NAME: [&str; 5] = [
    "vision|vl|vlm|multimodal|omni|visual",
    "[0-9]\\.[0-9]+v",
    "glm-[0-9]+v",
    "llava|pixtral|internvl|cogvlm|minicpm-v|moondream|idefics|fuyu",
    SEP,
];

fn boundary_match(id: &str, word: &str) -> bool {
    id.split(['-', '_', '/', ':', '.'])
        .any(|part| part.eq_ignore_ascii_case(word))
}

fn regex_like_match(id: &str, pattern: &str) -> bool {
    pattern.split('|').any(|word| {
        if word == "[0-9]\\.[0-9]+v" {
            return id.as_bytes().windows(3).enumerate().any(|(i, w)| {
                if !(w[0].is_ascii_digit() && w[1] == b'.' && w[2].is_ascii_digit()) {
                    return false;
                }
                let mut end = i + 3;
                while id.as_bytes().get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1;
                }
                id.as_bytes().get(end) == Some(&b'v')
                    && id
                        .as_bytes()
                        .get(end + 1)
                        .is_none_or(|b| matches!(*b, b'-' | b'_' | b'/' | b':' | b'.'))
            });
        }
        if word == "glm-[0-9]+v" {
            return id.match_indices("glm-").any(|(start, _)| {
                let bytes = id.as_bytes();
                let mut end = start + 4;
                let digits = end;
                while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1;
                }
                end > digits && bytes.get(end) == Some(&b'v')
            });
        }
        if word.contains("[0-9]") {
            return id.contains("gen") && id.contains("_image");
        }
        if word.contains('-') || word.chars().all(|c| c.is_ascii_alphanumeric()) {
            return id.contains(&word.to_ascii_lowercase());
        }
        boundary_match(id, word)
    })
}

// file.js:37-42
pub fn looks_like_vision_model(model_id: Value) -> Result<Value, String> {
    if !truthy(&model_id) {
        return Ok(Value::Bool(false));
    }
    let id = to_string(&model_id).to_ascii_lowercase();
    let blocked = NOT_VISION.iter().any(|word| {
        if word == &"image" || word == &"img" {
            boundary_match(&id, word)
        } else {
            regex_like_match(&id, word)
        }
    });
    if blocked {
        return Ok(Value::Bool(false));
    }
    let matched = regex_like_match(&id, VISION_NAME[0])
        || regex_like_match(&id, VISION_NAME[1])
        || regex_like_match(&id, VISION_NAME[2])
        || regex_like_match(&id, VISION_NAME[3]);
    Ok(Value::Bool(matched))
}

#[cfg(test)]
mod tests {
    use super::looks_like_vision_model;
    use serde_json::json;

    #[test]
    fn vision_name_matches() {
        assert_eq!(
            looks_like_vision_model(json!("qwen3-vl-plus")).ok(),
            Some(json!(true))
        );
    }

    #[test]
    fn generation_name_is_rejected() {
        assert_eq!(
            looks_like_vision_model(json!("flux-kontext-pro")).ok(),
            Some(json!(false))
        );
    }

    #[test]
    fn falsy_values_are_false() {
        assert_eq!(looks_like_vision_model(json!(0)).ok(), Some(json!(false)));
    }
}
