// The request-side token savers: the original functions (open-sse/rtk) against rust/nr-savers over
// one corpus. Compared as JSON text: the body after the call, the answer, the log lines and every
// request sent to a (scripted) Headroom proxy or PXPipe package. Nothing goes to the network.
// Usage (from rust/testkit, after `cargo build --example savers_probe` in rust/nr-savers):
//   node --no-warnings --import ./d1-loader-register.mjs token-saver-diff.mjs [--selftest]
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { CAVEMAN_PROMPTS } from "../../open-sse/rtk/cavemanPrompts.js";
import { PONYTAIL_PROMPTS } from "../../open-sse/rtk/ponytailPrompt.js";
import { injectSystemPrompt } from "../../open-sse/rtk/systemInject.js";
import { injectCaveman } from "../../open-sse/rtk/caveman.js";
import { injectPonytail } from "../../open-sse/rtk/ponytail.js";
import { injectCustomPrompt } from "../../open-sse/rtk/customPrompt.js";
import { compressWithHeadroom, formatHeadroomLog, formatHeadroomSizeLog, isHeadroomPhantomSavings } from "../../open-sse/rtk/headroom.js";
import { compressWithPxpipe, formatPxpipeLog } from "../../open-sse/rtk/pxpipe.js";
import { FORMATS } from "../../open-sse/translator/formats.js";
import { CLAUDE_SYSTEM_PROMPT } from "../../open-sse/config/appConstants.js";

const rust = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const scratch = mkdtempSync(path.join(os.tmpdir(), "token-savers-"));
console.warn = () => {};
const rows = [];
// As JSON, because Rust reads the row from a file: an undefined field does not exist there.
const add = (fn, row) => rows.push(JSON.parse(JSON.stringify({ id: rows.length, fn, ...row })));

// ---- bodies of every shape
const P = "Be short. é😀";
const user = (content) => ({ role: "user", content });
const sys = (content, role = "system") => ({ role, content });
const item = (role, content) => ({ type: "message", role, content });
const kiroUser = (content, extra = {}) => ({ userInputMessage: { content, modelId: "k", ...extra } });
const kiroSaid = (content, extra = {}) => ({ assistantResponseMessage: { content, ...extra } });
const cached = { type: "text", text: "cached", cache_control: { type: "ephemeral" } };
const identity = { type: "text", text: `${CLAUDE_SYSTEM_PROMPT} more`, cache_control: { type: "ephemeral" } };
const texts = [undefined, null, "", "Old", `Old\n\n${P}`, P, `x${P}`, `${P}\n\nmore`, 5, {}, [], [null, { type: "text", text: "a" }], [{ type: "text", text: P }], [{ type: "text", text: `a\n\n${P}` }], ["plain"]];
const bodies = [
  null, 5, "text", [], {}, { messages: null }, { input: "text" }, { input: null }, { input: {} },
  ...texts.flatMap((content) => [
    { messages: [sys(content), user("q")] },
    { messages: [user("q"), sys(content, "developer"), sys("second")] },
    { input: [item("system", content), item("user", "q")] },
    { input: [{ role: "system", content }, item("developer", content)] },
    { instructions: content, messages: [user("q")], input: [] },
    { system: content, messages: [user("q")] },
    { conversationState: { currentMessage: kiroUser(content) } },
    { systemInstruction: { parts: content }, contents: [{ role: "user", parts: [{ text: "q" }] }] },
  ]),
  { messages: [] }, { messages: [null, 5, "s", { role: "tool", content: 7 }] }, { input: [] }, { input: [null, { type: "message" }] },
  { system: [cached], messages: [] }, { system: [identity], messages: [] }, { system: [identity, cached], messages: [] },
  { system: [{ type: "text", text: "a" }, identity, { type: "text", text: "b" }], messages: [] },
  { system: [{ type: "text", text: CLAUDE_SYSTEM_PROMPT }, { type: "text", text: "b" }], messages: [] },
  { system: [{ type: "text", text: "a", cache_control: null }, null, 7], messages: [] },
  { system_instruction: { parts: [{ text: "a" }] } }, { system_instruction: null, systemInstruction: { parts: [] } },
  { request: { contents: [], systemInstruction: { parts: [null, { text: P }] } } }, { request: {} }, { request: null }, { request: "x" },
  { conversationState: null }, { conversationState: {} }, { conversationState: { history: "h", currentMessage: null } },
  { conversationState: { history: [null, kiroSaid("a"), { userInputMessage: null }, kiroUser("first"), kiroUser("next")], currentMessage: kiroUser("now") } },
  { conversationState: { history: [kiroSaid("a")] } }, { conversationState: { history: [{ userInputMessage: null }] }, messages: [user("q")] },
  { conversationState: { history: [{ userInputMessage: "text" }] } }, { conversationState: { currentMessage: { userInputMessage: false } }, messages: [user("q")] },
  { params: { system: "s", messages: [{ role: "user", content: [{ type: "text", text: "q" }] }] } }, { params: { messages: [] } },
];
const formats = [...Object.values(FORMATS), "", "unknown"];
for (const body of bodies) for (const format of formats) add("system", { body, format, prompt: P });
for (const body of bodies.slice(0, 40)) add("system", { body, format: "claude", prompt: "" });
for (const level of [...Object.keys(CAVEMAN_PROMPTS), "none", ""]) for (const format of ["openai", "claude", "gemini", "kiro"]) add("caveman", { body: { messages: [user("q")], system: "s" }, format, level });
for (const level of [...Object.keys(PONYTAIL_PROMPTS), "none", ""]) for (const format of ["openai", "claude", "openai-responses"]) add("ponytail", { body: { messages: [user("q")] }, format, level });

