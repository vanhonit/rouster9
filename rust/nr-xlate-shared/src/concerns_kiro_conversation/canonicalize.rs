// file.js:397
use std::collections::HashSet;

use nr_xlate_consts::config::KIRO_TOOL_ID_MAX_LENGTH;
use serde_json::{Map, Value, json};

use super::empty_user::kiro_empty_user_content;
use super::jsh::{
    ValueSet, append_text, at, del, get, gt_zero, is_und, json_clone, length, length_number,
    nullish, num, opt, set, spread, text, trim_code_points, truthy, und,
};
use super::validate::validate_kiro_conversation as validate;

/// One entry of `turns`: exactly one of `userInputMessage` / `assistantResponseMessage`.
type Turn = Map<String, Value>;

/// The `nameMap` argument: a `Map` (carried as the marker `{"$map": [[key, value], ...]}`) or
/// another value, whose `.get` call throws as the source's does.
enum NameMap {
    Map(Vec<(Value, Value)>),
    Other(Value),
}

impl NameMap {
    fn parse(v: &Value) -> NameMap {
        // nameMap = new Map() applies to an undefined argument only.
        if is_und(v) {
            return NameMap::Map(Vec::new());
        }
        if let Value::Object(o) = v
            && o.len() == 1
            && let Some(Value::Array(pairs)) = o.get("$map")
        {
            let pairs = pairs
                .iter()
                .filter_map(|pair| {
                    let items = pair.as_array()?;
                    Some((
                        items.first().cloned().unwrap_or_else(und),
                        items.get(1).cloned().unwrap_or_else(und),
                    ))
                })
                .collect();
            return NameMap::Map(pairs);
        }
        NameMap::Other(v.clone())
    }

    /// `nameMap.get(key)`.
    fn get(&self, key: &Value) -> Result<Value, String> {
        match self {
            NameMap::Map(pairs) => Ok(pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .unwrap_or_else(und)),
            NameMap::Other(v) => Err(if v.is_null() {
                "TypeError: Cannot read properties of null (reading 'get')".into()
            } else {
                "TypeError: nameMap.get is not a function".into()
            }),
        }
    }
}

/// The three counters the source updates in insertion order.
#[derive(Default)]
struct Repairs {
    missing_results: f64,
    orphan_results: f64,
    invalid_tool_uses: f64,
}

impl Repairs {
    fn to_value(&self) -> Value {
        json!({
            "missingResults": num(self.missing_results),
            "orphanResults": num(self.orphan_results),
            "invalidToolUses": num(self.invalid_tool_uses),
        })
    }
}

/// `rawId(value)` (line 204).
fn raw_id(v: &Value) -> String {
    v.as_str().map(str::to_owned).unwrap_or_default()
}

/// `toolCallText(toolUse)` (line 125).
fn tool_call_text(tool_use: &Value) -> Result<String, String> {
    // `${toolUse?.name || "unknown"}`
    let name = opt(tool_use, "name");
    let name = if truthy(&name) {
        nr_jsw::js_to_string(&name)
    } else {
        "unknown".to_owned()
    };
    // text(toolUse?.input || {})
    let input = opt(tool_use, "input");
    let input = if truthy(&input) { input } else { json!({}) };
    Ok(format!("[Tool call: {name}({})]", text(&input)))
}

/// `toolResultText(toolResult)` (line 129).
fn tool_result_text(tool_result: &Value) -> Result<String, String> {
    let raw = opt(tool_result, "content");
    let content = if let Value::Array(parts) = &raw {
        let mut kept = Vec::new();
        for part in parts {
            // text(part?.text ?? part)
            let rendered = text(&nullish(&opt(part, "text"), part));
            if !rendered.is_empty() {
                kept.push(rendered);
            }
        }
        kept.join("\n")
    } else {
        text(&raw)
    };
    let marker = if opt(tool_result, "status") == json!("error") {
        " (error)"
    } else {
        ""
    };
    Ok(format!("[Tool result{marker}: {content}]"))
}

