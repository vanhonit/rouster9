// Fusion combos: the original `handleFusionChat` against rust/nr-chat-handler/src/fusion.rs, over
// scripted answers on a clock of their own. Compared as JSON text: every request sent, in order, when
// the panel closed, and the final answer. Nothing reaches the network.
// Usage: node --no-warnings rust/testkit/fusion-diff.mjs [--selftest]
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { register } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
register("./f2-loader.mjs", import.meta.url);

const runs = [];
const three = ["a/1", "b/2", "c/3"];
const chat = (content) => ({ choices: [{ message: { role: "assistant", content } }] });
const at = (ms, body, status = 200) => ({ at: ms, status, body: typeof body === "string" ? body : JSON.stringify(body) });
const good = (ms, text = `answer at ${ms}`) => at(ms, chat(text));
const bad = (ms, status = 500) => at(ms, { error: { message: "no" } }, status);
const never = { at: null };
const lost = (ms) => ({ at: ms, throw: "socket gone" });
const hi = { model: "team", stream: true, messages: [{ role: "user", content: "hi" }] };
const add = (id, answers, extra = {}) => runs.push({ id, body: hi, models: three, own: {}, answers, ...extra });
const all = [good(10), good(20), good(30)];

// ---- the panel and the judge
add("all", all);
add("order-of-arrival", [good(30, "slow"), good(10, "fast"), good(20, "middle")]);
add("one-model", [], { models: ["a/1"] });
add("one-left", [], { models: ["", "b/2", ""] });
add("no-model", [], { models: ["", ""] });
for (const judgeModel of ["x/judge", "  x/judge ", "", "   ", null, "b/2"]) add(`judge ${judgeModel}`, all, { own: { judgeModel } });
add("no-settings", all, { own: null });

// ---- when the panel closes
add("straggler-dropped", [good(10), good(20), good(9000)]);
add("straggler-in-time", [good(10), good(20), good(7000)]);
add("straggler-never", [good(10), never, good(20)]);
add("quorum-never", [good(10), never, never]);
add("nobody", [never, never, never]);
add("one-good", [bad(10), good(20), bad(30, 429)]);
add("one-good-late", [bad(10), bad(20), good(80000)]);
add("too-late", [good(10), good(95000), bad(20)]);
add("all-bad", [bad(10), bad(20, 401), bad(30, 503)]);
add("lost", [lost(10), good(20), good(30)]);
add("all-lost", [lost(10), lost(20), lost(30)]);
add("bad-does-not-count", [bad(5), good(10), good(9000)]);
for (const fusionTuning of [
  { stragglerGraceMs: 50 }, { minPanel: 3, stragglerGraceMs: 50 }, { minPanel: 1, stragglerGraceMs: 5 }, { minPanel: 99 }, { minPanel: "3", stragglerGraceMs: 5 },
  { minPanel: "x", stragglerGraceMs: 5 }, { minPanel: null, stragglerGraceMs: 5 }, { minPanel: 2.5, stragglerGraceMs: 5 }, { panelHardTimeoutMs: 15 }, { panelHardTimeoutMs: 25, stragglerGraceMs: 9 },
  { stragglerGraceMs: 0 }, { stragglerGraceMs: -5 }, { stragglerGraceMs: "7" }, { stragglerGraceMs: 3e9 }, { panelHardTimeoutMs: 3e9 }, {}, null,
]) add(`tuning ${JSON.stringify(fusionTuning)}`, [good(10), good(20), good(100)], { own: { fusionTuning } });

