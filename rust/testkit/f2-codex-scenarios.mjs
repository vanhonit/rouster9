// Writes the Codex scenarios of the F2 harness (`open-sse/executors/codex.js`).
// Request scenarios: one executor, one call per body shape; the `fetch` row holds the URL, the
// headers and the body sent. Bootstrap scenarios: how the start of a 200 stream is held.
// Usage: node rust/testkit/f2-codex-scenarios.mjs
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const SSE = { "content-type": "text/event-stream; charset=utf-8" };
const JSON_TYPE = { "content-type": "application/json" };
const frame = (event, data, eol = "\n") => `event: ${event}${eol}data: ${JSON.stringify(data)}${eol}${eol}`;
const typed = (type, extra = {}) => frame(type, { type, ...extra });
const text = (...parts) => parts.map((part) => (typeof part === "string" ? { text: part } : part));
const done = typed("response.completed", { response: { id: "resp_1", output: [] } });
const answer = { status: 200, headers: SSE, body: done };

const base = { exec: "registry", provider: "codex", log: true, clockStart: 1700000000000, seed: 20261222 };
const credentials = {
  accessToken: "test-access", connectionId: "conn-1", rawHeaders: { "x-session-id": "client-session" },
  providerSpecificData: { chatgptAccountId: "acct-1" },
};
const call = (body, extra = {}) => ({
  model: body.model ?? "gpt-5.6-sol", body, stream: true, credentials, proxyOptions: null, ...extra,
});
const msg = (role, value, extra = {}) => ({ type: "message", role, content: [{ type: "input_text", text: value }], ...extra });
const hi = [msg("user", "hi")];
const fn = (name, extra = {}) => ({ type: "function", name, parameters: { type: "object", properties: {} }, ...extra });
const plain = (extra) => call({ model: "gpt-5.6-sol", input: hi, ...extra });
const lite = (extra) => call({ model: "gpt-6-sol", input: hi, ...extra });

