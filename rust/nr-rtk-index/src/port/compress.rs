//! Port of `compressMessages` (`open-sse/rtk/index.js:12-229`) and `safeApply`
//! (`open-sse/rtk/applyFilter.js`): compress tool results in place.

use serde_json::{Map, Value, json};

// Source: open-sse/rtk/constants.js:2.
const RAW_CAP: usize = 10 * 1024 * 1024;
// Source: open-sse/rtk/constants.js:3.
const MIN_COMPRESS_SIZE: usize = 500;
// Source: open-sse/rtk/constants.js:9, gitLog's default `maxLines` (safeApply passes one argument).
const GIT_LOG_MAX_LINES: u64 = 200;
// Source: open-sse/rtk/index.js:14.
const READ_TOOL_NAMES: [&str; 6] = [
    "read",
    "read_file",
    "readfile",
    "read_file_v2",
    "view",
    "view_file",
];

/// JS truthiness of a JSON value (`undefined` is `None`).
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) | Some(Value::Array(_)) | Some(Value::Object(_)) => true,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|v| v != 0.0 && !v.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
    }
}

/// A property read `value.name`: a primitive or an array answers `undefined` here.
fn prop<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value.as_object().and_then(|o| o.get(name))
}

fn prop_is(value: &Value, name: &str, expected: &str) -> bool {
    prop(value, name).and_then(Value::as_str) == Some(expected)
}

fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// SameValueZero for JSON values: primitives by value; an object or array is only equal to
/// itself, and a lookup always holds a different value, so it never matches.
fn same_value_zero(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Null, Value::Null) => true,
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => false,
    }
}

/// The JS `Map` of index.js:44 / :182: `set` on an existing key replaces the value in place.
#[derive(Default)]
struct ToolNames(Vec<(Value, Value)>);

impl ToolNames {
    fn set(&mut self, key: &Value, value: &Value) {
        match self.0.iter_mut().find(|(k, _)| same_value_zero(k, key)) {
            Some((_, old)) => *old = value.clone(),
            None => self.0.push((key.clone(), value.clone())),
        }
    }

    /// `map.get(key)`: an undefined key is never stored (every stored key is truthy).
    fn get(&self, key: Option<&Value>) -> Option<Value> {
        let key = key?;
        self.0
            .iter()
            .find(|(k, _)| same_value_zero(k, key))
            .map(|(_, v)| v.clone())
    }
}

/// index.js:16-18 isReadTool.
fn is_read_tool(name: Option<&Value>) -> bool {
    name.and_then(Value::as_str)
        .is_some_and(|n| READ_TOOL_NAMES.contains(&n.to_lowercase().as_str()))
}

/// index.js:43-60 buildToolNameMap.
fn build_tool_name_map(items: &[Value]) -> ToolNames {
    let mut map = ToolNames::default();
    for msg in items {
        // index.js:46.
        if !truthy(Some(msg)) {
            continue;
        }
        // index.js:47-51.
        if let Some(content) = prop(msg, "content").and_then(Value::as_array) {
            for block in content {
                let id = prop(block, "id");
                let name = prop(block, "name");
                if prop_is(block, "type", "tool_use") && truthy(id) && truthy(name) {
                    map.set(id.unwrap_or(&Value::Null), name.unwrap_or(&Value::Null));
                }
            }
        }
        // index.js:52-56.
        if let Some(calls) = prop(msg, "tool_calls").and_then(Value::as_array) {
            for call in calls {
                let id = prop(call, "id");
                let name = prop(call, "function").and_then(|f| prop(f, "name"));
                if truthy(id) && truthy(name) {
                    map.set(id.unwrap_or(&Value::Null), name.unwrap_or(&Value::Null));
                }
            }
        }
        // index.js:57.
        let call_id = prop(msg, "call_id");
        let name = prop(msg, "name");
        if prop_is(msg, "type", "function_call") && truthy(call_id) && truthy(name) {
            map.set(
                call_id.unwrap_or(&Value::Null),
                name.unwrap_or(&Value::Null),
            );
        }
    }
    map
}