/// `mergeUser(target, source)` (line 136).
fn merge_user(target: &mut Value, source: &Value) -> Result<(), String> {
    append_text(target, &get(source, "content")?)?;
    let images = get(source, "images")?;
    if images.is_array() && gt_zero(&length(&images)) {
        let base = get(target, "images")?;
        let base = if truthy(&base) { base } else { json!([]) };
        let mut merged = spread("target.images || []", &base)?;
        merged.extend(images.as_array().into_iter().flatten().cloned());
        set(target, "images", Value::Array(merged))?;
    }
    let results = opt(&opt(source, "userInputMessageContext"), "toolResults");
    if results.is_array() && gt_zero(&length(&results)) {
        // target.userInputMessageContext ||= {}
        let existing = get(target, "userInputMessageContext")?;
        if !truthy(&existing) {
            set(target, "userInputMessageContext", json!({}))?;
        }
        let base = get(&get(target, "userInputMessageContext")?, "toolResults")?;
        let base = if truthy(&base) { base } else { json!([]) };
        let mut merged = spread("target.userInputMessageContext.toolResults || []", &base)?;
        merged.extend(results.as_array().into_iter().flatten().cloned());
        at(target, "userInputMessageContext", |c| {
            set(c, "toolResults", Value::Array(merged))
        })?;
    }
    Ok(())
}

/// `mergeAssistant(target, source)` (line 151).
fn merge_assistant(target: &mut Value, source: &Value) -> Result<(), String> {
    append_text(target, &get(source, "content")?)?;
    let uses = get(source, "toolUses")?;
    if uses.is_array() && gt_zero(&length(&uses)) {
        let base = get(target, "toolUses")?;
        let base = if truthy(&base) { base } else { json!([]) };
        let mut merged = spread("target.toolUses || []", &base)?;
        merged.extend(uses.as_array().into_iter().flatten().cloned());
        set(target, "toolUses", Value::Array(merged))?;
    }
    Ok(())
}

/// `{ userInputMessage: { content: "continue", modelId } }` (lines 182 and 185).
fn placeholder_turn(model_id: &Value) -> Turn {
    let mut message = Map::new();
    message.insert("content".into(), json!("continue"));
    message.insert("modelId".into(), model_id.clone());
    let mut turn = Map::new();
    turn.insert("userInputMessage".into(), Value::Object(message));
    turn
}

/// `turn.userInputMessage.userInputMessageContext?.toolResults?.length > 0` of line 191.
fn leading_results_count(message: &Value) -> bool {
    let context = opt(message, "userInputMessageContext");
    let results = opt(&context, "toolResults");
    gt_zero(&opt(&results, "length"))
}

