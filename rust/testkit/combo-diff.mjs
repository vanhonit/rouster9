// The combo loop, the original `handleComboChat` against rust/nr-chat-handler/src/combo.rs, over
// scripted member answers. Compared: the models called in order, the waits, and the final answer.
// Nothing reaches the network. Usage: node --no-warnings rust/testkit/combo-diff.mjs [--selftest]
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { register } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
register("./f2-loader.mjs", import.meta.url);
const NOW = 1700000000000;
const DEADLINE = 45000;

// ---------------------------------------------------------------- member answers
const JSON_TYPE = { "content-type": "application/json" };
const answer = (status, body, headers = JSON_TYPE, statusText = "") => ({ status, statusText, headers, body: typeof body === "string" ? body : JSON.stringify(body) });
const fail = (status, message = `[${status}]: refused`, extra = {}) => answer(status, { error: { message }, ...extra });
const ok = answer(200, { choices: [{ message: { content: "hi" }, finish_reason: "stop" }] });
const sse = (parts, extra = {}) => ({ status: 200, headers: { "content-type": "text/event-stream" }, sse: parts.map((part) => [...(typeof part === "string" ? Buffer.from(part) : part)]), ...extra });
const data = (value) => `data: ${typeof value === "string" ? value : JSON.stringify(value)}\n\n`;
const chat = (delta, finish_reason = null) => data({ choices: [{ index: 0, delta, finish_reason }] });
const done = data("[DONE]");

// ---------------------------------------------------------------- requests
const runs = [];
const three = ["openai/gpt-4o", "glm/glm-5", "deepseek/deepseek-chat"];
const user = (content) => ({ messages: [{ role: "user", content }] });
const add = (id, answers, extra = {}) => runs.push({ id, body: user("hi"), models: three, name: id, strategy: "fallback", sticky: 1, answers, ...extra });

add("first-serves", [ok]);
add("one-member", [ok], { models: ["glm/glm-5"] });
add("one-member-fails", [fail(500)], { models: ["glm/glm-5"] });
for (const status of [400, 401, 402, 403, 404, 408, 413, 422, 429, 500, 502, 503, 504, 529]) {
  add(`then-serves-${status}`, [fail(status), ok]);
  add(`all-${status}`, [fail(status), fail(status, "second"), fail(status, "third")]);
}
add("scoped-first", [fail(400, "bad field"), fail(500), fail(429)]);
add("scoped-middle", [fail(500), fail(400, "bad field"), fail(401)]);
add("scoped-two", [fail(422, "one"), fail(400, "two"), fail(500)]);
add("rate-text-in-400", [fail(400, "rate limit reached"), ok]);
add("no-credentials", [fail(404, "No credentials"), fail(404, "No active credentials for provider: x"), fail(404, "no credentials here")]);
add("thrown", [{ throw: "socket gone" }, ok]);
add("all-thrown", [{ throw: "one" }, { throw: "two" }, { throw: "three" }]);
add("not-json", [answer(500, "<html>", { "content-type": "text/html" }), answer(500, "oops"), answer(500, "", {}, "Broken")]);
add("error-is-text", [answer(500, { error: "plain" }), answer(500, { message: "top" }), answer(500, { error: "last" })]);
add("error-is-object", [answer(500, { error: { code: 7, detail: ["é"] } }), answer(500, { error: { message: { a: 1 } } }), answer(500, { error: { message: { b: [1.5, null] } } })]);
add("error-is-null", [answer(500, "null"), answer(500, "[]"), answer(500, { error: null })]);
const at = (ms) => new Date(NOW + ms).toISOString();
add("retry-after", [fail(429, "a", { retryAfter: at(90000) }), fail(429, "b", { retryAfter: at(3700000) }), fail(429, "c", { retryAfter: at(65000) })]);
add("retry-after-past", [fail(429, "a", { retryAfter: at(-5000) }), fail(500), fail(500)]);
add("retry-after-invalid", [fail(429, "a", { retryAfter: "soon" }), fail(429, "b", { retryAfter: at(1000) }), fail(500)]);
add("retry-after-number", [fail(429, "a", { retryAfter: NOW + 7200000 }), fail(500), fail(500)]);
add("retry-after-then-serves", [fail(429, "a", { retryAfter: at(1000) }), ok]);
const claude = ["cc/claude-sonnet-4-5", "claude/claude-opus-4-5", "glm/glm-5"];
const rejected = { ...JSON_TYPE, "anthropic-ratelimit-unified-status": "rejected", "anthropic-ratelimit-unified-reset": String(NOW / 1000 + 60) };
add("claude-429-model", [fail(429, "fast request rejected"), fail(429, "busy"), fail(500)], { models: claude });
add("claude-429-quota", [answer(429, { error: { message: "limit" } }, rejected), ok], { models: claude });
add("claude-502-transport", [fail(502, "ECONNRESET"), fail(502, "bad gateway"), ok], { models: claude });
add("claude-500", [fail(500), ok], { models: claude });