// ---- the custom prompt with examples
const pairs = [{ user: "hi", assistant: "hello" }, { user: "bye", assistant: "see you" }];
const chatPairs = pairs.flatMap((pair) => [user(pair.user), { role: "assistant", content: pair.assistant }]);
const geminiTurn = (role, text) => ({ role, parts: [{ text }] });
const pairBodies = [
  ...bodies,
  { messages: [sys("s"), sys("d", "developer"), user("q")] }, { messages: [sys("s")] }, { messages: [sys("s"), { role: "tool", content: "x" }] },
  { messages: [sys("s"), ...chatPairs, user("q")] }, { messages: [...chatPairs.slice(0, 3), user("q")] },
  { messages: chatPairs.map((message) => ({ ...message, content: [{ type: "text", text: message.content }] })) },
  { messages: [user([{ type: "tool_result", content: "x" }])] }, { messages: [user([{ type: "text", text: "x" }])], system: "s" },
  { input: "question" }, { input: "" }, { input: [{ type: "function_call_output", output: "x" }] }, { input: [{ type: "custom_tool_call_output" }] }, { input: [item("user", "q")], instructions: "i" },
  { input: "q", previous_response_id: "r" }, { messages: [user("q")], conversation: { id: 1 } }, { messages: [user("q")], previous_response_id: "" },
  { contents: [geminiTurn("user", "q")] }, { contents: [{ role: "user", parts: [{ functionResponse: {} }] }] }, { request: { contents: [geminiTurn("user", "q")] } },
  { contents: [geminiTurn("user", "hi"), geminiTurn("model", "hello"), geminiTurn("user", "bye"), geminiTurn("model", "see you"), geminiTurn("user", "q")] },
  { conversationState: { history: [], currentMessage: kiroUser("now") } }, { conversationState: { currentMessage: { userInputMessage: { content: "x" } } } },
  { conversationState: { history: [kiroUser("hi"), kiroSaid("hello"), kiroUser("bye"), kiroSaid("see you")], currentMessage: kiroUser("now") } },
  { conversationState: { history: [kiroUser(`${P}\n\nhi`), kiroSaid("hello"), kiroUser("bye"), kiroSaid("see you")], currentMessage: kiroUser("now") } },
  { conversationState: { history: { a: 1 }, currentMessage: kiroUser("now") } },
  { params: { messages: [{ role: "user", content: [{ type: "text", text: "q" }] }] } }, { params: { messages: [{ role: "tool", content: [] }], system: "s" }, messages: [user("x")] },
];
for (const body of pairBodies) {
  for (const format of ["openai", "claude", "openai-responses", "gemini", "antigravity", "kiro", "commandcode"]) {
    add("custom", { body, format, prompt: P, pairs });
    add("custom", { body, format, prompt: " \ufeff\n", pairs });
  }
}
for (const body of pairBodies.slice(-28)) for (const [prompt, some] of [[P, null], [P, []], ["", []], [null, pairs], [5, null], [P, "text"], [P, [null]], [P, pairs.slice(0, 1)]]) add("custom", { body, format: "openai", prompt, pairs: some });

