// A whole Claude chat, the original against the port: chatCore with the REAL Claude executor and the
// real token refresh, over scripted answers of Anthropic. Compared: every request Anthropic would
// receive (URL, headers, body), the client's answer, the saved token counts and the refreshed
// credentials. Every token here is fake and nothing reaches the network.
// Usage: node --no-warnings rust/testkit/claude-e2e-diff.mjs [case-id] [--selftest]
// First, before anything can throw: a silent exit (console muted, ESM top-level rejection) hid
// the cause once already; this prints it.
process.on("uncaughtException", (error) => { process.stderr.write(`BROKEN uncaught: ${error?.stack ?? error}\n`); process.exit(2); });
process.on("unhandledRejection", (error) => { process.stderr.write(`BROKEN rejection: ${error?.stack ?? error}\n`); process.exit(2); });
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { register } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
const selftest = process.argv.includes("--selftest");
const only = process.argv.slice(2).find((arg) => !arg.startsWith("--"));
const say = (text) => process.stderr.write(`${text}\n`);

// ---------------------------------------------------------------- Anthropic's answers
const model = "claude-sonnet-4-5-20250929";
const start = { type: "message_start", message: { id: "msg_1", type: "message", role: "assistant", model, content: [], stop_reason: null, stop_sequence: null, usage: { input_tokens: 25, output_tokens: 1 } } };
const textBlockEvents = (index, words) => [
  { type: "content_block_start", index, content_block: { type: "text", text: "" } },
  ...words.map((text) => ({ type: "content_block_delta", index, delta: { type: "text_delta", text } })),
  { type: "content_block_stop", index },
];
const toolBlockEvents = (index) => [
  { type: "content_block_start", index, content_block: { type: "tool_use", id: "toolu_1", name: "read_file", input: {} } },
  { type: "content_block_delta", index, delta: { type: "input_json_delta", partial_json: "{\"path\":" } },
  { type: "content_block_delta", index, delta: { type: "input_json_delta", partial_json: "\"a.txt\"}" } },
  { type: "content_block_stop", index },
];
const thinkingBlockEvents = (index) => [
  { type: "content_block_start", index, content_block: { type: "thinking", thinking: "" } },
  { type: "content_block_delta", index, delta: { type: "thinking_delta", thinking: "look at " } },
  { type: "content_block_delta", index, delta: { type: "thinking_delta", thinking: "the file" } },
  { type: "content_block_delta", index, delta: { type: "signature_delta", signature: "c2lnbmVk" } },
  { type: "content_block_stop", index },
];
const end = (stop, output) => [
  { type: "message_delta", delta: { stop_reason: stop, stop_sequence: null }, usage: { output_tokens: output } },
  { type: "message_stop" },
];
const textAnswer = [start, ...textBlockEvents(0, ["hello ", "world", "!"]), ...end("end_turn", 6)];
const toolAnswer = [start, ...toolBlockEvents(0), ...end("tool_use", 12)];
// Signed thinking, then a tool call: a client that cannot replay thinking gets it stored.
const reasoningAnswer = [start, ...thinkingBlockEvents(0), ...toolBlockEvents(1), ...end("tool_use", 20)];
const overloaded = [start, { type: "error", error: { type: "overloaded_error", message: "Overloaded" } }];
// Each chunk is `{ text }`, the shape `chunkedBody` of f2-shared.mjs reads.
const sse = (events) => ({
  status: 200,
  headers: { "content-type": "text/event-stream; charset=utf-8" },
  chunks: events.map((event) => ({ text: `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n` })),
});
const jsonAnswer = (content, stop = "end_turn", usage = { input_tokens: 25, output_tokens: 6 }) => ({
  status: 200,
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ id: "msg_1", type: "message", role: "assistant", model, content, stop_reason: stop, stop_sequence: null, usage }),
});
const refusal = (status, error) => ({ status, headers: { "content-type": "application/json" }, body: JSON.stringify({ type: "error", error }) });
// Every access token is the same fake OAuth token: one connection, one cached identity.
const port_token = "sk-ant-oat01-fake-at";
// The answer of `GET /api/oauth/profile`: the account uuid the `user_id` is built from. The
// scripted upstream is a queue, so this is the first answer every case consumes.
const profile = () => ({ status: 200, headers: { "content-type": "application/json" }, body: JSON.stringify({ account: { uuid: "0a1b2c3d-1111-2222-3333-444455556666", email_address: "test@example.invalid" } }) });
const refreshed = { status: 200, headers: { "content-type": "application/json" }, body: JSON.stringify({ access_token: "sk-ant-oat01-new-at", refresh_token: "new-rt", expires_in: 3600 }) };
const textBlock = { type: "text", text: "hello world!" };
const toolBlock = { type: "tool_use", id: "toolu_1", name: "read_file", input: { path: "a.txt" } };
const thinkingBlock = { type: "thinking", thinking: "look at the file", signature: "c2lnbmVk" };

