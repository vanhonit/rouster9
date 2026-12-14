// file.js:74
use nr_jsw::props::nullish;
use nr_xlate_consts::OPENCODE_FINGERPRINT_TOOLS;
use serde_json::{Value, json};

pub fn run(name: Value) -> Result<Value, String> {
    // String(name ?? "").trim()
    let trimmed = nr_jsw::js_trim(&nr_jsw::js_to_string(&nullish(&name, &json!(""))));
    let is_one = OPENCODE_FINGERPRINT_TOOLS
        .iter()
        .any(|tool| *tool == trimmed);
    Ok(Value::String(if is_one { trimmed } else { String::new() }))
}
