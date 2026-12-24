//! Port of `open-sse/translator/response/openai-responses.js`, function by function.
//!
//! The state is the caller's plain object and crosses many chunks, so every read keeps the
//! source's truthiness (`""`, `null` and `undefined` are not the same as "absent"), the per-index
//! tables are walked by KEY (`for...in`), and a write on a missing table throws as in V8. The
//! whole-stream differential is rust/testkit/xlate-stream-diff.mjs.
#![forbid(unsafe_code)]

mod pinned;
use nr_jsw::props::{nullish, opt};
use nr_jsw::{keys, parse_int, to_number, to_string, truthy};
use nr_xlate_consts::RESPONSES_ITEM as ITEM;
use serde_json::{Value, json};

type Res<T> = Result<T, String>;
type Events = Vec<Value>;

fn undefined() -> Value {
    crate::js::undefined()
}

/// The word V8 uses for a base that has no properties at all.
fn no_base(v: &Value) -> Option<&'static str> {
    if v.is_null() {
        Some("null")
    } else if crate::js::is_undefined(v) {
        Some("undefined")
    } else {
        None
    }
}

/// `v.key`.
fn read(v: &Value, key: &str) -> Res<Value> {
    match no_base(v) {
        Some(kind) => Err(format!(
            "TypeError: Cannot read properties of {kind} (reading '{key}')"
        )),
        None => Ok(match (v, key.parse::<usize>()) {
            (Value::Array(items), Ok(i)) => items.get(i).cloned().unwrap_or_else(undefined),
            _ => opt(v, key),
        }),
    }
}

/// `v.key = value` in strict mode.
fn write(v: &mut Value, key: &str, value: Value) -> Res<()> {
    if let Some(kind) = no_base(v) {
        return Err(format!(
            "TypeError: Cannot set properties of {kind} (setting '{key}')"
        ));
    }
    match v {
        Value::Object(o) => {
            o.insert(key.into(), value);
        }
        Value::Array(items) => {
            // A named property of an array never shows in JSON; an index grows it.
            if let Ok(i) = key.parse::<usize>() {
                if items.len() <= i {
                    items.resize(i + 1, undefined());
                }
                items[i] = value;
            }
        }
        other => {
            return Err(format!(
                "TypeError: Cannot create property '{key}' on {} '{}'",
                nr_jsw::props::typeof_(other),
                to_string(other)
            ));
        }
    }
    Ok(())
}

/// `state.table[key]`.
fn slot(state: &Value, table: &str, key: &str) -> Res<Value> {
    read(&read(state, table)?, key)
}

/// `state.table[key] = value`.
fn put_slot(state: &mut Value, table: &str, key: &str, value: Value) -> Res<()> {
    match state.get_mut(table) {
        Some(inner) => write(inner, key, value),
        None => write(&mut undefined(), key, value),
    }
}

/// `a || b`.
fn or(a: Value, b: impl FnOnce() -> Value) -> Value {
    if truthy(&a) { a } else { b() }
}

fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}

/// `Number.isInteger(v)`, as the number.
fn integer(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| n.is_finite() && n.fract() == 0.0)
}

/// `[a, b].find(Number.isInteger)`.
fn first_integer(candidates: [Value; 2]) -> Option<f64> {
    candidates.iter().find_map(integer)
}

/// `emit` (:67-70): `sequence_number` is `++state.seq`.
fn emit(state: &mut Value, out: &mut Events, name: &str, mut data: Value) -> Res<()> {
    let previous = read(state, "seq")?;
    let next = if previous.is_null() {
        1.0
    } else {
        number(&previous) + 1.0
    };
    write(state, "seq", crate::js::number(next))?;
    write(&mut data, "sequence_number", crate::js::number(next))?;
    out.push(json!({"event": name, "data": data}));
    Ok(())
}

fn map_entries(map: &Value) -> Option<&Vec<Value>> {
    map.get("$map")?.as_array()
}

/// `map?.get(key)`: undefined when the map or the key is missing.
fn map_get(map: &Value, key: &Value) -> Value {
    map_entries(map)
        .and_then(|entries| entries.iter().find(|entry| entry.get(0) == Some(key)))
        .and_then(|entry| entry.get(1).cloned())
        .unwrap_or_else(undefined)
}

/// `state.name ??= new Map()` (or `new Set()`), in the recorded form of the collection.
fn ensure_collection(state: &mut Value, name: &str, marker: &str) -> Res<()> {
    if no_base(&read(state, name)?).is_some() {
        write(state, name, json!({ marker: [] }))?;
    }
    Ok(())
}

