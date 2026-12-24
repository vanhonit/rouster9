// Writes the F3 scenarios for tools Codex groups in a namespace (openai-responses.js prepareTools).
// Streams are compared by xlate-stream-diff.mjs: the F3 harness does not run the transform.
// Usage: node rust/testkit/f3-namespace-scenarios.mjs
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

// `flattenName` without a collision: the provider answers with the alias it was sent.
const alias = (space, name) => {
  const hash = createHash("sha256").update(`${JSON.stringify([space, name])}:0`).digest("hex");
  return `ns_${name.replace(/[^a-zA-Z0-9_-]/g, "_").slice(0, 28)}_${hash.slice(0, 24)}`;
};
const parameters = { type: "object", properties: { message: { type: "string" } }, required: ["message"] };
const spawn = { type: "function", name: "spawn_agent", description: "Spawn an agent", parameters, strict: true };
const exec = { type: "custom", name: "exec", description: "Run", format: { type: "grammar", syntax: "lark", definition: "start: /.+/" } };
const group = (name, ...tools) => ({ type: "namespace", name, description: `${name} tools`, tools });
const agents = group("collaboration", spawn);
const functions = group("functions", exec);
const user = { type: "message", role: "user", content: [{ type: "input_text", text: "hi" }] };
const lite = { type: "additional_tools", role: "developer", tools: [functions] };
const SPAWN = alias("collaboration", "spawn_agent"), EXEC = alias("functions", "exec");

const spawnArgs = JSON.stringify({ message: "go" }), execArgs = JSON.stringify({ input: "text(1);" });
const usage = { prompt_tokens: 9, completion_tokens: 4, total_tokens: 13 };
const call = (id, name, args) => ({ id, type: "function", function: { name, arguments: args } });
const json = (value) => ({ status: 200, headers: { "content-type": "application/json" }, body: JSON.stringify(value) });
const chat = (...tool_calls) => json({ id: "chatcmpl-n", object: "chat.completion", created: 1699999999, model: "m", choices: [{ index: 0, finish_reason: "tool_calls", message: { role: "assistant", content: null, tool_calls } }], usage });
const message = (...content) => json({ id: "msg_n", type: "message", role: "assistant", model: "m", stop_reason: "tool_use", content, usage: { input_tokens: 9, output_tokens: 4 } });
const use = (id, name, input) => ({ type: "tool_use", id, name, input });
const sse = (deltas) => ({
  status: 200, headers: { "content-type": "text/event-stream" },
  chunks: [
    ...deltas.map((tool) => ({ id: "c1", model: "m", choices: [{ index: 0, delta: { tool_calls: [tool] } }] })),
    { id: "c1", model: "m", choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }], usage },
  ].map((data) => `data: ${JSON.stringify(data)}\n\n`).concat("data: [DONE]\n\n"),
});
const part = (index, id, name, args) => ({ index, ...(id ? { id, type: "function" } : {}), function: { ...(name ? { name } : {}), arguments: args } });
const whole = [part(0, "call_1", SPAWN, spawnArgs), part(1, "call_2", EXEC, execArgs)];
const pieces = [
  part(0, "call_1", SPAWN.slice(0, 9), ""), part(0, null, SPAWN.slice(9), ""), part(0, null, null, spawnArgs.slice(0, 5)), part(0, null, null, spawnArgs.slice(5)),
  part(1, "call_2", EXEC.slice(0, 5), ""), part(1, null, EXEC.slice(5), execArgs.slice(0, 7)), part(1, null, null, execArgs.slice(7)),
];

const both = { input: [lite, user], tools: [agents] };
const COMPAT = ["openai-compatible-test", "fixture-model"], OPENAI = ["openai", "gpt-4o"], CLAUDE = ["claude", "claude-3-5-sonnet-20241022"];
const history = [
  { type: "custom_tool_call", namespace: "functions", name: "exec", call_id: "old_1", input: "x" },
  { type: "custom_tool_call_output", call_id: "old_1", output: "ok" },
  { type: "function_call", namespace: "retired", name: "gone", call_id: "old_2", arguments: "{}" },
  { type: "function_call_output", call_id: "old_2", output: "ok" },
];
const conflict = { input: [lite, user], tools: [group("functions", { ...spawn, name: "exec" })] };
const odd = [group("a", { ...spawn, name: "read.file" }, { ...spawn, name: "漢字" }, null, { ...exec, name: " " }), group("b", { ...spawn, name: "read.file" }), { type: "web_search", name: "hosted" }, { ...spawn, name: "plain" }];

const scenarios = [
  ["json", COMPAT, both, [chat(call("call_1", SPAWN, spawnArgs), call("call_2", EXEC, execArgs))]],
  ["echoed-names", COMPAT, both, [chat(call("call_1", "functions.exec", execArgs), call("call_2", "exec", execArgs), call("call_3", "spawn_agent", spawnArgs), call("call_4", "collaboration.spawn_agent", spawnArgs))]],
  ["odd-tools", COMPAT, { input: [user], tools: odd }, [chat(call("call_1", alias("a", "漢字"), "{}"), call("call_2", alias("b", "read.file"), "{}"), call("call_3", "read.file", "{}"), call("call_4", "plain", "{}"))]],
  ["history", COMPAT, { ...both, input: [...history, lite, user] }, [chat(call("call_1", alias("retired", "gone"), "{}"))]],
  ["choice", COMPAT, { ...both, tool_choice: { type: "custom", namespace: "functions", name: "exec" } }, [chat(call("call_1", EXEC, execArgs))]],
  ["choice-missing", COMPAT, { ...both, tool_choice: { type: "function", namespace: "functions", name: "missing" } }, []],
  ["conflict", COMPAT, conflict, []],
  ["conflict-claude", CLAUDE, conflict, []],
  ["spoofed", COMPAT, { input: [user], tools: [spawn], _customToolNames: ["spawn_agent"], _toolNameMap: { size: 1 }, _namespaceToolMap: { size: 1 } }, [chat(call("call_1", "spawn_agent", spawnArgs))]],
  ["claude", CLAUDE, both, [message(use("toolu_1", SPAWN, { message: "go" }), use("toolu_2", EXEC, { input: "text(1);" }))]],
  ["forced", OPENAI, both, [sse(whole)]],
  ["forced-pieces", OPENAI, both, [sse(pieces)]],
];

for (const [index, [name, [provider, model], body, upstream]] of scenarios.entries()) {
  const scenario = {
    name: `namespace-${name}`, clockStart: 1700000400000 + index * 10000, seed: 101 + index, provider, model,
    call: { body: { model, stream: false, ...body }, credentials: { accessToken: "<placeholder>", refreshToken: "<placeholder>", providerSpecificData: {} } },
    upstream,
  };
  writeFileSync(fileURLToPath(new URL(`f3-scenarios/namespace-${name}.json`, import.meta.url)), `${JSON.stringify(scenario)}\n`);
}
console.log(`${scenarios.length} scenarios written`);
