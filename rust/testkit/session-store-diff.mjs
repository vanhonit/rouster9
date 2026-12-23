// Session ids across a SEQUENCE of calls: `open-sse/utils/sessionManager.js` against the Rust port.
// Single recorded calls cannot see a store: which calls share an id is the behaviour that matters
// (two accounts must not share one). The Rust probe runs every call on a new thread, as the live
// server may, so a thread-local store fails here.
// Generated ids are random: both sides are numbered by first appearance (`gen#1`, `uuid#1`).
// Usage: node rust/testkit/session-store-diff.mjs [--selftest]
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import * as original from "../../open-sse/utils/sessionManager.js";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const long = (c, n = 60) => c.repeat(n);
const say = (content, key = "input") => ({ [key]: [{ role: "assistant", content }] });
const uuid = "123e4567-e89b-42d3-a456-426614174000";
const codex = (extra) => ["resolveSessionIdentity", { scope: "codex", ...extra }];
const kiro = (extra) => ["resolveSessionIdentity", { scope: "kiro", ...extra }];
const user = (user_id, extra) => codex({ body: { metadata: { user_id } }, connectionId: "c-user", ...extra });

const ops = [
  // Assistant text: stable per account, never shared between accounts or scopes.
  codex({ body: say(long("a")), connectionId: "A" }),
  codex({ body: say(long("a")), connectionId: "B" }),
  codex({ body: say(long("a")), connectionId: "A" }),
  codex({ body: say(long("a")) }),
  ["resolveSessionIdentity", { scope: "other", body: say(long("a")), connectionId: "A" }],
  ["resolveSessionIdentity", { body: say(long("a")), connectionId: "A" }],
  // Only the first 50 UTF-16 units count, and 49 are too few.
  codex({ body: say(long("a", 50) + "tail"), connectionId: "A" }),
  codex({ body: say(long("a", 49)), connectionId: "A" }),
  codex({ body: say(long("😀", 25)), connectionId: "A" }),
  codex({ body: say(long("😀", 24)), connectionId: "A" }),
  codex({ body: say(long("é", 50), "messages"), connectionId: "A" }),
  // `c?.text || c?.output || ""`, several parts and items, other roles skipped.
  codex({ body: say([{ text: "", output: long("o") }]), connectionId: "A" }),
  codex({ body: say([{ output: long("o") }]), connectionId: "A" }),
  codex({ body: say([{ text: long("p", 30) }, null, { text: long("q", 30) }]), connectionId: "A" }),
  codex({ body: { input: [{ role: "user", content: long("a") }] }, connectionId: "A" }),
  codex({ body: { messages: [], input: say(long("a")).input }, connectionId: "A" }),
  // Fallbacks: workspace, then one id per connection, a new one without a connection.
  codex({ body: {}, connectionId: "A", workspaceId: " ws-1 " }),
  codex({ body: {}, connectionId: "A", workspaceId: "   " }),
  codex({ body: {}, connectionId: "A" }),
  codex({ body: {}, connectionId: "B" }),
  codex({ body: {} }),
  codex({ body: {} }),
  ["deriveSessionId", "A"],
  ["deriveSessionId", ""],
  // Claude Code session: the suffix of a real user id, only lowercase hex and dashes.
  user(`user_0f_account__session_${uuid}`),
  user(`_session_${uuid}`),
  user(`user_x_session_${uuid} `),
  user("user_x_session_NOTHEX"),
  user(`{"device_id":"d","session_id":"${uuid}"}`),
  user('{"session_id":""}'),
  user("{broken"),
  user("plain-user"),
  user(`${long("x", 300)}_session_${uuid}`),
  user("plain-user", { headers: { "x-claude-code-session-id": ` ${uuid} ` } }),
  // Antigravity: request.sessionId of any type, then the conversation inside requestId.
  codex({ body: { request: { sessionId: 42 } } }),
  codex({ body: { request: { sessionId: 0 } } }),
  codex({ body: { request: { sessionId: "" }, requestId: `agent/${uuid}/1/x` } }),
  codex({ body: { requestId: `AGENT/${uuid.toUpperCase()}/1` } }),
  codex({ body: { requestId: `agent/${uuid}` }, connectionId: "A" }),
  codex({ body: { requestId: `agent1/${uuid}/1` }, connectionId: "A" }),
  // Client headers in priority order, trimmed, at most 256 UTF-16 units.
  codex({ headers: { session_id: "s3", "session-id": "s2", "x-session-id": "s1" }, body: {} }),
  codex({ headers: { session_id: "s3", "x-amp-thread-id": "amp" }, body: {} }),
  codex({ headers: { "x-session-id": "  ", "x-client-request-id": "req-1" }, body: {} }),
  codex({ headers: { "x-session-id": long("h", 256) }, body: {} }),
  codex({ headers: { "x-session-id": long("h", 257) }, body: {}, connectionId: "A" }),
  codex({ headers: { "x-session-id": long("😀", 129) }, body: {}, connectionId: "A" }),
  codex({ body: { prompt_cache_key: "pck", session_id: "sid" } }),
  codex({ body: { session_id: "sid", conversation_id: "cid" } }),
  codex({ body: { conversation_id: "cid" } }),
  // Kiro skips the request id and the assistant text, and its fallback is one-shot.
  kiro({ headers: { "x-client-request-id": "req-1" }, body: {}, connectionId: "A" }),
  kiro({ body: say(long("a")), connectionId: "A" }),
  kiro({ body: { metadata: { user_id: "plain-user" } } }),
  kiro({ body: {}, workspaceId: "ws-1" }),
  // Continuation ids and the helpers around them.
  ["resolveContinuationId", { sessionId: "s", connectionId: "A", scope: "kiro" }],
  ["resolveContinuationId", { sessionId: "s", connectionId: "B", scope: "kiro" }],
  ["resolveContinuationId", { sessionId: "s", connectionId: "A", scope: "kiro" }],
  ["resolveContinuationId", { sessionId: "s", connectionId: "A", scope: "kiro", ephemeral: true }],
  ["captureSessionId", say(long("a")), { rawHeaders: {} }, "A", "codex"],
  ["captureSessionId", {}, { rawHeaders: { "x-session-id": "raw" } }, "A", "codex"],
  ["captureSessionId", {}, null, "A", "codex"],
  // The stores are capped: the oldest entry leaves first (1000 connections, 5000 texts and
  // continuations), and only continuations are refreshed by a read.
  ...Array.from({ length: 1000 }, (_, i) => ["deriveSessionId", `fill-${i}`]),
  ["deriveSessionId", "A"],
  ["deriveSessionId", "fill-999"],
  ...Array.from({ length: 5000 }, (_, i) => codex({ body: say(String(i).padStart(50, "f")), connectionId: "A" })),
  codex({ body: say(long("a")), connectionId: "B" }),
  codex({ body: say("4999".padStart(50, "f")), connectionId: "A" }),
  ["resolveContinuationId", { sessionId: "keep" }],
  ["resolveContinuationId", { sessionId: "drop" }],
  ...Array.from({ length: 4998 }, (_, i) => ["resolveContinuationId", { sessionId: `cont-${i}` }]),
  ["resolveContinuationId", { sessionId: "keep" }],
  ["resolveContinuationId", { sessionId: "one-more" }],
  ["resolveContinuationId", { sessionId: "keep" }],
  ["resolveContinuationId", { sessionId: "drop" }],
];

