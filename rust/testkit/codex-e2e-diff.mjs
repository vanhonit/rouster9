// A whole Codex chat, the original against the port: chatCore with the REAL Codex executor and the
// real token refresh, over scripted answers of OpenAI. Compared: every request OpenAI would receive
// (URL, headers, body), the client's answer, the saved token counts and the refreshed credentials.
// Every token here is fake and nothing reaches the network.
// Usage: node --no-warnings rust/testkit/codex-e2e-diff.mjs [case-id] [--selftest]
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { register } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
const selftest = process.argv.includes("--selftest");
const only = process.argv.slice(2).find((arg) => !arg.startsWith("--"));

// ---------------------------------------------------------------- the cases
const event = (type, data = {}) => ({ text: `event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n` });
const usage = { input_tokens: 70, output_tokens: 30, total_tokens: 100, input_tokens_details: { cached_tokens: 50 }, output_tokens_details: { reasoning_tokens: 8 } };
const created = event("response.created", { response: { id: "resp_1", created_at: 1699999999, model: "gpt-6-astra", status: "in_progress" } });
const completed = event("response.completed", { response: { id: "resp_1", status: "completed", usage } });
const message = { type: "message", id: "msg_1", role: "assistant", content: [{ type: "output_text", text: "hello world" }] };
const textAnswer = [
  created,
  event("response.output_item.added", { output_index: 0, item: { type: "message", id: "msg_1", role: "assistant", content: [] } }),
  event("response.output_text.delta", { output_index: 0, item_id: "msg_1", delta: "hello " }),
  event("response.output_text.delta", { output_index: 0, item_id: "msg_1", delta: "world" }),
  event("response.output_text.done", { output_index: 0, item_id: "msg_1", text: "hello world" }),
  event("response.output_item.done", { output_index: 0, item: message }),
  completed,
];
const call = { type: "function_call", id: "fc_1", call_id: "call_1", name: "read_file", arguments: "{\"path\":\"a.txt\"}" };
const toolAnswer = [
  created,
  event("response.output_item.added", { output_index: 0, item: { ...call, arguments: "" } }),
  event("response.function_call_arguments.delta", { output_index: 0, item_id: "fc_1", delta: "{\"path\":" }),
  event("response.function_call_arguments.delta", { output_index: 0, item_id: "fc_1", delta: "\"a.txt\"}" }),
  event("response.function_call_arguments.done", { output_index: 0, item_id: "fc_1", arguments: call.arguments }),
  event("response.output_item.done", { output_index: 0, item: call }),
  completed,
];
const reasoning = { type: "reasoning", id: "rs_1", summary: [{ type: "summary_text", text: "think" }], encrypted_content: "opaque" };
const reasoningAnswer = [
  created,
  event("response.output_item.added", { output_index: 0, item: { type: "reasoning", id: "rs_1", summary: [] } }),
  event("response.reasoning_summary_text.delta", { output_index: 0, item_id: "rs_1", summary_index: 0, delta: "think" }),
  event("response.output_item.done", { output_index: 0, item: reasoning }),
  ...textAnswer.slice(1).map((chunk) => ({ text: chunk.text.replaceAll("\"output_index\":0", "\"output_index\":1") })),
];
const failed = [created, event("response.failed", { response: { id: "resp_1", status: "failed", error: { code: "context_length_exceeded", message: "too long" } } })];
const overloaded = [created, event("error", { error: { type: "service_unavailable_error", code: "server_is_overloaded", message: "busy" } })];