/// index.js:181-191 buildKiroToolNameMap.
fn build_kiro_tool_name_map(messages: &[Value]) -> ToolNames {
    let mut map = ToolNames::default();
    for msg in messages {
        let uses = prop(msg, "assistantResponseMessage").and_then(|m| prop(m, "toolUses"));
        let Some(uses) = uses.and_then(Value::as_array) else {
            continue;
        };
        for tool_use in uses {
            let id = prop(tool_use, "toolUseId");
            let name = prop(tool_use, "name");
            if truthy(id) && truthy(name) {
                map.set(id.unwrap_or(&Value::Null), name.unwrap_or(&Value::Null));
            }
        }
    }
    map
}

/// A filter port: `fn(text) -> Result`, where `Err` is the JS throw.
type Filter = fn(Value) -> Result<Value, String>;

fn git_diff(text: Value) -> Result<Value, String> {
    nr_xlate_shared::rtk_filters_git_diff::git_diff(text, None)
}

fn git_log(text: Value) -> Result<Value, String> {
    nr_xlate_shared::rtk_filters_git_log::git_log(text, json!(GIT_LOG_MAX_LINES))
}

/// The function autodetect.js names, with its `filterName` (filters/*.js, last line of each).
fn filter_for(name: &str) -> Option<(Filter, &'static str)> {
    let found: (Filter, &'static str) = match name {
        "gitDiff" => (git_diff, "git-diff"),
        "gitStatus" => (
            nr_xlate_shared::rtk_filters_git_status::git_status,
            "git-status",
        ),
        "gitLog" => (git_log, "git-log"),
        "buildOutput" => (
            nr_xlate_shared::rtk_filters_build_output::build_output,
            "build-output",
        ),
        "grep" => (nr_xlate_shared::rtk_filters_grep::grep, "grep"),
        "find" => (nr_xlate_shared::rtk_filters_find::find, "find"),
        "dedupLog" => (
            nr_xlate_shared::rtk_filters_dedup_log::dedup_log,
            "dedup-log",
        ),
        "ls" => (nr_xlate_shared::rtk_filters_ls::ls, "ls"),
        "tree" => (nr_xlate_shared::rtk_filters_tree::tree, "tree"),
        "smartTruncate" => (
            nr_xlate_shared::rtk_filters_smart_truncate::smart_truncate,
            "smart-truncate",
        ),
        "readNumbered" => (
            nr_xlate_shared::rtk_filters_read_numbered::read_numbered,
            "read-numbered",
        ),
        "searchList" => (
            nr_xlate_shared::rtk_filters_search_list::search_list,
            "search-list",
        ),
        "pytest" => (nr_xlate_shared::rtk_filters_pytest::pytest, "pytest"),
        "goTest" => (nr_xlate_shared::rtk_filters_go_test::go_test, "go-test"),
        _ => return None,
    };
    Some(found)
}

/// applyFilter.js:3-15 safeApply. The warning carries `err.message`, which has no
/// `<Name>Error: ` prefix.
fn safe_apply(filter: Filter, label: &str, text: &str, warn: &mut dyn FnMut(String)) -> String {
    match filter(Value::String(text.to_owned())) {
        Ok(Value::String(out)) => out,
        Ok(_) => text.to_owned(),
        Err(error) => {
            let message = error
                .split_once(": ")
                .filter(|(name, _)| name.ends_with("Error") && !name.contains(' '))
                .map_or(error.as_str(), |(_, message)| message);
            warn(format!(
                "[rtk] warning: filter '{label}' panicked \u{2014} passing through raw output: {message}"
            ));
            text.to_owned()
        }
    }
}

/// index.js:80 / :151 `{ bytesBefore: 0, bytesAfter: 0, hits: [] }`.
#[derive(Default)]
struct Stats {
    bytes_before: usize,
    bytes_after: usize,
    hits: Vec<Value>,
}

impl Stats {
    fn into_value(self) -> Value {
        let mut map = Map::new();
        map.insert("bytesBefore".into(), json!(self.bytes_before));
        map.insert("bytesAfter".into(), json!(self.bytes_after));
        map.insert("hits".into(), Value::Array(self.hits));
        Value::Object(map)
    }
}