/// `normalizeTurns(history, currentMessage, modelId)` (line 158).
fn normalize_turns(
    history: &Value,
    current: &Value,
    model_id: &Value,
) -> Result<Vec<Turn>, String> {
    // [...(Array.isArray(history) ? history : [])]
    let mut raw_turns: Vec<Value> = match history {
        Value::Array(items) => items.clone(),
        _ => Vec::new(),
    };
    if truthy(current) {
        raw_turns.push(current.clone());
    }
    let mut turns: Vec<Turn> = Vec::new();
    for raw in &raw_turns {
        let is_user = truthy(&opt(raw, "userInputMessage"));
        let is_assistant = truthy(&opt(raw, "assistantResponseMessage"));
        if is_user == is_assistant {
            continue;
        }
        let mut turn = Map::new();
        if is_user {
            turn.insert(
                "userInputMessage".into(),
                json_clone(&get(raw, "userInputMessage")?),
            );
        } else {
            turn.insert(
                "assistantResponseMessage".into(),
                json_clone(&get(raw, "assistantResponseMessage")?),
            );
        }
        let same_role = |key: &str| {
            turn.contains_key(key)
                && turns
                    .last()
                    .is_some_and(|previous| previous.get(key).is_some_and(truthy))
        };
        let merged = if same_role("userInputMessage") {
            let incoming = turn.shift_remove("userInputMessage").unwrap_or_default();
            if let Some(target) = turns.last_mut().and_then(|p| p.get_mut("userInputMessage")) {
                merge_user(target, &incoming)?;
            }
            true
        } else if same_role("assistantResponseMessage") {
            let incoming = turn
                .shift_remove("assistantResponseMessage")
                .unwrap_or_default();
            if let Some(target) = turns
                .last_mut()
                .and_then(|p| p.get_mut("assistantResponseMessage"))
            {
                merge_assistant(target, &incoming)?;
            }
            true
        } else {
            false
        };
        if !merged {
            turns.push(turn);
        }
    }

    if turns
        .first()
        .is_some_and(|t| t.get("assistantResponseMessage").is_some_and(truthy))
    {
        turns.insert(0, placeholder_turn(model_id));
    }
    if turns.is_empty()
        || turns
            .last()
            .is_some_and(|t| t.get("assistantResponseMessage").is_some_and(truthy))
    {
        turns.push(placeholder_turn(model_id));
    }

    for turn in &mut turns {
        if let Some(message) = turn.get_mut("userInputMessage")
            && truthy(message)
        {
            // turn.userInputMessage.content = text(...).trim() || kiroEmptyUserContent(...)
            let trimmed = nr_jsw::js_trim(&text(&get(message, "content")?));
            let content = if trimmed.is_empty() {
                kiro_empty_user_content(json!(leading_results_count(message)))?
            } else {
                Value::String(trimmed)
            };
            set(message, "content", content)?;
            // turn.userInputMessage.modelId ||= modelId
            if !truthy(&get(message, "modelId")?) {
                set(message, "modelId", model_id.clone())?;
            }
            // if (turn.userInputMessage.userInputMessageContext?.tools) delete ...tools
            let context = get(message, "userInputMessageContext")?;
            if truthy(&opt(&context, "tools")) {
                at(message, "userInputMessageContext", |c| del(c, "tools"))?;
            }
        } else if let Some(message) = turn.get_mut("assistantResponseMessage") {
            let trimmed = nr_jsw::js_trim(&text(&get(message, "content")?));
            let content = if trimmed.is_empty() { "..." } else { &trimmed };
            set(message, "content", json!(content))?;
        }
    }
    Ok(turns)
}

/// `reserveToolId(...)` (line 208).
fn reserve_tool_id(
    value: &Value,
    turn_index: usize,
    call_index: usize,
    name: &Value,
    used_ids: &mut HashSet<String>,
) -> Result<String, String> {
    // TOOL_ID_PATTERN is /^[a-zA-Z0-9_-]+$/: the kept characters are exactly its class.
    let sanitized: String = raw_id(value)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let name_text = if truthy(name) {
        nr_jsw::js_to_string(name)
    } else {
        "tool".to_owned()
    };
    let generated = format!("call_msg{turn_index}_tc{call_index}_{name_text}");
    let chosen = Value::String(if !sanitized.is_empty() {
        sanitized
    } else {
        generated
    });
    let limit = KIRO_TOOL_ID_MAX_LENGTH as usize;
    let base = trim_code_points(&chosen, limit);
    let mut candidate = base.clone();
    let mut suffix = 2;
    while used_ids.contains(&candidate) {
        let tail = format!("_{suffix}");
        suffix += 1;
        let keep = limit.saturating_sub(crate::utf16::units(&tail).len());
        candidate = format!(
            "{}{tail}",
            crate::utf16::slice(&crate::utf16::units(&base), 0, keep)
        );
    }
    used_ids.insert(candidate.clone());
    Ok(candidate)
}

/// `normalizeToolInput(input)` (line 225): `None` is the source's `null`.
fn normalize_tool_input(input: &Value) -> Result<Option<Value>, String> {
    let is_plain_object = matches!(input, Value::Object(_)) && !is_und(input);
    if truthy(input) && is_plain_object {
        return Ok(Some(json_clone(input)));
    }
    if let Value::String(s) = input {
        // JSON.parse(input), with the catch of the source
        if let Ok(parsed) = nr_auth::v8_json::parse(s) {
            let is_plain_object = matches!(parsed, Value::Object(_));
            if truthy(&parsed) && is_plain_object {
                return Ok(Some(parsed));
            }
        } else {
            return Ok(None);
        }
    }
    let present = !input.is_null() && !is_und(input);
    Ok(if present { None } else { Some(json!({})) })
}