// ---- the text of an answer, in every client format
const parts = (...texts) => texts.map((text) => ({ type: "text", text }));
const texts = {
  "parts": chat(parts("a", "b")), "other parts": chat([{ type: "image" }, ...parts("a")]), "blank": chat("  \n"), "nothing": {}, "null": null, "list": [1], "number": 5,
  "delta": { choices: [{ delta: { content: "d" } }] }, "null message": { choices: [{ message: null, delta: { content: "d" } }] }, "legacy": { choices: [{ text: "old" }] },
  "blank then legacy": { choices: [{ message: { content: " " }, text: "old" }] }, "no choices": { choices: [] }, "tools only": { choices: [{ message: { content: null, tool_calls: [{}] } }] },
  "claude": { content: [{ type: "thinking", thinking: "hmm" }, ...parts("c", "d")] }, "claude text": { content: "plain" },
  "gemini": { candidates: [{ content: { parts: [{ text: "g" }, {}, { text: "h" }] } }] }, "responses": { output: [{ type: "reasoning" }, { content: [{ text: "r" }, null, { text: "s" }] }] },
  "emoji": chat("😀 é 漢"), "padded": chat("  keep my spaces \n"), "choice wins": { ...chat("first"), content: "second" },
};
for (const [id, body] of Object.entries(texts)) add(`text ${id}`, [at(10, body), good(20), good(30)]);
add("text not json", [at(10, "<html>"), at(15, ""), good(30)]);

// ---- what the panel is sent
const tool = { type: "function", function: { name: "find" } };
const use = (name) => ({ type: "tool_use", id: "t", name });
const back = (content) => ({ type: "tool_result", tool_use_id: "t", content });
const turns = {
  "openai": [{ role: "user", content: "q" }, { role: "assistant", content: "", tool_calls: [tool, { name: "flat" }, {}, null] }, { role: "tool", tool_call_id: "c", content: "out" }, { role: "function", name: "f", content: parts("x", "y") }],
  "calls with text": [{ role: "assistant", content: "let me see", tool_calls: [tool], extra: 1 }, { role: "assistant", content: parts("p"), tool_calls: [tool] }, { role: "assistant", content: null, tool_calls: [] }, { role: "assistant", tool_calls: [tool] }],
  "odd results": [{ role: "tool", content: null }, { role: "tool" }, { role: "tool", content: 5 }, { role: "tool", content: { a: 1 } }, { role: "tool", content: [] }, { role: "tool", content: [{ type: "image" }] }],
  "claude": [{ role: "assistant", content: [...parts("one", "", "two"), use("run"), use("")] }, { role: "user", content: [back("done"), back(parts("m", "n")), back(null), back([{ type: "image" }]), ...parts("next")] }, { role: "user", content: [back("only")], id: 7 }],
  "untouched": [{ role: "user", content: [...parts("a"), { type: "image_url", image_url: { url: "data:x" } }] }, { role: "user", tool_calls: [tool], content: "x" }, null, { role: "system", content: "s" }],
};
for (const [id, messages] of Object.entries(turns)) {
  add(`history ${id}`, all, { body: { ...hi, messages } });
  add(`history as input ${id}`, all, { body: { model: "team", input: messages, stream: false } });
}
const extras = { tools: [tool], tool_choice: "auto", stream_options: { include_usage: true }, temperature: 0.5 };
add("tools and stream", all, { body: { ...extras, ...hi } });
add("no stream field", all, { body: { messages: hi.messages, ...extras } });
add("gemini body", all, { body: { contents: [{ role: "user", parts: [{ text: "q" }] }], tools: [tool] } });
add("text input", all, { body: { input: "q", tools: [tool] } });
add("both", all, { body: { input: turns.openai, messages: turns.claude } });
add("empty body", all, { body: {} });

// ---------------------------------------------------------------- the original
const { handleFusionChat } = await import("../../open-sse/services/combo.js");
console.log = () => {};
const real = { set: globalThis.setTimeout, clear: globalThis.clearTimeout, now: Date.now };
const quiet = { info() {}, warn() {}, debug() {}, error() {} };
const rest = () => new Promise((done) => setImmediate(done));