const zero = answer(200, { choices: [{ message: { content: "" }, finish_reason: null }] });
add("zero-first", [zero, ok]);
add("zero-last", [fail(500), fail(500), zero]);
add("zero-then-fails", [fail(503), zero, fail(500)]);
add("zero-no-choices", [answer(200, { choices: [] }), ok]);
add("zero-stop-is-served", [answer(200, { choices: [{ message: { content: "" }, finish_reason: "stop" }] })]);
add("zero-claude", [answer(200, { content: [], stop_reason: null }), ok]);
add("zero-other-type", [answer(200, { choices: [] }, { "content-type": "text/plain" })]);
add("ok-not-json-text", [answer(200, "{broken")]);

// ---- streams, each format: with content, empty, reasoning, tool call, filtered
const typed = (type, value = {}) => `event: ${type}\ndata: ${JSON.stringify({ type, ...value })}\n\n`;
const streams = {
  "openai-text": [chat({ role: "assistant" }), chat({ content: "hi" }), done],
  "openai-empty": [chat({ role: "assistant" }), chat({}, "stop"), done],
  "openai-reasoning": [chat({ reasoning_content: "hmm" }), chat({}, "stop"), done],
  "openai-tool": [chat({ tool_calls: [{ index: 0, id: "c", function: { name: "f", arguments: "" } }] })],
  "openai-filtered": [chat({}, "content_filter"), done],
  "openai-done-only": [done],
  nothing: [],
  "no-last-newline": [`data: ${JSON.stringify({ choices: [{ delta: { content: "x" } }] })}`],
  "no-last-newline-empty": [`data: ${JSON.stringify({ choices: [{ delta: {}, finish_reason: "length" }] })}`],
  crlf: [chat({ content: "hi" }).replaceAll("\n", "\r\n")],
  "comment-first": [": ping\n\n", chat({ content: "hi" })],
  bom: [Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from(chat({ content: "hi" }))])],
  "bad-bytes": [Buffer.concat([Buffer.from('data: {"choices":[{"delta":{"content":"'), Buffer.from([0xff, 0xc3]), Buffer.from('"}}]}\n\n')])],
  "claude-text": [typed("message_start", { message: {} }), typed("content_block_delta", { delta: { type: "text_delta", text: "hi" } })],
  "claude-empty": [typed("message_start", { message: {} }), typed("message_delta", { delta: { stop_reason: "end_turn" } }), typed("message_stop")],
  "claude-thinking": [typed("content_block_delta", { delta: { type: "thinking_delta", thinking: "hmm" } }), typed("message_stop")],
  "claude-tool": [typed("content_block_start", { content_block: { type: "tool_use", id: "t", name: "f" } })],
  "claude-refusal": [typed("message_delta", { delta: { stop_reason: "refusal" } })],
  "responses-text": [typed("response.created", { response: {} }), typed("response.output_text.delta", { delta: "hi" })],
  "responses-empty": [typed("response.created", { response: {} }), typed("response.completed", { response: {} })],
  "responses-tool": [typed("response.output_item.added", { item: { type: "custom_tool_call" } })],
  "responses-failed": [typed("response.failed", { response: {} })],
  "responses-filtered": [typed("response.incomplete", { response: { incomplete_details: { reason: "content_filter" } } })],
  "responses-length": [typed("response.incomplete", { response: { incomplete_details: { reason: "max_output_tokens" } } })],
};
for (const [id, parts] of Object.entries(streams)) {
  add(`stream-${id}`, [sse(parts), ok]);
  add(`stream-${id}-last`, [sse(parts)], { models: ["glm/glm-5"] });
}
const split = Buffer.from(chat({ content: "é漢" }));
add("stream-split-bytes", [sse([...split].map((byte) => Buffer.from([byte]))), ok]);
add("stream-stall", [sse([chat({ role: "assistant" })], { stall: true }), ok]);
add("stream-all-empty", [sse([done]), sse([chat({}, "stop")]), sse([chat({}, "length")])]);
add("stream-empty-then-fails", [sse([chat({}, "stop")]), fail(401), fail(500, "end")]);