const requests = {
  "codex-request-input": [
    call({ model: "gpt-5.6-sol", input: "hello" }),
    call({ model: "gpt-5.6-sol", input: "   " }),
    call({ model: "gpt-5.6-sol", input: [] }),
    call({ model: "gpt-5.6-sol" }),
    call({ input: hi }, { model: "gpt-5.6-terra" }),
    call({ model: "gpt-5.6-sol", input: { odd: true } }),
    call({
      model: "gpt-5.6-sol",
      input: [
        msg("system", "s1"), { role: "system", content: "s2" }, { type: "other", role: "system" },
        "rs_1", "keep", null, 5, ["system"],
        { type: "item_reference", id: "x" },
        msg("assistant", "a", { id: "msg_1" }), { type: "function_call", id: "fc_1", call_id: "c", name: "f", arguments: "{}" },
        { type: "reasoning", id: "rs_2", summary: [] }, msg("user", "u", { id: "own_1" }),
      ].filter((item) => item !== null && item !== 5 && !Array.isArray(item)),
    }),
    plain({ instructions: "mine" }), plain({ instructions: "  " }),
    // Throws before the upstream call: `throws` only tells the writer below to script no answer.
    { ...plain({ instructions: 5 }), throws: true },
    // Fields the backend refuses are dropped and the order of the others stays.
    plain({
      temperature: 1, top_p: 1, frequency_penalty: 0, presence_penalty: 0, logprobs: true, top_logprobs: 2, n: 1,
      seed: 1, max_tokens: 5, max_completion_tokens: 5, max_output_tokens: 5, user: "u", prompt_cache_retention: "24h",
      metadata: { a: 1 }, stream_options: {}, safety_identifier: "s", previous_response_id: "resp_1", unknown: 1,
      text: { verbosity: "low" }, client_metadata: { a: "b" }, include: ["x"], prompt_cache_key: "pck",
      parallel_tool_calls: true, store: true, stream: false,
    }),
    plain({ service_tier: "fast" }), plain({ service_tier: "priority" }), plain({ service_tier: "flex" }), plain({ service_tier: "" }),
  ],
  "codex-request-effort": [
    ...["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra", "odd"].flatMap((effort) => [
      plain({ reasoning_effort: effort }), lite({ reasoning: { effort } }),
    ]),
    plain({ reasoning: { effort: "high", summary: "detailed" } }), plain({ reasoning: {} }), lite({ reasoning: {} }),
    plain({ reasoning: { effort: "none" } }), lite({}),
    ...["none", "minimal", "low", "medium", "high", "xhigh", "max"].map((e) => call({ model: `gpt-5.6-sol-${e}`, input: hi })),
    call({ model: "gpt-high-x-high", input: hi }),
    call({ model: "gpt-5.6-sol-high", input: hi, reasoning_effort: "low" }),
    ...["gpt-5.6-sol(high)", "gpt-6-sol(high)", "gpt-6-sol[1m]", "gpt-6-sol[1m](max)", "gpt-5.6-sol[1m]", "gpt-5.6-luna-review",
      "gpt-5.6-luna-review(high)", "codex-auto-review", "gpt-9-review", "gpt-9", "gpt-6.3-astra (low) "].map((model) => call({ model, input: hi })),
    call({ input: hi }, { model: "gpt-6-luna" }),
  ],
  "codex-request-tools": [
    plain({
      tools: [
        fn("a", { description: "d", strict: true, extra: 1 }),
        { type: "function", function: { name: " b ", description: "fd", parameters: { type: "object", properties: { x: { type: "string", pattern: "^(?!a)b$", uniqueItems: true } } }, strict: false } },
        { type: "function", name: "n".repeat(140) }, { type: "function", name: "😀".repeat(70) },
        { type: "function", name: " " }, { type: "function" }, null, "x", [], {}, { name: "untyped" },
        { type: "web_search" }, { type: "image_generation", size: "1" }, { type: "mcp", name: "named" }, { type: "bogus" },
        { type: "custom", name: "patch", format: { type: "grammar" } },
        { type: "namespace", name: "ns", tools: [fn("inner", { parameters: { type: "object", properties: { y: { type: "string", pattern: "\\p{L}" } } } }), null, { name: 5 }] },
        { type: "namespace", name: "empty" },
        { type: "function", name: "arr", parameters: [], description: "", function: { parameters: { type: "object" } } },
      ],
      tool_choice: { type: "function", name: "inner" },
    }),
    plain({ tools: [fn("a")], tool_choice: { type: "function", name: "missing" } }),
    plain({ tools: [fn("a")], tool_choice: { type: "function", name: " a " } }),
    plain({ tools: [fn("a")], tool_choice: { type: "function" } }),
    plain({ tools: [fn("a")], tool_choice: { type: "allowed_tools" } }),
    plain({ tools: [fn("a")], tool_choice: "required" }),
    plain({ tool_choice: { type: "function", name: "missing" } }),
    plain({ tools: { odd: 1 } }), plain({ tools: null }), plain({ tools: [] }),
    plain({ _autoCodexWebSearch: true }), plain({ _autoCodexWebSearch: true, tools: [{ type: "web_search" }] }), plain({ _autoCodexWebSearch: "yes" }),
  ],
  "codex-request-lite": [
    lite({ instructions: "mine", tools: [fn("a")], tool_choice: "required", parallel_tool_calls: true }),
    lite({ instructions: " " }), lite({ instructions: 5 }),
    lite({ input: "text" }),
    // A native Lite client: its prefix and its developer message ids stay.
    lite({
      input: [{ type: "additional_tools", role: "developer", tools: [fn("run")] }, msg("developer", "native", { id: "msg_native" }), msg("user", "u", { id: "msg_u" }), msg("developer", "x", { id: "rs_1" })],
      instructions: "", tools: null, parallel_tool_calls: false, reasoning: { effort: "high", context: "other" },
    }),
    // Hosted search cannot run on Lite: the tools move out of the prefix, without duplicates.
    lite({ tools: [{ type: "web_search" }, fn("a")] }),
    lite({ _autoCodexWebSearch: true }),
    lite({
      input: [{ type: "additional_tools", tools: [fn("a"), { type: "web_search" }, { type: "function", function: { name: "b" } }, null] }, ...hi],
      tools: [fn("a"), { type: "function", function: { name: "b", parameters: {} } }],
    }),
    lite({ input: [{ type: "additional_tools", tools: [{ type: "web_search" }] }] }),
    call({ model: "gpt-5.6-sol", input: [{ type: "additional_tools", tools: [{ type: "web_search" }] }, ...hi] }),
  ],
  // Which account and session a request names, and the compact flag from one call to the next.
  "codex-request-identity": [
    ...[
      { accessToken: "t", connectionId: "c", providerSpecificData: { workspaceId: "ws", chatgptAccountId: "acct", accountId: "old" } },
      { accessToken: "t", connectionId: "c", providerSpecificData: { chatgptAccountId: "acct", accountId: "old" } },
      { accessToken: "t", connectionId: "c", providerSpecificData: { accountId: "old" } },
      { accessToken: "t", connectionId: "c", providerSpecificData: { workspaceId: 5, chatgptAccountId: "acct" } },
      { accessToken: "t", connectionId: "c" }, { accessToken: "t", connectionId: "d" }, { accessToken: "t", connectionId: "c" },
      { apiKey: "k", connectionId: "c", rawHeaders: { "x-claude-code-session-id": "s-1" } },
    ].map((creds) => call({ model: "gpt-5.6-sol", input: hi }, { credentials: creds })),
    call({ model: "gpt-5.6-sol", input: hi, prompt_cache_key: "body-key" }, { credentials: { accessToken: "t", connectionId: "c" } }),
    call({ model: "gpt-5.6-sol", input: hi, metadata: { user_id: "user_a_account__session_0a-1" } }, { credentials: { accessToken: "t" } }),
    call({ model: "gpt-5.6-sol", input: hi }, { stream: false }),
    call({ model: "gpt-5.6-sol", input: hi }, { providerOverrides: { headers: { originator: "mine", "ChatGPT-Account-ID": "mine" } } }),
    call({ model: "gpt-5.6-sol", input: hi, _compact: true }), call({ model: "gpt-5.6-sol", input: hi, _compact: true }), call({ model: "gpt-5.6-sol", input: hi }),
  ],
  "codex-request-images": [
    call({
      model: "gpt-5.6-sol",
      input: [
        { type: "message", role: "user", content: [
          { type: "image_url", image_url: "data:image/png;base64,AA==" }, { type: "image_url", image_url: { url: "data:image/png;base64,AB==", detail: "low" } },
          { type: "image_url", image_url: {} }, { type: "image_url" }, { type: "input_text", text: "t" },
        ] },
        { type: "message", role: "user", content: "text" },
      ],
    }),
  ],
};

