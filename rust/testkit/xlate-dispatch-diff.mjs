// Replay captured pair-translator calls through the translator hub and compare implementations.
import { createRequire } from "node:module";
import { readFileSync, readdirSync } from "node:fs";
import { join, basename } from "node:path";

const repo = new URL("../../", import.meta.url).pathname;
const callsDir = join(repo, "rust", "testkit", "calls");
const rustArgIndex = process.argv.indexOf("--rust");
const rustPath = rustArgIndex >= 0 ? process.argv[rustArgIndex + 1] : null;
if (rustArgIndex >= 0 && !rustPath) {
  console.error("--rust requires a path to index.cjs");
  process.exit(2);
}

// Pin the clock and the random source on both sides, the way rust-anything does while it
// records and diffs: Date.now() is RUST_ANYTHING_NOW_MS, Math.random() is mulberry32 seeded
// with RUST_ANYTHING_SEED and restarted for every call. The Rust side reads the same variables
// in each crate's `pinned` module and restarts when RUST_ANYTHING_CASE changes, so `pin()` runs
// before every call on either side. The crypto preload (crypto-global-register.mjs) draws
// randomUUID's bytes from Math.random, so generated ids line up too.
const NOW_MS = 1700000000000;
const SEED = 20261214;
const realRandom = Math.random;
process.env.RUST_ANYTHING_NOW_MS = String(NOW_MS);
process.env.RUST_ANYTHING_SEED = String(SEED);
const RealDate = Date;
class PinnedDate extends RealDate {
  constructor(...args) {
    if (args.length === 0) super(NOW_MS);
    else super(...args);
  }
  static now() { return NOW_MS; }
}
globalThis.Date = PinnedDate;
let caseNo = 0;
const pin = () => {
  let state = SEED >>> 0;
  Math.random = () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), state | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  process.env.RUST_ANYTHING_CASE = String(++caseNo);
};

const MARKERS = new Set(["$undefined", "$utf16", "$num", "$bigint", "$date", "$bytes", "$buffer", "$map", "$set", "$object"]);
const single = (v, key) => v && typeof v === "object" && !Array.isArray(v) && Object.keys(v).length === 1 && key in v;
const fromUnits = units => {
  let out = "";
  for (let i = 0; i < units.length; i += 8192) out += String.fromCharCode(...units.slice(i, i + 8192));
  return out;
};
const revive = v => Array.isArray(v) ? v.map(revive) : v && typeof v === "object"
  ? single(v, "$object") ? Object.fromEntries(Object.entries(v.$object).map(([k, x]) => [k, revive(x)]))
  : single(v, "$undefined") ? undefined
  : single(v, "$utf16") ? fromUnits(v.$utf16)
  : single(v, "$num") ? Number(v.$num)
  : single(v, "$bigint") ? BigInt(v.$bigint)
  : single(v, "$date") ? new Date(v.$date)
  : single(v, "$bytes") ? Uint8Array.from(v.$bytes)
  : single(v, "$buffer") ? Buffer.from(v.$buffer)
  : single(v, "$map") ? new Map(v.$map.map(([k, x]) => [revive(k), revive(x)]))
  : single(v, "$set") ? new Set(v.$set.map(revive))
  : Object.fromEntries(Object.entries(v).map(([k, x]) => [k, revive(x)]))
  : v;
