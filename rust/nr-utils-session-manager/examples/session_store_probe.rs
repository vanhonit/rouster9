//! The Rust side of `rust/testkit/session-store-diff.mjs`: runs each call on a NEW thread, one after
//! the other, so an id kept in a thread-local store is lost between calls.
#![forbid(unsafe_code)]

use std::error::Error;

use nr_utils_session_manager::port;
use serde_json::{Value, json};

fn call(op: &Value) -> Result<Value, String> {
    let undefined = || json!({"$undefined": true});
    let arg = |i: usize| op.get(i).cloned().unwrap_or_else(undefined);
    match op.get(0).and_then(Value::as_str).unwrap_or("") {
        "resolveSessionIdentity" => port::resolve_session_identity(arg(1)),
        "deriveSessionId" => port::derive_session_id(arg(1)),
        "resolveContinuationId" => port::resolve_continuation_id(arg(1)),
        "captureSessionId" => {
            let scope = arg(4).as_str().map(str::to_owned);
            port::capture_session_id(arg(1), arg(2), arg(3), scope)
        }
        other => Err(format!("unknown function {other}")),
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let input = args.next().ok_or("missing input")?;
    let output = args.next().ok_or("missing output")?;
    let ops: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(input)?)?;
    let mut text = String::new();
    for op in ops {
        let row = std::thread::spawn(move || call(&op))
            .join()
            .map_err(|_| "a call panicked")?;
        text.push_str(&row.map_or_else(|e| format!("ERR {e}"), |v| nr_jsw::stringify(&v)));
        text.push('\n');
    }
    std::fs::write(output, text)?;
    Ok(())
}
