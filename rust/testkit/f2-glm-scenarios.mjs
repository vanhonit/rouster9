// Writes the GLM endpoint scenarios of the F2 harness: the request the executor sends once
// chatCore picked the endpoint (`credentials.runtimeTransport`, chatCore.js:93-114).
// Usage: node rust/testkit/f2-glm-scenarios.mjs
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import glm from "../../open-sse/providers/registry/glm.js";

const transport = (format) => glm.transports.find((item) => item.format === format);
const scenarios = [
  ["glm-openai-endpoint", "glm", transport("openai")],
  ["glm-claude-endpoint", "glm", transport("claude")],
  ["glm-cn-apikey", "glm-cn", undefined],
];
for (const [name, provider, runtimeTransport] of scenarios) {
  const scenario = {
    name, exec: "registry", provider,
    args: {
      model: "glm-5",
      body: { model: "glm-5", max_tokens: 16, stream: false, messages: [{ role: "user", content: "hi" }] },
      stream: false,
      credentials: { apiKey: "sk-test-key", ...(runtimeTransport ? { runtimeTransport } : {}) },
      proxyOptions: null,
    },
    log: true, clockStart: 1700000000000, seed: 20261222,
    upstream: [{ status: 200, headers: { "content-type": "application/json" }, body: "{\"choices\":[]}" }],
  };
  writeFileSync(fileURLToPath(new URL(`./f2-scenarios/${name}.json`, import.meta.url)), `${JSON.stringify(scenario, null, 2)}\n`);
  console.log(`wrote ${name}`);
}
