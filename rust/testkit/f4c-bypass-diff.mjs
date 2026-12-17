import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

if (!process.execArgv.some((arg) => arg.includes("f4c-loader-register"))) {
  console.error("Usage: node --import ./f4c-loader-register.mjs f4c-bypass-diff.mjs [--selftest]");
  process.exit(2);
}

const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const scratchRoot = "/Users/honnguyen/.hermes/cache/scratch";
mkdirSync(scratchRoot, { recursive: true });
const scratch = mkdtempSync(path.join(scratchRoot, "f4c-bypass-"));
const selftest = process.argv.includes("--selftest");
const load = (rel) => import(pathToFileURL(path.join(repo, rel)).href);
const original = await load("open-sse/utils/bypassHandler.js");

const warm = (extra = {}) => ({ messages: [{ role: "user", content: "Warmup" }], ...extra });
const user = (content, extra = {}) => ({ messages: [{ role: "user", content }], ...extra });
const formats = [
  ["openai", { messages: [{ role: "user", content: "Warmup" }], stream: false }],
  ["claude", { messages: [{ role: "user", content: "Warmup" }], stream: false, anthropic_version: "2023-06-01" }],
  ["responses", { input: [{ role: "user", content: [{ type: "input_text", text: "Warmup" }] }], messages: [{ role: "user", content: "Warmup" }], stream: false }],
  ["gemini", { contents: [{ role: "user", parts: [{ text: "Warmup" }] }], messages: [{ role: "user", content: "Warmup" }], stream: false }],
];

function buildCorpus() {
  const calls = [];
  const add = (name, body, model = "probe-model", userAgent = "claude-cli/1", ccFilterNaming = false, nowMs = 1700000000123) =>
    calls.push({ id: `${name}-${calls.length}`, body, model, userAgent, ccFilterNaming, nowMs });
  add("no-cli", warm(), "m", "curl/1");
  add("no-messages", {});
  add("null-body", null);
  add("empty-messages", { messages: [] });
  add("title", { messages: [{ role: "assistant", content: [{ type: "text", text: "{" }] }] });
  add("title-near", { messages: [{ role: "assistant", content: [{ type: "text", text: "{" }, { type: "text", text: "x" }] }] });
  add("warmup", warm());
  add("warmup-near", user("Warmup "));
  add("count", user("count"));
  add("count-near", user(" count"));
  add("skip", user("Please write a 5-10 word title for the following conversation:"));
  add("skip-near", user("Please write a 5-10 word title for the following conversation"));
  add("bad-null-message", { messages: [null, { role: "user", content: "hello" }] });
  add("bad-string-messages", { messages: "abc" });
  add("bad-object-messages", { messages: { length: 1 } });
  add("bad-string-message-item", { messages: ["hello"] });
  add("bad-content-block", { messages: [{ role: "user", content: [{ type: "text" }] }] });
  add("name-off", { messages: [{ role: "user", content: "fix the login bug" }, { role: "system", content: "isNewTopic" }] });
  add("name-message", { messages: [{ role: "system", content: "isNewTopic" }, { role: "user", content: "  fix the login bug now " }] }, "m", "claude-cli", true);
  add("name-body-string", { system: "isNewTopic", messages: [{ role: "user", content: "one two three four" }] }, "m", "claude-cli", true);
  add("name-body-blocks", { system: [{ type: "text", text: "prefix" }, { type: "text", text: "isNewTopic" }], messages: [{ role: "user", content: [{ type: "text", text: "one two three four" }] }] }, "m", "claude-cli", true);
  add("name-priority", { system: "fallback isNewTopic", messages: [{ role: "system", content: "ordinary" }, { role: "user", content: "one two three" }] }, "m", "claude-cli", true);
  add("name-block-priority", { system: "fallback isNewTopic", messages: [{ role: "system", content: [{ type: "text", text: "isNewTopic" }] }, { role: "user", content: "one two three" }] }, "m", "claude-cli", true);
  for (const [format, body] of formats) {
    for (const stream of [false, true]) {
      add(`${format}-${stream ? "stream" : "json"}`, { ...body, stream });
    }
  }
  add("title-stream", { messages: [{ role: "assistant", content: [{ type: "text", text: "{" }] }], stream: true }, "model/quoted");
  add("unicode-title", { messages: [{ role: "user", content: "\ufeff alpha\u00a0beta\u0085gamma delta" }], system: "isNewTopic" }, "m", "claude-cli", true);
  return calls;
}

async function answerOriginal(call) {
  globalThis.__f4cNowMs = call.nowMs;
  try {
    const result = original.handleBypassRequest(call.body, call.model, call.userAgent, call.ccFilterNaming);
    if (!result) return { id: call.id, ok: null };
    const headers = [];
    for (const [key, value] of result.response.headers) headers.push([key.toLowerCase(), value]);
    return { id: call.id, ok: { status: result.response.status, headers, body: await result.response.text() } };
  } catch (error) {
    return { id: call.id, err: String(error?.message ?? error) };
  }
}

async function originalAnswers(calls) {
  const out = [];
  for (const call of calls) out.push(await answerOriginal(call));
  return out;
}

function rustAnswers(calls) {
  const corpus = path.join(scratch, "corpus.jsonl");
  const answers = path.join(scratch, "rust.jsonl");
  writeFileSync(corpus, calls.map((call) => JSON.stringify(call)).join("\n") + "\n");
  const run = spawnSync("cargo", ["run", "--quiet", "--manifest-path", "rust/nr-chat-seams/Cargo.toml", "--example", "f4c_bypass_probe", "--", corpus, answers], { cwd: repo, encoding: "utf8" });
  if (run.status !== 0) throw new Error(`Rust probe failed (${run.status})\n${run.stderr || run.stdout}`);
  return readFileSync(answers, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line));
}

function normalized(value) { return JSON.stringify(value); }
function compare(calls, node, rust) {
  const rows = [];
  if (node.length !== calls.length || rust.length !== calls.length) rows.push({ id: "<count>", node: node.length, rust: rust.length });
  for (let i = 0; i < calls.length; i += 1) {
    if (normalized(node[i]) !== normalized(rust[i])) rows.push({ id: calls[i].id, Node: node[i], Rust: rust[i] });
  }
  return rows;
}

const calls = buildCorpus();
const node = await originalAnswers(calls);
let other;
if (selftest) {
  const second = await originalAnswers(calls);
  const stable = compare(calls, node, second);
  if (stable.length) { console.log(`F4c SELFTEST nondeterministic: ${JSON.stringify(stable[0])}`); process.exit(1); }
  const mutated = second.map((row) => structuredClone(row));
  mutated[0] = { ...mutated[0], ok: { mutated: true } };
  const detected = compare(calls, node, mutated);
  if (detected.length !== 1) { console.log(`F4c SELFTEST mutation failed: ${detected.length} mismatches`); process.exit(1); }
  console.log("F4c SELFTEST PASS (1 mutation mismatch detected)");
  process.exit(0);
}
other = rustAnswers(calls);
const mismatches = compare(calls, node, other);
if (!mismatches.length && node.length === calls.length && other.length === calls.length) {
  console.log(`F4c calls ${calls.length}/${calls.length} PASS`);
  process.exit(0);
}
console.log(`F4c RED: ${mismatches.length} mismatches`);
for (const row of mismatches.slice(0, 15)) console.log(`DIFF ${row.id} Node=${JSON.stringify(row.Node)} Rust=${JSON.stringify(row.Rust)}`);
process.exit(1);
