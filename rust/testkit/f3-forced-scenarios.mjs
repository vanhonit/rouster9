// Writes the forced-streaming scenarios of the F3 harness: the provider always streams, the
// client wants JSON (sseToJsonHandler.js).
// Usage: node rust/testkit/f3-forced-scenarios.mjs
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const events = (list) => list.map((data) => `event: ${data.type}\ndata: ${JSON.stringify(data)}\n\n`);
const chat = (list) => [...list.map((data) => `data: ${JSON.stringify(data)}\n\n`), "data: [DONE]\n\n"];
const chunk = (delta, finish_reason = null, extra = {}) => ({ id: "chatcmpl-9", created: 1699999999, model: "up", choices: [{ index: 0, delta, finish_reason }], ...extra });
const text = (value) => ({ type: "message", role: "assistant", content: [{ type: "output_text", text: value }] });
const created = { type: "response.created", response: { id: "resp_9", created_at: 1699999999 } };
const completed = { type: "response.completed", response: { id: "resp_9", usage: { input_tokens: 7, output_tokens: 3, total_tokens: 10, input_tokens_details: { cached_tokens: 5 } } } };
const call = { type: "function_call", call_id: "call_1", name: "read", arguments: "{\"path\":\"a\"}" };
const done = (output_index, item) => ({ type: "response.output_item.done", output_index, item });

const openai = { messages: [{ role: "user", content: "hi" }], stream: false };
const claude = { max_tokens: 64, system: "be brief", messages: [{ role: "user", content: [{ type: "text", text: "hi" }] }], stream: false };
const unset = { messages: [{ role: "user", content: "hi" }] };
const usage = { prompt_tokens: 7, completion_tokens: 3, total_tokens: 10, prompt_tokens_details: { cached_tokens: 5 } };
const toolDelta = (args, extra = {}) => ({ tool_calls: [{ index: 0, ...extra, function: { arguments: args, ...(extra.id ? { name: "read" } : {}) } }] });

const codexText = events([created, done(0, text("")), done(2, text("hello")), completed]);
const codexTool = events([created, done(0, call), completed]);
const chatText = chat([chunk({ role: "assistant", reasoning_content: "think" }), chunk({ content: "hel" }), chunk({ content: "lo" }, "stop"), chunk({}, null, { usage })]);
const chatTool = chat([chunk(toolDelta("{\"pa", { id: "call_1" })), chunk(toolDelta("th\":1}"), "tool_calls", { usage })]);

const scenarios = [
  ["forced-codex-text", "codex", "gpt-6-astra", openai, codexText],
  ["forced-codex-tool", "codex", "gpt-6-astra", openai, codexTool],
  ["forced-codex-claude-client", "codex", "gpt-6-astra", claude, codexText],
  ["forced-codex-claude-tool", "codex", "gpt-6-astra", claude, codexTool],
  ["forced-codex-failed", "codex", "gpt-6-astra", openai, events([created, { type: "response.failed", response: {} }])],
  ["forced-openai-text", "openai", "gpt-4o", openai, chatText],
  ["forced-openai-unset", "openai", "gpt-4o", unset, chatText],
  ["forced-openai-tool", "openai", "gpt-4o", openai, chatTool],
  ["forced-openai-claude-client", "openai", "gpt-4o", claude, chatText],
  ["forced-openai-error", "openai", "gpt-4o", openai, chat([{ error: { status: 429, message: "slow down" } }])],
  ["forced-openai-empty", "openai", "gpt-4o", openai, ["data: [DONE]\n\n"]],
];
scenarios.forEach(([name, provider, model, body, chunks], at) => {
  const scenario = {
    name, clockStart: 1700000200000 + at * 10000, seed: 60 + at, provider, model,
    call: { body: { model, ...body }, credentials: { accessToken: "<placeholder>", refreshToken: "<placeholder>", providerSpecificData: {} } },
    upstream: [{ status: 200, headers: { "content-type": "text/event-stream" }, chunks }],
  };
  writeFileSync(fileURLToPath(new URL(`./f3-scenarios/${name}.json`, import.meta.url)), `${JSON.stringify(scenario)}\n`);
  console.log(`wrote ${name}`);
});