/// index.js:193-228 compressText.
fn compress_text(
    text: &str,
    stats: &mut Stats,
    shape: &str,
    tool_name: Option<&Value>,
    warn: &mut dyn FnMut(String),
) -> String {
    let bytes_in = js_len(text);
    stats.bytes_before += bytes_in;
    // index.js:197-200.
    if !(MIN_COMPRESS_SIZE..=RAW_CAP).contains(&bytes_in) {
        stats.bytes_after += bytes_in;
        return text.to_owned();
    }
    // index.js:203-206.
    if is_read_tool(tool_name) {
        stats.bytes_after += bytes_in;
        return text.to_owned();
    }
    // index.js:210.
    let base = if truthy(tool_name) {
        super::normalize_tool_result(Value::String(text.to_owned()))
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| text.to_owned())
    } else {
        text.to_owned()
    };
    // index.js:211-212.
    let detected = nr_xlate_shared::rtk_autodetect::auto_detect_filter(Value::String(base.clone()))
        .ok()
        .and_then(|v| {
            prop(&v, "$function")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .and_then(|name| filter_for(&name));
    let mut out = match detected {
        Some((filter, label)) => safe_apply(filter, label, &base, warn),
        None => base.clone(),
    };
    // index.js:215-219.
    if out.is_empty() || js_len(&out) >= bytes_in {
        out = base.clone();
    }
    if out.is_empty() || js_len(&out) >= bytes_in {
        stats.bytes_after += bytes_in;
        return text.to_owned();
    }
    // index.js:221-227.
    let out_len = js_len(&out);
    stats.bytes_after += out_len;
    let filter = match detected {
        Some((_, label)) if out != base => label,
        _ => "normalize",
    };
    stats
        .hits
        .push(json!({"shape": shape, "filter": filter, "saved": bytes_in - out_len}));
    out
}

/// `value[field] = compressText(value[field], ...)` when that field holds a string.
fn compress_field(
    value: &mut Value,
    field: &str,
    stats: &mut Stats,
    shape: &str,
    tool_name: Option<&Value>,
    warn: &mut dyn FnMut(String),
) {
    let Some(slot) = value.as_object_mut().and_then(|o| o.get_mut(field)) else {
        return;
    };
    let Some(text) = slot.as_str() else {
        return;
    };
    let out = compress_text(text, stats, shape, tool_name, warn);
    *slot = Value::String(out);
}

/// Compress the `text` of every truthy part whose `type` is `part_type`.
fn compress_parts(
    parts: Option<&mut Value>,
    part_type: &str,
    stats: &mut Stats,
    shape: &str,
    tool_name: Option<&Value>,
    warn: &mut dyn FnMut(String),
) {
    let Some(parts) = parts.and_then(Value::as_array_mut) else {
        return;
    };
    for part in parts.iter_mut() {
        if truthy(Some(part)) && prop_is(part, "type", part_type) {
            compress_field(part, "text", stats, shape, tool_name, warn);
        }
    }
}

/// `compressMessages(body, enabled)` (`open-sse/rtk/index.js:63`): mutates `body` in place and
/// answers the stats object, or `Value::Null` where the source returns null. Every
/// `console.warn` line the source prints goes to `warn` (arguments joined by one space).
pub fn compress_messages(body: &mut Value, enabled: &Value, warn: &mut dyn FnMut(String)) -> Value {
    // index.js:64-65.
    if !truthy(Some(enabled)) || !truthy(Some(body)) {
        return Value::Null;
    }
    // index.js:68-70.
    if truthy(prop(body, "conversationState")) {
        return compress_kiro_format(body, warn);
    }
    // index.js:73-76.
    let key = if prop(body, "messages").is_some_and(Value::is_array) {
        "messages"
    } else if prop(body, "input").is_some_and(Value::is_array) {
        "input"
    } else {
        return Value::Null;
    };
    let Some(items) = body.get_mut(key).and_then(Value::as_array_mut) else {
        return Value::Null;
    };
    // index.js:78-79.
    let tool_names = build_tool_name_map(items);
    let mut stats = Stats::default();
    // index.js:81-141 (nothing in the loop can throw, so the catch at :142-145 is unreachable).
    for msg in items.iter_mut() {
        // index.js:83.
        if !truthy(Some(msg)) {
            continue;
        }
        // index.js:86-99: OpenAI Responses function_call_output.
        if prop_is(msg, "type", "function_call_output") {
            let tool_name = tool_names.get(prop(msg, "call_id"));
            if prop(msg, "output").is_some_and(Value::is_string) {
                let shape = "openai-responses-string";
                compress_field(msg, "output", &mut stats, shape, tool_name.as_ref(), warn);
            } else {
                let shape = "openai-responses-array";
                let parts = msg.get_mut("output");
                compress_parts(
                    parts,
                    "input_text",
                    &mut stats,
                    shape,
                    tool_name.as_ref(),
                    warn,
                );
            }
            continue;
        }
        // index.js:102-105: OpenAI tool message with a string content.
        if prop_is(msg, "role", "tool") && prop(msg, "content").is_some_and(Value::is_string) {
            let tool_name = tool_names.get(prop(msg, "tool_call_id"));
            let shape = "openai-tool";
            compress_field(msg, "content", &mut stats, shape, tool_name.as_ref(), warn);
            continue;
        }
        // index.js:107.
        if !prop(msg, "content").is_some_and(Value::is_array) {
            continue;
        }
        // index.js:110-119: OpenAI tool message with an array content.
        if prop_is(msg, "role", "tool") {
            let tool_name = tool_names.get(prop(msg, "tool_call_id"));
            let shape = "openai-tool-array";
            let parts = msg.get_mut("content");
            compress_parts(parts, "text", &mut stats, shape, tool_name.as_ref(), warn);
            continue;
        }
        // index.js:122-140: tool_result blocks.
        let Some(blocks) = msg.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        for block in blocks.iter_mut() {
            if !truthy(Some(block)) || !prop_is(block, "type", "tool_result") {
                continue;
            }
            if prop(block, "is_error") == Some(&Value::Bool(true)) {
                continue;
            }
            let tool_name = tool_names.get(prop(block, "tool_use_id"));
            if prop(block, "content").is_some_and(Value::is_string) {
                let shape = "claude-string";
                compress_field(
                    block,
                    "content",
                    &mut stats,
                    shape,
                    tool_name.as_ref(),
                    warn,
                );
            } else {
                let shape = "claude-array";
                let parts = block.get_mut("content");
                compress_parts(parts, "text", &mut stats, shape, tool_name.as_ref(), warn);
            }
        }
    }
    stats.into_value()
}

/// index.js:150-179 compressKiroFormat: every history entry (a copy of the array), then
/// `currentMessage` when truthy, each mutated in place by position.
fn compress_kiro_format(body: &mut Value, warn: &mut dyn FnMut(String)) -> Value {
    let mut stats = Stats::default();
    let Some(state) = body.get_mut("conversationState") else {
        return stats.into_value();
    };
    // index.js:154-155.
    let history: Vec<Value> = prop(state, "history")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let history_len = history.len();
    let has_current = truthy(prop(state, "currentMessage"));
    let mut all = history;
    if has_current {
        all.push(
            prop(state, "currentMessage")
                .cloned()
                .unwrap_or(Value::Null),
        );
    }
    // index.js:157.
    let tool_names = build_kiro_tool_name_map(&all);
    // index.js:158-173.
    for index in 0..all.len() {
        let msg = if index < history_len {
            state
                .get_mut("history")
                .and_then(Value::as_array_mut)
                .and_then(|h| h.get_mut(index))
        } else {
            state.get_mut("currentMessage")
        };
        let results = msg
            .and_then(|m| m.get_mut("userInputMessage"))
            .and_then(|m| m.get_mut("userInputMessageContext"))
            .and_then(|m| m.get_mut("toolResults"))
            .and_then(Value::as_array_mut);
        let Some(results) = results else {
            continue;
        };
        for tool_result in results.iter_mut() {
            // index.js:163 reads `tr.status`: null throws, and the catch (:174-177) answers null
            // after the parts already rewritten.
            if tool_result.is_null() {
                warn(
                    "[RTK] compressKiroFormat error: Cannot read properties of null (reading 'status')"
                        .into(),
                );
                return Value::Null;
            }
            if prop_is(tool_result, "status", "error") {
                continue;
            }
            // index.js:164.
            if !prop(tool_result, "content").is_some_and(Value::is_array) {
                continue;
            }
            // index.js:166-171.
            let tool_name = tool_names.get(prop(tool_result, "toolUseId"));
            let Some(parts) = tool_result.get_mut("content").and_then(Value::as_array_mut) else {
                continue;
            };
            for part in parts.iter_mut() {
                if truthy(Some(part)) {
                    let shape = "kiro-tool-result";
                    compress_field(part, "text", &mut stats, shape, tool_name.as_ref(), warn);
                }
            }
        }
    }
    stats.into_value()
}