async function original(run) {
  let now = 0;
  let next = 1;
  const timers = new Map();
  globalThis.setTimeout = (fn, ms) => {
    const delay = ms >= 1 && ms <= 2147483647 ? Math.trunc(Number(ms)) : 1;
    timers.set(next, { at: now + delay, fn });
    next += 1;
    return next - 1;
  };
  globalThis.clearTimeout = (id) => timers.delete(id);
  Date.now = () => now;
  const calls = [];
  let closed = 0;
  const panel = run.models.filter(Boolean);
  const handleSingleModel = (body, model, isPanel) => {
    const index = calls.length;
    calls.push({ model, body: structuredClone(body), panel: isPanel === true });
    if (!isPanel) { closed = now; return Promise.resolve(new Response("{}", { headers: { "x-member": "1" } })); }
    if (panel[index] !== model) throw new Error("the panel was not asked in order");
    const a = run.answers[index];
    return new Promise((resolve, reject) => {
      if (a.at === null) return;
      // After the timers of the same moment, as an answer of the network is.
      timers.set(next, { at: a.at, fn: () => (a.throw ? reject(new Error(a.throw)) : resolve(new Response(a.body, { status: a.status }))) });
      next += 1;
    });
  };
  let done = null;
  const own = run.own || {};
  handleFusionChat({ body: structuredClone(run.body), models: run.models, handleSingleModel, log: quiet, comboName: run.id, judgeModel: own.judgeModel, tuning: own.fusionTuning })
    .then((response) => { done = { response }; }, (error) => { done = { error }; });
  await rest();
  while (!done) {
    const [id, timer] = [...timers].sort((a, b) => a[1].at - b[1].at || a[0] - b[0])[0] ?? [];
    if (!timer) throw new Error(`${run.id}: the original waits for nothing`);
    timers.delete(id);
    now = timer.at;
    timer.fn();
    for (let i = 0; i < 6; i += 1) await rest();
  }
  Object.assign(globalThis, { setTimeout: real.set, clearTimeout: real.clear });
  Date.now = real.now;
  if (done.error) throw done.error;
  const { response } = done;
  if (response.headers.has("x-member")) return { calls, at: closed, result: "member" };
  return { calls, at: now, result: { status: response.status, headers: [...response.headers], body: JSON.parse(await response.text()) } };
}
const expected = [];
for (const run of runs) expected.push(await original(run));

// ---------------------------------------------------------------- the port
const scratch = mkdtempSync(path.join(os.tmpdir(), "fusion-diff-"));
const [input, output] = [path.join(scratch, "in.json"), path.join(scratch, "out.json")];
writeFileSync(input, JSON.stringify(runs));
const probe = spawnSync("cargo", ["run", "--quiet", "--manifest-path", path.join(root, "rust/nr-chat-handler/Cargo.toml"), "--example", "fusion_probe", "--", input, output], { encoding: "utf8" });
if (probe.status !== 0 || !existsSync(output)) {
  process.stderr.write(probe.stderr.slice(-4000));
  process.exit(2);
}
const actual = JSON.parse(readFileSync(output, "utf8"));
const selftest = process.argv.includes("--selftest");
if (selftest) actual[0].calls.at(-1).body.messages.at(-1).content += " ";
let passed = 0;
runs.forEach((run, i) => {
  const [n, r] = [expected[i], actual[i]].map((value) => JSON.stringify(value));
  if (n === r) { passed += 1; return; }
  let from = 0;
  while (n[from] === r[from]) from += 1;
  const cut = (text) => text.slice(Math.max(0, from - 120), from + 200);
  process.stdout.write(`RED ${run.id} at ${from}\n  Node: ${cut(n)}\n  Rust: ${cut(r)}\n`);
});
if (selftest) {
  const seen = passed === runs.length - 1;
  process.stdout.write(`SELFTEST ${seen ? "PASS" : "FAIL"}\n`);
  process.exit(seen ? 0 : 1);
}
process.stdout.write(`FUSION ${passed}/${runs.length} ${passed === runs.length ? "PASS" : "FAIL"}\n`);
process.exit(passed === runs.length ? 0 : 1);