const created = typed("response.created", { response: { id: "resp_1" } });
const progress = typed("response.in_progress", { response: { id: "resp_1" } });
const metadata = typed("response.metadata", { metadata: {} });
const beat = ": keep-alive\n\n";
const alive = typed("keepalive");
const delta = typed("response.output_text.delta", { delta: "Hi 😀" });
const failure = (type, code, message) => typed("error", { error: { type, code, message } });
const overload = failure("service_unavailable_error", "server_is_overloaded", "Our servers are currently overloaded.");
const capacity = failure("server_error", "x", "Selected model is at capacity. Please try a different model.");
const limited = failure("rate_limit_error", "rate_limit_exceeded", "Rate limit reached");
const invalid = failure("invalid_request_error", "invalid_value", "Invalid input.");
const failed = (error) => typed("response.failed", { response: { error } });

const stream = (...parts) => ({ status: 200, headers: SSE, chunks: text(...parts) });
const smile = Buffer.from(delta);
const cut = smile.indexOf(Buffer.from("😀")) + 2;
const raw = (bytes) => ({ b64: bytes.toString("base64") });
const accounts = (n) => call({ model: "gpt-5.6-sol", input: hi }, { credentials: { ...credentials, availableAccountCount: n } });
const many = accounts(3);
const one = accounts(1);
const json = { ...many, clientRequestedStreaming: false, stream: true };