/// The members of `state.name`, created first when missing.
fn collection<'a>(state: &'a mut Value, name: &str, marker: &str) -> Res<&'a mut Vec<Value>> {
    ensure_collection(state, name, marker)?;
    state
        .get_mut(name)
        .and_then(|c| c.get_mut(marker))
        .and_then(Value::as_array_mut)
        .ok_or_else(|| format!("TypeError: state.{name} is not a collection"))
}

fn map_set(state: &mut Value, name: &str, key: Value, value: Value) -> Res<()> {
    let entries = collection(state, name, "$map")?;
    match entries.iter_mut().find(|entry| entry.get(0) == Some(&key)) {
        Some(entry) => entry[1] = value,
        None => entries.push(json!([key, value])),
    }
    Ok(())
}

fn set_add(state: &mut Value, name: &str, value: Value) -> Res<()> {
    let members = collection(state, name, "$set")?;
    if !members.contains(&value) {
        members.push(value);
    }
    Ok(())
}

fn set_has(set: &Value, value: &Value) -> bool {
    set.get("$set")
        .and_then(Value::as_array)
        .is_some_and(|members| members.contains(value))
}

// openai-responses.js:27-48
fn to_responses_usage(usage: &Value) -> Option<Value> {
    if !nr_jsw::is_object(usage) {
        return None;
    }
    let field = |name: &str| opt(usage, name);
    let detail = |group: &str, name: &str| opt(&opt(usage, group), name);
    let input = first_integer([field("input_tokens"), field("prompt_tokens")])?;
    let output = first_integer([field("output_tokens"), field("completion_tokens")])?;
    if input + output <= 0.0 {
        return None;
    }
    let mut out = json!({
        "input_tokens": crate::js::number(input),
        "output_tokens": crate::js::number(output),
        "total_tokens": crate::js::number(input + output)
    });
    if let Some(cached) = first_integer([
        detail("input_tokens_details", "cached_tokens"),
        detail("prompt_tokens_details", "cached_tokens"),
    ]) {
        out["input_tokens_details"] = json!({"cached_tokens": crate::js::number(cached)});
    }
    if let Some(reasoning) = first_integer([
        detail("output_tokens_details", "reasoning_tokens"),
        detail("completion_tokens_details", "reasoning_tokens"),
    ]) {
        out["output_tokens_details"] = json!({"reasoning_tokens": crate::js::number(reasoning)});
    }
    Some(out)
}

// openai-responses.js:50-176
pub fn openai_to_open_ai_responses_response(chunk: Value, state: &mut Value) -> Res<Value> {
    if !truthy(&chunk) {
        return flush_events(state).map(Value::Array);
    }
    if let Some(usage) = to_responses_usage(&opt(&chunk, "usage")) {
        write(state, "responsesUsage", usage)?;
    }
    let choices = opt(&chunk, "choices");
    if !truthy(&nr_jsw::props::length(&choices)) {
        let complete =
            truthy(&read(state, "completionPending")?) && truthy(&read(state, "responsesUsage")?);
        let events = if complete {
            flush_events(state)?
        } else {
            Vec::new()
        };
        return Ok(Value::Array(events));
    }
    let mut out = Vec::new();
    let choice = read(&choices, "0")?;
    let idx = or(read(&choice, "index")?, || json!(0));
    let delta = or(read(&choice, "delta")?, || json!({}));

    if !truthy(&read(state, "started")?) {
        emit_start(state, &mut out, &chunk)?;
    }
    let reasoning = nr_xlate_shared::concerns_reasoning::extract_reasoning_text(delta.clone())?;
    if truthy(&reasoning) {
        start_reasoning(state, &mut out, &idx)?;
        emit_reasoning_delta(state, &mut out, &reasoning)?;
    }
    let content = opt(&delta, "content");
    if truthy(&content) && emit_content(state, &mut out, &idx, content)? {
        return Ok(Value::Array(out));
    }
    let tool_calls = opt(&delta, "tool_calls");
    if truthy(&nr_jsw::props::length(&tool_calls)) {
        close_reasoning(state, &mut out)?;
        close_message(state, &mut out, &to_string(&idx))?;
        for tool_call in nr_jsw::props::spread("delta.tool_calls", &tool_calls)? {
            emit_tool_call(state, &mut out, &tool_call)?;
        }
    }
    if truthy(&opt(&choice, "finish_reason")) {
        close_everything(state, &mut out)?;
        // Only the direct openai route sees the terminal null chunk, so only it may wait for a
        // later usage chunk; an unknown (missing) format completes now (:159-172).
        let flush_reaches_us = opt(state, "targetFormat") == "openai";
        if truthy(&opt(state, "responsesUsage")) || !flush_reaches_us {
            send_completed(state, &mut out)?;
        } else {
            write(state, "completionPending", json!(true))?;
        }
    }
    Ok(Value::Array(out))
}