// ---- Headroom
const calls = [{ id: "c1", type: "function", function: { name: "f", arguments: "{}" } }];
const long = "line of output é😀 ".repeat(20);
const native = {
  openai: [{ messages: [sys("s"), user(long), { role: "assistant", tool_calls: calls }, { role: "tool", tool_call_id: "c1", content: long }], tools: [{ a: 1 }] }, { input: [user("a")] }, { messages: "x" }, {}],
  claude: [
    { system: "s", messages: [user(long)] }, { messages: [] }, { messages: "x" }, { messages: [user([{ type: "image" }])] }, { messages: [null, user(null), { content: "no role" }] },
    { system: [cached, { type: "x", text: "no" }], tools: [{ name: "t" }], messages: [
      user([{ type: "text", text: "a" }, { type: "document", source: 1 }]),
      { role: "assistant", content: [{ type: "thinking", thinking: "t", signature: "s" }, { type: "text", text: "b" }, { type: "tool_use", id: "t1", name: "n", input: { a: 1.0, b: "é" } }, { type: "tool_use" }] },
      user([{ type: "tool_result", tool_use_id: "t1", content: long }, { type: "tool_result", content: [{ type: "text", text: "in" }, { type: "image" }] }, { type: "tool_result", tool_use_id: null, content: "n" }]),
    ] },
  ],
  "openai-responses": [
    { input: "question", instructions: "i" }, { input: [item("user", [{ type: "input_text", text: long }])], instructions: "i", tools: [] }, { input: [] }, {}, { input: 5 },
    { input: [item("user", "q"), { type: "function_call", call_id: "f" }, { type: "function_call_output", call_id: "f", output: long }] },
    { input: [{ type: "reasoning" }, { type: "function_call_output", output: [{ type: "input_text", text: long }, { type: "input_image", text: "no" }, " ", "{\"json\":1}", "1e999", "\"\\ud800\"", "tail"] }] },
    { input: [{ type: "reasoning" }, { type: "function_call_output", output: "[1,2]" }] },
  ],
  gemini: [
    { contents: [geminiTurn("user", "q")] }, { contents: "x" }, {}, { messages: [user("q")] },
    { contents: [null, { parts: "x" }, { parts: [null, { functionResponse: { response: { result: long, output: { content: [{ text: "deep" }] }, other: "no", type: "" } } }, { functionResponse: { response: { type: "image", text: "no" } } }, { functionResponse: { response: "plain" } }] }], tools: [1] },
    { request: { contents: [{ parts: [{ functionResponse: { response: { output: long } } }] }], tools: [2] } }, { request: { contents: null }, contents: [{ parts: [{ functionResponse: { response: "r" } }, { functionCall: {} }] }] },
    { contents: [{ parts: [{ functionResponse: { response: [[[[[[["seven"]]]]]]] } }, { functionResponse: { response: [[[[[[[["eight"]]]]]]]] } }, { functionResponse: { response: [[[[[[[[["nine"]]]]]]]]] } }] }] },
  ],
  kiro: [
    {}, { conversationState: {} }, { conversationState: { history: [null, 5], currentMessage: null } },
    { conversationState: { history: [kiroUser("a", { systemInstruction: "sys" }), kiroSaid("b", { toolUses: [{ toolUseId: "k1", name: "n", input: { x: 1 } }, {}, { name: "only" }] }), kiroSaid(5), { assistantResponseMessage: { content: "c", toolUses: [] } }],
      currentMessage: kiroUser("now", { userInputMessageContext: { toolResults: [{ toolUseId: "k1", content: [{ text: long }, { json: 1 }, null] }, { content: [{ text: "no id" }] }, { content: "x" }, null] } }) } },
  ],
  commandcode: [
    {}, { params: {} }, { params: { messages: [] } }, { params: { messages: [{ role: "user", content: "x" }] } },
    { params: { system: "s", tools: [1], messages: [{ role: "user", content: [{ type: "text", text: long }] }, { role: "assistant", content: [{ type: "text", text: "b" }, { type: "tool-call", toolCallId: "t", toolName: "n", input: 0 }, { type: "tool-call", input: null }, { type: "reasoning", text: "r" }] }, { role: "tool", content: [{ type: "tool-result", toolCallId: "t", toolName: "n", output: { type: "text", value: long } }, { type: "tool-result", output: { type: "json", value: {} } }] }] } },
  ],
};
// What the proxy got is needed to answer it, so each body is run once to record that.
const realNow = Date.now;
let script = null;
let sent = [];
let limits = [];
AbortSignal.timeout = (ms) => { limits.push(ms); return new AbortController().signal; };
globalThis.fetch = async (url, init) => {
  if (init.method !== "POST" || JSON.stringify(init.headers) !== '{"Content-Type":"application/json"}') throw new Error("unexpected request");
  sent.push([String(url), init.body, limits.pop()]);
  if (script.fail !== undefined) throw Object.assign(new TypeError("fetch failed"), { cause: Object.assign(new Error(script.fail), script.code ? { code: script.code } : {}) });
  const status = script.status ?? 200;
  return { ok: status >= 200 && status < 300, status, json: async () => JSON.parse(script.text ?? "") };
};
const messagesFor = async (body, format) => {
  script = { status: 500 };
  sent = [];
  await compressWithHeadroom(structuredClone(body), { enabled: true, url: "http://x", format });
  return sent.length ? JSON.parse(sent[0][1]).messages : [];
};
const stats = { tokens_before: 80, tokens_after: 70.5, tokens_saved: 10 };
for (const [format, list] of Object.entries(native)) {
  for (const body of list) {
    const got = await messagesFor(body, format);
    const map = (change) => got.map((message, at) => change(structuredClone(message), at));
    const short = map((message) => (typeof message.content === "string" && message.content ? { ...message, content: `${message.content.slice(0, 3)}…` } : message));
    const answers = [
      short, got, short.slice(1), [...short, user("extra")], [...short].reverse(), map((message) => ({ ...message, content: [{ type: "text", text: "a" }, "b", { x: 1 }] })),
      map((message) => ({ ...message, content: null })), map((message) => ({ ...message, content: " " })), map((message) => ({ ...message, content: `${message.content}${long}${long}` })), map((message) => ({ ...message, tool_call_id: "other" })),
      map((message) => ({ ...message, tool_call_id: null })), map(() => null), map((message, at) => (at ? message : { content: message.content })), [],
    ].map((messages) => ({ text: JSON.stringify({ messages, ...stats }) }));
    answers.push({ text: "{}" }, { text: "null" }, { text: "[]" }, { text: '{"messages":"x"}' }, { text: "<html>" }, { status: 404, text: "{}" }, { status: 302 }, { status: 204, text: JSON.stringify({ messages: short, tokens_saved: 0 }) }, { fail: "connect refused", code: "ECONNREFUSED" }, { fail: "bad http://u:p@h/x?k=1 and (https://h/y#z)" });
    for (const answer of answers) add("headroom", { body, format, url: "http://localhost:8787", model: "m", answer });
  }
}
const plain = native.openai[0];
const ok = { text: JSON.stringify({ messages: [user("s")], tokens_before: 8, tokens_saved: 0.02 }) };
for (const url of ["", "http://h", "http://h/", "http://u:p@h:1/base/?k=1#f", "https://H.example/a//", "localhost:8787", "h:1/x", "not a url", "//h/x?a=1?b=2#c", "u:p@h?x", "http://", "http://h/%zz é"]) for (const answer of [ok, { status: 503 }]) add("headroom", { body: plain, format: "openai", url, answer });
for (const timeoutMs of [undefined, null, 0, -1, 1.5, 9000, "5000"]) add("headroom", { body: plain, format: "openai", url: "http://h", timeoutMs, answer: ok, user: true, model: "m é" });
for (const row of [{ enabled: false, body: plain }, { body: null }, { body: 0 }]) add("headroom", { format: "openai", url: "http://h", answer: ok, ...row });
for (const format of formats) add("headroom", { body: plain, format, url: "http://h", answer: ok });
for (const body of [{}, { contents: [] }, { conversationState: { currentMessage: kiroUser("q") } }]) for (const format of ["openai", "", "ollama"]) add("headroom", { body, format, url: "http://h", answer: ok });
for (const numbers of [{ tokens_before: 4, tokens_after: 0, tokens_saved: 0.01 }, { tokens_before: 0, tokens_saved: 5 }, { tokens_before: 400, tokens_after: 351, tokens_saved: 49 }, { tokens_before: "9", tokens_saved: "3" }, { tokens_saved: -4, tokens_before: 1000 }]) add("headroom", { body: plain, format: "openai", url: "http://h", answer: { text: JSON.stringify({ messages: plain.messages, ...numbers }) } });

