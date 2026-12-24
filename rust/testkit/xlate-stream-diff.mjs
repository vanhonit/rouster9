// Stream differential for the response translators: whole provider streams through the ORIGINAL
// hub and the Rust hub (its Node add-on), one chunk at a time, each side carrying its OWN state
// from the state `stream.js` really starts with. Single-call recordings cannot show a fault that
// needs the real initial state or two chunks in a row. Compares the output events and the state
// after every chunk; a stream stops at its first difference.
// Usage: node --import ./rust/testkit/alias-loader.mjs rust/testkit/xlate-stream-diff.mjs [--only from:to] [-v]
//   Build the add-on first: rust-anything build rust/nr-translator-index
import { createRequire } from "node:module";
import { isDeepStrictEqual } from "node:util";

const NOW_MS = 1700000000000;
const SEED = 20261214;
process.env.RUST_ANYTHING_NOW_MS = String(NOW_MS);
process.env.RUST_ANYTHING_SEED = String(SEED);
const RealDate = Date;
globalThis.Date = class extends RealDate {
  constructor(...args) { if (args.length) super(...args); else super(NOW_MS); }
  static now() { return NOW_MS; }
};
let caseNo = 0;
function pin() {
  let state = SEED >>> 0;
  Math.random = () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), state | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  process.env.RUST_ANYTHING_CASE = String(++caseNo);
}

// Upstream streams in OpenAI chat chunks. `c(delta, finish, extra)` is one chunk.
const c = (delta, finish = null, extra = {}) => ({
  id: "chatcmpl-1", object: "chat.completion.chunk", created: 1700000000, model: "m",
  choices: [{ index: 0, delta, finish_reason: finish }], ...extra,
});
const tool = (index, id, name, args) => ({
  tool_calls: [{ index, ...(id === undefined ? {} : { id }), type: "function", function: { ...(name === undefined ? {} : { name }), ...(args === undefined ? {} : { arguments: args }) } }],
});
const usage = { prompt_tokens: 11, completion_tokens: 7, total_tokens: 18, prompt_tokens_details: { cached_tokens: 3 }, completion_tokens_details: { reasoning_tokens: 2 } };
const trailer = { id: "chatcmpl-1", object: "chat.completion.chunk", created: 1700000000, model: "m", choices: [], usage };
const zero = { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 };