// openai-responses.js:77-103
fn emit_start(state: &mut Value, out: &mut Events, chunk: &Value) -> Res<()> {
    write(state, "started", json!(true))?;
    let id = opt(chunk, "id");
    if truthy(&id) {
        let id = format!("resp_{}", to_string(&id));
        write(state, "responseId", json!(id))?;
    }
    let created = json!({
        "type": "response.created",
        "response": {
            "id": opt(state, "responseId"),
            "object": "response",
            "created_at": opt(state, "created"),
            "status": "in_progress",
            "background": false,
            "error": null,
            "output": []
        }
    });
    emit(state, out, "response.created", created)?;
    let in_progress = json!({
        "type": "response.in_progress",
        "response": {
            "id": opt(state, "responseId"),
            "object": "response",
            "created_at": opt(state, "created"),
            "status": "in_progress"
        }
    });
    emit(state, out, "response.in_progress", in_progress)
}

/// openai-responses.js:113-143. True where the source returns from the whole function: text
/// inside an open `<think>` ends the chunk, its finish_reason included.
fn emit_content(state: &mut Value, out: &mut Events, idx: &Value, content: Value) -> Res<bool> {
    let mut content = content;
    if let Value::String(text) = &content {
        let mut text = text.clone();
        if text.contains("<think>") {
            write(state, "inThinking", json!(true))?;
            text = text.replacen("<think>", "", 1);
            start_reasoning(state, out, idx)?;
        }
        if let Some((think, answer)) = text.clone().split_once("</think>") {
            emit_reasoning_delta(state, out, &json!(think))?;
            close_reasoning(state, out)?;
            write(state, "inThinking", json!(false))?;
            text = answer.to_owned();
        }
        content = json!(text);
    } else if !content.is_array() {
        return Err("TypeError: content.includes is not a function".to_owned());
    }
    if !truthy(&content) {
        return Ok(false);
    }
    if truthy(&opt(state, "inThinking")) {
        emit_reasoning_delta(state, out, &content)?;
        return Ok(true);
    }
    close_reasoning(state, out)?;
    emit_text_content(state, out, idx, content)?;
    Ok(false)
}

// openai-responses.js:179-199
fn start_reasoning(state: &mut Value, out: &mut Events, idx: &Value) -> Res<()> {
    if truthy(&read(state, "reasoningId")?) {
        return Ok(());
    }
    let id = format!(
        "rs_{}_{}",
        to_string(&opt(state, "responseId")),
        to_string(idx)
    );
    write(state, "reasoningId", json!(id))?;
    write(state, "reasoningIndex", idx.clone())?;
    let added = json!({
        "type": "response.output_item.added",
        "output_index": idx,
        "item": {"id": id, "type": ITEM::REASONING, "summary": []}
    });
    emit(state, out, "response.output_item.added", added)?;
    let part = json!({
        "type": "response.reasoning_summary_part.added",
        "item_id": id,
        "output_index": idx,
        "summary_index": 0,
        "part": {"type": ITEM::SUMMARY_TEXT, "text": ""}
    });
    emit(state, out, "response.reasoning_summary_part.added", part)?;
    write(state, "reasoningPartAdded", json!(true))
}

// openai-responses.js:201-211
fn emit_reasoning_delta(state: &mut Value, out: &mut Events, text: &Value) -> Res<()> {
    if !truthy(text) {
        return Ok(());
    }
    let buffer = format!(
        "{}{}",
        to_string(&read(state, "reasoningBuf")?),
        to_string(text)
    );
    write(state, "reasoningBuf", json!(buffer))?;
    let data = json!({
        "type": "response.reasoning_summary_text.delta",
        "item_id": opt(state, "reasoningId"),
        "output_index": opt(state, "reasoningIndex"),
        "summary_index": 0,
        "delta": text
    });
    emit(state, out, "response.reasoning_summary_text.delta", data)
}

// openai-responses.js:213-247
fn close_reasoning(state: &mut Value, out: &mut Events) -> Res<()> {
    if !truthy(&read(state, "reasoningId")?) || truthy(&opt(state, "reasoningDone")) {
        return Ok(());
    }
    write(state, "reasoningDone", json!(true))?;
    let id = opt(state, "reasoningId");
    let index = opt(state, "reasoningIndex");
    let text = opt(state, "reasoningBuf");
    let text_done = json!({
        "type": "response.reasoning_summary_text.done",
        "item_id": id,
        "output_index": index,
        "summary_index": 0,
        "text": text
    });
    emit(
        state,
        out,
        "response.reasoning_summary_text.done",
        text_done,
    )?;
    let part_done = json!({
        "type": "response.reasoning_summary_part.done",
        "item_id": id,
        "output_index": index,
        "summary_index": 0,
        "part": {"type": ITEM::SUMMARY_TEXT, "text": text}
    });
    emit(
        state,
        out,
        "response.reasoning_summary_part.done",
        part_done,
    )?;
    let item = json!({
        "id": id,
        "type": ITEM::REASONING,
        "summary": [{"type": ITEM::SUMMARY_TEXT, "text": text}]
    });
    emit_item_done(state, out, index, item)
}