function numbered(rows) {
  const seen = new Map();
  const name = (kind) => (text) => {
    if (!seen.has(text)) seen.set(text, `${kind}#${seen.size + 1}`);
    return seen.get(text);
  };
  const hex = "[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}";
  return rows.map((row) => row
    .replace(new RegExp(`(?<=")${hex}\\d{13}(?=")`, "g"), name("gen"))
    .replace(new RegExp(`(?<=")(?!${uuid}")${hex}(?=")`, "g"), name("uuid")));
}

const nodeRows = numbered(ops.map(([fn, ...args]) => JSON.stringify(original[fn](...args))));
if (new Set(nodeRows.slice(0, 2)).size !== 2) throw new Error("the original no longer separates accounts");

let rustRows;
if (process.argv.includes("--selftest")) {
  rustRows = [...nodeRows];
  rustRows[1] = rustRows[0];
} else {
  const dir = join(process.env.HOME, ".hermes/cache/scratch", `session-store-${Date.now()}`);
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "ops.json"), JSON.stringify(ops));
  const run = spawnSync("bash", ["rust/testkit/heavy.sh", "--", "cargo", "run", "--quiet", "--manifest-path",
    "rust/nr-utils-session-manager/Cargo.toml", "--example", "session_store_probe", "--",
    join(dir, "ops.json"), join(dir, "rust.jsonl")], { cwd: repo, encoding: "utf8" });
  if (run.status !== 0) {
    console.error(`probe exited ${run.status}: ${run.stderr}`);
    process.exit(2);
  }
  rustRows = numbered(readFileSync(join(dir, "rust.jsonl"), "utf8").split("\n").slice(0, -1));
}

const count = Math.max(nodeRows.length, rustRows.length);
const wrong = Array.from({ length: count }, (_, i) => i).filter((i) => nodeRows[i] !== rustRows[i]);
for (const i of wrong.slice(0, 25)) {
  console.log(`op ${i + 1} ${JSON.stringify(ops[i])?.slice(0, 160)}\n  node ${nodeRows[i]}\n  rust ${rustRows[i]}`);
}
console.log(`SESSION STORE ${wrong.length ? "FAIL" : "PASS"} ${count - wrong.length}/${count}`);
if (process.argv.includes("--selftest")) {
  console.log(wrong.length === 1 ? "SELFTEST PASS" : "SELFTEST FAIL");
  process.exit(wrong.length === 1 ? 0 : 1);
}
process.exit(wrong.length ? 1 : 0);