const openai = {
  "text, usage trailer": [c({ role: "assistant", content: "" }), c({ content: "Hel" }), c({ content: "lo" }), c({}, "stop"), trailer, null],
  "text, usage on finish": [c({ content: "Hi" }), c({}, "stop", { usage }), null],
  "text, no usage": [c({ content: "Hi" }), c({}, "stop"), null],
  "zero usage placeholders": [c({ content: "Hi" }, null, { usage: zero }), c({}, "stop", { usage: zero }), trailer, null],
  "empty choices before finish": [c({ content: "Hi" }), { ...trailer, usage: null }, c({}, "stop"), { ...trailer, usage: null }, null],
  "length finish": [c({ content: "Hi" }), c({}, "length"), trailer, null],
  "text and finish in one chunk": [c({ content: "Hi" }, "stop"), null],
  "stream cut": [c({ content: "Hi" }), null],
  "empty stream": [null],
  "reasoning_content then text": [c({ reasoning_content: "think" }), c({ reasoning_content: " more" }), c({ content: "answer" }), c({}, "stop"), trailer, null],
  "reasoning only": [c({ reasoning_content: "think" }), c({}, "stop"), null],
  "reasoning field": [c({ reasoning: "think" }), c({ content: "a" }), c({}, "stop"), null],
  "reasoning_details": [c({ reasoning_details: [{ type: "reasoning.text", text: "think" }] }), c({ content: "a" }), c({}, "stop"), null],
  "think tags split": [c({ content: "<think>" }), c({ content: "plan" }), c({ content: "</think>" }), c({ content: "answer" }), c({}, "stop"), null],
  "think tags in one chunk": [c({ content: "<think>plan</think>answer" }), c({}, "stop"), null],
  "think never closed": [c({ content: "<think>plan" }), c({ content: " more" }, "stop"), null],
  "tool call": [c(tool(0, "call_a", "read", "")), c(tool(0, undefined, undefined, "{\"p\":")), c(tool(0, undefined, undefined, "1}")), c({}, "tool_calls"), trailer, null],
  "tool call without arguments": [c(tool(0, "call_a", "now", "")), c({}, "tool_calls"), null],
  "tool call empty id on later chunks": [c(tool(0, "call_a", "read", "{")), c(tool(0, "", "", "}")), c({}, "tool_calls"), null],
  "tool call null id on later chunks": [c(tool(0, "call_a", "read", "{")), c(tool(0, null, null, "}")), c({}, "tool_calls"), null],
  "tool call only index 1": [c(tool(1, "call_b", "read", "{}")), c({}, "tool_calls"), trailer, null],
  "tool calls out of order": [c(tool(2, "call_c", "c", "{}")), c(tool(0, "call_a", "a", "{}")), c({}, "tool_calls"), null],
  "tool call without index": [c({ tool_calls: [{ id: "call_a", type: "function", function: { name: "read", arguments: "{}" } }] }), c({}, "tool_calls"), null],
  "tool id and name split": [c(tool(0, "call_a", undefined, "")), c(tool(0, undefined, "read", "{}")), c({}, "tool_calls"), null],
  "tool call without id": [c(tool(0, undefined, "read", "{}")), c({}, "tool_calls"), null],
  "text then tool": [c({ content: "Let me see" }), c(tool(0, "call_a", "read", "{}")), c({}, "tool_calls"), trailer, null],
  "reasoning, text, two tools": [c({ reasoning_content: "r" }), c({ content: "t" }), c(tool(0, "call_a", "a", "{\"x\":1}")), c(tool(1, "call_b", "b", "{\"y\":2}")), c({}, "tool_calls"), trailer, null],
  "two tools in one chunk": [c({ tool_calls: [...tool(0, "call_a", "a", "{}").tool_calls, ...tool(1, "call_b", "b", "{}").tool_calls] }), c({}, "tool_calls"), null],
  "empty tool_calls array": [c({ content: "a", tool_calls: [] }), c({ tool_calls: [] }, "stop"), null],
  "custom tool wrapped input": [c(tool(0, "call_x", "exec", "{\"input\":")), c(tool(0, undefined, undefined, "\"ls\"}")), c({}, "tool_calls"), null],
  "custom tool raw input": [c(tool(0, "call_x", "exec", "ls -la")), c({}, "tool_calls"), null],
  "custom tool numeric input": [c(tool(0, "call_x", "exec", "{\"input\":5}")), c({}, "tool_calls"), null],
  "cut inside a tool call": [c(tool(0, "call_a", "read", "{\"p\"")), null],
  "finish twice": [c({ content: "a" }), c({}, "stop"), c({}, "stop"), trailer, null],
  "text after finish": [c({ content: "a" }), c({}, "stop"), c({ content: "b" }), null],
  "choice index 1": [{ ...c({ content: "a" }), choices: [{ index: 1, delta: { content: "a" }, finish_reason: null }] }, c({}, "stop"), null],
  "null content": [c({ role: "assistant", content: null }), c({ content: "a" }), c({}, "stop"), null],
  "no chunk id": [{ choices: [{ index: 0, delta: { content: "a" } }] }, { choices: [{ index: 0, delta: {}, finish_reason: "stop" }] }, null],
};