// ---- capabilities reorder the members
const image = user([{ type: "text", text: "see" }, { type: "image_url", image_url: { url: "data:image/png;base64,AA" } }]);
const pdf = user([{ type: "file", file: { filename: "a.pdf", file_data: "data:application/pdf;base64,AA" } }]);
const blind = ["deepseek/deepseek-chat", "glm/glm-5", "openai/gpt-4o"];
const needs = {
  image,
  pdf,
  search: { ...user("hi"), tools: [{ type: "web_search" }] },
  "old-image": { messages: [...image.messages, { role: "assistant", content: "ok" }, { role: "user", content: "next" }] },
};
for (const [id, body] of Object.entries(needs)) add(`needs-${id}`, [fail(500), fail(500), ok], { body, models: blind });

// ---- rotation: the state runs over several requests
for (const [id, sticky] of [["1", 1], ["2", 2], ["text", "3"], ["invalid", "x"], ["zero", 0], ["null", null], ["part", 2.9]]) {
  for (let turn = 0; turn < 8; turn += 1) {
    add(`rotate-${id}-${turn}`, turn === 3 ? [fail(500), ok] : [ok], { name: `rotate-${id}`, strategy: "round-robin", sticky, ...(turn === 5 ? { body: image } : {}) });
  }
}
for (const models of [three, three.slice(0, 2), three]) add(`rotate-resized-${runs.length}`, [ok], { name: "resized", strategy: "round-robin", models });
add("rotate-no-name", [ok], { name: "", strategy: "round-robin" });
add("unknown-strategy", [ok], { strategy: "other" });

// ---- smart: the router's scripted answers, over conversations of several requests
const pick = (choice, confidence = 0.9, probabilities = null) => ({ choice, confidence, probabilities });
const HOUR = 3600000;
let talks = 0;
function talk(id, own, turns) {
  talks += 1;
  turns.forEach(([choice, answers = [ok], extra = {}], turn) => add(`smart-${id}-${turn}`, answers, { name: `smart-${id}`, strategy: "smart", own, session: `talk-${talks}`, choice, ...extra }));
}
const [a, b, c] = three;
const policies = [undefined, "", "smart", "SMART", "strict", "per-turn", "smart-switch", "smart-switch-70", "smart-switch-90", "smart-switch-x", "custom", "other", 5];
for (const smartPolicy of policies) {
  talk(`policy-${JSON.stringify(smartPolicy)}`, { smartPolicy }, [[pick(b)], [pick(c, 0.75)], [pick(c, 0.85)], [pick(a, 0.95)], [pick(a, null)], [null], [pick("x/y")]]);
  for (const confidenceThreshold of [0.5, 0, -1, "0.5", 2]) talk(`limit-${JSON.stringify(smartPolicy)}-${confidenceThreshold}`, { smartPolicy, confidenceThreshold }, [[pick(b, 0.6)], [pick(c, 0.4)], [pick(c, 0.6)]]);
}
talk("not-sticky", { sessionSticky: false }, [[pick(b)], [pick(c, 0.5)], [null]]);
talk("sticky-null", { sessionSticky: null }, [[pick(b)], [null]]);
talk("no-session", {}, [[pick(b), [ok], { session: null }], [null, [ok], { session: null }]]);
talk("no-settings", null, [[pick(b)], [null]]);
talk("unsure-first", {}, [[pick(b, 0.5)], [pick(b, null)], [null]]);
talk("ranked", {}, [[pick(b, 0.9, { [a]: 0.1, [c]: 0.3 }), [fail(500), fail(500), ok]], [pick(b, 0.9, { [c]: 0.3 }), [fail(500), fail(500), ok]], [pick(a, 0.9, {}), [fail(500), fail(500), ok]]]);
for (const [id, answer] of Object.entries({ 500: fail(500), 400: fail(400, "bad field"), 401: fail(401), thrown: { throw: "gone" }, zero, empty: sse([chat({}, "stop")]) })) {
  talk(`fails-${id}`, { smartPolicy: "strict" }, [[pick(b)], [null, [answer, ok]], [pick(c)], [null]]);
  talk(`other-fails-${id}`, { smartPolicy: "strict" }, [[pick(b)], [null, [fail(500), answer, ok]], [null]]);
}
talk("filtered", { smartPolicy: "strict" }, [[pick(b)], [null, [sse([chat({}, "content_filter")])]], [null]]);
talk("first-fails", { smartPolicy: "strict" }, [[pick(b), [fail(500), ok]], [pick(c)], [null]]);
talk("expires", { smartPolicy: "strict" }, [[pick(b)], [null, [ok], { later: 1.5 * HOUR }], [null, [ok], { later: 3.4 * HOUR }], [pick(c), [ok], { later: 5.5 * HOUR }]]);
talk("member-gone", { smartPolicy: "strict" }, [[pick(b)], [pick(c), [ok], { models: [a, c] }], [null]]);
talk("twice", { smartPolicy: "strict" }, [[pick(b), [ok], { models: [a, b, b] }], [null, [fail(500), ok], { models: [a, b, b] }]]);
talk("needs-image", {}, [[pick(blind[0]), [ok], { body: image, models: blind }], [null, [ok], { models: blind }]]);