// ---------------------------------------------------------------- the cases
const user = (content) => ({ role: "user", content });
const chatTools = [{ type: "function", function: { name: "read_file", description: "Reads", parameters: { type: "object", properties: { path: { type: "string" } } } } }];
const claudeTools = [{ name: "read_file", description: "Reads", input_schema: { type: "object", properties: { path: { type: "string" } } } }];
const chatHistory = [user("read a.txt"), { role: "assistant", content: null, tool_calls: [{ id: "call_1", type: "function", function: { name: "read_file", arguments: "{\"path\":\"a.txt\"}" } }] }, { role: "tool", tool_call_id: "call_1", content: "alpha" }, user("and now?")];
const claudeHistory = [user("read a.txt"), { role: "assistant", content: [toolBlock] }, { role: "user", content: [{ type: "tool_result", tool_use_id: "toolu_1", content: "alpha" }] }, user("and now?")];
const chat = (extra = {}) => ({ messages: [user("hi")], ...extra });
const claude = (extra = {}) => ({ max_tokens: 500, messages: [user("hi")], ...extra });
const CLAUDE_CODE = { "user-agent": "claude-cli/2.1.0 (external, cli)", "x-app": "cli" };
const cases = [];
const add = (id, format, body, upstream, extra = {}) => {
  const { model: name = "claude-sonnet-4-5", headers = {} } = extra;
  const endpoint = { claude: "/v1/messages", "openai-responses": "/v1/responses" }[format] ?? "/v1/chat/completions";
  cases.push({
    id, format, endpoint, model: name,
    body: { model: `cc/${name}`, ...body },
    headers: { "content-type": "application/json", ...headers },
    connectionId: `conn-${id}`,
    // The real token shape: `isClaudeOAuthToken` and the beta selection read the `sk-ant-oat` prefix.
    credentials: { accessToken: port_token, refreshToken: `fake-rt-${id}`, connectionId: `conn-${id}`, connectionName: "test", providerSpecificData: {} },
    // The account profile read (`ensureClaudeAccountIdentity`) comes first on the real path.
    upstream: [profile(), ...upstream],
  });
};
// Each shape for both client formats, as a stream and as JSON.
for (const [name, openaiBody, claudeBody, events, plain, stop] of [
  ["text", chat(), claude(), textAnswer, [textBlock], "end_turn"],
  ["tools", chat({ messages: chatHistory, tools: chatTools }), claude({ system: "Be short.", messages: claudeHistory, tools: claudeTools }), toolAnswer, [toolBlock], "tool_use"],
  ["reasoning", chat({ messages: chatHistory, tools: chatTools }), claude({ system: "Be short.", messages: claudeHistory, tools: claudeTools, thinking: { type: "enabled", budget_tokens: 1024 } }), reasoningAnswer, [thinkingBlock, toolBlock], "tool_use"],
]) {
  for (const stream of [true, false]) {
    const way = stream ? "stream" : "json";
    add(`chat-${name}-${way}`, "openai", { ...openaiBody, stream }, stream ? [sse(events)] : [jsonAnswer(plain, stop)]);
    add(`claude-${name}-${way}`, "claude", { ...claudeBody, stream }, stream ? [sse(events)] : [jsonAnswer(plain, stop)]);
  }
}
add("claude-code-tools", "claude", { ...claude({ system: "Be short.", messages: claudeHistory, tools: claudeTools }), stream: true, metadata: { user_id: "user_abc_account__session_0a1b2c3d-1111-2222-3333-444455556666" } }, [sse(toolAnswer)], { headers: CLAUDE_CODE });
add("stream-unset", "openai", chat(), [sse(textAnswer)]);
// Answers served from Anthropic's prompt cache (ADR-063).
const cachedUsage = { input_tokens: 25, cache_read_input_tokens: 90000, cache_creation_input_tokens: 500 };
const cachedStart = { ...start, message: { ...start.message, usage: { ...cachedUsage, output_tokens: 1 } } };
const cachedAnswer = [cachedStart, ...textAnswer.slice(1)];
for (const [format, make] of [["openai", chat], ["claude", claude]]) {
  add(`cached-stream-${format}`, format, make({ stream: true }), [sse(cachedAnswer)]);
  add(`cached-json-${format}`, format, make({ stream: false }), [jsonAnswer([textBlock], "end_turn", { ...cachedUsage, output_tokens: 6 })]);
}
{
  const whole = sse(textAnswer).chunks.map((chunk) => chunk.text).join("");
  add("split-chunks", "openai", chat({ stream: true }), [{ ...sse(textAnswer), chunks: [{ text: whole.slice(0, 400) }, { text: whole.slice(400) }] }]);
}
for (const [format, make] of [["openai", chat], ["claude", claude]]) {
  const expired = { type: "authentication_error", message: "OAuth token has expired" };
  add(`refresh-${format}`, format, make({ stream: true }), [refusal(401, expired), refreshed, sse(textAnswer)]);
  add(`login-refused-${format}`, format, make({ stream: true }), [refusal(401, expired), refusal(400, { type: "invalid_request_error", message: "refresh token invalid" })]);
  add(`usage-limit-${format}`, format, make({ stream: false }), [refusal(429, { type: "rate_limit_error", message: "This request would exceed your account's rate limit" })]);
  add(`bad-request-${format}`, format, make({ stream: true }), [refusal(400, { type: "invalid_request_error", message: "max_tokens: too large" })]);
  add(`overloaded-${format}`, format, make({ stream: true }), [sse(overloaded)]);
  add(`overloaded-json-${format}`, format, make({ stream: false }), [refusal(529, { type: "overloaded_error", message: "Overloaded" })]);
}