const ev = (type, rest = {}) => ({ type, ...rest });
const fc = (id, call, name, args) => ({ id, type: "function_call", call_id: call, name, ...(args === undefined ? {} : { arguments: args }) });
const done = (u) => ev("response.completed", { response: { id: "resp_1", ...(u ? { usage: u } : {}) } });
const respUsage = { input_tokens: 11, output_tokens: 7, total_tokens: 18, input_tokens_details: { cached_tokens: 3 } };
const responses = {
  "text": [ev("response.created", { response: { id: "resp_1" } }), ev("response.output_text.delta", { delta: "Hi" }), ev("response.output_text.done", { text: "Hi" }), done(respUsage), null],
  "text, no usage": [ev("response.output_text.delta", { delta: "Hi" }), done(), null],
  "text cut": [ev("response.output_text.delta", { delta: "Hi" }), null],
  "chat style usage": [ev("response.output_text.delta", { delta: "Hi" }), done({ prompt_tokens: 5, completion_tokens: 6, cache_read_input_tokens: 2 }), null],
  "zero then prompt usage": [done({ input_tokens: 0, prompt_tokens: 5, output_tokens: 0, completion_tokens: 6 }), null],
  "reasoning summary": [ev("response.reasoning_summary_text.delta", { delta: "r" }), ev("response.output_text.delta", { delta: "a" }), done(respUsage), null],
  "tool": [ev("response.output_item.added", { item: fc("fc_1", "call_1", "read") }), ev("response.function_call_arguments.delta", { item_id: "fc_1", delta: "{}" }), ev("response.output_item.done", { item: fc("fc_1", "call_1", "read", "{}") }), done(respUsage), null],
  "tool, arguments only on done": [ev("response.output_item.added", { item: fc("fc_1", "call_1", "read") }), ev("response.output_item.done", { item: fc("fc_1", "call_1", "read", "{\"a\":1}") }), done(), null],
  "two parallel tools": [ev("response.output_item.added", { item: fc("fc_1", "call_1", "a") }), ev("response.output_item.added", { item: fc("fc_2", "call_2", "b") }), ev("response.function_call_arguments.delta", { item_id: "fc_2", delta: "{2}" }), ev("response.function_call_arguments.delta", { item_id: "fc_1", delta: "{1}" }), done(), null],
  "duplicate added": [ev("response.output_item.added", { item: fc("fc_1", "call_1", "a") }), ev("response.output_item.added", { item: fc("fc_1", "call_1", "a") }), done(), null],
  "tool without item id": [ev("response.output_item.added", { item_id: "it_9", item: { type: "function_call", call_id: "call_1", name: "a" } }), ev("response.function_call_arguments.delta", { item_id: "it_9", delta: "{}" }), done(), null],
  "unknown item id": [ev("response.output_item.added", { item: fc("fc_1", "call_1", "a") }), ev("response.function_call_arguments.delta", { item_id: "nope", delta: "{}" }), done(), null],
  "tool cut": [ev("response.output_item.added", { item: fc("fc_1", "call_1", "a") }), null],
  "message item done": [ev("response.output_item.added", { item: { id: "msg_1", type: "message" } }), ev("response.output_text.delta", { delta: "a" }), ev("response.output_item.done", { item: { id: "msg_1", type: "message", content: [] } }), done(), null],
  "custom tool": [ev("response.output_item.added", { item: { id: "ctc_1", type: "custom_tool_call", call_id: "call_1", name: "exec" } }), ev("response.custom_tool_call_input.delta", { item_id: "ctc_1", delta: "ls" }), ev("response.output_item.done", { item: { id: "ctc_1", type: "custom_tool_call", call_id: "call_1", name: "exec", input: "ls" } }), done(), null],
  "error event": [ev("error", { error: { message: "boom", code: "x" } }), ev("response.failed", { response: { error: { message: "boom" } } }), null],
  "failed event": [ev("response.failed", { response: { error: { message: "no model" } } }), null],
  "failed without error": [ev("response.failed", { response: {} }), null],
  "error without message": [ev("error", { error: { code: "x" } }), null],
  "event and data shape": [{ event: "response.output_text.delta", data: { delta: "Hi" } }, { event: "response.completed", data: { response: { usage: respUsage } } }, null],
  "empty stream": [null],
};

const cl = (type, rest = {}) => ({ type, ...rest });
const start = cl("message_start", { message: { id: "msg_1", model: "claude-x", usage: { input_tokens: 11, cache_read_input_tokens: 3, cache_creation_input_tokens: 1, output_tokens: 1 } } });
const block = (index, content_block) => cl("content_block_start", { index, content_block });
const bd = (index, delta) => cl("content_block_delta", { index, delta });
const stop = index => cl("content_block_stop", { index });
const end = reason => [cl("message_delta", { delta: { stop_reason: reason }, usage: { output_tokens: 7 } }), cl("message_stop"), null];
const claude = {
  "text": [start, block(0, { type: "text", text: "" }), bd(0, { type: "text_delta", text: "Hi" }), stop(0), ...end("end_turn")],
  "thinking then text": [start, block(0, { type: "thinking", thinking: "" }), bd(0, { type: "thinking_delta", thinking: "r" }), bd(0, { type: "signature_delta", signature: "sig" }), stop(0), block(1, { type: "text", text: "" }), bd(1, { type: "text_delta", text: "a" }), stop(1), ...end("end_turn")],
  "text then tool": [start, block(0, { type: "text", text: "" }), bd(0, { type: "text_delta", text: "a" }), stop(0), block(1, { type: "tool_use", id: "toolu_1", name: "read", input: {} }), bd(1, { type: "input_json_delta", partial_json: "{\"p\":1}" }), stop(1), ...end("tool_use")],
  "tool without arguments": [start, block(0, { type: "tool_use", id: "toolu_1", name: "now", input: {} }), stop(0), ...end("tool_use")],
  "two tools": [start, block(0, { type: "tool_use", id: "toolu_1", name: "a", input: {} }), bd(0, { type: "input_json_delta", partial_json: "{}" }), stop(0), block(1, { type: "tool_use", id: "toolu_2", name: "b", input: {} }), bd(1, { type: "input_json_delta", partial_json: "{}" }), stop(1), ...end("tool_use")],
  "max tokens": [start, block(0, { type: "text", text: "" }), bd(0, { type: "text_delta", text: "a" }), stop(0), ...end("max_tokens")],
  "ping and cut": [start, cl("ping"), block(0, { type: "text", text: "" }), bd(0, { type: "text_delta", text: "a" }), null],
};