// ---- PXPipe
const big = { model: "m", system: "é".repeat(300), messages: [user("q".repeat(900))] };
const result = (info, more = {}) => ({ result: { applied: true, body: JSON.stringify({ messages: [user("img é")] }), info, ...more } });
const pxAnswers = [
  null, { result: null }, { throw: "broken" }, { result: { applied: false } }, { result: { applied: false, reason: "small", detail: { a: 1 } } }, { result: { applied: false, reason: "" } },
  result({}), result(undefined), result({ compressedChars: 700, imageCount: 2, imageBytes: 5000, imagePixels: 1125 }), result({ compressedChars: 700, imageCount: 1 }), result({ compressedChars: 9999, imageTokens: 3, baselineTokens: 800 }, { cache: { ownsCacheControl: true } }),
  result({ imageTokens: 1, compressedChars: 1000 }, { cache: { ownsCacheControl: "yes" } }),
];
for (const answer of pxAnswers) for (const format of ["claude", "openai"]) for (const minChars of [100, 5000, undefined, "200", 0, -5, null]) add("pxpipe", { body: big, format, model: "m", minChars, answer });
add("pxpipe", { body: null, format: "claude", minChars: 1, answer: result({}) });
add("pxpipe", { body: { t: "x".repeat(25001) }, format: "claude", timeoutMs: 5, answer: { result: null } });