// ---------------------------------------------------------------- the original
const usageDb = `
export const appendRequestLog = async () => {};
export const saveRequestDetail = async () => {};
export const saveUsageStats = async () => {};
export const saveRequestUsage = async (row) => { globalThis.__E2E.push({ ev: "usage", tokens: row.tokens }); };
export const trackPendingRequest = () => ({ finish() {}, touch() {} });`;
const requestLogger = "export const createRequestLogger = async () => new Proxy({}, { get: (_, key) => key === 'then' ? undefined : () => {} });";
// Instrumentation (CCH_PROBE=1): the ORIGINAL module source with one line appended that writes
// the string it hashes, so no export or module-cycle is touched.
const cloakingSource = process.env.CCH_PROBE
  ? readFileSync(new URL("../../open-sse/utils/claudeCloaking.js", import.meta.url), "utf8").replace(
      "const cch = computeCch(JSON.stringify(result));",
      "const cch = computeCch(JSON.stringify(result)); (globalThis.__CCH_IN ??= []).push(JSON.stringify(result));")
  : "";
const swaps = process.env.CCH_PROBE
  ? { "src/lib/usageDb.js": usageDb, "open-sse/utils/requestLogger.js": requestLogger, "open-sse/utils/claudeCloaking.js": cloakingSource }
  : { "src/lib/usageDb.js": usageDb, "open-sse/utils/requestLogger.js": requestLogger };