/// The `response.output_item.done` event and `recordCompletedOutputItem` (:447-451).
fn emit_item_done(state: &mut Value, out: &mut Events, index: Value, item: Value) -> Res<()> {
    let data = json!({"type": "response.output_item.done", "output_index": index, "item": item});
    emit(state, out, "response.output_item.done", data)?;
    let key = integer(&index).unwrap_or_else(|| {
        let parsed = parse_int(&to_string(&index));
        if parsed.is_nan() { 0.0 } else { parsed }
    });
    map_set(state, "completedOutputItems", crate::js::number(key), item)
}

// openai-responses.js:249-284
fn emit_text_content(state: &mut Value, out: &mut Events, idx: &Value, content: Value) -> Res<()> {
    let key = to_string(idx);
    let id = format!("msg_{}_{key}", to_string(&opt(state, "responseId")));
    if !truthy(&slot(state, "msgItemAdded", &key)?) {
        put_slot(state, "msgItemAdded", &key, json!(true))?;
        let data = json!({
            "type": "response.output_item.added",
            "output_index": idx,
            "item": {"id": id, "type": ITEM::MESSAGE, "content": [], "role": "assistant"}
        });
        emit(state, out, "response.output_item.added", data)?;
    }
    if !truthy(&slot(state, "msgContentAdded", &key)?) {
        put_slot(state, "msgContentAdded", &key, json!(true))?;
        let data = json!({
            "type": "response.content_part.added",
            "item_id": id,
            "output_index": idx,
            "content_index": 0,
            "part": {"type": ITEM::OUTPUT_TEXT, "annotations": [], "logprobs": [], "text": ""}
        });
        emit(state, out, "response.content_part.added", data)?;
    }
    let data = json!({
        "type": "response.output_text.delta",
        "item_id": id,
        "output_index": idx,
        "content_index": 0,
        "delta": content,
        "logprobs": []
    });
    emit(state, out, "response.output_text.delta", data)?;
    let old = or(slot(state, "msgTextBuf", &key)?, || json!(""));
    let text = format!("{}{}", to_string(&old), to_string(&content));
    put_slot(state, "msgTextBuf", &key, json!(text))
}

// openai-responses.js:286-324
fn close_message(state: &mut Value, out: &mut Events, key: &str) -> Res<()> {
    if !truthy(&slot(state, "msgItemAdded", key)?) || truthy(&slot(state, "msgItemDone", key)?) {
        return Ok(());
    }
    put_slot(state, "msgItemDone", key, json!(true))?;
    let text = or(slot(state, "msgTextBuf", key)?, || json!(""));
    let id = format!("msg_{}_{key}", to_string(&opt(state, "responseId")));
    let index = crate::js::number(parse_int(key));
    let part = json!({"type": ITEM::OUTPUT_TEXT, "annotations": [], "logprobs": [], "text": text});
    let text_done = json!({
        "type": "response.output_text.done",
        "item_id": id,
        "output_index": index,
        "content_index": 0,
        "text": text,
        "logprobs": []
    });
    emit(state, out, "response.output_text.done", text_done)?;
    let part_done = json!({
        "type": "response.content_part.done",
        "item_id": id,
        "output_index": index,
        "content_index": 0,
        "part": part
    });
    emit(state, out, "response.content_part.done", part_done)?;
    let item = json!({"id": id, "type": ITEM::MESSAGE, "content": [part], "role": "assistant"});
    emit_item_done(state, out, index, item)
}

/// `RESPONSES_NAMESPACES` (schema/blocks.js:36): a Symbol, so no tool name can equal this key of
/// the tool name map. Written as the recorder writes a symbol.
pub fn namespaces_key() -> Value {
    json!({"$symbol": "responses.namespaces"})
}

/// `toolNameMap?.get(RESPONSES_NAMESPACES)`: undefined without grouped tools.
pub fn namespaces_of(tool_name_map: &Value) -> Value {
    map_get(tool_name_map, &namespaces_key())
}

fn is_grouped(tool_name_map: &Value) -> bool {
    no_base(&namespaces_of(tool_name_map)).is_none()
}

// openai-responses.js:327-336
fn extract_custom_tool_input(value: &Value) -> Value {
    let Some(text) = value.as_str() else {
        let input = opt(value, "input");
        return if input.is_string() {
            input
        } else {
            json!(nr_jsw::stringify(&nullish(value, &json!({}))))
        };
    };
    match nr_jsw::parse(text).map(|parsed| opt(&parsed, "input")) {
        Some(Value::String(input)) => Value::String(input),
        _ => json!(text),
    }
}

