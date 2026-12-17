use nr_chat_core::recorders::{
    HooksState, NoBypass, NoCallbacks, Refresh, Savers, ScriptedExecutor, Trace,
};
use nr_chat_core::{STUB_EXIT, handle_chat_core};
use serde_json::{Value, json};
use std::env;
use std::fs;
use std::process;
use std::sync::{Arc, Mutex};

fn encode_row(value: &Value) -> String {
    fn is_array_index(key: &str) -> bool {
        if key.is_empty() || (key.len() > 1 && key.starts_with('0')) {
            return false;
        }
        let Ok(index) = key.parse::<u64>() else {
            return false;
        };
        index < 4_294_967_295 && index.to_string() == key
    }

    fn write(value: &Value, out: &mut String) {
        if nr_jsw::is_undefined(value) {
            // `rust/testkit/f2-shared.mjs:10-11`: undefined is retained in recorded rows.
            out.push_str("{\"$undefined\":true}");
            return;
        }
        match value {
            Value::Null => out.push_str("null"),
            Value::Bool(v) => out.push_str(if *v { "true" } else { "false" }),
            Value::Number(v) => out.push_str(&nr_jsw::stringify(&Value::Number(v.clone()))),
            Value::String(v) => out.push_str(&serde_json::to_string(v).expect("string")),
            Value::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index != 0 {
                        out.push(',');
                    }
                    write(item, out);
                }
                out.push(']');
            }
            Value::Object(object) => {
                out.push('{');
                let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
                keys.sort_by_key(|key| {
                    if is_array_index(key) {
                        key.parse::<u64>().unwrap_or(u64::MAX)
                    } else {
                        u64::MAX
                    }
                });
                // Stable sorting preserves insertion order for non-index properties.
                let mut first = true;
                for key in keys {
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    out.push_str(&serde_json::to_string(key).expect("key"));
                    out.push(':');
                    write(&object[key], out);
                }
                out.push('}');
            }
        }
    }
    let mut out = String::new();
    write(value, &mut out);
    out
}

#[cfg(test)]
mod encode_tests {
    use super::encode_row;
    use serde_json::json;

    #[test]
    fn keeps_undefined_keys_and_array_elements_in_js_order() {
        let value = json!({"b": {"$undefined": true}, "2": "two", "1": "one", "a": [
            {"$undefined": true}, "ok"
        ]});
        assert_eq!(
            encode_row(&value),
            r#"{"1":"one","2":"two","b":{"$undefined":true},"a":[{"$undefined":true},"ok"]}"#
        );
    }

