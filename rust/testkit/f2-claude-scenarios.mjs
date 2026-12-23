// Writes the multi-turn Claude scenarios of the F2 harness: one answer with signed thinking and a
// tool call, then the tool turn that replays it and is refused by the upstream.
// Usage: node rust/testkit/f2-claude-scenarios.mjs
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const model = "claude-sonnet-4-5";
const sse = [
  { type: "message_start", message: { model: "claude-sonnet-4-5-20250929" } },
  { type: "content_block_start", index: 0, content_block: { type: "thinking", thinking: "" } },
  { type: "content_block_delta", index: 0, delta: { type: "thinking_delta", thinking: "look at " } },
  { type: "content_block_delta", index: 0, delta: { type: "thinking_delta", thinking: "the file" } },
  { type: "content_block_delta", index: 0, delta: { type: "signature_delta", signature: "c2lnbmVk" } },
  { type: "content_block_start", index: 1, content_block: { type: "tool_use", id: "toolu_1", name: "read", input: {} } },
  { type: "content_block_delta", index: 1, delta: { type: "input_json_delta", partial_json: "{}" } },
  { type: "message_stop" },
].map((event) => `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`).join("");
const json = { "content-type": "application/json" };
const refusal = (message) => ({ status: 400, headers: json, body: JSON.stringify({ type: "error", error: { type: "invalid_request_error", message } }) });
const signature = "messages.1.content.0: Invalid `signature` in `thinking` block";
const answer = { status: 200, headers: { "content-type": "text/event-stream; charset=utf-8" }, body: sse };
const plain = { status: 200, headers: json, body: JSON.stringify({ model, content: [{ type: "text", text: "ok" }] }) };

const user = { role: "user", content: "read it" };
const toolTurn = [
  user,
  {
    role: "assistant",
    content: [
      { type: "thinking", thinking: "look at the file", signature: "c2lnbmVk" },
      { type: "tool_use", id: "toolu_1", name: "read", input: {} },
    ],
  },
  { role: "user", content: [{ type: "tool_result", tool_use_id: "toolu_1", content: "text" }] },
];
const call = (messages, stream, extra = {}) => ({
  model,
  body: { model, max_tokens: 16, stream, messages },
  stream,
  credentials: { apiKey: "sk-test-key", connectionId: "conn-test" },
  proxyOptions: null,
  ...extra,
});
const scenario = (name, calls, upstream) => ({
  name, exec: "registry", provider: "claude", calls, log: true, clockStart: 1700000000000, seed: 20261222, upstream,
});

const native = { clientTool: "claude" };
const scenarios = [
  // Stored, refused, resent once without the block; the next refusal finds nothing stored.
  scenario("claude-thinking-recovery",
    [call([user], true), call(toolTurn, false), call(toolTurn, false)],
    [answer, refusal(signature), plain, refusal(signature)]),
  // Claude Code replays its own thinking: nothing is stored, so the refusal reaches the client.
  scenario("claude-thinking-native-client",
    [call([user], true, native), call(toolTurn, false, native)],
    [answer, refusal(signature)]),
  // A 400 about something else is not ours to fix, and its body still reaches the client.
  scenario("claude-thinking-other-400",
    [call([user], true), call(toolTurn, false)],
    [answer, refusal("max_tokens: too large")]),
];
for (const item of scenarios) {
  const file = fileURLToPath(new URL(`./f2-scenarios/${item.name}.json`, import.meta.url));
  writeFileSync(file, `${JSON.stringify(item, null, 2)}\n`);
  console.log(`wrote ${item.name}`);
}