const bootstraps = {
  // Committed: the client gets every byte, in order.
  "codex-stream-commit": [
    [many, stream(created, progress, delta, done)],
    [many, stream(created + progress + delta + done)],
    [many, stream(beat, created, alive, metadata, delta, done)],
    [many, stream(...created.match(/.{1,7}/gs), delta, done)],
    [many, stream(raw(smile.subarray(0, cut)), raw(smile.subarray(cut)), done)],
    [many, stream(created.replaceAll("\n", "\r\n"), delta.replaceAll("\n", "\r\n"))],
    [many, stream("event: response.created\r", "\ndata: {\"type\":\"response.created\"}\r\n\r", "\n", delta)],
    [many, stream(created, invalid, done)], [many, stream(created, failed({ code: "context_length_exceeded", message: "long" }))],
    [many, stream(created, "data: not json\n\n", overload)], [many, stream(created, "data: null\n\n", overload)], [many, stream("data:\n\ndata: [DONE]\n\n")],
    [many, stream(created)], [many, stream()], [many, stream(created, delta, overload)],
    [many, stream(created, delta, { error: "socket closed" })],
    [many, { status: 200, headers: {}, chunks: text(created, delta) }],
    [many, { status: 200, headers: JSON_TYPE, chunks: text('{"id":"resp_1",', '"output":[]}') }],
    [many, { status: 200, headers: JSON_TYPE, chunks: text('{"error":"server_is_overloaded"}') }, { status: 200, headers: JSON_TYPE, chunks: text("{}") }],
    [many, { status: 200, headers: JSON_TYPE, chunks: text('{"message":"Selected Model Is At Capacity"}') }],
    [many, { status: 400, headers: JSON_TYPE, body: '{"error":{"message":"server_is_overloaded"}}' }],
    [many, { status: 204, headers: {} }],
  ],
  // Several accounts: an overload before any output is a 503, so the caller changes account.
  "codex-stream-failover": [
    [many, stream(created, progress, overload)], [many, stream(created + progress + overload)], [many, stream(created, metadata, capacity)],
    [many, stream(created, limited)], [many, stream(created, failed({ code: "server_is_overloaded", message: "Overloaded" }))],
    [many, stream(created, failed({ code: "SERVER_IS_OVERLOADED" }))], [many, stream(created, failed(null))], [many, stream(created, failed("model_at_capacity now"))],
    [many, stream(created, typed("error", { message: "model_at_capacity" }))], [many, stream('data: {"error":{"message":"selected model is at capacity"}}\n\n')],
    [many, stream(created, overload.trimEnd())], [many, stream(overload.replaceAll("\n", "\r"), delta)],
    [accounts("4"), stream(overload)], [call({ model: "gpt-5.6-sol", input: hi }), stream(overload)],
  ],
  // The window that holds the stream: 16 handshakes, or four minutes of heartbeats.
  "codex-stream-window": [
    [many, stream(...Array(16).fill(progress), overload)], [many, stream(...Array(17).fill(progress), overload)],
    [many, stream(created, ...Array(40).fill(beat), ...Array(40).fill(alive), overload)],
    [many, stream(created, { text: beat, advanceMs: 239000 }, overload)], [many, stream(created, { text: beat, advanceMs: 241000 }, overload)],
    [many, stream(created, `: ${"x".repeat(262200)}\n\n`, overload)],
  ],
  // One account: the overload is retried on it, then given up; a capacity answer is not retried.
  "codex-stream-single": [
    [one, stream(created, overload), stream(created, overload), stream(created, delta)],
    [one, stream(overload), stream(overload), stream(overload), stream(overload)],
    [one, stream(created, limited), stream(delta)], [one, stream(capacity)], [accounts(0), stream(overload), stream(delta)],
  ],
  // The client wants JSON: a stalled read ends in a 504 after the idle timeout.
  "codex-stream-json-client": [
    [json, stream(created, delta, done)], [json, stream(created, { stall: true })], [json, stream(created, overload)],
    [json, { status: 200, headers: JSON_TYPE, chunks: text('{"id":"resp_1"}') }],
  ],
};

const write = (name, value) => {
  const file = fileURLToPath(new URL(`./f2-scenarios/${name}.json`, import.meta.url));
  writeFileSync(file, `${JSON.stringify({ name, ...base, ...value }, null, 1)}\n`);
  console.log(`wrote ${name}: ${value.calls.length} calls`);
};
for (const [name, calls] of Object.entries(requests)) write(name, { calls, upstream: calls.filter((c) => !c.throws).map(() => answer) });
for (const [name, turns] of Object.entries(bootstraps)) {
  write(name, { calls: turns.map(([args]) => args), upstream: turns.flatMap(([, ...steps]) => steps) });
}
write("codex-stream-retry-config", {
  configPatch: { retry: { 503: 1 } }, calls: [one], upstream: [stream(overload), stream(overload)],
});