const hooks = `const swaps = ${JSON.stringify(swaps)};
export async function load(url, context, next) {
  const key = Object.keys(swaps).find((file) => url.endsWith("/" + file));
  return key ? { format: "module", source: swaps[key], shortCircuit: true } : next(url, context);
}`;
register("./f2-loader.mjs", import.meta.url);
register(`data:text/javascript,${encodeURIComponent(hooks)}`);
const { F2, scriptedFetch } = await import("./f2-shared.mjs");
globalThis.fetch = scriptedFetch;
// The refresh and the stall watchdog wait on timers; a short one fires at once.
const realTimeout = globalThis.setTimeout;
// A short timer fires at once; a long one (a deadline) is unref'd so it never holds the loop
// open. A SHORT one must stay ref'd: if nothing else is pending, unref'ing it drains the event
// loop under a pending top-level await and Node exits 13 with no output.
globalThis.setTimeout = (fn, ms, ...args) => {
  const long = ms > 10_000;
  const timer = realTimeout(fn, long ? ms : 0, ...args);
  if (long) timer.unref?.();
  return timer;
};
// The original's own log lines would bury the verdicts; they go to stderr, the verdict to stdout.
const print = (text = "") => process.stdout.write(`${text}\n`);
console.log = () => {};
for (const level of ["info", "warn", "error"]) console[level] = () => {};
process.on("unhandledRejection", (error) => { say(`BROKEN unhandled rejection: ${error?.stack ?? error}`); process.exit(2); });
const { handleChatCore } = await import("../../open-sse/handlers/chatCore.js");
const { getExecutor } = await import("../../open-sse/executors/index.js");

async function runOriginal(test) {
  const rows = (globalThis.__E2E = []);
  F2.trace.length = 0;
  F2.upstream.splice(0, Infinity, ...structuredClone(test.upstream));
  const result = await handleChatCore({
    body: structuredClone(test.body),
    modelInfo: { provider: "claude", model: test.model },
    credentials: structuredClone(test.credentials),
    connectionId: test.connectionId,
    clientRawRequest: { endpoint: test.endpoint, body: structuredClone(test.body), headers: test.headers },
    rtkEnabled: true,
    userAgent: test.headers["user-agent"] ?? "",
    sourceFormatOverride: test.format === "openai" ? null : test.format,
    onCredentialsRefreshed: (credentials) => { rows.push({ ev: "refreshed", credentials: JSON.parse(JSON.stringify(credentials)) }); },
  });
  const body = await result.response.text();
  if (process.env.CCH_PROBE) {
    const hashed = globalThis.__CCH_IN.at(-1) ?? "";
    const wire = F2.trace.filter((row) => row.ev === "fetch" && row.method === "POST").at(-1)?.body ?? "";
    const restore = (s) => s.replace(/cch=[0-9a-f]{5};/, "cch=00000;");
    say(`CCH hashed len=${hashed.length} sent len=${wire.length} equal-after-restore=${restore(hashed) === restore(wire)}`);
    if (process.env.CCH_DUMP) { writeFileSync(process.env.CCH_DUMP + ".hashed.json", hashed); writeFileSync(process.env.CCH_DUMP + ".wire.json", wire); }
    if (restore(hashed) !== restore(wire)) {
      const [a, b] = [restore(hashed), restore(wire)];
      let i = 0; while (a[i] === b[i]) i++;
      say(`CCH diff at ${i}\n  hashed: ${JSON.stringify(a.slice(Math.max(0, i - 160), i + 160))}\n  sent:   ${JSON.stringify(b.slice(Math.max(0, i - 160), i + 160))}`);
    }
  }
  const sent = F2.trace.filter((row) => row.ev === "fetch").map(({ method, url, headers, body: text }) => ({ ev: "fetch", method, url, headers, body: text }));
  const answer = { ev: "answer", success: result.success !== false, status: result.response.status, type: result.response.headers.get("content-type"), error: result.error ?? null, resetsAtMs: result.resetsAtMs ?? null, body };
  return { id: test.id, sent, rows, answer, unused: F2.upstream.length };
}