/// `responsesToolCall` (:338-351): the item of a call, under the name and namespace the client
/// declared.
fn responses_tool_call(
    call_id: &Value,
    name: &Value,
    arguments: &Value,
    custom_tool_names: &Value,
    tool_name_map: &Value,
) -> Value {
    let identity = map_get(&namespaces_of(tool_name_map), name);
    let known = truthy(&identity);
    let custom = if known {
        opt(&identity, "type") == "custom"
    } else {
        set_has(custom_tool_names, name)
    };
    let (prefix, kind) = if custom {
        ("ctc", ITEM::CUSTOM_TOOL_CALL)
    } else {
        ("fc", ITEM::FUNCTION_CALL)
    };
    let mut item = json!({
        "type": kind,
        "id": format!("{prefix}_{}", to_string(call_id)),
        "call_id": call_id,
        "name": nullish(&opt(&identity, "name"), name)
    });
    if known {
        item["namespace"] = opt(&identity, "namespace");
    }
    if custom {
        item["input"] = extract_custom_tool_input(arguments);
    } else if arguments.is_string() {
        item["arguments"] = arguments.clone();
    } else {
        item["arguments"] = json!(nr_jsw::stringify(&nullish(arguments, &json!({}))));
    }
    item
}

/// `responsesToolCalls` (:353-361): the calls of a whole Chat Completions answer.
pub fn responses_tool_calls(
    calls: Value,
    custom_tool_names: Value,
    tool_name_map: Value,
) -> Res<Value> {
    let custom = if custom_tool_names.is_array() {
        json!({ "$set": custom_tool_names })
    } else {
        custom_tool_names
    };
    let mut items = Vec::new();
    for call in calls.as_array().into_iter().flatten() {
        let function = read(call, "function")?;
        let sent = opt(&function, "name");
        let name = or(map_get(&tool_name_map, &sent), || or(sent, || json!("")));
        items.push(responses_tool_call(
            &or(read(call, "id")?, || json!("")),
            &name,
            &opt(&function, "arguments"),
            &custom,
            &tool_name_map,
        ));
    }
    Ok(Value::Array(items))
}

// openai-responses.js:363-379
fn start_tool_call(state: &mut Value, out: &mut Events, key: &str) -> Res<()> {
    let call_id = slot(state, "funcCallIds", key)?;
    let name = slot(state, "funcNames", key)?;
    if truthy(&slot(state, "funcItemAdded", key)?) || !truthy(&call_id) || !truthy(&name) {
        return Ok(());
    }
    let item = responses_tool_call(
        &call_id,
        &name,
        &json!(""),
        &opt(state, "customToolNames"),
        &opt(state, "toolNameMap"),
    );
    put_slot(state, "funcItemAdded", key, opt(&item, "type"))?;
    let index = crate::js::number(to_number(&json!(key)));
    let data = json!({
        "type": "response.output_item.added",
        "output_index": index,
        "item": item
    });
    emit(state, out, "response.output_item.added", data)?;
    let buffer = slot(state, "funcArgsBuf", key)?;
    if truthy(&buffer) && item["type"] == ITEM::FUNCTION_CALL {
        let data = json!({
            "type": "response.function_call_arguments.delta",
            "item_id": item["id"],
            "output_index": index,
            "delta": buffer
        });
        emit(state, out, "response.function_call_arguments.delta", data)?;
    }
    Ok(())
}

// openai-responses.js:381-414
fn emit_tool_call(state: &mut Value, out: &mut Events, tool_call: &Value) -> Res<()> {
    let index = nullish(&read(tool_call, "index")?, &json!(0));
    let key = to_string(&index);
    let new_id = opt(tool_call, "id");
    let function = opt(tool_call, "function");
    let name = opt(&function, "name");
    let arguments = opt(&function, "arguments");
    let grouped = is_grouped(&opt(state, "toolNameMap"));
    if truthy(&name) && !truthy(&slot(state, "funcItemAdded", &key)?) {
        let previous = or(slot(state, "funcNames", &key)?, || json!(""));
        let name = if grouped {
            json!(format!("{}{}", to_string(&previous), to_string(&name)))
        } else {
            name
        };
        put_slot(state, "funcNames", &key, name)?;
    }
    if truthy(&new_id) {
        put_slot(state, "funcCallIds", &key, new_id)?;
    }
    // A grouped alias may arrive in pieces: it is complete once arguments follow.
    if !grouped || truthy(&arguments) || truthy(&slot(state, "funcArgsBuf", &key)?) {
        start_tool_call(state, out, &key)?;
    }
    if !truthy(&slot(state, "funcArgsBuf", &key)?) {
        put_slot(state, "funcArgsBuf", &key, json!(""))?;
    }
    if !truthy(&arguments) {
        return Ok(());
    }
    let reference = slot(state, "funcCallIds", &key)?;
    if slot(state, "funcItemAdded", &key)? == ITEM::FUNCTION_CALL && truthy(&reference) {
        let data = json!({
            "type": "response.function_call_arguments.delta",
            "item_id": format!("fc_{}", to_string(&reference)),
            "output_index": index,
            "delta": arguments
        });
        emit(state, out, "response.function_call_arguments.delta", data)?;
    }
    // Custom input is emitted once at close, after its JSON wrapper can be parsed.
    let buffer = to_string(&slot(state, "funcArgsBuf", &key)?);
    let buffer = format!("{buffer}{}", to_string(&arguments));
    put_slot(state, "funcArgsBuf", &key, json!(buffer))
}

