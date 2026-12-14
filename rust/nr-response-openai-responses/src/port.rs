//! Port of `open-sse/translator/response/openai-responses.js`.
#![forbid(unsafe_code)]

mod pinned;
use serde_json::{Value, json};

fn u() -> Value {
    crate::js::undefined()
}
fn p(v: &Value, k: &str) -> Value {
    nr_jsw::get_undefined(v, k)
}
fn s(v: &Value, k: &str) -> Option<String> {
    p(v, k).as_str().map(str::to_owned)
}
fn b(v: &Value, k: &str) -> bool {
    nr_jsw::truthy(&p(v, k))
}
fn put(v: &mut Value, k: &str, x: Value) {
    nr_jsw::set(v, k, x);
}
fn state_read_error(state: &Value, key: &str) -> Option<String> {
    if state.is_null() || crate::js::is_undefined(state) {
        let kind = if state.is_null() { "null" } else { "undefined" };
        return Some(format!(
            "TypeError: Cannot read properties of {kind} (reading '{key}')"
        ));
    }
    None
}
fn state_write_error(state: &Value, key: &str) -> Option<String> {
    if state.is_null() || crate::js::is_undefined(state) {
        let kind = if state.is_null() { "null" } else { "undefined" };
        return Some(format!(
            "TypeError: Cannot set properties of {kind} (setting '{key}')"
        ));
    }
    if !state.is_object() && !state.is_array() {
        return Some(format!(
            "TypeError: Cannot create property '{key}' on {} '{}'",
            nr_jsw::props::typeof_(state),
            nr_jsw::to_string(state)
        ));
    }
    None
}
fn indexed_get(v: &Value, i: i64) -> Value {
    match v {
        Value::Array(a) => a.get(i as usize).cloned().unwrap_or_else(u),
        _ => nr_jsw::get_undefined(v, &i.to_string()),
    }
}
fn indexed_bool(v: &Value, i: i64) -> bool {
    nr_jsw::truthy(&indexed_get(v, i))
}
fn indexed_string(v: &Value, i: i64) -> String {
    indexed_get(v, i).as_str().unwrap_or("").to_owned()
}
fn indexed_set(v: &mut Value, i: i64, x: Value) {
    match v {
        Value::Array(a) => {
            let index = i as usize;
            while a.len() <= index {
                a.push(u());
            }
            if let Some(slot) = a.get_mut(index) {
                *slot = x;
            }
        }
        _ => {
            nr_jsw::set(v, &i.to_string(), x);
        }
    }
}
fn arr(v: &Value, k: &str) -> Vec<Value> {
    p(v, k).as_array().cloned().unwrap_or_default()
}
fn map_entries(v: &Value) -> Option<&Vec<Value>> {
    v.get("$map")?.as_array()
}
fn map_get(v: &Value, key: &Value) -> Option<Value> {
    map_entries(v)?.iter().find_map(|e| {
        let a = e.as_array()?;
        (a.first()? == key).then(|| a.get(1).cloned()).flatten()
    })
}
fn map_set(v: &mut Value, key: Value, value: Value) {
    if let Some(es) = v.get_mut("$map").and_then(Value::as_array_mut) {
        if let Some(e) = es
            .iter_mut()
            .find(|e| e.as_array().and_then(|a| a.first()) == Some(&key))
        {
            e[1] = value;
        } else {
            es.push(json!([key, value]));
        }
    }
}
fn set_has(v: &Value, x: i64) -> bool {
    v.get("$set")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|y| y.as_i64() == Some(x)))
}
fn set_add(v: &mut Value, x: Value) {
    match v.get_mut("$set").and_then(Value::as_array_mut) {
        Some(a) if !a.iter().any(|v| v == &x) => a.push(x),
        _ => {}
    }
}
fn num(v: &Value, k: &str) -> f64 {
    p(v, k).as_f64().unwrap_or(0.0)
}
fn idx(v: &Value, k: &str) -> i64 {
    p(v, k).as_i64().unwrap_or(0)
}
fn event(seq: &mut Value, out: &mut Vec<Value>, name: &str, mut data: Value) {
    let previous = p(seq, "n");
    let n = if crate::js::is_undefined(&previous) {
        f64::NAN
    } else if previous.is_null() {
        1.0
    } else {
        previous.as_f64().map_or(f64::NAN, |x| x + 1.0)
    };
    put(seq, "n", crate::js::number(n));
    if let Some(o) = data.as_object_mut() {
        o.insert("sequence_number".into(), crate::js::number(n));
    }
    out.push(json!({"event": name, "data": data}));
}
fn state_array(state: &Value, key: &str) -> Value {
    p(state, key)
}
fn ensure_array(state: &mut Value, key: &str) {
    if crate::js::is_undefined(&p(state, key)) {
        put(state, key, json!([]));
    }
}
fn ensure_map(state: &mut Value, key: &str) {
    if map_entries(&p(state, key)).is_none() {
        put(state, key, json!({"$map": []}));
    }
}
fn ensure_set(state: &mut Value, key: &str) {
    if p(state, key).get("$set").is_none() {
        put(state, key, json!({"$set": []}));
    }
}
fn emit_tool_call(
    state: &mut Value,
    seq: &mut Value,
    out: &mut Vec<Value>,
    tc: &Value,
) -> Result<(), String> {
    let i = idx(tc, "index");
    let function = p(tc, "function");
    let name = s(&function, "name");
    let id = s(tc, "id");
    if let Some(x) = name.clone() {
        put(
            state,
            "funcNames",
            if crate::js::is_undefined(&p(state, "funcNames")) {
                json!({i.to_string(): x})
            } else {
                let mut v = p(state, "funcNames");
                put(&mut v, &i.to_string(), json!(x));
                v
            },
        );
    }
    if let Some(x) = id.clone() {
        put(
            state,
            "funcCallIds",
            if crate::js::is_undefined(&p(state, "funcCallIds")) {
                json!({i.to_string(): x})
            } else {
                let mut v = p(state, "funcCallIds");
                put(&mut v, &i.to_string(), json!(x));
                v
            },
        );
    }
    let call_id = indexed_get(&p(state, "funcCallIds"), i)
        .as_str()
        .map(str::to_owned);
    let func_name = indexed_get(&p(state, "funcNames"), i)
        .as_str()
        .map(str::to_owned);
    let added = indexed_bool(&p(state, "funcItemAdded"), i);
    if !added && call_id.is_some() && func_name.is_some() {
        if crate::js::is_undefined(&p(state, "funcItemAdded")) {
            put(state, "funcItemAdded", json!({i.to_string(): true}));
        } else {
            let mut v = p(state, "funcItemAdded");
            put(&mut v, &i.to_string(), json!(true));
            put(state, "funcItemAdded", v);
        }
        let custom = p(state, "customToolNames")
            .get("$set")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|v| v.as_str() == func_name.as_deref()));
        let item = if custom {
            json!({
                "id": format!("ctc_{}", call_id.clone().unwrap_or_default()),
                "type": "custom_tool_call",
                "input": "",
                "call_id": call_id.clone().unwrap_or_default(),
                "name": func_name.clone().unwrap_or_default()
            })
        } else {
            json!({
                "id": format!("fc_{}", call_id.clone().unwrap_or_default()),
                "type": "function_call",
                "arguments": "",
                "call_id": call_id.clone().unwrap_or_default(),
                "name": func_name.clone().unwrap_or_default()
            })
        };
        event(
            seq,
            out,
            "response.output_item.added",
            json!({"type":"response.output_item.added","output_index":i,"item":item}),
        );
    }
    if crate::js::is_undefined(&p(state, "funcArgsBuf")) {
        return Err(format!(
            "TypeError: Cannot set properties of undefined (setting '{}')",
            i
        ));
    }
    let mut buffers = p(state, "funcArgsBuf");
    let old = indexed_string(&buffers, i);
    let args = s(&function, "arguments").unwrap_or_default();
    indexed_set(&mut buffers, i, json!(format!("{old}{args}")));
    put(state, "funcArgsBuf", buffers);
    let custom = p(state, "customToolNames")
        .get("$set")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|v| v.as_str() == func_name.as_deref()));
    if !args.is_empty()
        && indexed_bool(&p(state, "funcItemAdded"), i)
        && call_id.is_some()
        && !custom
    {
        event(
            seq,
            out,
            "response.function_call_arguments.delta",
            json!({
                "type":"response.function_call_arguments.delta", "item_id":format!("fc_{}", call_id.unwrap_or_default()),
                "output_index":i, "delta":args
            }),
        );
    }
    Ok(())
}

