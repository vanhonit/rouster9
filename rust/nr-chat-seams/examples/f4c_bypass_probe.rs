use nr_chat_seams::bypass::handle_bypass_request;
use serde_json::{Value, json};
use std::fs;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let corpus = args
        .next()
        .ok_or("usage: f4c_bypass_probe <corpus> <answers>")?;
    let answers = args.next().ok_or("missing answers path")?;
    let input = fs::read_to_string(corpus).map_err(|e| e.to_string())?;
    let mut output = String::new();
    for line in input.lines().filter(|line| !line.is_empty()) {
        let call: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let id = call.get("id").cloned().ok_or("missing id")?;
        let body = call.get("body").ok_or("missing body")?;
        let model = call.get("model").and_then(Value::as_str).unwrap_or("");
        let user_agent = call.get("userAgent").and_then(Value::as_str).unwrap_or("");
        let naming = call
            .get("ccFilterNaming")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let now_ms = call.get("nowMs").and_then(Value::as_f64).unwrap_or(0.0);
        let mut clock = || now_ms;
        let answer = match handle_bypass_request(body, model, user_agent, naming, &mut clock) {
            Ok(None) => json!({"id": id, "ok": null}),
            Ok(Some(response)) => json!({
                "id": id,
                "ok": {
                    "status": response.status,
                    "headers": response.headers,
                    "body": response.body
                }
            }),
            Err(error) => json!({"id": id, "err": error}),
        };
        output.push_str(&serde_json::to_string(&answer).map_err(|e| e.to_string())?);
        output.push('\n');
    }
    fs::write(answers, output).map_err(|e| e.to_string())?;
    Ok(())
}