// openai-responses.js:416-457
fn close_tool_call(state: &mut Value, out: &mut Events, key: &str) -> Res<()> {
    let call_id = slot(state, "funcCallIds", key)?;
    if !truthy(&call_id) || truthy(&slot(state, "funcItemDone", key)?) {
        return Ok(());
    }
    start_tool_call(state, out, key)?;
    let arguments = or(slot(state, "funcArgsBuf", key)?, || json!("{}"));
    let item = responses_tool_call(
        &call_id,
        &or(slot(state, "funcNames", key)?, || json!("")),
        &arguments,
        &opt(state, "customToolNames"),
        &opt(state, "toolNameMap"),
    );
    let index = crate::js::number(parse_int(key));
    if item["type"] == ITEM::CUSTOM_TOOL_CALL {
        let id = format!("ctc_{}", to_string(&call_id));
        let delta = json!({
            "type": "response.custom_tool_call_input.delta",
            "item_id": id,
            "output_index": index,
            "delta": item["input"]
        });
        emit(state, out, "response.custom_tool_call_input.delta", delta)?;
        let done = json!({
            "type": "response.custom_tool_call_input.done",
            "item_id": id,
            "output_index": index,
            "input": item["input"]
        });
        emit(state, out, "response.custom_tool_call_input.done", done)?;
    } else {
        let done = json!({
            "type": "response.function_call_arguments.done",
            "item_id": format!("fc_{}", to_string(&call_id)),
            "output_index": index,
            "arguments": arguments
        });
        emit(state, out, "response.function_call_arguments.done", done)?;
    }
    emit_item_done(state, out, index, item)?;
    put_slot(state, "funcItemDone", key, json!(true))?;
    put_slot(state, "funcArgsDone", key, json!(true))
}

/// The keys `for (const key in state.table)` visits: none for null and undefined.
fn table_keys(state: &Value, table: &str) -> Res<Vec<String>> {
    let table = read(state, table)?;
    Ok(if no_base(&table).is_some() {
        Vec::new()
    } else {
        keys(&table)
    })
}

/// The three closing loops of `finish_reason` (:156-158) and `flushEvents` (:490-492).
fn close_everything(state: &mut Value, out: &mut Events) -> Res<()> {
    for key in table_keys(state, "msgItemAdded")? {
        close_message(state, out, &key)?;
    }
    close_reasoning(state, out)?;
    for key in table_keys(state, "funcCallIds")? {
        close_tool_call(state, out, &key)?;
    }
    Ok(())
}

// openai-responses.js:453-459
fn collect_completed_output_items(state: &Value) -> Vec<Value> {
    let recorded = opt(state, "completedOutputItems");
    let mut entries = map_entries(&recorded).cloned().unwrap_or_default();
    entries.sort_by(|left, right| number(&left[0]).total_cmp(&number(&right[0])));
    entries.into_iter().map(|entry| entry[1].clone()).collect()
}

// openai-responses.js:461-478
fn send_completed(state: &mut Value, out: &mut Events) -> Res<()> {
    if truthy(&read(state, "completedSent")?) {
        return Ok(());
    }
    write(state, "completedSent", json!(true))?;
    let mut response = json!({
        "id": opt(state, "responseId"),
        "object": "response",
        "created_at": opt(state, "created"),
        "status": "completed",
        "background": false,
        "error": null,
        "output": collect_completed_output_items(state)
    });
    let usage = opt(state, "responsesUsage");
    if truthy(&usage) {
        response["usage"] = usage;
    }
    let data = json!({"type": "response.completed", "response": response});
    emit(state, out, "response.completed", data)
}

// openai-responses.js:480-496
fn flush_events(state: &mut Value) -> Res<Events> {
    let mut out = Vec::new();
    if truthy(&read(state, "completedSent")?) {
        return Ok(out);
    }
    close_everything(state, &mut out)?;
    send_completed(state, &mut out)?;
    Ok(out)
}