// ---- the original
async function original(row) {
  let body = structuredClone(row.body);
  const { format } = row;
  if (row.fn === "system") injectSystemPrompt(body, format, row.prompt);
  if (row.fn === "caveman") injectCaveman(body, format, row.level);
  if (row.fn === "ponytail") injectPonytail(body, format, row.level);
  if (row.fn === "custom") {
    const done = injectCustomPrompt(body, format, row.prompt, row.pairs);
    return { id: row.id, done, body };
  }
  if (row.fn === "headroom") {
    script = row.answer;
    sent = [];
    const seen = {};
    const got = await compressWithHeadroom(body, { enabled: row.enabled !== false, url: row.url, model: row.model, format, compressUserMessages: row.user === true, timeoutMs: row.timeoutMs, diagnostics: seen });
    const logs = [formatHeadroomLog(got), formatHeadroomSizeLog(seen), isHeadroomPhantomSavings(got, seen)];
    return { id: row.id, stats: got, body, calls: sent, reason: seen.reason ?? null, endpoint: seen.endpoint ?? null, before: seen.before ?? null, after: seen.after ?? null, logs };
  }
  if (row.fn === "pxpipe") {
    const seen = [];
    let clock = 1000;
    Date.now = () => (clock += 7);
    const transform = row.answer && (async ({ body: bytes, model, options }) => {
      seen.push([new TextDecoder().decode(bytes), model, options.minCompressChars]);
      if (row.answer.throw) throw new Error(row.answer.throw);
      const answer = row.answer.result;
      return answer && { ...answer, ...(answer.body ? { body: new TextEncoder().encode(answer.body) } : {}) };
    });
    const { body: made, summary } = await compressWithPxpipe(body, { enabled: true, format, model: row.model, minChars: row.minChars, timeoutMs: row.timeoutMs, transform });
    Date.now = realNow;
    return { id: row.id, new: made, summary, body, calls: seen, log: formatPxpipeLog(summary) };
  }
  return { id: row.id, body };
}