const enc = (v, key = "", skipToJson = false) => {
  if (v === undefined) return { $undefined: true };
  if (typeof v === "bigint") return { $bigint: String(v) };
  if (typeof v === "number") return Number.isFinite(v) && !Object.is(v, -0) ? v : { $num: Object.is(v, -0) ? "-0" : String(v) };
  if (typeof v === "string" && !v.isWellFormed()) return { $utf16: Array.from({ length: v.length }, (_, i) => v.charCodeAt(i)) };
  if (v === null || typeof v !== "object") return v;
  if (Array.isArray(v)) return v.map((x, i) => enc(x, String(i)));
  if (v instanceof Date) return { $date: Number.isNaN(v.getTime()) ? "Invalid" : v.toISOString() };
  if (Buffer.isBuffer(v)) return { $buffer: Array.from(v) };
  if (v instanceof Uint8Array) return { $bytes: Array.from(v) };
  if (v instanceof Map) return { $map: [...v].map(([k, x]) => [enc(k), enc(x)]) };
  if (v instanceof Set) return { $set: [...v].map(enc) };
  if (!skipToJson && typeof v.toJSON === "function") return enc(v.toJSON(key), key, true);
  const plain = Object.fromEntries(Object.entries(v).filter(([, x]) => typeof x !== "function").map(([k, x]) => [k, enc(x, k)]));
  return Object.keys(plain).length === 1 && MARKERS.has(Object.keys(plain)[0]) ? { $object: plain } : plain;
};
const clone = value => revive(JSON.parse(JSON.stringify(enc(value))));
const json = value => JSON.stringify(enc(value));
const hasUnrecordable = value => {
  if (typeof value === "function") return true;
  if (value && typeof value === "object") {
    if (!Array.isArray(value) && Object.keys(value).length === 1 && ["$function", "$stream", "$error", "$depth"].some(k => k in value)) return true;
    return Object.values(value).some(hasUnrecordable);
  }
  return false;
};
const paths = (a, b, path = "$", out = []) => {
  if (out.length >= 10) return out;
  if (JSON.stringify(a) === JSON.stringify(b)) return out;
  if (a && b && typeof a === "object" && typeof b === "object" && Array.isArray(a) === Array.isArray(b)) {
    const keys = Array.isArray(a) ? Array.from({ length: Math.max(a.length, b.length) }, (_, i) => String(i)) : [...new Set([...Object.keys(a), ...Object.keys(b)])];
    for (const key of keys) paths(a[key], b[key], `${path}.${key}`, out);
    return out;
  }
  out.push(path);
  return out;
};

// Explicitly mirrors every register(...) in translator/request and translator/response.
const pairs = [
  ["request/claude-to-openai.js", "claude", "openai", "claudeToOpenAIRequest"],
  ["request/openai-to-claude.js", "openai", "claude", "openaiToClaudeRequest"],
  ["request/gemini-to-openai.js", "gemini", "openai", "geminiToOpenAIRequest"],
  ["request/gemini-to-openai.js", "gemini-cli", "openai", "geminiToOpenAIRequest"],
  ["request/openai-to-gemini.js", "openai", "gemini", "openaiToGeminiRequest"],
  ["request/openai-to-gemini.js", "openai", "gemini-cli", "openaiToGeminiCLIRequest"],
  ["request/openai-to-gemini.js", "openai", "antigravity", "openaiToAntigravityRequest"],
  ["request/antigravity-to-openai.js", "antigravity", "openai", "antigravityToOpenAIRequest"],
  ["request/openai-responses.js", "openai-responses", "openai", "openaiResponsesToOpenAIRequest"],
  ["request/openai-responses.js", "openai", "openai-responses", "openaiToOpenAIResponsesRequest"],
  ["request/openai-to-vertex.js", "openai", "vertex", "openaiToVertexRequest"],
  ["request/openai-to-kiro.js", "openai", "kiro", "openaiToKiroRequest"],
  ["request/openai-to-cursor.js", "openai", "cursor", "openaiToCursorRequest"],
  ["request/openai-to-ollama.js", "openai", "ollama", "openaiToOllamaRequest"],
  ["request/openai-to-commandcode.js", "openai", "commandcode", "openaiToCommandCodeRequest"],
  ["request/claude-to-kiro.js", "claude", "kiro", "claudeToKiroRequest"],
  ["response/claude-to-openai.js", "claude", "openai", "claudeToOpenAIResponse"],
  ["response/openai-to-claude.js", "openai", "claude", "openaiToClaudeResponse"],
  ["response/gemini-to-openai.js", "gemini", "openai", "geminiToOpenAIResponse"],
  ["response/gemini-to-openai.js", "gemini-cli", "openai", "geminiToOpenAIResponse"],
  ["response/gemini-to-openai.js", "antigravity", "openai", "geminiToOpenAIResponse"],
  ["response/gemini-to-openai.js", "vertex", "openai", "geminiToOpenAIResponse"],
  ["response/openai-to-antigravity.js", "openai", "antigravity", "openaiToAntigravityResponse"],
  ["response/openai-responses.js", "openai", "openai-responses", "openaiToOpenAIResponsesResponse"],
  ["response/openai-responses.js", "openai-responses", "openai", "openaiResponsesToOpenAIResponse"],
  ["response/kiro-to-openai.js", "kiro", "openai", "kiroToOpenAIResponse"],
  ["response/cursor-to-openai.js", "cursor", "openai", "cursorToOpenAIResponse"],
  ["response/ollama-to-openai.js", "ollama", "openai", "ollamaToOpenAIResponse"],
  ["response/commandcode-to-openai.js", "commandcode", "openai", "commandCodeToOpenAIResponse"],
  ["response/kiro-to-claude.js", "kiro", "claude", "kiroToClaudeResponse"],
].map(([file, from, to, fn]) => ({ file, from, to, fn, direction: file.startsWith("request/") ? "request" : "response" }));

