//! `wrapInCloudCodeEnvelope` (`open-sse/translator/request/openai-to-gemini.js:343`) for the
//! hub's `openai:gemini-cli` registration (file.js:533), which wraps
//! `openaiToGeminiCLIRequest(...)` with `isAntigravity = false`.
//!
//! The member crate `nr-request-openai-to-gemini` only ever wraps for Antigravity (its export
//! `openaiToAntigravityRequest`), so the Gemini CLI branch (a generated project id, request id
//! and session id from `formats/gemini.js:139-155`) is ported here, drawing from the shared
//! crate's single random stream exactly in the source's order.

use nr_jsw::{get_undefined, truthy};
use nr_xlate_shared::{rng, utils_session_manager};
use serde_json::{Value, json};

/// `crypto.randomUUID()` as the pinned shim draws it: 16 bytes of `Math.random() * 256`.
fn uuid() -> String {
    let mut b = [0u8; 16];
    for x in &mut b {
        *x = (rng::random() * 256.0).floor() as u8;
    }
    b[6] = (b[6] & 15) | 64;
    b[8] = (b[8] & 63) | 128;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// `generateProjectId` (formats/gemini.js:149).
fn generate_project_id() -> String {
    const ADJECTIVES: [&str; 5] = ["useful", "bright", "swift", "calm", "bold"];
    const NOUNS: [&str; 5] = ["fuze", "wave", "spark", "flow", "core"];
    let pick = |list: &[&'static str; 5]| list[((rng::random() * 5.0).floor() as usize).min(4)];
    let adj = pick(&ADJECTIVES);
    let noun = pick(&NOUNS);
    let id = uuid();
    format!("{adj}-{noun}-{}", &id[0..5])
}

/// `wrapInCloudCodeEnvelope(model, geminiCLI, credentials)` with `isAntigravity = false`.
pub fn wrap_gemini_cli(
    model: &Value,
    gemini_cli: &Value,
    credentials: &Value,
) -> Result<Value, String> {
    let project = get_undefined(credentials, "projectId");
    let project = if truthy(&project) {
        project
    } else {
        json!(generate_project_id())
    };
    // `generateRequestId()` (formats/gemini.js:139).
    let request_id = format!("agent-{}", uuid());
    let numeric = utils_session_manager::to_numeric_session_id(get_undefined(
        credentials,
        "_clientSessionId",
    ))?;
    let session_id = if truthy(&numeric) {
        numeric
    } else {
        // `generateSessionId()` (formats/gemini.js:144): randomUUID + Date.now().
        json!(format!(
            "{}{}",
            uuid(),
            nr_jsw::number_to_string(rng::now_ms())
        ))
    };
    let mut request = json!({
        "sessionId": session_id,
        "contents": get_undefined(gemini_cli, "contents"),
        "systemInstruction": get_undefined(gemini_cli, "systemInstruction"),
        "generationConfig": get_undefined(gemini_cli, "generationConfig"),
        "tools": get_undefined(gemini_cli, "tools"),
    });
    if let Some(o) = request.as_object_mut() {
        o.insert(
            "safetySettings".into(),
            get_undefined(gemini_cli, "safetySettings"),
        );
        let tools = get_undefined(gemini_cli, "tools");
        let length = match &tools {
            Value::Array(a) => a.len(),
            Value::String(s) => s.encode_utf16().count(),
            _ => 0,
        };
        if length > 0 {
            o.insert(
                "toolConfig".into(),
                json!({"functionCallingConfig": {"mode": "VALIDATED"}}),
            );
        }
    }
    Ok(json!({
        "project": project,
        "model": model,
        "userAgent": "gemini-cli",
        "requestId": request_id,
        "request": request,
    }))
}