// The text of a JSON parse error is V8's own; it is only logged.
const normal = (line) => line.replace(/"reason":"unexpected error: (?:Unexpected|expected|EOF|key must|trailing)(?:[^"\\]|\\.)*"/, '"reason":"JSON ERROR"');
const wanted = [];
for (const row of rows) wanted.push(normal(JSON.stringify(await original(row))));

const promptFile = readFileSync(path.join(rust, "nr-savers/src/prompts.json"), "utf8");
const promptsMatch = promptFile === `${JSON.stringify({ caveman: CAVEMAN_PROMPTS, ponytail: PONYTAIL_PROMPTS }, null, 2)}\n`;
if (!promptsMatch) console.log("RED prompts.json is old: run node rust/nr-savers/generate-prompts.mjs");

let got;
if (process.argv.includes("--selftest")) {
  got = [...wanted];
  got[7] = `${got[7]} `;
} else {
  const [corpus, out] = ["corpus.jsonl", "rust.jsonl"].map((name) => path.join(scratch, name));
  writeFileSync(corpus, `${rows.map((row) => JSON.stringify(row)).join("\n")}\n`);
  const target = process.env.SAVERS_PROBE || path.join(rust, "nr-savers/target/debug/examples/savers_probe");
  const run = spawnSync(target, [corpus, out], { stdio: ["ignore", "inherit", "inherit"] });
  if (run.status !== 0) { console.log(`TOKEN SAVERS FAIL: the probe ended with ${run.status}`); process.exit(1); }
  got = readFileSync(out, "utf8").trimEnd().split("\n").map(normal);
}
const counts = {};
let shown = 0;
let passed = 0;
rows.forEach((row, at) => {
  const count = (counts[row.fn] ??= [0, 0]);
  count[1] += 1;
  if (wanted[at] === got[at]) { count[0] += 1; passed += 1; return; }
  shown += 1;
  if (shown > 12) return;
  let from = 0;
  while (wanted[at][from] === got[at]?.[from]) from += 1;
  const cut = (text) => String(text).slice(Math.max(0, from - 80), from + 160);
  console.log(`RED ${JSON.stringify(row).slice(0, 330)}\n  Node: ${cut(wanted[at])}\n  Rust: ${cut(got[at])}`);
});
const good = passed === rows.length && got.length === rows.length && promptsMatch;
console.log(Object.entries(counts).map(([name, [some, all]]) => `${name} ${some}/${all}`).join(", "));
console.log(`TOKEN SAVERS ${good ? "PASS" : "FAIL"} ${passed}/${rows.length}`);
process.exit(good ? 0 : 1);