/// `normalizeToolResult(result)` (line 238).
fn normalize_tool_result(result: &Value) -> Result<Value, String> {
    let raw = opt(result, "content");
    let mut content: Vec<Value> = Vec::new();
    if let Value::Array(parts) = &raw {
        for part in parts {
            content.push(json!({"text": text(&nullish(&opt(part, "text"), part))}));
        }
    } else {
        content.push(json!({"text": text(&raw)}));
    }
    if content.is_empty() {
        content.push(json!({"text": ""}));
    }
    let status = if opt(result, "status") == json!("error") {
        "error"
    } else {
        "success"
    };
    Ok(json!({
        "toolUseId": raw_id(&opt(result, "toolUseId")),
        "status": status,
        "content": content,
    }))
}

/// `flattenResults(userMessage, results)` (line 249).
fn flatten_results(user_message: &mut Value, results: &Value) -> Result<(), String> {
    for result in spread("results", results)? {
        append_text(user_message, &Value::String(tool_result_text(&result)?))?;
    }
    Ok(())
}

/// `cleanUserContext(userMessage)` (line 253).
fn clean_user_context(user_message: &mut Value) -> Result<(), String> {
    let context = get(user_message, "userInputMessageContext")?;
    if !truthy(&context) {
        return Ok(());
    }
    if !truthy(&opt(&opt(&context, "toolResults"), "length")) {
        at(user_message, "userInputMessageContext", |c| {
            del(c, "toolResults")
        })?;
    }
    let context = get(user_message, "userInputMessageContext")?;
    if !truthy(&opt(&opt(&context, "tools"), "length")) {
        at(user_message, "userInputMessageContext", |c| del(c, "tools"))?;
    }
    let context = get(user_message, "userInputMessageContext")?;
    if nr_jsw::keys(&context).is_empty() {
        del(user_message, "userInputMessageContext")?;
    }
    Ok(())
}

/// One entry of `callRecords` (line 277); `result` is a normalized result once one was paired.
struct CallRecord {
    call_index: usize,
    key: String,
    mapped_name: Value,
    /// `None` is the source's `null` (an input that cannot be kept).
    input: Option<Value>,
    result: Option<Value>,
}

