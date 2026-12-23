// Writes the multi-endpoint scenarios of the F3 harness: GLM (`glm`) picks its upstream endpoint by
// the client's wire format (chatCore.js:93-114); `glm-cn` has one endpoint and always translates.
// Usage: node rust/testkit/f3-glm-scenarios.mjs
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const json = { "content-type": "application/json" };
const openaiAnswer = {
  id: "chatcmpl-glm",
  choices: [{ index: 0, message: { role: "assistant", content: "hello" }, finish_reason: "stop" }],
  usage: { prompt_tokens: 3, completion_tokens: 2, total_tokens: 5 },
};
const claudeAnswer = {
  id: "msg_glm", type: "message", role: "assistant", model: "glm-5", stop_reason: "end_turn",
  content: [{ type: "text", text: "hello" }], usage: { input_tokens: 3, output_tokens: 2 },
};
const openaiBody = { model: "glm-5", messages: [{ role: "system", content: "be brief" }, { role: "user", content: "hi" }], stream: false };
const claudeBody = { model: "glm-5", max_tokens: 64, system: "be brief", messages: [{ role: "user", content: [{ type: "text", text: "hi" }] }], stream: false };
const toolAnswer = {
  id: "chatcmpl-tool", object: "chat.completion", created: 1699999999, model: "glm-5",
  choices: [{
    index: 0, finish_reason: "stop",
    message: { role: "assistant", content: null, reasoning_content: "think", tool_calls: [{ id: "call_1", type: "function", function: { name: "read", arguments: "{\"path\":\"a\"}" } }] },
  }],
  usage: { prompt_tokens: 3, completion_tokens: 2, total_tokens: 5 },
};

const scenarios = [
  ["glm-openai-client-tool", "glm", openaiBody, toolAnswer],
  ["glm-cn-claude-client-tool", "glm-cn", claudeBody, toolAnswer],
  ["glm-openai-client", "glm", openaiBody, openaiAnswer],
  ["glm-claude-client", "glm", claudeBody, claudeAnswer],
  ["glm-cn-openai-client", "glm-cn", openaiBody, openaiAnswer],
  ["glm-cn-claude-client", "glm-cn", claudeBody, openaiAnswer],
];
scenarios.forEach(([name, provider, body, answer], at) => {
  const scenario = {
    name, clockStart: 1700000100000 + at * 10000, seed: 40 + at, provider, model: "glm-5",
    call: { body, credentials: { accessToken: "<placeholder>", refreshToken: "<placeholder>", providerSpecificData: {} } },
    upstream: [{ status: 200, headers: json, body: JSON.stringify(answer) }],
  };
  writeFileSync(fileURLToPath(new URL(`./f3-scenarios/${name}.json`, import.meta.url)), `${JSON.stringify(scenario)}\n`);
  console.log(`wrote ${name}`);
});