const sse = (chunks) => ({ status: 200, headers: { "content-type": "text/event-stream" }, chunks });
const refusal = (status, body) => ({ status, headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
const refreshed = { status: 200, headers: { "content-type": "application/json" }, body: JSON.stringify({ access_token: "new-at", refresh_token: "new-rt", id_token: "new-id", expires_in: 3600 }) };

const user = (content) => ({ role: "user", content });
const chatTools = [{ type: "function", function: { name: "read_file", description: "Reads", parameters: { type: "object", properties: { path: { type: "string" } } } } }];
const claudeTools = [{ name: "read_file", description: "Reads", input_schema: { type: "object", properties: { path: { type: "string" } } } }];
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
const chatHistory = [
  { role: "system", content: "Be short." }, user("read a.txt"),
  { role: "assistant", content: null, tool_calls: [{ id: "call_1", type: "function", function: { name: "read_file", arguments: "{\"path\":\"a.txt\"}" } }] },
  { role: "tool", tool_call_id: "call_1", content: "alpha" }, user("and now?"),
];
const claudeHistory = [
  user("read a.txt"),
  { role: "assistant", content: [{ type: "text", text: "Reading." }, { type: "tool_use", id: "toolu_1", name: "read_file", input: { path: "a.txt" } }] },
  { role: "user", content: [{ type: "tool_result", tool_use_id: "toolu_1", content: "alpha" }, { type: "text", text: "and now?" }] },
];

const chat = (extra = {}) => ({ messages: [user("hi")], ...extra });
const claude = (extra = {}) => ({ max_tokens: 500, messages: [user("hi")], ...extra });
const CLAUDE_CODE = { "user-agent": "claude-cli/2.1.0 (external, cli)", "x-app": "cli" };
// The request shapes, each run for both client formats, as a stream and as JSON.
const shapes = [
  ["text", chat(), claude(), textAnswer],
  ["tools", chat({ messages: chatHistory, tools: chatTools }), claude({ system: "Be short.", messages: claudeHistory, tools: claudeTools }), toolAnswer],
  ["reasoning", chat({ reasoning_effort: "high" }), claude({ thinking: { type: "enabled", budget_tokens: 8000 } }), reasoningAnswer],
  ["failed", chat(), claude(), failed],
];
const cases = [];
const add = (id, format, body, upstream, extra = {}) => {
  const { model = "gpt-6-astra", headers = {}, credentials = {} } = extra;
  const endpoint = { claude: "/v1/messages", "openai-responses": "/v1/responses" }[format] ?? "/v1/chat/completions";
  cases.push({ id, format, endpoint, model, body: { model: `codex/${model}`, ...body }, headers: { "content-type": "application/json", ...headers }, connectionId: `conn-${id}`, credentials: { accessToken: "fake-at", refreshToken: `fake-rt-${id}`, idToken: "fake-id", connectionId: `conn-${id}`, connectionName: "test", providerSpecificData: { chatgptAccountId: "acct-1" }, ...credentials }, upstream });
};
for (const [name, openaiBody, claudeBody, answer] of shapes) {
  for (const stream of [true, false]) {
    const way = stream ? "stream" : "json";
    add(`chat-${name}-${way}`, "openai", { ...openaiBody, stream }, [sse(answer)]);
    add(`claude-${name}-${way}`, "claude", { ...claudeBody, stream }, [sse(answer)]);
  }
}
const lite = { model: "gpt-6.3-astra" };
add("lite-chat-tools", "openai", { ...shapes[1][1], stream: true }, [sse(toolAnswer)], lite);
add("lite-claude-tools", "claude", { ...shapes[1][2], stream: true }, [sse(toolAnswer)], lite);
// "persistent" is a level of GPT-6.3 Astra only; anywhere else the original drops it.
for (const model of ["gpt-6.3-astra", "gpt-6.2-sol", "gpt-6-astra"]) {
  add(`persistent-chat-${model}`, "openai", chat({ stream: true, reasoning_effort: "persistent" }), [sse(textAnswer)], { model });
  add(`persistent-claude-${model}`, "claude", claude({ stream: true, output_config: { effort: "persistent" } }), [sse(textAnswer)], { model });
  add(`persistent-suffix-${model}`, "openai", chat({ stream: true }), [sse(textAnswer)], { model: `${model}(persistent)` });
  add(`persistent-suffix-asked-${model}`, "openai", chat({ stream: true, reasoning_effort: "high" }), [sse(textAnswer)], { model: `${model}(persistent)` });
  add(`persistent-responses-${model}`, "openai-responses", { input: [user("hi")], stream: true, reasoning: { effort: "persistent" } }, [sse(textAnswer)], { model });
}
add("extended-context", "openai", chat({ stream: true }), [sse(textAnswer)], { model: "gpt-6-astra[1m]" });
add("review-model", "openai", chat({ stream: true }), [sse(textAnswer)], { model: "gpt-5.6-sol-review" });
add("unknown-model", "openai", chat({ stream: true }), [sse(textAnswer)], { model: "gpt-next" });
add("stream-unset", "openai", chat(), [sse(textAnswer)]);
add("claude-code", "claude", { ...shapes[1][2], stream: true, metadata: { user_id: "user_abc_account__session_0a1b2c3d-1111-2222-3333-444455556666" } }, [sse(toolAnswer)], { headers: CLAUDE_CODE });
add("chat-image", "openai", chat({ stream: true, messages: [user([{ type: "text", text: "see" }, { type: "image_url", image_url: { url: `data:image/png;base64,${PNG}` } }])] }), [sse(textAnswer)]);
add("claude-image", "claude", claude({ stream: true, messages: [user([{ type: "text", text: "see" }, { type: "image", source: { type: "base64", media_type: "image/png", data: PNG } }])] }), [sse(textAnswer)]);
{
  const web = "https://pictures.example";
  const linked = (url, detail) => ({ type: "image_url", image_url: { url, ...(detail && { detail }) } });
  const claudeLinked = (url) => ({ type: "image", source: { type: "url", url } });
  const see = { type: "text", text: "see" };
  const addLinked = (name, format, content, extra) => {
    const make = { openai: chat, claude }[format];
    add(`linked-${name}`, format, make({ stream: true, messages: [user(content)] }), [sse(textAnswer)], extra);
  };
  addLinked("chat", "openai", [see, linked(`${web}/a-ok.png`)]);
  addLinked("chat-detail", "openai", [see, linked(`${web}/a-ok.png`, "low")]);
  addLinked("chat-failed", "openai", [see, linked(`${web}/missing.png`, "high")]);
  addLinked("chat-text-address", "openai", [see, { type: "image_url", image_url: `${web}/a-ok.png` }]);
  addLinked("chat-other-scheme", "openai", [see, linked("ftp://pictures.example/a.png")]);
  addLinked("chat-mixed", "openai", [linked(`${web}/1-ok.png`), linked(`data:image/png;base64,${PNG}`), linked(`${web}/gone.png`), see, linked(`${web}/2-ok.png`)]);
  addLinked("claude", "claude", [see, claudeLinked(`${web}/a-ok.png`)]);
  addLinked("claude-failed", "claude", [see, claudeLinked(`${web}/missing.png`)]);
  addLinked("claude-code", "claude", [see, claudeLinked(`${web}/a-ok.png`)], { headers: CLAUDE_CODE });
  add("linked-two-messages", "openai", chat({ stream: true, messages: [user([linked(`${web}/1-ok.png`)]), { role: "assistant", content: "a cat" }, user([see, linked(`${web}/2-ok.png`)])] }), [sse(textAnswer)]);
  for (const image_url of [`${web}/a-ok.png`, `${web}/missing.png`]) {
    const content = [{ type: "input_text", text: "see" }, { type: "input_image", image_url, detail: "low" }];
    add(`linked-responses-${image_url.includes("ok") ? "ok" : "failed"}`, "openai-responses", { input: [user(content)], stream: true }, [sse(textAnswer)]);
  }
  // One block without its array, which some clients send.
  const single = (id, content) => add(id, "claude", claude({ stream: true, messages: [user("hi"), { role: "assistant", content: { type: "text", text: "hello" } }, user(content)] }), [sse(textAnswer)]);
  single("single-block-text", see);
  single("single-block-image", { type: "image", source: { type: "base64", media_type: "image/png", data: PNG } });
  single("single-block-tool-result", { type: "tool_result", tool_use_id: "toolu_1", content: "alpha" });
  add("single-block-system", "claude", claude({ stream: true, messages: [user("hi"), { role: "system", content: { type: "text", text: "Be kind." } }] }), [sse(textAnswer)]);
  // Only a chat-style part inside a Responses request is downloaded; every shape above goes out as a link.
  const addRaw = (name, contents, extra) => add(`downloaded-${name}`, "openai-responses", { input: contents.map(user), stream: true }, [sse(textAnswer)], extra);
  const say = { type: "input_text", text: "see" };
  addRaw("one", [[say, linked(`${web}/a-ok.png`)]]);
  addRaw("detail", [[say, linked(`${web}/a-ok.png`, "low")]]);
  addRaw("failed", [[say, linked(`${web}/missing.png`, "high")]]);
  addRaw("text-address", [[say, { type: "image_url", image_url: `${web}/a-ok.png` }]]);
  addRaw("other-scheme", [[say, linked("ftp://pictures.example/a.png")]]);
  addRaw("mixed", [[linked(`${web}/1-ok.png`), linked(`data:image/png;base64,${PNG}`), linked(`${web}/gone.png`), say, linked(`${web}/2-ok.png`)]]);
  addRaw("two-messages", [[linked(`${web}/1-ok.png`)], [say, linked(`${web}/2-ok.png`)]]);
  addRaw("cli", [[say, linked(`${web}/a-ok.png`)]], { headers: { "user-agent": "codex-cli/1.0" } });
}
add("chat-tool-choice", "openai", chat({ stream: true, tools: chatTools, tool_choice: { type: "function", function: { name: "read_file" } }, max_tokens: 50, temperature: 0.5 }), [sse(toolAnswer)]);
add("client-session-header", "openai", chat({ stream: true }), [sse(textAnswer)], { headers: { "x-session-id": "client-session" } });
add("split-chunks", "openai", chat({ stream: true }), [sse([{ text: textAnswer.map((c) => c.text).join("").slice(0, 333) }, { text: textAnswer.map((c) => c.text).join("").slice(333) }])]);
for (const [format, make] of [["openai", chat], ["claude", claude]]) {
  add(`refresh-${format}`, format, make({ stream: true }), [refusal(401, { detail: "expired" }), refreshed, sse(textAnswer)]);
  add(`login-refused-${format}`, format, make({ stream: true }), [refusal(401, { detail: "expired" }), refusal(400, { error: "invalid_grant" })]);
  add(`usage-limit-${format}`, format, make({ stream: false }), [refusal(429, { error: { type: "usage_limit_reached", message: "limit", resets_at: 4102444800 } })]);
  add(`bad-request-${format}`, format, make({ stream: true }), [refusal(400, { detail: "bad input" })]);
  add(`overloaded-${format}`, format, make({ stream: true }), [sse(overloaded)]);
}

// The Codex CLI and other Responses clients: `/v1/responses`.
const said = (text) => ({ type: "message", role: "user", content: [{ type: "input_text", text }] });
const responses = (extra = {}) => ({ instructions: "Be short.", input: [said("hi")], store: false, ...extra });
const CODEX_CLI = { "user-agent": "codex_cli_rs/0.130.0 (Mac OS 26.0; arm64) iTerm", originator: "codex_cli_rs", session_id: "0a1b2c3d-1111-4222-8333-444455556666" };
const responsesTools = [
  { type: "function", name: "read_file", description: "Reads", strict: false, parameters: { type: "object", properties: { path: { type: "string" } } } },
  { type: "custom", name: "apply_patch", description: "Edits", format: { type: "grammar", syntax: "lark", definition: "start: /.+/" } },
  { type: "web_search" },
];
const responsesHistory = [
  { type: "message", role: "developer", content: [{ type: "input_text", text: "rules" }] }, said("read a.txt"),
  { type: "reasoning", id: "rs_0", summary: [], encrypted_content: "opaque" }, call,
  { type: "function_call_output", call_id: "call_1", output: "alpha" }, said("and now?"),
];
const customCall = { type: "custom_tool_call", id: "ctc_1", call_id: "call_2", name: "apply_patch", input: "*** Begin Patch" };
const customAnswer = [created, event("response.output_item.added", { output_index: 0, item: { ...customCall, input: "" } }), event("response.custom_tool_call_input.delta", { output_index: 0, item_id: "ctc_1", delta: customCall.input }), event("response.output_item.done", { output_index: 0, item: customCall }), completed];
const cli = { headers: CODEX_CLI };
for (const stream of [true, false]) {
  const way = stream ? "stream" : "json";
  const addR = (name, body, answer, extra) => add(`responses-${name}-${way}`, "openai-responses", { ...responses(body), stream }, answer, extra);
  addR("text", {}, [sse(textAnswer)]);
  addR("string-input", { input: "hi" }, [sse(textAnswer)]);
  addR("cli-text", { prompt_cache_key: "0a1b2c3d-1111-4222-8333-444455556666", include: ["reasoning.encrypted_content"], reasoning: { effort: "high", summary: "auto" }, parallel_tool_calls: true, tool_choice: "auto", text: { verbosity: "low" } }, [sse(reasoningAnswer)], cli);
  for (const model of ["gpt-6.3-astra", "gpt-6.2-sol", "gpt-6-astra"]) {
    for (const level of ["high", "max", "persistent", "nonsense"]) {
      addR(`cli-suffix-${level}-${model}`, { reasoning: { effort: "low", summary: "auto" } }, [sse(textAnswer)], { ...cli, model: `${model}(${level})` });
      addR(`cli-suffix-bare-${level}-${model}`, { reasoning_effort: "low" }, [sse(textAnswer)], { ...cli, model: `${model}(${level})` });
      add(`chat-suffix-${level}-${model}-${way}`, "openai", chat({ stream }), [sse(textAnswer)], { model: `${model}(${level})` });
    }
  }
  addR("cli-tools", { input: responsesHistory, tools: responsesTools }, [sse(toolAnswer)], cli);
  addR("cli-custom-tool", { tools: responsesTools }, [sse(customAnswer)], cli);
  addR("cli-lite-tools", { input: responsesHistory, tools: responsesTools }, [sse(toolAnswer)], { ...lite, ...cli });
  addR("failed", {}, [sse(failed)], cli);
  addR("cut", {}, [sse(textAnswer.slice(0, 4))], cli);
  addR("compact", { _compact: true }, [sse(textAnswer)], cli);
}
for (const agent of ["codex-cli/1.0", "factory-droid/2"]) {
  const passed = { headers: { ...CODEX_CLI, "user-agent": agent } };
  add(`responses-${agent.split("/")[0]}`, "openai-responses", { ...responses(), stream: true }, [sse(toolAnswer)], passed);
  add(`responses-${agent.split("/")[0]}-cut`, "openai-responses", { ...responses(), stream: true }, [sse(textAnswer.slice(0, 4))], passed);
}
add("responses-stream-unset", "openai-responses", responses(), [sse(textAnswer)], cli);
{
  const addR = (name, answer) => add(`responses-${name}`, "openai-responses", { ...responses(), stream: true }, answer, cli);
  addR("refresh", [refusal(401, { detail: "expired" }), refreshed, sse(textAnswer)]);
  addR("login-refused", [refusal(401, { detail: "expired" }), refusal(400, { error: "invalid_grant" })]);
  addR("usage-limit", [refusal(429, { error: { type: "usage_limit_reached", message: "limit", resets_at: 4102444800 } })]);
  addR("bad-request", [refusal(400, { detail: "bad input" })]);
  addR("overloaded", [sse(overloaded)]);
}

// ---------------------------------------------------------------- the original
const usageDb = `
export const appendRequestLog = async () => {};
export const saveRequestDetail = async () => {};
export const saveUsageStats = async () => {};
export const saveRequestUsage = async (row) => { globalThis.__E2E.push({ ev: "usage", tokens: row.tokens }); };
export const trackPendingRequest = () => ({ finish() {}, touch() {} });`;
const requestLogger = "export const createRequestLogger = async () => new Proxy({}, { get: (_, key) => key === 'then' ? undefined : () => {} });";
const swaps = { "src/lib/usageDb.js": usageDb, "open-sse/utils/requestLogger.js": requestLogger };
// Linked images: the original's guard stays out of this run (it needs DNS); app/src/remote_image.rs
// has its own tests. An address that ends in ok.png is an image, any other one fails.
globalThis.__IMAGE = (url, { timeoutMs } = {}) => {
  F2.trace.push({ ev: "image", url, timeoutMs });
  return url.endsWith("ok.png") ? { url: `data:image/png;base64,${PNG}`, mimeType: "image/png" } : null;
};
const hooks = `const swaps = ${JSON.stringify(swaps)};
export async function load(url, context, next) {
  if (url.endsWith("/open-sse/translator/concerns/image.js")) {
    const { source } = await next(url, context);
    const name = "export async function fetchImageAsBase64(";
    const text = Buffer.from(source).toString("utf8");
    if (!text.includes(name)) throw new Error("codex-e2e: fetchImageAsBase64 moved");
    const scripted = "export const fetchImageAsBase64 = async (url, options) => globalThis.__IMAGE(url, options);";
    return { format: "module", source: text.replace(name, "async function guardedFetch(") + scripted, shortCircuit: true };
  }
  const key = Object.keys(swaps).find((file) => url.endsWith("/" + file));
  return key ? { format: "module", source: swaps[key], shortCircuit: true } : next(url, context);
}`;
register("./f2-loader.mjs", import.meta.url);
register(`data:text/javascript,${encodeURIComponent(hooks)}`);
const { F2, scriptedFetch } = await import("./f2-shared.mjs");
globalThis.fetch = scriptedFetch;
// The refresh and the stall watchdog wait on timers; a short one fires at once.
const realTimeout = globalThis.setTimeout;
globalThis.setTimeout = (fn, ms, ...args) => {
  const timer = realTimeout(fn, ms > 10_000 ? ms : 0, ...args);
  timer.unref?.();
  return timer;
};
for (const level of ["log", "info", "warn", "error"]) console[level] = level === "log" ? console.log : () => {};
const print = console.log.bind(console);
console.log = () => {};
const { handleChatCore } = await import("../../open-sse/handlers/chatCore.js");
const { getExecutor } = await import("../../open-sse/executors/index.js");

async function runOriginal(test) {
  const rows = (globalThis.__E2E = []);
  F2.trace.length = 0;
  // The original's one executor keeps the compact flag for the NEXT request; the port does not.
  getExecutor("codex")._isCompact = false;
  F2.upstream.splice(0, Infinity, ...structuredClone(test.upstream));
  const result = await handleChatCore({
    body: structuredClone(test.body),
    modelInfo: { provider: "codex", model: test.model },
    credentials: structuredClone(test.credentials),
    connectionId: test.connectionId,
    clientRawRequest: { endpoint: test.endpoint, body: structuredClone(test.body), headers: test.headers },
    rtkEnabled: true,
    userAgent: test.headers["user-agent"] ?? "",
    sourceFormatOverride: test.format === "openai" ? null : test.format,
    onCredentialsRefreshed: (credentials) => { rows.push({ ev: "refreshed", credentials: JSON.parse(JSON.stringify(credentials)) }); },
  });
  const body = await result.response.text();
  const sent = F2.trace.filter((row) => row.ev === "fetch" || row.ev === "image").map((row) => (row.ev === "image" ? row : { ev: "fetch", method: row.method, url: row.url, headers: row.headers, body: row.body }));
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
    .replace(/(\\*"created\\*":)\d{10}/g, "$1<time>")
    .replace(/((?:chatcmpl|msg|resp)[-_])\d{13}/g, "$1<time>")
    // A failed answer has no upstream id: the message id is the clock alone.
    .replace(/(\\*"id\\*":\\*")\d{13}(?=\\*")/g, "$1<time>");
}

const wanted = cases.filter((test) => !only || test.id === only);
const node = [];
for (const test of wanted) node.push(normalize(await runOriginal(test)));

// ---------------------------------------------------------------- the port
const dir = mkdtempSync(path.join(process.env.TMPDIR || os.tmpdir(), "codex-e2e-"));
const [input, output] = [path.join(dir, "cases.json"), path.join(dir, "rust.jsonl")];
writeFileSync(input, JSON.stringify(wanted));
const args = ["run", "--quiet", "--manifest-path", "rust/nr-chat-core/Cargo.toml", "--example", "codex_e2e_probe", "--", input, output];
const run = spawnSync("cargo", args, { cwd: root, encoding: "utf8" });
if (run.status !== 0) {
  print(run.stderr);
  process.exit(1);
}
const rust = readFileSync(output, "utf8").trimEnd().split("\n").map((line) => normalize(JSON.parse(line)));
if (selftest) rust[0] = rust[0].replace("hello", "jello");
writeFileSync(path.join(dir, "node.jsonl"), node.join("\n"));
writeFileSync(path.join(dir, "port.jsonl"), rust.join("\n"));

// The original drops an image that a Claude client links to; the port sends the link (ADR-060,
// nr-chat-core/src/linked_images.rs). Accepted only when that image is the whole difference.
const ACCEPTED = new Set(["linked-claude", "linked-claude-failed", "linked-claude-code"]);
function withoutLinks(line) {
  const row = JSON.parse(line);
  let links = 0;
  for (const request of row.sent ?? []) {
    if (request.ev !== "fetch") continue;
    const body = JSON.parse(request.body);
    for (const item of body.input ?? []) {
      if (!Array.isArray(item.content)) continue;
      const kept = item.content.filter((part) => !(part.type === "input_image" && part.image_url.startsWith("https://pictures.example/")));
      links += item.content.length - kept.length;
      item.content = kept;
    }
    request.body = JSON.stringify(body);
  }
  return links === 1 ? JSON.stringify(row) : null;
}
const isAccepted = (i) => ACCEPTED.has(wanted[i].id) && withoutLinks(rust[i]) === node[i];
const different = wanted.map((_, i) => i).filter((i) => node[i] !== rust[i]);
const accepted = different.filter(isAccepted);
// An accepted case that is equal again means the fix is gone.
const red = wanted.map((_, i) => i).filter((i) => (ACCEPTED.has(wanted[i].id) || different.includes(i)) && !accepted.includes(i));
if (selftest) {
  print(red.includes(0) ? "SELFTEST PASS: a changed answer is seen" : "SELFTEST FAIL");
  process.exit(red.includes(0) ? 0 : 1);
}
for (const i of red) {
  const [a, b] = [node[i], rust[i] ?? ""];
  let at = 0;
  while (at < a.length && a[at] === b[at]) at++;
  const cut = (text) => text.slice(Math.max(0, at - 90), at + 130);
  print(`RED ${wanted[i].id} at ${at}\n  node: ${cut(a)}\n  rust: ${cut(b)}`);
}
print(`CODEX E2E ${red.length ? "FAIL" : "PASS"} ${wanted.length - red.length}/${wanted.length}, ${accepted.length} of them with the accepted image link (${dir})`);
process.exit(red.length ? 1 : 0);