/// `reconcileToolPair(assistant, user, turnIndex, nameMap, specNames, usedIds, repairs)`
/// (line 261). `assistant` and `user` are the two message objects themselves.
fn reconcile_tool_pair(
    assistant: &mut Value,
    user: &mut Value,
    turn_index: usize,
    name_map: &NameMap,
    spec_names: &ValueSet,
    used_ids: &mut HashSet<String>,
    repairs: &mut Repairs,
) -> Result<(), String> {
    let raw_calls = get(assistant, "toolUses")?;
    let calls: Vec<Value> = match &raw_calls {
        Value::Array(items) => items.clone(),
        _ => Vec::new(),
    };
    // Array.isArray(user.userInputMessageContext?.toolResults) ? ....map(normalizeToolResult) : []
    let raw_results = opt(&opt(user, "userInputMessageContext"), "toolResults");
    let results: Vec<Value> = if raw_results.is_array() {
        let again = get(&get(user, "userInputMessageContext")?, "toolResults")?;
        let mut normalized = Vec::new();
        for result in again.as_array().into_iter().flatten() {
            normalized.push(normalize_tool_result(result)?);
        }
        normalized
    } else {
        Vec::new()
    };

    if calls.is_empty() {
        if !results.is_empty() {
            flatten_results(user, &Value::Array(results.clone()))?;
            repairs.orphan_results += results.len() as f64;
        }
        if truthy(&get(user, "userInputMessageContext")?) {
            at(user, "userInputMessageContext", |c| del(c, "toolResults"))?;
        }
        clean_user_context(user)?;
        return Ok(());
    }

    // callQueues: the records of every key, in first-seen order
    let mut call_queues: Vec<(String, Vec<usize>)> = Vec::new();
    let mut records: Vec<CallRecord> = Vec::new();
    for (call_index, call) in calls.iter().enumerate() {
        let key = raw_id(&opt(call, "toolUseId"));
        // nameMap.get(call?.name) || call?.name
        let mapped = name_map.get(&opt(call, "name"))?;
        let mapped_name = if truthy(&mapped) {
            mapped
        } else {
            opt(call, "name")
        };
        let input = normalize_tool_input(&opt(call, "input"))?;
        let record_index = records.len();
        records.push(CallRecord {
            call_index,
            key: key.clone(),
            mapped_name,
            input,
            result: None,
        });
        match call_queues.iter_mut().find(|(k, _)| *k == key) {
            Some((_, queue)) => queue.push(record_index),
            None => call_queues.push((key, vec![record_index])),
        }
    }

    let mut orphan_results: Vec<Value> = Vec::new();
    for result in results {
        let id = raw_id(&get(&result, "toolUseId")?);
        let queue = call_queues
            .iter()
            .find(|(k, _)| *k == id)
            .map(|(_, queue)| queue.as_slice());
        let free =
            queue.and_then(|queue| queue.iter().copied().find(|&i| records[i].result.is_none()));
        match free {
            Some(i) => records[i].result = Some(result),
            None => orphan_results.push(result),
        }
    }

    let mut kept_calls: Vec<Value> = Vec::new();
    let mut kept_results: Vec<Value> = Vec::new();
    for record in &records {
        let has_spec = record.mapped_name.is_string() && spec_names.has(&record.mapped_name);
        let valid = record.result.is_some() && has_spec && record.input.is_some();
        if !valid {
            let call = &calls[record.call_index];
            let mut view = Map::new();
            view.insert("name".into(), record.mapped_name.clone());
            view.insert("input".into(), opt(call, "input"));
            let line = tool_call_text(&Value::Object(view))?;
            append_text(assistant, &Value::String(line))?;
            if record.result.is_none() {
                repairs.missing_results += 1.0;
            }
            if !(has_spec && record.input.is_some()) {
                repairs.invalid_tool_uses += 1.0;
            }
            if let Some(result) = &record.result {
                flatten_results(user, &json!([result.clone()]))?;
                repairs.orphan_results += 1.0;
            }
            continue;
        }
        let (Some(result), Some(input)) = (&record.result, &record.input) else {
            continue;
        };
        let tool_use_id = reserve_tool_id(
            &Value::String(record.key.clone()),
            turn_index,
            record.call_index,
            &record.mapped_name,
            used_ids,
        )?;
        kept_calls.push(json!({
            "toolUseId": tool_use_id,
            "name": record.mapped_name,
            "input": input,
        }));
        // { ...record.result, toolUseId }
        let mut merged = result.as_object().cloned().unwrap_or_default();
        merged.insert("toolUseId".into(), json!(tool_use_id));
        kept_results.push(Value::Object(merged));
    }

    if !orphan_results.is_empty() {
        flatten_results(user, &Value::Array(orphan_results.clone()))?;
        repairs.orphan_results += orphan_results.len() as f64;
    }

    if kept_calls.is_empty() {
        del(assistant, "toolUses")?;
    } else {
        set(assistant, "toolUses", Value::Array(kept_calls))?;
    }
    // user.userInputMessageContext ||= {}
    if !truthy(&get(user, "userInputMessageContext")?) {
        set(user, "userInputMessageContext", json!({}))?;
    }
    at(user, "userInputMessageContext", |c| {
        if kept_results.is_empty() {
            del(c, "toolResults")
        } else {
            set(c, "toolResults", Value::Array(kept_results.clone()))
        }
    })?;
    clean_user_context(user)?;
    Ok(())
}

/// `flattenAllStructuredTools(turns, repairs)` (line 373).
fn flatten_all_structured_tools(turns: &mut [Turn], repairs: &mut Repairs) -> Result<(), String> {
    for turn in turns {
        // turn.assistantResponseMessage?.toolUses?.length
        let has_calls = turn
            .get("assistantResponseMessage")
            .is_some_and(|m| truthy(&opt(&opt(m, "toolUses"), "length")));
        if has_calls && let Some(message) = turn.get_mut("assistantResponseMessage") {
            for call in spread(
                "turn.assistantResponseMessage.toolUses",
                &get(message, "toolUses")?,
            )? {
                let line = tool_call_text(&call)?;
                append_text(message, &Value::String(line))?;
            }
            repairs.invalid_tool_uses += length_number(&get(message, "toolUses")?);
            del(message, "toolUses")?;
        }
        // user?.userInputMessageContext?.toolResults
        let has_results = turn.get("userInputMessage").is_some_and(|m| {
            truthy(&opt(
                &opt(&opt(m, "userInputMessageContext"), "toolResults"),
                "length",
            ))
        });
        if has_results && let Some(user) = turn.get_mut("userInputMessage") {
            let results = opt(&opt(user, "userInputMessageContext"), "toolResults");
            flatten_results(user, &results)?;
            repairs.orphan_results +=
                length_number(&get(&get(user, "userInputMessageContext")?, "toolResults")?);
            at(user, "userInputMessageContext", |c| del(c, "toolResults"))?;
            clean_user_context(user)?;
        }
    }
    Ok(())
}