// openai-responses.js:500-504
fn compute_finish_reason(state: &Value) -> &'static str {
    let calls = opt(state, "toolCallIndex");
    if nr_jsw::props::gt_zero(&calls) || truthy(&opt(state, "currentToolCallId")) {
        "tool_calls"
    } else {
        "stop"
    }
}

/// `{ id: state.chatId, created: state.created, model: state.model || MODEL_FALLBACK }`.
fn chunk_meta(state: &Value) -> Value {
    json!({
        "id": opt(state, "chatId"),
        "created": opt(state, "created"),
        "model": or(opt(state, "model"), || json!(nr_xlate_consts::MODEL_FALLBACK))
    })
}

/// The same with the id and time a stream that never started gets (:521, :684).
fn late_chunk_meta(state: &Value) -> Value {
    let mut meta = chunk_meta(state);
    meta["id"] = or(opt(state, "chatId"), || json!(new_chat_id()));
    meta["created"] = or(opt(state, "created"), now_seconds);
    meta
}

fn new_chat_id() -> String {
    format!("chatcmpl-{}", pinned::now_ms() as i64)
}

fn now_seconds() -> Value {
    json!((pinned::now_ms() / 1000.0).floor() as i64)
}

fn chunk_of(meta: Value, delta: Value, finish: Value) -> Res<Value> {
    nr_xlate_shared::concerns_chunk::build_chunk(meta, delta, finish)
}

/// The final chunk, with `state.usage` when it is an object (:520-530, :656-667).
fn final_chunk(state: &mut Value, late: bool) -> Res<Value> {
    let finish = compute_finish_reason(state);
    write(state, "finishReasonSent", json!(true))?;
    write(state, "finishReason", json!(finish))?;
    let meta = if late {
        late_chunk_meta(state)
    } else {
        chunk_meta(state)
    };
    let mut chunk = chunk_of(meta, json!({}), json!(finish))?;
    let usage = opt(state, "usage");
    if nr_jsw::is_object(&usage) {
        chunk["usage"] = usage;
    }
    Ok(chunk)
}

/// `Math.max(0, (state.toolCallIndex || 1) - 1)`.
fn last_tool_index(state: &Value) -> Value {
    let calls = or(opt(state, "toolCallIndex"), || json!(1));
    crate::js::number((to_number(&calls) - 1.0).max(0.0))
}

// openai-responses.js:510-704
pub fn openai_responses_to_open_ai_response(chunk: Value, state: &mut Value) -> Res<Value> {
    if !truthy(&chunk) {
        if truthy(&read(state, "finishReasonSent")?) || !truthy(&opt(state, "started")) {
            return Ok(Value::Null);
        }
        return final_chunk(state, true);
    }
    let kind = or(opt(&chunk, "type"), || opt(&chunk, "event"));
    let data = or(opt(&chunk, "data"), || chunk.clone());
    if !truthy(&read(state, "started")?) {
        write(state, "started", json!(true))?;
        write(state, "chatId", json!(new_chat_id()))?;
        write(state, "created", now_seconds())?;
        write(state, "toolCallIndex", json!(0))?;
        write(state, "currentToolCallId", Value::Null)?;
        ensure_collection(state, "respToolChatIndex", "$map")?;
        ensure_collection(state, "respToolArgsEmitted", "$set")?;
    }
    let item = opt(&data, "item");
    let item_kind = opt(&item, "type");
    let is_call = item_kind == ITEM::FUNCTION_CALL || item_kind == ITEM::CUSTOM_TOOL_CALL;
    match kind.as_str().unwrap_or_default() {
        "response.output_text.delta" => {
            text_delta(state, &data, |delta| Ok(json!({"content": delta})))
        }
        "response.output_item.added" if is_call => tool_added(state, &data, &item),
        "response.function_call_arguments.delta" | "response.custom_tool_call_input.delta" => {
            tool_arguments_delta(state, &data)
        }
        "response.output_item.done" if is_call => tool_done(state, &data, &item),
        "response.completed" | "response.done" => completed(state, &data),
        "error" | "response.failed" => failed(state, &data),
        "response.reasoning_summary_text.delta" => text_delta(state, &data, |delta| {
            nr_xlate_shared::concerns_reasoning::reasoning_delta(delta, json!(false))
        }),
        _ => Ok(Value::Null),
    }
}

/// `data.delta || ""`, nothing for an empty one (:554-562, :693-700).
fn text_delta(state: &Value, data: &Value, wrap: impl FnOnce(Value) -> Res<Value>) -> Res<Value> {
    let delta = opt(data, "delta");
    if !truthy(&delta) {
        return Ok(Value::Null);
    }
    chunk_of(chunk_meta(state), wrap(delta)?, undefined())
}