fn usage(raw: &Value) -> Option<Value> {
    if !raw.is_object() || crate::js::is_undefined(raw) {
        return None;
    }
    let input = ["input_tokens", "prompt_tokens"]
        .iter()
        .find_map(|k| p(raw, k).as_i64());
    let output = ["output_tokens", "completion_tokens"]
        .iter()
        .find_map(|k| p(raw, k).as_i64());
    let (input, output) = (input?, output?);
    if input + output <= 0 {
        return None;
    }
    let mut x = json!({"input_tokens":input,"output_tokens":output,"total_tokens":input+output});
    if let Some(n) = [
        p(raw, "input_tokens_details")
            .get("cached_tokens")
            .cloned()
            .unwrap_or_else(u),
        p(raw, "prompt_tokens_details")
            .get("cached_tokens")
            .cloned()
            .unwrap_or_else(u),
    ]
    .iter()
    .find_map(Value::as_i64)
    {
        x["input_tokens_details"] = json!({"cached_tokens":n});
    }
    if let Some(n) = [
        p(raw, "output_tokens_details")
            .get("reasoning_tokens")
            .cloned()
            .unwrap_or_else(u),
        p(raw, "completion_tokens_details")
            .get("reasoning_tokens")
            .cloned()
            .unwrap_or_else(u),
    ]
    .iter()
    .find_map(Value::as_i64)
    {
        x["output_tokens_details"] = json!({"reasoning_tokens":n});
    }
    Some(x)
}
fn add_completed(state: &mut Value, i: i64, item: Value) {
    ensure_map(state, "completedOutputItems");
    map_set(&mut state["completedOutputItems"], json!(i), item);
}
fn completed(state: &Value) -> Vec<Value> {
    let mut a: Vec<(i64, Value)> = map_entries(&p(state, "completedOutputItems"))
        .unwrap_or(&Vec::new())
        .iter()
        .filter_map(|e| {
            let a = e.as_array()?;
            Some((a.first()?.as_i64()?, a.get(1)?.clone()))
        })
        .collect();
    a.sort_by_key(|x| x.0);
    a.into_iter().map(|x| x.1).collect()
}
fn close_reasoning(state: &mut Value, seq: &mut Value, out: &mut Vec<Value>) {
    if !b(state, "reasoningId") || b(state, "reasoningDone") {
        return;
    }
    put(state, "reasoningDone", json!(true));
    let id = p(state, "reasoningId");
    let oi = p(state, "reasoningIndex");
    let text = s(state, "reasoningBuf").unwrap_or_default();
    event(
        seq,
        out,
        "response.reasoning_summary_text.done",
        json!({"type":"response.reasoning_summary_text.done","item_id":id,"output_index":oi,"summary_index":0,"text":text}),
    );
    event(
        seq,
        out,
        "response.reasoning_summary_part.done",
        json!({
            "type": "response.reasoning_summary_part.done",
            "item_id": id,
            "output_index": oi,
            "summary_index": 0,
            "part": {"type": "summary_text", "text": text}
        }),
    );
    let item = json!({"id":id,"type":"reasoning","summary":[{"type":"summary_text","text":text}]});
    event(
        seq,
        out,
        "response.output_item.done",
        json!({"type":"response.output_item.done","output_index":oi,"item":item}),
    );
    add_completed(state, oi.as_i64().unwrap_or(0), item);
}
fn close_message(state: &mut Value, seq: &mut Value, out: &mut Vec<Value>, i: i64) {
    if !arr(&state_array(state, "msgItemAdded"), &i.to_string()).is_empty() { /* arrays are handled below */
    }
    let added = indexed_bool(&state_array(state, "msgItemAdded"), i);
    let done = indexed_bool(&state_array(state, "msgItemDone"), i);
    if !added || done {
        return;
    }
    ensure_array(state, "msgItemDone");
    indexed_set(&mut state["msgItemDone"], i, json!(true));
    let id = format!("msg_{}_{}", s(state, "responseId").unwrap_or_default(), i);
    let text = indexed_string(&state_array(state, "msgTextBuf"), i);
    event(
        seq,
        out,
        "response.output_text.done",
        json!({"type":"response.output_text.done","item_id":id,"output_index":i,"content_index":0,"text":text,"logprobs":[]}),
    );
    event(
        seq,
        out,
        "response.content_part.done",
        json!({
            "type": "response.content_part.done",
            "item_id": id,
            "output_index": i,
            "content_index": 0,
            "part": {
                "type": "output_text",
                "annotations": [],
                "logprobs": [],
                "text": text
            }
        }),
    );
    let item = json!({
        "id": id,
        "type": "message",
        "content": [{
            "type": "output_text",
            "annotations": [],
            "logprobs": [],
            "text": text
        }],
        "role": "assistant"
    });
    event(
        seq,
        out,
        "response.output_item.done",
        json!({"type":"response.output_item.done","output_index":i,"item":item}),
    );
    add_completed(state, i, item);
}
fn send_completed(state: &mut Value, seq: &mut Value, out: &mut Vec<Value>) {
    if b(state, "completedSent") {
        return;
    }
    put(state, "completedSent", json!(true));
    let mut r = json!({
        "id": p(state, "responseId"),
        "object": "response",
        "created_at": p(state, "created"),
        "status": "completed",
        "background": false,
        "error": null,
        "output": completed(state)
    });
    if !crate::js::is_undefined(&p(state, "responsesUsage")) {
        r["usage"] = p(state, "responsesUsage");
    }
    event(
        seq,
        out,
        "response.completed",
        json!({"type":"response.completed","response":r}),
    );
}
fn close_tool_call(
    state: &mut Value,
    seq: &mut Value,
    out: &mut Vec<Value>,
    i: i64,
) -> Result<(), String> {
    let call_id = indexed_get(&p(state, "funcCallIds"), i);
    if !call_id.is_string() || indexed_bool(&p(state, "funcItemDone"), i) {
        return Ok(());
    }
    let call_id = call_id.as_str().unwrap_or_default().to_owned();
    let name = indexed_string(&p(state, "funcNames"), i);
    let args = indexed_string(&p(state, "funcArgsBuf"), i);
    let custom = p(state, "customToolNames")
        .get("$set")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(&name)));
    if custom {
        let input = if let Ok(v) = serde_json::from_str::<Value>(&args) {
            s(&v, "input").unwrap_or(args.clone())
        } else {
            args.clone()
        };
        event(
            seq,
            out,
            "response.custom_tool_call_input.delta",
            json!({
                "type":"response.custom_tool_call_input.delta", "item_id":format!("ctc_{call_id}"),
                "output_index":i, "delta":input
            }),
        );
        event(
            seq,
            out,
            "response.custom_tool_call_input.done",
            json!({
                "type":"response.custom_tool_call_input.done", "item_id":format!("ctc_{call_id}"),
                "output_index":i, "input":input
            }),
        );
    } else {
        event(
            seq,
            out,
            "response.function_call_arguments.done",
            json!({
                "type":"response.function_call_arguments.done", "item_id":format!("fc_{call_id}"),
                "output_index":i, "arguments":args
            }),
        );
    }
    let item_type = if custom {
        "custom_tool_call"
    } else {
        "function_call"
    };
    let item_id = format!("{}_{}", if custom { "ctc" } else { "fc" }, call_id);
    let item = if custom {
        let input = if let Ok(v) = serde_json::from_str::<Value>(&args) {
            s(&v, "input").unwrap_or(args.clone())
        } else {
            args.clone()
        };
        json!({"id":item_id,"type":item_type,"input":input,"call_id":call_id,"name":name})
    } else {
        json!({"id":item_id,"type":item_type,"arguments":args,"call_id":call_id,"name":name})
    };
    event(
        seq,
        out,
        "response.output_item.done",
        json!({
            "type":"response.output_item.done", "output_index":i, "item":item
        }),
    );
    add_completed(state, i, item);
    let mut done = p(state, "funcItemDone");
    indexed_set(&mut done, i, json!(true));
    put(state, "funcItemDone", done);
    if crate::js::is_undefined(&p(state, "funcArgsDone")) {
        put(state, "seq", p(seq, "n"));
        return Err("TypeError: Cannot set properties of undefined (setting '0')".into());
    }
    let mut args_done = p(state, "funcArgsDone");
    indexed_set(&mut args_done, i, json!(true));
    put(state, "funcArgsDone", args_done);
    Ok(())
}