const original = await import(new URL("../../open-sse/translator/index.js", import.meta.url));
let other = original;
if (rustPath) other = createRequire(import.meta.url)(join(repo, rustPath));
const readRows = entry => {
  const file = join(callsDir, `nr-${entry.direction}-${basename(entry.file, ".js")}.jsonl`);
  try { return readFileSync(file, "utf8").split("\n").filter(Boolean).map(JSON.parse).filter(row => row.fn === entry.fn); }
  catch { return []; }
};
let rowsTotal = 0, rowsCompared = 0, rowsSkipped = 0, totalDiff = 0;
// `--only <from:to>` limits the run to one registered route (a worker porting one pair).
const onlyIndex = process.argv.indexOf("--only");
const only = onlyIndex >= 0 ? process.argv[onlyIndex + 1] : null;
for (const entry of pairs) {
  if (only && `${entry.from}:${entry.to}` !== only) continue;
  const rows = readRows(entry);
  let compared = 0, differ = 0, shown = 0;
  // Exercise both non-translation helpers for every explicitly registered route.
  try {
    pin();
    const na = original.needsTranslation(entry.from, entry.to);
    const nb = rustPath ? other.needsTranslation(entry.from, entry.to) : na;
    if (json(na) !== json(nb)) { differ++; if (shown++ < 5) console.log(`${entry.from}:${entry.to} needsTranslation differs at $`); }
    pin();
    const ia = original.initState(entry.from);
    pin();
    const ib = rustPath ? other.initState(entry.from) : ia;
    const initPaths = paths(enc(ia), enc(ib));
    if (initPaths.length) { differ++; if (shown++ < 5) console.log(`${entry.from}:${entry.to} initState differs at ${initPaths.join(", ")}`); }
  } catch (error) { differ++; if (shown++ < 5) console.log(`${entry.from}:${entry.to} helper error: ${error.message}`); }
  for (const row of rows) {
    rowsTotal++;
    if (hasUnrecordable(row.args)) { rowsSkipped++; continue; }
    const raw = row.args.map(revive);
    let a, b, aa, bb;
    try {
      if (entry.direction === "request") {
        const bodyA = clone(raw[1]);
        const bodyB = clone(raw[1]);
        const argsA = [entry.from, entry.to, raw[0] ?? "test-model", bodyA];
        const argsB = [entry.from, entry.to, raw[0] ?? "test-model", bodyB];
        pin();
        a = original.translateRequest(...argsA);
        pin();
        if (rustPath) b = other.translateRequest(...argsB); else b = a;
        aa = bodyA; bb = rustPath ? bodyB : bodyA;
      } else {
        const chunkA = clone(raw[0]);
        const chunkB = clone(raw[0]);
        pin();
        const state = raw.length > 1 && raw[1] !== undefined ? raw[1] : original.initState(entry.from);
        const stateA = clone(state); const stateB = clone(state);
        pin();
        a = original.translateResponse(entry.to, entry.from, chunkA, stateA);
        pin();
        if (rustPath) b = other.translateResponse(entry.to, entry.from, chunkB, stateB); else b = a;
        aa = { chunk: chunkA, state: stateA }; bb = rustPath ? { chunk: chunkB, state: stateB } : { chunk: chunkA, state: stateA };
      }
    } catch (error) {
      differ++; if (shown++ < 5) console.log(`${entry.from}:${entry.to} row error: ${error.message}`); continue;
    }
    compared++; rowsCompared++;
    const diffPaths = paths({ result: enc(a), args: enc(aa) }, { result: enc(b), args: enc(bb) });
    if (diffPaths.length) { differ++; if (shown++ < 5) console.log(`${entry.from}:${entry.to} difference at ${diffPaths.join(", ")}`); }
  }
  totalDiff += differ;
  console.log(`${entry.from}:${entry.to} ${entry.direction} ${compared} compared, ${differ} differ`);
}
globalThis.Date = RealDate;
Math.random = realRandom;
console.log(`total: ${rowsTotal} rows, ${rowsCompared} compared, ${rowsSkipped} skipped, ${totalDiff} differences`);
process.exit(totalDiff ? 1 : 0);