fn tool_chunk(state: &Value, call: Value) -> Res<Value> {
    chunk_of(
        chunk_meta(state),
        json!({"tool_calls": [call]}),
        undefined(),
    )
}

// openai-responses.js:574-598
fn tool_added(state: &mut Value, data: &Value, item: &Value) -> Res<Value> {
    let call_id = or(opt(item, "call_id"), || {
        json!(format!("call_{}", pinned::now_ms() as i64))
    });
    write(state, "currentToolCallId", call_id.clone())?;
    collection(state, "respToolChatIndex", "$map")?;
    let key = or(opt(item, "id"), || {
        or(opt(data, "item_id"), || call_id.clone())
    });
    let known = map_get(&opt(state, "respToolChatIndex"), &key);
    let index = if no_base(&known).is_none() {
        known
    } else {
        let next = to_number(&opt(state, "toolCallIndex"));
        write(state, "toolCallIndex", crate::js::number(next + 1.0))?;
        let index = crate::js::number(next);
        map_set(state, "respToolChatIndex", key, index.clone())?;
        index
    };
    let name = or(opt(item, "name"), || json!(""));
    tool_chunk(
        state,
        json!({
            "index": index,
            "id": call_id,
            "type": "function",
            "function": {"name": name, "arguments": ""}
        }),
    )
}

// openai-responses.js:602-614
fn tool_arguments_delta(state: &mut Value, data: &Value) -> Res<Value> {
    let delta = opt(data, "delta");
    if !truthy(&delta) {
        return Ok(Value::Null);
    }
    let item_id = opt(data, "item_id");
    let known = if truthy(&item_id) {
        map_get(&opt(state, "respToolChatIndex"), &item_id)
    } else {
        undefined()
    };
    let index = nullish(&known, &last_tool_index(state));
    set_add(state, "respToolArgsEmitted", index.clone())?;
    tool_chunk(
        state,
        json!({"index": index, "function": {"arguments": delta}}),
    )
}

// openai-responses.js:619-634
fn tool_done(state: &mut Value, data: &Value, item: &Value) -> Res<Value> {
    let key = or(opt(item, "id"), || opt(data, "item_id"));
    // `(key && map?.get(key)) ?? last`: a falsy key that is not nullish stays the index.
    let known = if truthy(&key) {
        map_get(&opt(state, "respToolChatIndex"), &key)
    } else {
        key
    };
    let index = nullish(&known, &last_tool_index(state));
    let arguments = opt(item, "arguments");
    if !arguments.is_string() || !truthy(&arguments) {
        return Ok(Value::Null);
    }
    if set_has(&opt(state, "respToolArgsEmitted"), &index) {
        return Ok(Value::Null);
    }
    set_add(state, "respToolArgsEmitted", index.clone())?;
    tool_chunk(
        state,
        json!({"index": index, "function": {"arguments": arguments}}),
    )
}

// openai-responses.js:637-670
fn completed(state: &mut Value, data: &Value) -> Res<Value> {
    let usage = opt(&opt(data, "response"), "usage");
    if nr_jsw::is_object(&usage) {
        let pick = |a: &str, b: &str| or(opt(&usage, a), || or(opt(&usage, b), || json!(0)));
        let input = pick("input_tokens", "prompt_tokens");
        let output = pick("output_tokens", "completion_tokens");
        let cached = or(
            opt(&opt(&usage, "input_tokens_details"), "cached_tokens"),
            || or(opt(&usage, "cache_read_input_tokens"), || json!(0)),
        );
        let total = if input.is_number() && output.is_number() {
            crate::js::number(number(&input) + number(&output))
        } else {
            json!(format!("{}{}", to_string(&input), to_string(&output)))
        };
        let built = nr_xlate_shared::concerns_usage::build_usage(json!({
            "promptTokens": input,
            "completionTokens": output,
            "totalTokens": total,
            "cachedTokens": cached
        }))?;
        write(state, "usage", built)?;
    }
    if truthy(&opt(state, "finishReasonSent")) {
        return Ok(Value::Null);
    }
    final_chunk(state, false)
}

// openai-responses.js:673-690
fn failed(state: &mut Value, data: &Value) -> Res<Value> {
    if truthy(&opt(state, "finishReasonSent")) {
        return Ok(Value::Null);
    }
    let error = or(opt(data, "error"), || opt(&opt(data, "response"), "error"));
    if !truthy(&error) {
        return Ok(Value::Null);
    }
    write(state, "error", error.clone())?;
    write(state, "finishReasonSent", json!(true))?;
    let message = or(opt(&error, "message"), || json!(nr_jsw::stringify(&error)));
    chunk_of(
        late_chunk_meta(state),
        json!({"content": format!("[Error] {}", to_string(&message))}),
        json!("stop"),
    )
}
