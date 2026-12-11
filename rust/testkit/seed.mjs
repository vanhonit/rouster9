// Seed fake provider nodes and credentials through the running management API.
import { mkdir, writeFile } from "node:fs/promises";

const base = process.env.BASE_URL || "http://127.0.0.1:20231";
const password = process.env.INITIAL_PASSWORD || "TEST-PASSWORD-ONLY";

async function api(path, options = {}) {
  const response = await fetch(base + path, {
    ...options,
    headers: { "content-type": "application/json", ...(options.headers || {}) },
  });
  const text = await response.text();
  if (!response.ok) throw new Error(`${path} ${response.status}: ${text}`);
  return { body: JSON.parse(text), headers: response.headers };
}

const login = await api("/api/auth/login", {
  method: "POST",
  body: JSON.stringify({ password }),
});
const cookie = login.headers.get("set-cookie")?.split(";")[0] || "";
const auth = { cookie };
await api("/api/settings", {
  method: "PATCH",
  headers: auth,
  body: JSON.stringify({ requireApiKey: true }),
});
const openNode = await api("/api/provider-nodes", {
  method: "POST",
  headers: auth,
  body: JSON.stringify({
    name: "TEST Mock OpenAI",
    prefix: "mock",
    apiType: "chat",
    baseUrl: "http://127.0.0.1:20240/v1",
    type: "openai-compatible",
  }),
});
const openConnection = await api("/api/providers", {
  method: "POST",
  headers: auth,
  body: JSON.stringify({
    provider: openNode.body.node.id,
    name: "TEST Mock OpenAI Key",
    apiKey: "sk-test-FAKE-000000000000",
    defaultModel: "mock-model",
  }),
});
await api("/api/models/custom", {
  method: "POST",
  headers: auth,
  body: JSON.stringify({
    providerAlias: "mock",
    id: "mock-model",
    name: "TEST Mock Model",
  }),
});
let anthropic = null;
try {
  const node = await api("/api/provider-nodes", {
    method: "POST",
    headers: auth,
    body: JSON.stringify({
      name: "TEST Mock Anthropic",
      prefix: "mocka",
      baseUrl: "http://127.0.0.1:20240/v1",
      type: "anthropic-compatible",
    }),
  });
  anthropic = await api("/api/providers", {
    method: "POST",
    headers: auth,
    body: JSON.stringify({
      provider: node.body.node.id,
      name: "TEST Mock Anthropic Key",
      apiKey: "sk-test-FAKE-000000000000",
      defaultModel: "mock-model",
    }),
  });
} catch (error) {
  console.error(`anthropic seed skipped: ${error.message}`);
}
let gateway = null;
try {
  gateway = await api("/api/keys", {
    method: "POST",
    headers: auth,
    body: JSON.stringify({ name: "TEST Gateway Key" }),
  });
} catch (error) {
  console.error(`gateway key skipped: ${error.message}`);
}
const result = {
  baseUrl: base,
  openaiNodeId: openNode.body.node.id,
  openaiConnectionId: openConnection.body.connection.id,
  anthropicProviderId: anthropic?.body?.connection?.provider || null,
  modelId: "mock-model",
  modelName: "mock/mock-model",
  gatewayKey: gateway?.body?.key || null,
  fakeProviderKey: "sk-test-FAKE-000000000000",
};
const directory = process.env.SCRATCH_DIR || "/Users/honnguyen/Workspace/9router/rust/testkit/.scratch/run";
await mkdir(directory, { recursive: true });
await writeFile(`${directory}/seed.json`, JSON.stringify(result, null, 2));
console.log(JSON.stringify({ ...result, gatewayKey: gateway ? "REDACTED" : null }, null, 2));
