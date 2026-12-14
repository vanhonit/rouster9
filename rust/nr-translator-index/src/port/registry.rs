//! The explicit translator table of `open-sse/translator/index.js`.
//!
//! JS fills two Maps as an import side effect: each pair file calls
//! `register(from, to, requestFn, responseFn)`. This port writes the same table out by hand,
//! one arm per `register(...)` call (index.js imports them at lines 322-343; no key is
//! registered twice, so import order does not change any entry). Every pair function is a
//! gated port in `nr_xlate_shared`; the two Kiro request translators are private modules of
//! this crate (the bridge refuses them as crates of their own: they log with `console.error`).

use nr_xlate_consts::formats::{
    ANTIGRAVITY, CLAUDE, COMMANDCODE, CURSOR, GEMINI, GEMINI_CLI, KIRO, OLLAMA, OPENAI,
    OPENAI_RESPONSES, VERTEX,
};
use nr_xlate_shared::{
    request_antigravity_to_openai as ag_req, request_claude_to_openai as claude_req,
    request_gemini_to_openai as gem_req, request_openai_responses as resp_req,
    request_openai_to_claude as to_claude, request_openai_to_commandcode as cc_req,
    request_openai_to_cursor as cursor_req, request_openai_to_gemini as to_gem,
    request_openai_to_ollama as ollama_req, request_openai_to_vertex as vertex_req,
};
use nr_xlate_shared::{
    response_claude_to_openai as claude_res, response_commandcode_to_openai as cc_res,
    response_cursor_to_openai as cursor_res, response_gemini_to_openai as gem_res,
    response_kiro_to_claude as kiro_claude, response_kiro_to_openai as kiro_res,
    response_ollama_to_openai as ollama_res, response_openai_responses as resp_res,
    response_openai_to_antigravity as to_ag_res, response_openai_to_claude as to_claude_res,
};
use serde_json::Value;

use super::{claude_to_kiro, cloud_code, openai_to_kiro};

fn key(from: &str, to: &str) -> String {
    format!("{from}:{to}")
}

/// `requestRegistry.has(key)`.
pub fn has_request(k: &str) -> bool {
    REQUEST_KEYS.iter().any(|(from, to)| key(from, to) == k)
}

/// `responseRegistry.has(key)`.
pub fn has_response(k: &str) -> bool {
    RESPONSE_KEYS.iter().any(|(from, to)| key(from, to) == k)
}

const REQUEST_KEYS: [(&str, &str); 16] = [
    (CLAUDE, OPENAI),
    (OPENAI, CLAUDE),
    (GEMINI, OPENAI),
    (GEMINI_CLI, OPENAI),
    (OPENAI, GEMINI),
    (OPENAI, GEMINI_CLI),
    (OPENAI, ANTIGRAVITY),
    (OPENAI, VERTEX),
    (ANTIGRAVITY, OPENAI),
    (OPENAI_RESPONSES, OPENAI),
    (OPENAI, OPENAI_RESPONSES),
    (OPENAI, KIRO),
    (OPENAI, CURSOR),
    (OPENAI, OLLAMA),
    (OPENAI, COMMANDCODE),
    (CLAUDE, KIRO),
];

const RESPONSE_KEYS: [(&str, &str); 14] = [
    (CLAUDE, OPENAI),
    (OPENAI, CLAUDE),
    (GEMINI, OPENAI),
    (GEMINI_CLI, OPENAI),
    (ANTIGRAVITY, OPENAI),
    (VERTEX, OPENAI),
    (OPENAI, ANTIGRAVITY),
    (OPENAI, OPENAI_RESPONSES),
    (OPENAI_RESPONSES, OPENAI),
    (KIRO, OPENAI),
    (CURSOR, OPENAI),
    (OLLAMA, OPENAI),
    (COMMANDCODE, OPENAI),
    (KIRO, CLAUDE),
];