fn flush(state: &mut Value) -> Value {
    let mut out = Vec::new();
    if b(state, "completedSent") {
        return json!(out);
    }
    let mut seq = json!({"n":p(state,"seq")});
    let n = match state_array(state, "msgItemAdded") {
        Value::Array(a) => a.len(),
        Value::Object(o) => o.len(),
        _ => 0,
    };
    for i in 0..n {
        close_message(state, &mut seq, &mut out, i as i64);
    }
    close_reasoning(state, &mut seq, &mut out);
    let n = match state_array(state, "funcCallIds") {
        Value::Array(a) => a.len(),
        Value::Object(o) => o.len(),
        _ => 0,
    };
    for i in 0..n {
        let _ = close_tool_call(state, &mut seq, &mut out, i as i64);
    }
    send_completed(state, &mut seq, &mut out);
    put(state, "seq", p(&seq, "n"));
    json!(out)
}

// open-sse/translator/response/openai-responses.js:50-175
pub fn openai_to_open_ai_responses_response(
    chunk: Value,
    state: &mut Value,
) -> Result<Value, String> {
    if !nr_jsw::truthy(&chunk) {
        if let Some(error) = state_read_error(state, "completedSent") {
            return Err(error);
        }
        if !state.is_object() && !state.is_array() && !b(state, "completedSent") {
            return Err(state_write_error(state, "completedSent").unwrap_or_default());
        }
        return Ok(flush(state));
    }
    if let Some(x) = usage(&p(&chunk, "usage")) {
        put(state, "responsesUsage", x);
    }
    let choices = arr(&chunk, "choices");
    if choices.is_empty() {
        if let Some(error) = state_read_error(state, "completionPending") {
            return Err(error);
        }
        return Ok(
            if b(state, "completionPending")
                && !crate::js::is_undefined(&p(state, "responsesUsage"))
            {
                flush(state)
            } else {
                json!([])
            },
        );
    }
    let mut out = Vec::new();
    let mut seq = json!({"n":p(state,"seq")});
    let choice = &choices[0];
    let i = idx(choice, "index");
    let delta = p(choice, "delta");
    if !b(state, "started") {
        put(state, "started", json!(true));
        if let Some(id) = s(&chunk, "id") {
            put(state, "responseId", json!(format!("resp_{id}")));
        }
        event(
            &mut seq,
            &mut out,
            "response.created",
            json!({
                "type": "response.created",
                "response": {
                    "id": p(state, "responseId"),
                    "object": "response",
                    "created_at": p(state, "created"),
                    "status": "in_progress",
                    "background": false,
                    "error": null,
                    "output": []
                }
            }),
        );
        event(
            &mut seq,
            &mut out,
            "response.in_progress",
            json!({
                "type": "response.in_progress",
                "response": {
                    "id": p(state, "responseId"),
                    "object": "response",
                    "created_at": p(state, "created"),
                    "status": "in_progress"
                }
            }),
        );
    }
    let reasoning = nr_xlate_shared::concerns_reasoning::extract_reasoning_text(delta.clone())?;
    if let Some(t) = reasoning.as_str().filter(|x| !x.is_empty()) {
        if crate::js::is_undefined(&p(state, "reasoningId")) {
            put(
                state,
                "reasoningId",
                json!(format!(
                    "rs_{}_{}",
                    s(state, "responseId").unwrap_or_default(),
                    i
                )),
            );
            put(state, "reasoningIndex", json!(i));
            event(
                &mut seq,
                &mut out,
                "response.output_item.added",
                json!({
                    "type": "response.output_item.added",
                    "output_index": i,
                    "item": {"id": p(state, "reasoningId"), "type": "reasoning", "summary": []}
                }),
            );
            event(
                &mut seq,
                &mut out,
                "response.reasoning_summary_part.added",
                json!({
                    "type": "response.reasoning_summary_part.added",
                    "item_id": p(state, "reasoningId"),
                    "output_index": i,
                    "summary_index": 0,
                    "part": {"type": "summary_text", "text": ""}
                }),
            );
            put(state, "reasoningPartAdded", json!(true));
        }
        let old = s(state, "reasoningBuf").unwrap_or_default();
        put(state, "reasoningBuf", json!(format!("{old}{t}")));
        event(
            &mut seq,
            &mut out,
            "response.reasoning_summary_text.delta",
            json!({
                "type": "response.reasoning_summary_text.delta",
                "item_id": p(state, "reasoningId"),
                "output_index": p(state, "reasoningIndex"),
                "summary_index": 0,
                "delta": t
            }),
        );
    }
    if let Some(mut text) = s(&delta, "content") {
        if text.contains("<think>") {
            put(state, "inThinking", json!(true));
            if crate::js::is_undefined(&p(state, "reasoningId")) {
                put(
                    state,
                    "reasoningId",
                    json!(format!(
                        "rs_{}_{}",
                        s(state, "responseId").unwrap_or_default(),
                        i
                    )),
                );
                put(state, "reasoningIndex", json!(i));
                event(
                    &mut seq,
                    &mut out,
                    "response.output_item.added",
                    json!({
                        "type": "response.output_item.added",
                        "output_index": i,
                        "item": {"id": p(state, "reasoningId"), "type": "reasoning", "summary": []}
                    }),
                );
                event(
                    &mut seq,
                    &mut out,
                    "response.reasoning_summary_part.added",
                    json!({
                        "type": "response.reasoning_summary_part.added",
                        "item_id": p(state, "reasoningId"),
                        "output_index": i,
                        "summary_index": 0,
                        "part": {"type": "summary_text", "text": ""}
                    }),
                );
                put(state, "reasoningPartAdded", json!(true));
            }
            text = text.replacen("<think>", "", 1);
        }
        if text.contains("</think>") {
            let parts: Vec<_> = text.split("</think>").map(str::to_owned).collect();
            if !parts[0].is_empty() {
                let old = s(state, "reasoningBuf").unwrap_or_default();
                put(state, "reasoningBuf", json!(format!("{old}{}", parts[0])));
                event(
                    &mut seq,
                    &mut out,
                    "response.reasoning_summary_text.delta",
                    json!({
                        "type": "response.reasoning_summary_text.delta",
                        "item_id": p(state, "reasoningId"),
                        "output_index": p(state, "reasoningIndex"),
                        "summary_index": 0,
                        "delta": parts[0]
                    }),
                );
            }
            close_reasoning(state, &mut seq, &mut out);
            put(state, "inThinking", json!(false));
            text = parts[1..].join("</think>");
        }
        if b(state, "inThinking") && !text.is_empty() {
            let old = s(state, "reasoningBuf").unwrap_or_default();
            put(state, "reasoningBuf", json!(format!("{old}{text}")));
            event(
                &mut seq,
                &mut out,
                "response.reasoning_summary_text.delta",
                json!({
                    "type": "response.reasoning_summary_text.delta",
                    "item_id": p(state, "reasoningId"),
                    "output_index": p(state, "reasoningIndex"),
                    "summary_index": 0,
                    "delta": text
                }),
            );
        } else if !text.is_empty() {
            close_reasoning(state, &mut seq, &mut out);
            ensure_array(state, "msgItemAdded");
            if !indexed_bool(&state["msgItemAdded"], i) {
                indexed_set(&mut state["msgItemAdded"], i, json!(true));
                event(
                    &mut seq,
                    &mut out,
                    "response.output_item.added",
                    json!({
                        "type": "response.output_item.added",
                        "output_index": i,
                        "item": {
                            "id": format!("msg_{}_{}", s(state, "responseId").unwrap_or_default(), i),
                            "type": "message",
                            "content": [],
                            "role": "assistant"
                        }
                    }),
                );
            }
            ensure_array(state, "msgContentAdded");
            if !indexed_bool(&state["msgContentAdded"], i) {
                indexed_set(&mut state["msgContentAdded"], i, json!(true));
                event(
                    &mut seq,
                    &mut out,
                    "response.content_part.added",
                    json!({
                        "type": "response.content_part.added",
                        "item_id": format!(
                            "msg_{}_{}",
                            s(state, "responseId").unwrap_or_default(),
                            i
                        ),
                        "output_index": i,
                        "content_index": 0,
                        "part": {
                            "type": "output_text",
                            "annotations": [],
                            "logprobs": [],
                            "text": ""
                        }
                    }),
                );
            }
            event(
                &mut seq,
                &mut out,
                "response.output_text.delta",
                json!({
                    "type": "response.output_text.delta",
                    "item_id": format!(
                        "msg_{}_{}",
                        s(state, "responseId").unwrap_or_default(),
                        i
                    ),
                    "output_index": i,
                    "content_index": 0,
                    "delta": text,
                    "logprobs": []
                }),
            );
            ensure_array(state, "msgTextBuf");
            let old = indexed_string(&state["msgTextBuf"], i);
            indexed_set(&mut state["msgTextBuf"], i, json!(format!("{old}{text}")));
        }
    }
    if let Some(tool_calls) = p(&delta, "tool_calls").as_array() {
        if tool_calls.is_empty() {
            // No tool call to emit.
        } else {
            close_reasoning(state, &mut seq, &mut out);
            for tc in tool_calls {
                emit_tool_call(state, &mut seq, &mut out, tc)?;
            }
        }
    }
    if let Some(fr) = s(choice, "finish_reason") {
        let n = match state_array(state, "msgItemAdded") {
            Value::Array(a) => a.len(),
            Value::Object(o) => o.len(),
            _ => 0,
        };
        for j in 0..n {
            close_message(state, &mut seq, &mut out, j as i64);
        }
        close_reasoning(state, &mut seq, &mut out);
        let n = match state_array(state, "funcCallIds") {
            Value::Array(a) => a.len(),
            Value::Object(o) => o.len(),
            _ => 0,
        };
        for j in 0..n {
            close_tool_call(state, &mut seq, &mut out, j as i64)?;
        }
        if b(state, "responsesUsage") {
            send_completed(state, &mut seq, &mut out);
        } else {
            put(state, "completionPending", json!(true));
            if s(state, "targetFormat").is_some_and(|x| x != "openai") {
                send_completed(state, &mut seq, &mut out);
            }
        }
        let _ = fr;
    }
    put(state, "seq", p(&seq, "n"));
    Ok(json!(out))
}