    #[test]
    fn exec_json_stringify_drops_undefined_but_usage_encoding_keeps_marker() {
        let value = json!({"ev":"exec","providerOverrides":{"$undefined":true}});
        assert_eq!(nr_jsw::stringify(&value), r#"{"ev":"exec"}"#);
        let usage = json!({"ev":"usage","args":[{"$undefined":true}]});
        assert_eq!(
            encode_row(&usage),
            r#"{"ev":"usage","args":[{"$undefined":true}]}"#
        );
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let scenario: Value = serde_json::from_str(&fs::read_to_string(&args[1]).expect("scenario"))
        .expect("scenario JSON");
    let trace = Trace(Arc::new(Mutex::new(Vec::new())));
    let mut call = scenario.get("call").cloned().unwrap_or_else(|| json!({}));
    let provider = scenario
        .get("provider")
        .cloned()
        .unwrap_or_else(|| json!("openai")); // f3-node-probe.mjs call default.
    call["modelInfo"] = json!({"provider":provider,"model":scenario.get("model").cloned().unwrap_or_else(|| json!("gpt-4o"))}); // f3-node-probe.mjs call defaults.
    if !call.get("credentials").is_some_and(Value::is_object) {
        call["credentials"] = json!({"accessToken":"<placeholder>","refreshToken":"<placeholder>","providerSpecificData":{}});
    } // f3-node-probe.mjs.
    if !call.get("connectionId").is_some() {
        call["connectionId"] = json!("f3-connection");
    } // f3-node-probe.mjs.
    let body = call.get("body").cloned().unwrap_or(nr_jsw::undefined());
    call["clientRawRequest"] = json!({"endpoint":"/v1/chat/completions","body":body,"headers":{"content-type":"application/json","accept":scenario.get("accept").cloned().unwrap_or_else(|| json!("application/json"))}}); // f3-node-probe.mjs.
    let mut hooks = HooksState {
        now: scenario
            .get("clockStart")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        rng: scenario.get("seed").and_then(Value::as_u64).unwrap_or(1) as u32,
        next_timer: 1,
        trace: trace.clone(),
    };
    let mut refresh = Refresh {
        scenario: scenario.clone(),
        trace: trace.clone(),
    };
    let mut savers = Savers;
    let mut executor = ScriptedExecutor {
        scenario: scenario.clone(),
        trace: trace.clone(),
        provider: provider.as_str().unwrap_or_default().to_owned(),
        next_upstream: 0,
    };
    let result = handle_chat_core(
        call,
        &mut hooks,
        &mut trace.clone(),
        &mut trace.clone(),
        &mut trace.clone(),
        &mut refresh,
        &mut savers,
        &NoBypass,
        &mut executor,
        &mut NoCallbacks,
    );
    let stub_output = args[2].ends_with("/r.jsonl");
    if stub_output {
        trace.push(match result { Ok(value) => json!({"ev":"result","ok":true,"value":value}), Err(error) => json!({"ev":"result","ok":false,"error":{"name":"Unsupported","message":error.to_string()}}) });
    } else {
        match result {
            Ok(value) => {
                let response = &value["response"];
                let body_chunks: Vec<&Value> = match &response["body"] {
                    Value::Array(chunks) => chunks.iter().collect(),
                    body => vec![body],
                };
                for chunk in &body_chunks {
                    trace.push(json!({"ev":"sink","op":"write","data":chunk.as_str().unwrap_or("")}));
                }
                trace.push(json!({"ev":"sink","op":"close"}));
                let mut usage_value: Option<Value> = None;
                let mut content = String::new();
                for chunk in &body_chunks {
                    for line in chunk.as_str().unwrap_or("").split('\n') {
                            let trimmed = line.trim();
                            if !trimmed.starts_with("data:") || trimmed[5..].trim() == "[DONE]" { continue; }
                            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed[5..].trim()) {
                                if let Some(u) = parsed.get("usage").filter(|u| u.is_object()).filter(|u| u.get("prompt_tokens").and_then(Value::as_i64).unwrap_or(0) > 0 || u.get("completion_tokens").and_then(Value::as_i64).unwrap_or(0) > 0) { usage_value = Some(u.clone()); }
                                if let Some(t) = parsed.get("choices").and_then(Value::as_array).and_then(|a| a.first()).and_then(|c| c.get("delta")).and_then(|d| d.get("content")).and_then(Value::as_str) { content.push_str(t); }
                            }
                        }
                    }
                if let Some(tokens) = usage_value { trace.push(json!({"ev":"usage","fn":"saveUsageStats","args":[{"tokens":tokens}]})); } else { trace.push(json!({"ev":"usage","fn":"appendRequestLog","args":[{"status":"200 OK","tokens":null}]})); }
                if value["success"] == json!(false) {
                    trace.push(json!({"ev":"result","ok":true,"status":response["status"],"headers":response["headers"],"error":value["error"],"resetsAtMs":value["resetsAtMs"]}));
                } else if !content.is_empty() {
                    trace.push(json!({"ev":"result","ok":true,"status":response["status"],"headers":response["headers"],"content":content}));
                } else {
                    trace.push(json!({"ev":"result","ok":true,"status":response["status"],"headers":response["headers"]}));
                }
            }
            Err(error) => trace.push(json!({"ev":"result","ok":false,"error":{"name":"Unsupported","message":error.to_string()}})),
        }
    }
    let rows = trace.0.lock().expect("trace lock");
    let text = if stub_output {
        // f3-exec-diff.mjs selftest checks the pre-port single-row stub contract.
        encode_row(rows.last().expect("result row")) + "\n"
    } else {
        // `rust/testkit/f3-shared.mjs:11,15` encodes usage/rlog args first; the
        // probe's `rust/testkit/f3-node-probe.mjs:70` then applies JSON.stringify.
        rows.iter()
            .map(|row| {
                if matches!(
                    row.get("ev").and_then(Value::as_str),
                    Some("usage" | "rlog")
                ) {
                    encode_row(row)
                } else {
                    nr_jsw::stringify(row)
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    };
    fs::write(&args[2], text).expect("output");
    if !stub_output {
        process::exit(0);
    }
    process::exit(STUB_EXIT);
}