/// Calls the request translator registered under `k` as `fn(model, body, stream, credentials,
/// options)`; JS passes the extra arguments to every function, each reads what it declares.
pub fn call_request(
    k: &str,
    model: Value,
    body: &mut Value,
    stream: Value,
    credentials: &Value,
    options: Option<Value>,
) -> Result<Value, String> {
    let creds = credentials.clone();
    let owned = body.clone();
    match k.split_once(':') {
        Some((ANTIGRAVITY, OPENAI)) => ag_req::antigravity_to_open_ai_request(model, owned, stream),
        Some((CLAUDE, KIRO)) => {
            claude_to_kiro::claude_to_kiro_request(&model, &owned, &stream, credentials)
        }
        Some((CLAUDE, OPENAI)) => {
            claude_req::claude_to_open_ai_request(model, owned, stream, creds, options)
        }
        Some((GEMINI, OPENAI)) | Some((GEMINI_CLI, OPENAI)) => {
            gem_req::gemini_to_open_ai_request(model, owned, stream)
        }
        Some((OPENAI_RESPONSES, OPENAI)) => {
            resp_req::openai_responses_to_open_ai_request(model, owned, stream, creds)
        }
        Some((OPENAI, OPENAI_RESPONSES)) => {
            resp_req::openai_to_open_ai_responses_request(model, owned, stream, creds)
        }
        Some((OPENAI, CLAUDE)) => to_claude::openai_to_claude_request(model, body, stream),
        Some((OPENAI, COMMANDCODE)) => {
            cc_req::openai_to_command_code_request(model, owned, stream, creds)
        }
        Some((OPENAI, CURSOR)) => cursor_req::openai_to_cursor_request(model, owned, stream, creds),
        Some((OPENAI, GEMINI)) => to_gem::openai_to_gemini_request(model, owned, stream, creds),
        // openai-to-gemini.js:533 registers a closure:
        // `wrapInCloudCodeEnvelope(model, openaiToGeminiCLIRequest(model, body, stream), credentials)`
        // (the inner call gets no credentials, so its default `null`).
        Some((OPENAI, GEMINI_CLI)) => {
            let cli =
                to_gem::openai_to_gemini_cli_request(model.clone(), owned, stream, Value::Null)?;
            cloud_code::wrap_gemini_cli(&model, &cli, credentials)
        }
        Some((OPENAI, ANTIGRAVITY)) => {
            to_gem::openai_to_antigravity_request(model, body, stream, creds)
        }
        Some((OPENAI, KIRO)) => {
            openai_to_kiro::openai_to_kiro_request(&model, &owned, &stream, credentials)
        }
        Some((OPENAI, OLLAMA)) => ollama_req::openai_to_ollama_request(model, owned, stream),
        Some((OPENAI, VERTEX)) => vertex_req::openai_to_vertex_request(model, body, stream, creds),
        _ => Err(format!("Error: no request translator registered for {k}")),
    }
}

/// Calls the response translator registered under `k` as `fn(chunk, state)`.
pub fn call_response(k: &str, chunk: Value, state: &mut Value) -> Result<Value, String> {
    match k.split_once(':') {
        Some((CLAUDE, OPENAI)) => claude_res::claude_to_open_ai_response(chunk, state),
        Some((COMMANDCODE, OPENAI)) => cc_res::command_code_to_open_ai_response(chunk, state),
        Some((CURSOR, OPENAI)) => cursor_res::cursor_to_open_ai_response(chunk, state.clone()),
        Some((GEMINI, OPENAI))
        | Some((GEMINI_CLI, OPENAI))
        | Some((ANTIGRAVITY, OPENAI))
        | Some((VERTEX, OPENAI)) => gem_res::gemini_to_open_ai_response(chunk, state),
        Some((KIRO, CLAUDE)) => kiro_claude::kiro_to_claude_response(chunk, state),
        Some((KIRO, OPENAI)) => kiro_res::kiro_to_open_ai_response(chunk, state),
        Some((OLLAMA, OPENAI)) => ollama_res::ollama_to_open_ai_response(chunk, state),
        Some((OPENAI, OPENAI_RESPONSES)) => {
            resp_res::openai_to_open_ai_responses_response(chunk, state)
        }
        Some((OPENAI_RESPONSES, OPENAI)) => {
            resp_res::openai_responses_to_open_ai_response(chunk, state)
        }
        Some((OPENAI, ANTIGRAVITY)) => to_ag_res::openai_to_antigravity_response(chunk, state),
        Some((OPENAI, CLAUDE)) => to_claude_res::openai_to_claude_response(chunk, state),
        _ => Err(format!("Error: no response translator registered for {k}")),
    }
}