// open-sse/translator/response/openai-responses.js:510-703
pub fn openai_responses_to_open_ai_response(
    chunk: Value,
    state: &mut Value,
) -> Result<Value, String> {
    if !nr_jsw::truthy(&chunk) {
        if let Some(error) = state_read_error(state, "finishReasonSent") {
            return Err(error);
        }
        if b(state, "finishReasonSent") || !b(state, "started") {
            return Ok(Value::Null);
        }
        let fr = if idx(state, "toolCallIndex") > 0
            || !crate::js::is_undefined(&p(state, "currentToolCallId"))
                && !p(state, "currentToolCallId").is_null()
        {
            "tool_calls"
        } else {
            "stop"
        };
        put(state, "finishReasonSent", json!(true));
        put(state, "finishReason", json!(fr));
        let now = pinned::now_ms();
        let created =
            if crate::js::is_undefined(&p(state, "created")) || p(state, "created").is_null() {
                (now / 1000.0).floor()
            } else {
                num(state, "created")
            };
        let mut x = nr_xlate_shared::concerns_chunk::build_chunk(
            json!({
                "id": s(state, "chatId")
                    .unwrap_or_else(|| format!("chatcmpl-{}", now as i64)),
                "created": created,
                "model": s(state, "model")
                    .unwrap_or_else(|| nr_xlate_consts::MODEL_FALLBACK.into())
            }),
            json!({}),
            json!(fr),
        )?;
        if usage_is_object(state) {
            x["usage"] = p(state, "usage");
        }
        return Ok(x);
    }
    if let Some(error) = state_read_error(state, "started") {
        return Err(error);
    }
    if let Some(error) = state_write_error(state, "started") {
        return Err(error);
    }
    let typ = s(&chunk, "type").or_else(|| s(&chunk, "event"));
    let data = if !crate::js::is_undefined(&p(&chunk, "data")) {
        p(&chunk, "data")
    } else {
        chunk.clone()
    };
    if !b(state, "started") {
        put(state, "started", json!(true));
        put(
            state,
            "chatId",
            json!(format!("chatcmpl-{}", pinned::now_ms() as i64)),
        );
        put(
            state,
            "created",
            json!((pinned::now_ms() / 1000.0).floor() as i64),
        );
        put(state, "toolCallIndex", json!(0));
        put(state, "currentToolCallId", Value::Null);
        ensure_map(state, "respToolChatIndex");
        ensure_set(state, "respToolArgsEmitted");
    }
    let meta = json!({
        "id": p(state, "chatId"),
        "created": p(state, "created"),
        "model": s(state, "model")
            .unwrap_or_else(|| nr_xlate_consts::MODEL_FALLBACK.into())
    });
    match typ.as_deref() {
        Some("response.output_text.delta") => {
            let d = s(&data, "delta").unwrap_or_default();
            if d.is_empty() {
                Ok(Value::Null)
            } else {
                Ok(nr_xlate_shared::concerns_chunk::build_chunk(
                    meta,
                    json!({"content":d}),
                    u(),
                )?)
            }
        }
        Some("response.output_text.done") => Ok(Value::Null),
        Some("response.output_item.added")
            if [
                Some(nr_xlate_consts::RESPONSES_ITEM::FUNCTION_CALL),
                Some(nr_xlate_consts::RESPONSES_ITEM::CUSTOM_TOOL_CALL),
            ]
            .contains(&s(&p(&data, "item"), "type").as_deref()) =>
        {
            let item = p(&data, "item");
            let id = s(&item, "call_id").unwrap_or_else(|| "call_0".into());
            put(state, "currentToolCallId", json!(id));
            let key = s(&item, "id").unwrap_or_else(|| id.clone());
            ensure_map(state, "respToolChatIndex");
            let ix = map_get(&state["respToolChatIndex"], &json!(key))
                .and_then(|v| v.as_i64())
                .unwrap_or_else(|| {
                    let n = idx(state, "toolCallIndex");
                    put(state, "toolCallIndex", json!(n + 1));
                    map_set(&mut state["respToolChatIndex"], json!(key), json!(n));
                    n
                });
            Ok(nr_xlate_shared::concerns_chunk::build_chunk(
                meta,
                json!({
                    "tool_calls": [{
                        "index": ix,
                        "id": id,
                        "type": "function",
                        "function": {
                            "name": s(&item, "name").unwrap_or_default(),
                            "arguments": ""
                        }
                    }]
                }),
                u(),
            )?)
        }
        Some("response.function_call_arguments.delta")
        | Some("response.custom_tool_call_input.delta") => {
            let d = s(&data, "delta").unwrap_or_default();
            if d.is_empty() {
                Ok(Value::Null)
            } else {
                let ix = map_get(
                    &state["respToolChatIndex"],
                    &json!(s(&data, "item_id").unwrap_or_default()),
                )
                .and_then(|v| v.as_i64())
                .unwrap_or_else(|| (idx(state, "toolCallIndex") - 1).max(0));
                set_add(&mut state["respToolArgsEmitted"], json!(ix));
                Ok(nr_xlate_shared::concerns_chunk::build_chunk(
                    meta,
                    json!({"tool_calls":[{"index":ix,"function":{"arguments":d}}]}),
                    u(),
                )?)
            }
        }
        Some("response.output_item.done") => {
            let item = p(&data, "item");
            let key = s(&item, "id").or_else(|| s(&data, "item_id"));
            let ix = key
                .as_ref()
                .and_then(|k| map_get(&p(state, "respToolChatIndex"), &json!(k)))
                .and_then(|v| v.as_i64())
                .unwrap_or_else(|| (idx(state, "toolCallIndex") - 1).max(0));
            let args = s(&item, "arguments").unwrap_or_default();
            if !args.is_empty() && !set_has(&p(state, "respToolArgsEmitted"), ix) {
                set_add(&mut state["respToolArgsEmitted"], json!(ix));
                Ok(nr_xlate_shared::concerns_chunk::build_chunk(
                    meta,
                    json!({"tool_calls":[{"index":ix,"function":{"arguments":args}}]}),
                    u(),
                )?)
            } else {
                Ok(Value::Null)
            }
        }
        Some("response.reasoning_summary_text.delta") => {
            let d = s(&data, "delta").unwrap_or_default();
            if d.is_empty() {
                Ok(Value::Null)
            } else {
                Ok(nr_xlate_shared::concerns_chunk::build_chunk(
                    meta,
                    nr_xlate_shared::concerns_reasoning::reasoning_delta(json!(d), json!(false))?,
                    u(),
                )?)
            }
        }
        Some("response.completed") | Some("response.done") => {
            let r = p(&data, "response");
            let us = p(&r, "usage");
            if us.is_object() && !crate::js::is_undefined(&p(&r, "usage")) {
                let input = num(&us, "input_tokens").max(num(&us, "prompt_tokens"));
                let output = num(&us, "output_tokens").max(num(&us, "completion_tokens"));
                put(
                    state,
                    "usage",
                    nr_xlate_shared::concerns_usage::build_usage(json!({
                        "promptTokens": input,
                        "completionTokens": output,
                        "totalTokens": input + output,
                        "cachedTokens": num(
                            &p(&us, "input_tokens_details"),
                            "cached_tokens"
                        )
                    }))?,
                );
            }
            if b(state, "finishReasonSent") {
                Ok(Value::Null)
            } else {
                let fr = if idx(state, "toolCallIndex") > 0 {
                    "tool_calls"
                } else {
                    "stop"
                };
                put(state, "finishReasonSent", json!(true));
                put(state, "finishReason", json!(fr));
                let mut x =
                    nr_xlate_shared::concerns_chunk::build_chunk(meta, json!({}), json!(fr))?;
                if usage_is_object(state) {
                    x["usage"] = p(state, "usage");
                }
                Ok(x)
            }
        }
        Some("error") | Some("response.failed") => {
            if b(state, "finishReasonSent") {
                Ok(Value::Null)
            } else {
                let e = if let Some(error) = data.get("error") {
                    if error.is_object() {
                        error.clone()
                    } else {
                        u()
                    }
                } else {
                    chunk
                        .as_object()
                        .and_then(|v| v.get("response"))
                        .and_then(|v| v.get("error"))
                        .cloned()
                        .unwrap_or_else(u)
                };
                put(state, "error", e.clone());
                put(state, "finishReasonSent", json!(true));
                let msg = s(&e, "message")
                    .unwrap_or_else(|| serde_json::to_string(&e).unwrap_or_default());
                Ok(nr_xlate_shared::concerns_chunk::build_chunk(
                    meta,
                    json!({"content":format!("[Error] {msg}")}),
                    json!("stop"),
                )?)
            }
        }
        _ => Ok(Value::Null),
    }
}

/// `state.usage && typeof state.usage === "object"` (file.js:526, 663): null, undefined and
/// primitives are skipped.
fn usage_is_object(state: &Value) -> bool {
    let usage = p(state, "usage");
    (usage.is_object() && !crate::js::is_undefined(&usage)) || usage.is_array()
}