// ---------------------------------------------------------------- the original
const { handleComboChat } = await import("../../open-sse/services/combo.js");
console.log = () => {};
let later = 0;
Date.now = () => NOW + later;
const realTimeout = globalThis.setTimeout;
const quiet = { info() {}, warn() {}, debug() {}, error() {} };

async function original(run) {
  const calls = [];
  const waits = [];
  let asked = 0;
  later = run.later ?? 0;
  const own = run.own || {};
  // As src/sse/handlers/chat.js passes them.
  const smart = run.strategy === "smart" && {
    sessionId: run.session, smartPolicy: own.smartPolicy || "smart", sessionSticky: own.sessionSticky !== false,
    confidenceThreshold: typeof own.confidenceThreshold === "number" ? own.confidenceThreshold : 0.8,
    resolveSmartChoice: async () => { asked += 1; return structuredClone(run.choice); },
  };
  globalThis.setTimeout = (fn, ms, ...args) => {
    if (ms === DEADLINE) return realTimeout(fn, run.answers.some((a) => a.stall) ? 20 : 60000, ...args);
    waits.push(ms);
    return realTimeout(fn, 0, ...args);
  };
  const handleSingleModel = async (_body, model) => {
    const index = calls.length;
    calls.push(model);
    const a = run.answers[index];
    if (!a) throw new Error(`no scripted answer ${index}`);
    if (a.throw !== undefined) throw new Error(a.throw);
    const body = a.sse
      ? new ReadableStream({ start(c) { for (const chunk of a.sse) c.enqueue(Uint8Array.from(chunk)); if (!a.stall) c.close(); } })
      : a.body;
    return new Response(body, { status: a.status, statusText: a.statusText ?? "", headers: { ...a.headers, "x-member": String(index) } });
  };
  const response = await handleComboChat({ body: structuredClone(run.body), models: run.models, handleSingleModel, log: quiet, comboName: run.name, comboStrategy: run.strategy, comboStickyLimit: run.sticky, ...smart });
  globalThis.setTimeout = realTimeout;
  const member = response.headers.get("x-member");
  if (member === null) return { calls, waits, asked, result: { status: response.status, headers: [...response.headers], body: JSON.parse(await response.text()) } };
  // A member's own answer must come through complete, also after the peek.
  const a = run.answers[member];
  if (!a.stall) {
    const expected = a.sse ? Buffer.concat(a.sse.map((chunk) => Buffer.from(chunk))) : Buffer.from(a.body);
    if (!expected.equals(Buffer.from(await response.arrayBuffer()))) throw new Error(`${run.id}: the original changed a member's answer`);
  }
  return { calls, waits, asked, result: { member: Number(member) } };
}

const expected = [];
for (const run of runs) expected.push(await original(run));

// ---------------------------------------------------------------- the port
const scratch = mkdtempSync(path.join(os.tmpdir(), "combo-diff-"));
const [input, output] = [path.join(scratch, "in.json"), path.join(scratch, "out.json")];
writeFileSync(input, JSON.stringify(runs));
rmSync(output, { force: true });
const probe = spawnSync("cargo", ["run", "--quiet", "--manifest-path", path.join(root, "rust/nr-chat-handler/Cargo.toml"), "--example", "combo_probe", "--", input, output], { encoding: "utf8" });
if (probe.status !== 0 || !existsSync(output)) {
  process.stderr.write(probe.stderr.slice(-4000));
  process.exit(2);
}
const actual = JSON.parse(readFileSync(output, "utf8"));
if (process.argv.includes("--selftest")) actual[0].calls.push("made/up");
const sorted = (v) => {
  if (Array.isArray(v)) return v.map(sorted);
  if (v && typeof v === "object") return Object.fromEntries(Object.keys(v).sort().map((key) => [key, sorted(v[key])]));
  return v;
};
let passed = 0;
runs.forEach((run, i) => {
  const [n, r] = [expected[i], actual[i]].map((v) => JSON.stringify(sorted(v)));
  if (n === r) passed += 1;
  else process.stdout.write(`RED ${run.id}\n  Node: ${n}\n  Rust: ${r}\n`);
});
process.stdout.write(`COMBO ${passed}/${runs.length} ${passed === runs.length ? "PASS" : "FAIL"}\n`);
process.exit(passed === runs.length ? 0 : 1);