// Ids and times are made at random on both sides: numbered by first appearance, or blanked.
function normalize(row) {
  const seen = new Map();
  const uuid = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}(\d{13})?/g;
  return JSON.stringify(row)
    .replace(uuid, (id) => { if (!seen.has(id)) seen.set(id, `<id ${seen.size + 1}>`); return seen.get(id); })
    .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "<time>")
    // The body is a JSON string inside the row, so the key appears as \"created\": (one backslash
    // before each quote). The earlier `\*"created"\*` never matched: 9 cases differed on the
    // clock alone.
    .replace(/(\\"created\\":)\d{10}/g, "$1<time>")
    .replace(/((?:chatcmpl|msg|resp|toolu|req)[-_])\d{13}/g, "$1<time>")
    // A failed answer has no upstream id: the message id is the clock alone.
    .replace(/(\*"id\*":\*")\d{13}(?=\*")/g, "$1<time>")
    // cch is a hash over the body, which holds the random session id: it is not comparable
    // across runs. It is verified separately (same input, same hash) by the harness's selftest.
    .replace(/cch=[0-9a-f]{5};/g, "cch=<cch>;");
}

const wanted = cases.filter((test) => !only || test.id === only);
const node = [];
for (const test of wanted) {
  try {
    node.push(normalize(await runOriginal(test)));
  } catch (error) {
    say(`BROKEN ${test.id}: ${error?.stack ?? error}`);
    process.exit(2);
  }
}

// ---------------------------------------------------------------- the port
const dir = mkdtempSync(path.join(process.env.TMPDIR || os.tmpdir(), "claude-e2e-"));
const [input, output] = [path.join(dir, "cases.json"), path.join(dir, "rust.jsonl")];
writeFileSync(input, JSON.stringify(wanted));
// Build the probe through the guarded runner, then run the BINARY: a bare `cargo run` once linked a
// probe built at 17:48 against four crates changed after it, and every verdict measured the stale
// binary. A build is a separate step so its output cannot be mistaken for a verdict.
const manifest = "rust/nr-chat-core/Cargo.toml";
const build = spawnSync("bash", ["rust/testkit/heavy.sh", "--ram-gb", "6", "--minutes", "8", "--label", "claude-probe", "cargo", "build", "--quiet", "--manifest-path", manifest, "--example", "claude_e2e_probe"], { cwd: root, encoding: "utf8" });
if (build.status !== 0) {
  say(`PROBE BUILD FAILED\n${build.stdout}${build.stderr}`);
  process.exit(1);
}
const target = process.env.CARGO_TARGET_DIR || path.join(root, "rust/target");
const probe = path.join(target, "debug/examples/claude_e2e_probe");
const stat = await import("node:fs").then((fs) => fs.statSync(probe));
say(`probe built ${stat.mtime.toISOString()}`);
const run = spawnSync(probe, [input, output], { cwd: root, encoding: "utf8" });
if (run.status !== 0) {
  say(run.stderr);
  process.exit(1);
}
const rustRows = readFileSync(output, "utf8").trimEnd().split("\n").map((line) => JSON.parse(line));
// cch: the port's checksum over its own signed body must equal the original's over the same string,
// and must be what it actually emitted. Any mismatch fails the run before the comparison below.
const { computeCch } = await import("../../open-sse/utils/claudeCloaking.js");
const cchBad = rustRows.filter((row) => row.cch).filter((row) => {
  const expected = computeCch(row.cch.placeholder);
  return expected !== row.cch.cch || expected !== row.cch.emitted;
});
for (const row of cchBad) print(`CCH MISMATCH ${row.id}: original=${computeCch(row.cch.placeholder)} port=${row.cch.cch} emitted=${row.cch.emitted}`);
if (cchBad.length) { print(`CLAUDE E2E FAIL cch ${cchBad.length} case(s) (${dir})`); process.exit(1); }
const cchCases = rustRows.filter((row) => row.cch).length;
const rust = rustRows.map((row) => { const { cch, ...rest } = row; return normalize(rest); });
if (selftest) rust[0] = rust[0].replace("hello", "jello"); // chat-text-stream: never an accepted case
writeFileSync(path.join(dir, "node.jsonl"), node.join("\n"));
writeFileSync(path.join(dir, "port.jsonl"), rust.join("\n"));