const g = (parts, finishReason, extra = {}) => ({ responseId: "g1", modelVersion: "gemini-x", candidates: [{ index: 0, content: { role: "model", parts }, ...(finishReason ? { finishReason } : {}) }], ...extra });
const gUsage = { usageMetadata: { promptTokenCount: 11, candidatesTokenCount: 5, thoughtsTokenCount: 2, totalTokenCount: 18, cachedContentTokenCount: 3 } };
const gemini = {
  "text": [g([{ text: "Hi" }]), g([{ text: "!" }], "STOP", gUsage), null],
  "thought then text": [g([{ text: "r", thought: true }]), g([{ text: "a" }]), g([], "STOP", gUsage), null],
  "function call": [g([{ functionCall: { name: "read", args: { p: 1 } } }], "STOP", gUsage), null],
  "function call without args": [g([{ functionCall: { name: "now" } }], "STOP"), null],
  "text and two calls": [g([{ text: "a" }, { functionCall: { name: "a", args: {} } }, { functionCall: { name: "b", args: {} } }], "STOP", gUsage), null],
  "max tokens": [g([{ text: "a" }], "MAX_TOKENS", gUsage), null],
  "wrapped response": [{ response: g([{ text: "a" }], "STOP", gUsage) }, null],
  "cut": [g([{ text: "a" }]), null],
};

const o = (message, doneFlag = false, extra = {}) => ({ model: "m", created_at: "2026-01-01T00:00:00Z", message: { role: "assistant", content: "", ...message }, done: doneFlag, ...extra });
const ollama = {
  "text": [o({ content: "Hi" }), o({}, true, { done_reason: "stop", prompt_eval_count: 11, eval_count: 7 }), null],
  "thinking": [o({ thinking: "r" }), o({ content: "a" }), o({}, true, { done_reason: "stop" }), null],
  "tool": [o({ tool_calls: [{ function: { name: "read", arguments: { p: 1 } } }] }), o({}, true, { done_reason: "stop", prompt_eval_count: 1, eval_count: 2 }), null],
  "length": [o({ content: "a" }), o({}, true, { done_reason: "length" }), null],
};

// Tools Codex groups in a namespace: the state carries the lookup the request translation made.
const NS = { SPAWN: "ns_spawn_agent_aa", EXEC: "ns_exec_bb" };
const identities = () => new Map([
  [NS.SPAWN, { namespace: "collaboration", name: "spawn_agent", type: "function" }],
  [NS.EXEC, { namespace: "functions", name: "exec", type: "custom" }],
  ["functions.exec", { namespace: "functions", name: "exec", type: "custom" }],
]);
const namespaced = {
  openai: {
    "namespace: whole calls": [c(tool(0, "call_a", NS.SPAWN, "{\"m\":1}")), c(tool(1, "call_b", NS.EXEC, "{\"input\":\"ls\"}")), c({}, "tool_calls"), trailer, null],
    "namespace: name in pieces": [c(tool(0, "call_a", "ns_spawn", "")), c(tool(0, undefined, "_agent_aa", "")), c(tool(0, undefined, undefined, "{\"m\":")), c(tool(0, undefined, undefined, "1}")), c({}, "tool_calls"), trailer, null],
    "namespace: custom name in pieces": [c(tool(0, "call_a", "ns_ex", "")), c(tool(0, undefined, "ec_bb", "{\"inp")), c(tool(0, undefined, undefined, "ut\":\"ls\"}")), c({}, "tool_calls"), null],
    "namespace: name, then no arguments": [c(tool(0, "call_a", NS.SPAWN, "")), c({}, "tool_calls"), null],
    "namespace: arguments before the id": [c(tool(0, undefined, NS.SPAWN, "{\"m\":")), c(tool(0, "call_a", undefined, "1}")), c({}, "tool_calls"), null],
    "namespace: name repeated after arguments": [c(tool(0, "call_a", NS.SPAWN, "{")), c(tool(0, "call_a", NS.SPAWN, "}")), c({}, "tool_calls"), null],
    "namespace: echoed and unknown names": [c(tool(0, "call_a", "functions.exec", "raw")), c(tool(1, "call_b", "exec", "{\"input\":\"x\"}")), c(tool(2, "call_c", "other", "{}")), c({}, "tool_calls"), null],
    "namespace: cut": [c(tool(0, "call_a", NS.EXEC, "{\"input\"")), null],
  },
  claude: {
    "namespace: two tools": [start, block(0, { type: "tool_use", id: "toolu_1", name: NS.SPAWN, input: {} }), bd(0, { type: "input_json_delta", partial_json: "{\"m\":1}" }), stop(0), block(1, { type: "tool_use", id: "toolu_2", name: NS.EXEC, input: {} }), bd(1, { type: "input_json_delta", partial_json: "{\"input\":\"ls\"}" }), stop(1), ...end("tool_use")],
  },
  gemini: {
    "namespace: two calls": [g([{ functionCall: { name: NS.SPAWN, args: { m: 1 } } }, { functionCall: { name: NS.EXEC, args: { input: "ls" } } }], "STOP", gUsage), null],
  },
};