/// `toolSpecs.map(...)`: the elements, or the TypeError of a value without `map`.
fn map_items(name: &str, values: &Value) -> Result<Vec<Value>, String> {
    match values {
        Value::Array(items) => Ok(items.clone()),
        Value::Null => Err("TypeError: Cannot read properties of null (reading 'map')".into()),
        _ => Err(format!("TypeError: {name}.map is not a function")),
    }
}

/// `new Set(toolSpecs.map((spec) => spec?.toolSpecification?.name).filter(Boolean))`.
fn spec_names(tool_specs: &Value) -> Result<ValueSet, String> {
    let mut names = ValueSet::default();
    for spec in map_items("toolSpecs", tool_specs)? {
        let name = opt(&opt(&spec, "toolSpecification"), "name");
        if truthy(&name) {
            names.add(name);
        }
    }
    Ok(names)
}

/// `canonicalizeKiroConversation({ history, currentMessage, modelId, toolSpecs, nameMap } = {})`.
/// An omitted argument arrives as the undefined marker, a null one as null.
pub fn canonicalize_kiro_conversation(arg: Value) -> Result<Value, String> {
    let arg = if is_und(&arg) { json!({}) } else { arg };
    if arg.is_null() {
        return Err(
            "TypeError: Cannot destructure property 'history' of '(intermediate value)(intermediate value)(intermediate value)' as it is null."
                .into(),
        );
    }
    let history = opt(&arg, "history");
    let current = opt(&arg, "currentMessage");
    let model_id = opt(&arg, "modelId");
    let tool_specs = opt(&arg, "toolSpecs");
    let tool_specs = if is_und(&tool_specs) {
        json!([])
    } else {
        tool_specs
    };
    let name_map = NameMap::parse(&opt(&arg, "nameMap"));

    let mut turns = normalize_turns(&history, &current, &model_id)?;
    let mut repairs = Repairs::default();
    let spec_names = spec_names(&tool_specs)?;
    let mut used_ids: HashSet<String> = HashSet::new();

    let mut index = 0;
    while index < turns.len() {
        if index == 0 {
            // const user = turns[0].userInputMessage
            let Some(user) = turns[index].get_mut("userInputMessage") else {
                return Err(
                    "TypeError: Cannot read properties of undefined (reading 'userInputMessageContext')"
                        .into(),
                );
            };
            // const leadingResults = user.userInputMessageContext?.toolResults || []
            let raw = opt(&opt(user, "userInputMessageContext"), "toolResults");
            let leading = if truthy(&raw) { raw } else { json!([]) };
            if gt_zero(&length(&leading)) {
                flatten_results(user, &leading)?;
                repairs.orphan_results += length_number(&leading);
                at(user, "userInputMessageContext", |c| del(c, "toolResults"))?;
                clean_user_context(user)?;
            }
        }
        // const assistant = turns[index + 1]?.assistantResponseMessage;
        // const nextUser = turns[index + 2]?.userInputMessage;
        let has_assistant = turns
            .get(index + 1)
            .is_some_and(|t| t.get("assistantResponseMessage").is_some_and(truthy));
        let has_next_user = turns
            .get(index + 2)
            .is_some_and(|t| t.get("userInputMessage").is_some_and(truthy));
        if has_assistant && has_next_user {
            // The two message objects leave their turns while they are reconciled, and return.
            let mut assistant = turns[index + 1]
                .insert("assistantResponseMessage".into(), Value::Null)
                .unwrap_or_default();
            let mut user = turns[index + 2]
                .insert("userInputMessage".into(), Value::Null)
                .unwrap_or_default();
            let outcome = reconcile_tool_pair(
                &mut assistant,
                &mut user,
                index + 1,
                &name_map,
                &spec_names,
                &mut used_ids,
                &mut repairs,
            );
            turns[index + 1].insert("assistantResponseMessage".into(), assistant);
            turns[index + 2].insert("userInputMessage".into(), user);
            outcome?;
        }
        index += 2;
    }

    // const finalCurrent = turns[turns.length - 1]
    let Some(final_current) = turns.last_mut() else {
        return Err(
            "TypeError: Cannot read properties of undefined (reading 'userInputMessage')".into(),
        );
    };
    let Some(message) = final_current.get_mut("userInputMessage") else {
        return Err(
            "TypeError: Cannot read properties of undefined (reading 'userInputMessage')".into(),
        );
    };
    // finalCurrent.userInputMessage.userInputMessageContext ||= {}
    if !truthy(&get(message, "userInputMessageContext")?) {
        set(message, "userInputMessageContext", json!({}))?;
    }
    // if (toolSpecs.length > 0) ....tools = clone(toolSpecs)
    if gt_zero(&length(&tool_specs)) {
        at(message, "userInputMessageContext", |c| {
            set(c, "tools", json_clone(&tool_specs))
        })?;
    }
    clean_user_context(message)?;
    let current_out = Value::Object(final_current.clone());

    let history_out = |all: &[Turn]| -> Value {
        Value::Array(
            all[..all.len() - 1]
                .iter()
                .cloned()
                .map(Value::Object)
                .collect(),
        )
    };
    let mut history = history_out(&turns);
    let mut validation = validate(history.clone(), current_out.clone(), tool_specs.clone())?;
    if validation.get("valid") == Some(&Value::Bool(false)) {
        flatten_all_structured_tools(&mut turns, &mut repairs)?;
        history = history_out(&turns);
        validation = validate(history.clone(), current_out.clone(), tool_specs.clone())?;
    }

    Ok(json!({
        "history": history,
        "currentMessage": current_out,
        "repairs": repairs.to_value(),
        "valid": validation.get("valid").cloned().unwrap_or(Value::Null),
        "errors": validation.get("errors").cloned().unwrap_or(Value::Null),
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::jsh::und;
    use super::{
        canonicalize_kiro_conversation, clean_user_context, normalize_tool_input, tool_call_text,
        tool_result_text,
    };

    #[test]
    fn a_null_argument_throws_as_the_destructuring_does() {
        assert!(canonicalize_kiro_conversation(json!(null)).is_err());
    }

    #[test]
    fn no_argument_gives_the_default_conversation() {
        let out = canonicalize_kiro_conversation(nr_jsw::undefined()).unwrap();
        assert_eq!(
            out,
            json!({
                "history": [],
                "currentMessage": {"userInputMessage": {"content": "continue", "modelId": und()}},
                "repairs": {"missingResults": 0, "orphanResults": 0, "invalidToolUses": 0},
                "valid": true,
                "errors": [],
            })
        );
    }

    #[test]
    fn an_unpaired_tool_call_is_flattened_into_the_assistant_text() {
        let out = canonicalize_kiro_conversation(json!({
            "history": [{"assistantResponseMessage": {
                "content": "hi",
                "toolUses": [{"toolUseId": "t1", "name": "ghost"}]
            }}],
            "currentMessage": {"userInputMessage": {"content": ""}},
            "modelId": "claude-sonnet-4-5",
            "toolSpecs": [{"toolSpecification": {"name": "read_file"}}]
        }))
        .unwrap();
        assert_eq!(
            out["history"][0],
            json!({"userInputMessage": {"content": "continue", "modelId": "claude-sonnet-4-5"}})
        );
        assert_eq!(
            out["history"][1]["assistantResponseMessage"]["content"],
            json!("hi\n\n[Tool call: ghost({})]")
        );
        assert_eq!(
            out["repairs"],
            json!({"missingResults": 1, "orphanResults": 0, "invalidToolUses": 1})
        );
        assert_eq!(out["valid"], json!(true));
    }

    #[test]
    fn a_paired_call_keeps_its_id_and_the_result_is_normalized() {
        let out = canonicalize_kiro_conversation(json!({
            "history": [
                {"userInputMessage": {"content": "look"}},
                {"assistantResponseMessage": {
                    "content": "",
                    "toolUses": [{"toolUseId": "call_1", "name": "read", "input": "{\"p\":1}"}]
                }}
            ],
            "currentMessage": {"userInputMessage": {
                "content": "",
                "userInputMessageContext": {"toolResults": [{"toolUseId": "call_1", "content": "x"}]}
            }},
            "toolSpecs": [{"toolSpecification": {"name": "read"}}]
        }))
        .unwrap();
        let call = out["history"][1]["assistantResponseMessage"]["toolUses"][0].clone();
        assert_eq!(
            call,
            json!({"toolUseId": "call_1", "name": "read", "input": {"p": 1}})
        );
        assert_eq!(
            out["currentMessage"]["userInputMessage"]["content"],
            json!("Tool results provided.")
        );
        assert_eq!(out["valid"], json!(true));
    }

    #[test]
    fn a_duplicate_result_for_one_call_is_an_orphan() {
        let out = canonicalize_kiro_conversation(json!({
            "history": [
                {"assistantResponseMessage": {
                    "toolUses": [{"toolUseId": "call_1", "name": "read", "input": {}}]
                }}
            ],
            "currentMessage": {"userInputMessage": {
                "content": "",
                "userInputMessageContext": {"toolResults": [
                    {"toolUseId": "call_1", "content": "first"},
                    {"toolUseId": "call_1", "content": "second"}
                ]}
            }},
            "toolSpecs": [{"toolSpecification": {"name": "read"}}]
        }))
        .unwrap();
        assert_eq!(out["repairs"]["orphanResults"], json!(1));
        assert_eq!(
            out["currentMessage"]["userInputMessage"]["content"],
            json!("Tool results provided.\n\n[Tool result: second]")
        );
    }

    #[test]
    fn an_assistant_current_message_moves_into_the_history() {
        let out = canonicalize_kiro_conversation(json!({
            "history": [],
            "currentMessage": {"assistantResponseMessage": {
                "content": "run",
                "toolUses": [{"toolUseId": "c", "name": "first", "input": {}}]
            }}
        }))
        .unwrap();
        assert_eq!(out["history"].as_array().map(Vec::len), Some(2));
        assert_eq!(
            out["history"][1]["assistantResponseMessage"]["content"],
            json!("run\n\n[Tool call: first({})]")
        );
        assert_eq!(
            out["currentMessage"]["userInputMessage"]["content"],
            json!("continue")
        );
    }

    #[test]
    fn the_text_helpers_follow_the_source() {
        assert_eq!(
            tool_call_text(&json!({"name": "a", "input": {"x": 1}})).unwrap(),
            "[Tool call: a({\"x\":1})]"
        );
        assert_eq!(
            tool_call_text(&json!(null)).unwrap(),
            "[Tool call: unknown({})]"
        );
        assert_eq!(
            tool_result_text(&json!({"status": "error", "content": [{"text": "bad"}]})).unwrap(),
            "[Tool result (error): bad]"
        );
        assert_eq!(
            tool_result_text(&json!({"content": "plain"})).unwrap(),
            "[Tool result: plain]"
        );
    }

    #[test]
    fn a_string_input_is_parsed_and_an_unparsable_one_is_null() {
        assert_eq!(
            normalize_tool_input(&json!("{\"a\":1}")).unwrap(),
            Some(json!({"a": 1}))
        );
        assert_eq!(normalize_tool_input(&json!("[1]")).unwrap(), None);
        assert_eq!(normalize_tool_input(&json!("{")).unwrap(), None);
        assert_eq!(normalize_tool_input(&json!(null)).unwrap(), Some(json!({})));
    }

    #[test]
    fn a_context_left_empty_is_removed() {
        let mut user = json!({"content": "x", "userInputMessageContext": {"tools": []}});
        clean_user_context(&mut user).unwrap();
        assert_eq!(user, json!({"content": "x"}));
    }
}