// Differences the port keeps ON PURPOSE, each with its reason. They are reported by name, never
// counted as passes: a case here must still differ, or the reason is stale and the entry goes.
const ACCEPTED = {
  "refresh-openai": "onCredentialsRefreshed also receives expiresAt/lastRefreshAt: the port's merge_refreshed_credentials stamps them where the original's credential manager does at persist time. Same answer, same usage.",
  "refresh-claude": "onCredentialsRefreshed also receives expiresAt/lastRefreshAt: the port's merge_refreshed_credentials stamps them where the original's credential manager does at persist time. Same answer, same usage.",
  "login-refused-openai": "The original's refreshWithRetry(…, 3) re-POSTs a REFUSED refresh token three times (chatCore.js:470). The port's shared refresh coordinator makes one network call and hands the retries its answer: a second POST with a consumed rotating token is the invalid_grant hazard chatCore.js:466-469 itself works around. Same 401 to the client.",
  "login-refused-claude": "The original's refreshWithRetry(…, 3) re-POSTs a REFUSED refresh token three times (chatCore.js:470). The port's shared refresh coordinator makes one network call and hands the retries its answer: a second POST with a consumed rotating token is the invalid_grant hazard chatCore.js:466-469 itself works around. Same 401 to the client.",
};
// The original hides the cached tokens from an OpenAI client (ADR-063). Undoing that one change in the
// port's row must give the original's row: nothing else may differ, and the change must be there.
const details = String.raw`,\"prompt_tokens_details\":{\"cached_tokens\":90000,\"cache_creation_tokens\":500}`;
const counts = (prompt) => String.raw`\"prompt_tokens\":${prompt},\"completion_tokens\":6,\"total_tokens\":${prompt + 6}`;
const CACHE_SHOWN = {
  "cached-stream-openai": [counts(92525) + details, counts(92525)],
  "cached-json-openai": [counts(92525) + details, counts(2025)],
};
let shown = 0;
wanted.forEach(({ id }, i) => {
  if (!(id in CACHE_SHOWN)) return;
  const [port, original] = CACHE_SHOWN[id];
  if (rust[i].split(port).length !== 2) { rust[i] = `NO CACHED TOKENS ${rust[i]}`; return; }
  rust[i] = rust[i].replace(port, original);
  if (rust[i] === node[i]) shown += 1;
});
const red = wanted.map((_, i) => i).filter((i) => node[i] !== rust[i]);
// An accepted case that no longer differs means the port drifted back or the original changed.
const stale = red.filter((i) => wanted[i].id in ACCEPTED).filter((i) => node[i] === rust[i]);
const accepted = red.filter((i) => wanted[i].id in ACCEPTED);
const failed = red.filter((i) => !(wanted[i].id in ACCEPTED));
if (selftest) {
  print(red.includes(0) ? "SELFTEST PASS: a changed answer is seen" : "SELFTEST FAIL");
  process.exit(red.includes(0) ? 0 : 1);
}
for (const i of failed) {
  const [a, b] = [node[i], rust[i] ?? ""];
  let at = 0;
  while (at < a.length && a[at] === b[at]) at++;
  const cut = (text) => text.slice(Math.max(0, at - 90), at + 150);
  print(`RED ${wanted[i].id} at ${at}\n  node: ${cut(a)}\n  rust: ${cut(b)}`);
}
for (const i of accepted) print(`ACCEPTED ${wanted[i].id}: ${ACCEPTED[wanted[i].id]}`);
for (const i of stale) print(`STALE ACCEPTED ${wanted[i].id}: it no longer differs, remove its entry`);
print(`cached tokens shown to an OpenAI client in ${shown} cases (ADR-063)`);
print(`cch verified on ${cchCases} signed bodies`);
print(`CLAUDE E2E ${failed.length || stale.length ? "FAIL" : "PASS"} passed ${wanted.length - red.length}/${wanted.length}, failed ${failed.length}, accepted ${accepted.length}, stale ${stale.length} (${dir})`);
process.exit(failed.length || stale.length ? 1 : 0);