const upstreams = { openai, "openai-responses": responses, claude, gemini, ollama };
const clients = ["openai", "claude", "openai-responses", "antigravity"];

const original = await import("../../open-sse/translator/index.js");
const { RESPONSES_NAMESPACES } = await import("../../open-sse/translator/schema/blocks.js");
const rust = createRequire(import.meta.url)("../nr-translator-index/index.cjs");
const verbose = process.argv.includes("-v");
const onlyAt = process.argv.indexOf("--only");
const only = onlyAt > 0 ? process.argv[onlyAt + 1] : null;

function step(side, from, to, chunk, state) {
  pin();
  try {
    return { events: [...side.translateResponse(from, to, structuredClone(chunk), state)] };
  } catch (error) {
    return { thrown: error.constructor.name };
  }
}
const show = value => JSON.stringify(value, (_, v) => v instanceof Map ? { $map: [...v] } : v instanceof Set ? { $set: [...v] } : v === undefined ? "$undefined" : v);
function firstDifference(a, b, path = "$") {
  if (isDeepStrictEqual(a, b) && show(a) === show(b)) return null;
  if (a && b && typeof a === "object" && typeof b === "object" && !(a instanceof Map) && !(a instanceof Set) && Array.isArray(a) === Array.isArray(b)) {
    for (const key of new Set([...Object.keys(a), ...Object.keys(b)])) {
      const found = firstDifference(a[key], b[key], `${path}.${key}`);
      if (found) return found;
    }
    return `${path}: key order node ${Object.keys(a)} rust ${Object.keys(b)}`;
  }
  return `${path}: node ${(show(a) ?? "$undefined").slice(0, 220)} | rust ${(show(b) ?? "$undefined").slice(0, 220)}`;
}

let streams = 0, different = 0;
for (const [from, table] of Object.entries(upstreams)) {
  for (const to of clients) {
    if (from === to || (only && only !== `${from}:${to}`)) continue;
    let bad = 0;
    const grouped = to === "openai-responses" ? namespaced[from] ?? {} : {};
    const all = Object.entries({ ...table, ...grouped });
    for (const [name, chunks] of all) {
      streams += 1;
      // stream.js: the state the TRANSLATE mode starts with.
      const fresh = () => { pin(); return { ...original.initState(to), provider: "p", toolNameMap: null, model: "m", ...(to === "openai-responses" ? { customToolNames: new Set(["exec"]) } : {}), targetFormat: from }; };
      const nodeState = fresh(), rustState = fresh();
      if (name in grouped) {
        // A Symbol does not cross to Rust: its key travels in the recorder's written form.
        nodeState.toolNameMap = new Map([[RESPONSES_NAMESPACES, identities()]]);
        rustState.toolNameMap = new Map([[{ $symbol: RESPONSES_NAMESPACES.description }, identities()]]);
      }
      const comparable = (state) => (name in grouped ? { ...state, toolNameMap: null } : state);
      for (let i = 0; i < chunks.length; i += 1) {
        const node = step(original, from, to, chunks[i], nodeState);
        const port = step(rust, from, to, chunks[i], rustState);
        const found = firstDifference(node, port) ?? firstDifference(comparable(nodeState), comparable(rustState), "state");
        if (!found) continue;
        bad += 1;
        console.log(`  DIFF ${from} -> ${to} "${name}" chunk ${i}: ${found}`);
        if (verbose) console.log(`    node ${show(node)}\n    rust ${show(port)}`);
        break;
      }
    }
    different += bad;
    console.log(`${bad ? "RED " : "same"} ${from} -> ${to}: ${all.length - bad}/${all.length} streams`);
  }
}
console.log(`XLATE STREAMS ${different ? "FAIL" : "PASS"}: ${streams - different}/${streams}`);
process.exit(different ? 1 : 0);
