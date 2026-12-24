// The dashboard's API: the original route handlers against the standalone Rust server over HTTP.
// Both sides start from copies of one database, so ids and times are the same. Every credential is
// generated for this run and no provider is contacted.
// Usage (from rust/testkit, after `cargo build` in rust/app):
//   node --no-warnings --import ./b1-loader-register.mjs dashboard-diff.mjs [--selftest]
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, statSync, writeFileSync } from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const scratch = mkdtempSync(path.join(os.tmpdir(), "dashboard-diff-"));
const selftest = process.argv.includes("--selftest");
const port = 20448;
const base = `http://127.0.0.1:${port}`;
const secret = () => randomBytes(24).toString("hex");
const password = secret();
const shared = { API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(), JWT_SECRET: secret(), INITIAL_PASSWORD: password };
const dataDir = (name) => {
  const dir = path.join(scratch, name);
  mkdirSync(path.join(dir, "db"), { recursive: true });
  writeFileSync(path.join(dir, "machine-id"), "dashboard-diff-machine", { mode: 0o600 });
  return dir;
};
const [nodeDir, rustDir] = [dataDir("node"), dataDir("rust")];
const peer = secret();
Object.assign(process.env, shared, { HOME: scratch, DATA_DIR: nodeDir, NINEROUTER_PEER_TOKEN: peer });
const realFetch = globalThis.fetch;
const load = (file) => import(pathToFileURL(path.join(root, file)).href);
const print = (text) => process.stdout.write(`${text}\n`);
for (const name of ["log", "warn", "error"]) console[name] = () => {};

const names = ["settings", "provider-nodes", "models", "models/alias", "models/custom", "models/disabled", "models/availability", "pricing",
  "proxy-pools", "usage/stats", "usage/keys", "usage/chart", "usage/logs", "usage/request-logs", "usage/request-details", "usage/providers", "providers/[id]",
  "providers", "providers/[id]/test", "providers/[id]/models", "providers/validate", "providers/test-batch", "provider-nodes/[id]", "provider-nodes/validate", "settings/database", "usage/history", "providers/suggested-models"];
const routes = {};
for (const name of names) routes[name] = await load(`src/app/api/${name}/route.js`);
const lib = await load("src/lib/db/index.js");
const { getAdapter } = await load("src/lib/db/driver.js");

let passed = 0;
let chats = 0;
let failed = 0;
function check(name, node, rust) {
  if (selftest && passed === 3 && failed === 0) rust = `${rust} `;
  if (node === rust) { passed += 1; return; }
  failed += 1;
  let at = 0;
  while (node[at] === rust[at]) at += 1;
  const cut = (text) => text.slice(Math.max(0, at - 80), at + 160);
  print(`RED ${name}\n  Node: ${cut(node)}\n  Rust: ${cut(rust)}`);
}

// ---- a custom provider on this machine: the key says which status it answers
const live = http.createServer((request, answer) => {
  if (!request.url.endsWith("/models")) chats += 1;
  const [, status = "200", chat = status] = /^Bearer fake-secret-(\d+)?(?:-(\d+))?/.exec(request.headers.authorization) ?? [];
  request.resume().on("end", () => {
    const listing = request.url.endsWith("/models");
    answer.writeHead(Number(listing ? status : chat), { "content-type": "application/json" });
    answer.end(JSON.stringify({ data: [{ id: "gpt-6-x", owned_by: "me" }, { id: "org/claude-opus-5", name: "O", contextLength: 7, isVL: false }, { object: "no id" }] }));
  });
}).listen(0, "127.0.0.1");
await new Promise((done) => live.once("listening", done));
const liveUrl = `http://127.0.0.1:${live.address().port}/v1`;
const own = "openai-compatible-chat-live";

let server;
try {
  // ---- one database, then a copy of it
  const later = new Date(Date.now() + 3_600_000).toISOString();
  const connection = (provider, name, more) => lib.createProviderConnection({ provider, authType: "apikey", name, apiKey: `fake-secret-${name}`, isActive: true, testStatus: "active", ...more });
  const glm = await connection("glm", "main", { providerSpecificData: { connectionProxyEnabled: false, proxyPoolId: "pool-x" } });
  const plain = await connection("deepseek", "plain");
  const oauth = await lib.createProviderConnection({ provider: "codex", authType: "oauth", email: "a@example.invalid", accessToken: "fake-secret-access", refreshToken: "fake-secret-refresh", idToken: "fake-secret-id", isActive: true, testStatus: "unavailable", lastError: "down" });
  await lib.updateProviderConnection(glm.id, { "modelLock_glm-5.4": later, modelLock_old: "2020-01-01T00:00:00.000Z", modelLock___all: later });
  await lib.createProviderNode({ id: "openai-compatible-chat-fake", type: "openai-compatible", prefix: "fake", apiType: "chat", baseUrl: "http://127.0.0.1:9/v1", name: "Fake é" });
  await lib.createProviderNode({ id: own, type: "openai-compatible", prefix: "live", apiType: "chat", baseUrl: liveUrl, name: "Live" });
  const ownData = { prefix: "live", apiType: "chat", baseUrl: `${liveUrl}/`, nodeName: "Live" };
  const good = await connection(own, "200", { providerSpecificData: ownData });
  const denied = await connection(own, "401", { providerSpecificData: ownData });
  const noBase = await connection(own, "no-base", { providerSpecificData: { prefix: "live" } });
  await lib.createProxyPool({ name: "pool", proxyUrl: "http://127.0.0.1:9", noProxy: "", isActive: true, strictProxy: false, type: "http" });
  await lib.createProxyPool({ name: "off", proxyUrl: "http://127.0.0.1:8", noProxy: "", isActive: false, strictProxy: false, type: "http" });
  await lib.setModelAlias("fast", "glm/glm-5.4");
  await lib.addCustomModel({ providerAlias: "glm", id: "own", type: "llm", name: "Own" });
  await lib.addCustomModel({ providerAlias: "glm", id: "own2", type: "llm", name: "Own 2" });
  await lib.addCustomModel({ providerAlias: "ocg", id: "my-claude-haiku", type: "llm", name: "Mine", caps: { vision: false, reasoning: true } });
  await lib.addCustomModel({ providerAlias: "cx", id: "gpt-6-luna", type: "llm", name: "Shadow" });
  await lib.addCustomModel({ providerAlias: "openai", id: "voice", type: "tts" });
  await lib.addCustomModel({ providerAlias: "openai-compatible-chat-fake", id: "org/gpt-6-x", type: "llm" });
  await lib.setModelAlias("cx/gpt-6-luna", "luna");
  await lib.disableModels("cx", ["gpt-6-sol"]);
  await lib.disableModels("glm", ["a", "b", "glm-5.4"]);
  const team = await lib.createApiKey("Team", "machine-1");
  const idle = await lib.createApiKey("Idle", "machine-2");
  for (let i = 0; i < 12; i += 1) {
    const timestamp = new Date(Date.now() - i * 7 * 3_600_000).toISOString();
    await lib.saveRequestUsage({ provider: i % 2 ? "glm" : "codex", model: i % 3 ? "glm-5.4" : "gpt-6-luna", connectionId: i % 2 ? glm.id : oauth.id, timestamp, status: "ok", endpoint: "/v1/messages", apiKey: i % 4 ? null : team.key, tokens: { prompt_tokens: 100 + i, completion_tokens: 10 + i } });
  }
  await lib.updateSettings({ enableObservability: true });
  const used = ["codex", "glm", "openai-compatible-chat-fake", "cx", "own-thing"];
  for (let i = 0; i < 5; i += 1) {
    await lib.saveRequestDetail({ id: `detail-${i}`, provider: used[i], model: "m", connectionId: glm.id, timestamp: new Date(Date.now() - i * 60_000).toISOString(), status: i ? "success" : "error", latency: { ttft: 1, total: 2 }, tokens: { prompt_tokens: 1, completion_tokens: 1 }, request: { messages: "fake-secret-chat" }, response: { content: "fake-secret-answer" } });
  }
  await new Promise((done) => setTimeout(done, 6000));
  const db = await getAdapter();
  const copy = path.join(rustDir, "db/data.sqlite").replaceAll("'", "''");
  db.exec(`VACUUM INTO '${copy}'`);
  check("seeded rows", "6 12 5", ["providerConnections", "usageHistory", "requestDetails"].map((table) => db.get(`SELECT count(*) AS n FROM ${table}`).n).join(" "));

  const env = { PATH: process.env.PATH, ...shared, HOME: scratch, NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off", NODE_ENV: "production", DATA_DIR: rustDir, HOST: "127.0.0.1", PORT: String(port) };
  if (process.env.TZ) env.TZ = process.env.TZ;
  server = spawn(path.join(root, "rust/app/target/debug/record-launcher"), [], { env, stdio: "ignore" });
  for (let i = 0; i < 80; i += 1) {
    if (await realFetch(`${base}/api/health`).then((answer) => answer.ok, () => false)) break;
    await new Promise((done) => setTimeout(done, 250));
  }
  const login = await realFetch(`${base}/api/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ password }) });
  if (!login.ok) throw new Error(`login ${login.status}`);
  const cookie = login.headers.get("set-cookie").split(";")[0];

  const callNode = async (method, url, body) => {
    const name = url.split("?")[0].slice("/api/".length);
    const [, group, id, rest = ""] = routes[name] ? [] : /^(providers|provider-nodes)\/([^/]+)(\/.+)?$/.exec(name);
    const answer = await routes[id ? `${group}/[id]${rest}` : name][method](new Request(`http://localhost${url}`, { method, body, headers: { "x-9r-real-ip": "127.0.0.1", "x-9r-peer-token": peer } }), { params: Promise.resolve({ id }) });
    return `${answer.status} ${await answer.text()}`;
  };
  const callRust = async (method, url, body) => {
    const answer = await realFetch(base + url, { method, body, headers: { cookie } });
    return `${answer.status} ${await answer.text()}`;
  };
  const known = new Set((await lib.getProviderConnections()).map((row) => `"id":"${row.id}"`));
  const normal = (text) => text.replace(/"(updatedAt|createdAt|testedAt|lastErrorAt)":"[^"]+Z"/g, '"$1":"T"').replace(/(\\?")(updatedAt|createdAt|lastErrorAt)\\?":\\?"[^"]+Z\\?"/g, "$1$2:T").replace(/\$2[aby]\$10\$[./A-Za-z0-9]{53}/g, "HASH").replace(/"latencyMs":\d+/g, '"latencyMs":0').replace(/"id":"[0-9a-f-]{36}"/g, (id) => (known.has(id) ? id : '"id":"NEW"'));
  const get = (...urls) => urls.map((url) => ["GET", url]);
  const send = (method, url, ...bodies) => bodies.map((body) => [method, url, body]);
  const one = `/api/providers/${glm.id}`;
  const steps = [
    ...get("/api/models", "/api/settings", "/api/provider-nodes", "/api/models/alias", "/api/models/custom", "/api/models/disabled", "/api/models/disabled?providerAlias=glm",
      "/api/models/disabled?providerAlias=none", "/api/models/availability", "/api/pricing", "/api/proxy-pools", "/api/proxy-pools?isActive=true", "/api/proxy-pools?isActive=false&includeUsage=true",
      one, `/api/providers/${plain.id}`, `/api/providers/${oauth.id}`, "/api/providers/none"),
    ...["", "?period=today", "?period=24h", "?period=7d", "?period=30d", "?period=60d", "?period=all", "?period=1y", "?period="].flatMap((query) => get(`/api/usage/stats${query}`, `/api/usage/chart${query}`)),
    ...get("/api/usage/history", "/api/providers/suggested-models", "/api/providers/suggested-models?url=http://127.0.0.1:9/", "/api/providers/suggested-models?url=http://127.0.0.1:9/&type=openai"),
    ...["", "&period=today", "&period=24h", "&period=30d", "&period=60d", "&period=all", "&period=1y", "&period=", "&keyId=x"]
      .flatMap((more) => [team.id, idle.id, "none", "", "%20"].flatMap((id) => get(`/api/usage/keys?keyId=${id}${more}`, `/api/usage/stats?keyId=${id}${more}`))),
    ...get("/api/usage/keys", "/api/usage/keys?period=all", "/api/usage/keys?period=1y"),
    ...get("/api/usage/logs", "/api/usage/request-logs", "/api/usage/providers"),
    ...["", "?page=2&pageSize=2", "?page=0", "?pageSize=0", "?pageSize=101", "?page=x&pageSize=3abc", "?provider=glm", "?status=error", "?model=none", `?connectionId=${glm.id}`, "?startDate=2020-01-01&endDate=2021-01-01"].flatMap((query) => get(`/api/usage/request-details${query}`)),
    ...send("PATCH", "/api/settings", { comboStrategy: "round-robin" }, { comboStickyRoundRobinLimit: 2, comboStrategies: { team: { fallbackStrategy: "round-robin" } } }, { providerStrategies: { glm: { fallbackStrategy: "round-robin" } } }, { fallbackStrategy: "round-robin", stickyRoundRobinLimit: 5 }, { quotaVisibility: { a: false } }, { requireApiKey: false }, {}),
    ...get("/api/settings"),
    ...send("PUT", "/api/models", { model: "cx/gpt-6.2-sol", alias: "sol" }, { model: "a/b", alias: "sol" }, { model: "cx/gpt-6.2-sol", alias: "sol" }, { model: "a" }, "{bad", "null"),
    ...get("/api/models"),
    ...send("PUT", "/api/models/alias", { model: "glm/x", alias: "é" }, { model: "a" }, {}, "{bad", "null"),
    ["DELETE", "/api/models/alias?alias=fast"], ["DELETE", "/api/models/alias?alias=none"], ["DELETE", "/api/models/alias"], ...get("/api/models/alias"),
    ["DELETE", "/api/models/custom?providerAlias=glm&id=own"], ["DELETE", "/api/models/custom?id=own"], ...get("/api/models/custom"),
    ...send("POST", "/api/models/disabled", { providerAlias: "ds", ids: ["x", "x", "y"] }, { providerAlias: "ds" }, { ids: [] }, "{bad"),
    ["DELETE", "/api/models/disabled?providerAlias=glm&id=a"], ["DELETE", "/api/models/disabled?providerAlias=ds"], ["DELETE", "/api/models/disabled"], ...get("/api/models/disabled"),
    ...send("PATCH", "/api/pricing", { glm: { "glm-5.4": { input: 1.5, output: 2 } } }, { glm: 5 }, { glm: { x: null } }, { glm: { x: { bad: 1 } } }, { glm: { x: { input: -1 } } }, { glm: { x: { input: "1" } } }, 5, "null", "{bad"),
    ["DELETE", "/api/pricing?provider=glm&model=glm-5.4"], ["DELETE", "/api/pricing?provider=glm"], ["DELETE", "/api/pricing"],
    ...send("POST", "/api/models/availability", { action: "clearCooldown", provider: "glm", model: "glm-5.4" }, { action: "x", provider: "glm", model: "y" }, {}, "{bad"), ...get("/api/models/availability"),
    ...send("PUT", one, { isActive: false }, { name: "renamed", priority: 2 }, { apiKey: "fake-secret-new" }, { connectionProxyEnabled: false, connectionProxyUrl: "" }, { proxyPoolId: null }, { defaultModel: "x", globalPriority: 3 }, { testStatus: "active", lastError: null, lastErrorAt: null }, {}, "{bad", "null"),
    ...send("PUT", `/api/providers/${plain.id}`, { isActive: false }), ...send("PUT", `/api/providers/${oauth.id}`, { apiKey: "fake-secret-ignored", isActive: true }), ...send("PUT", "/api/providers/none", { name: "x" }),
    ...get(one, `/api/providers/${plain.id}`),
    // custom models and providers, account tests
    ...send("POST", "/api/models/custom", { providerAlias: "live", id: "a" }, { providerAlias: "live", id: "a" }, { providerAlias: "live", id: "b", name: "B", caps: { reasoning: true, vision: false, x: true }, upstreamModelId: " up " }, { providerAlias: "live", id: "c", type: "stt", transport: " gemini-live " }, { providerAlias: "live", id: "d", caps: { vision: "yes" }, transport: "gemini-live", upstreamModelId: "a\nb" }, { id: "x" }, {}, "{bad", "null"),
    ...get("/api/models/custom", "/api/models"),
    ...[good, denied, noBase].flatMap((row) => [["POST", `/api/providers/${row.id}/test`], ["GET", `/api/providers/${row.id}`], ["GET", `/api/providers/${row.id}/models`]]),
    ["POST", "/api/providers/none/test"], ["GET", "/api/providers/none/models"],
    ...send("POST", "/api/providers/test-batch", { mode: "compatible" }, { mode: "provider", providerId: own }, { mode: "provider", providerId: "none" }, { mode: "provider" }, { mode: "x" }, {}, "{bad", "null"),
    ...send("POST", "/api/providers/validate", { provider: own, apiKey: "fake-secret-200" }, { provider: own, apiKey: "fake-secret-404" }, { provider: "openai-compatible-chat-none", apiKey: "x" }, { provider: "glm" }, { apiKey: "x" }, "{bad", "null"),
    ...send("POST", "/api/provider-nodes/validate", ...["200", "401", "404", "500", "418", "404-200", "404-400", "404-401", "500-404", "500-500", "404-418"].flatMap((key) => [{}, { modelId: "m" }].map((more) => ({ baseUrl: liveUrl, apiKey: `fake-secret-${key}`, ...more }))), { baseUrl: "x", apiKey: "k" }, { baseUrl: liveUrl }, {}),
    ...send("PUT", `/api/provider-nodes/${own}`, { name: " Moved ", prefix: " mv ", apiType: "chat", baseUrl: ` ${liveUrl} ` }, { prefix: "a", apiType: "chat", baseUrl: liveUrl }, { name: "a", apiType: "chat", baseUrl: liveUrl }, { name: "a", prefix: "b", baseUrl: liveUrl }, { name: "a", prefix: "b", apiType: "chat" }, "{bad"),
    ...send("PUT", "/api/provider-nodes/none", { name: "a" }),
    ...get("/api/provider-nodes", `/api/providers/${good.id}`),
    ...send("POST", "/api/providers", { provider: own, apiKey: "fake-secret-added", name: "added" }, { provider: own, apiKey: "fake-secret-added" }, { provider: "openai-compatible-chat-none", apiKey: "k", name: "x" }),
    ["DELETE", "/api/provider-nodes/openai-compatible-chat-fake"], ["DELETE", "/api/provider-nodes/none"], ...get("/api/provider-nodes"),
  ];
  for (const [method, url, body] of steps) {
    const text = body === undefined || typeof body === "string" ? body : JSON.stringify(body);
    const [node, rust] = [normal(await callNode(method, url, text)), normal(await callRust(method, url, text))];
    check(`${method} ${url} ${text ?? ""}`.slice(0, 160), node, rust);
    if (rust.includes("fake-secret")) check(`${method} ${url} leaks nothing`, "clean", "a secret is in the answer");
  }

  // ---- a new custom provider gets its own id, so it is checked on the Rust side alone, then used
  const created = JSON.parse((await callRust("POST", "/api/provider-nodes", JSON.stringify({ name: " New ", prefix: " nw ", apiType: "chat", baseUrl: liveUrl }))).slice(4)).node;
  check("new provider", `true New nw chat ${liveUrl}`, [/^openai-compatible-chat-[0-9a-f-]{36}$/.test(created.id), created.name, created.prefix, created.apiType, created.baseUrl].join(" "));
  check("model test names the failure", "false", String(JSON.parse((await callRust("POST", "/api/models/test", JSON.stringify({ model: "nw/m" }))).slice(4)).ok));
  // ---- every model of an account, on an account of its own: a chat changes the saved row
  const added = JSON.parse((await callRust("POST", "/api/providers", JSON.stringify({ provider: created.id, apiKey: "fake-secret-200", name: "batch" }))).slice(4)).connection;
  const chatsBefore = chats;
  const batch = await callRust("POST", `/api/providers/${added.id}/test-models`);
  const tested = JSON.parse(batch.slice(4)).results ?? [];
  const silent = "Provider returned no completion choices for this model";
  check("batch model test: every listed model in order", "200 gpt-6-x org/claude-opus-5", [batch.slice(0, 3), ...tested.map((row) => row.modelId)].join(" "));
  check("batch model test: names the failure of each", `${silent}|${silent}`, tested.map((row) => row.error).join("|"));
  check("batch model test: one chat for each model", "2", String(chats - chatsBefore));
  await callRust("DELETE", `/api/providers/${added.id}`);
  await callRust("DELETE", `/api/provider-nodes/${created.id}`);
  for (const body of [{ name: "a", prefix: "b", type: "anthropic-compatible" }, { name: "a", prefix: "b", apiType: "responses" }]) {
    check(`refused ${JSON.stringify(body)}`, "501", (await callRust("POST", "/api/provider-nodes", JSON.stringify(body))).slice(0, 3));
  }
  const far = await realFetch(`${base}/api/provider-nodes/validate`, { method: "POST", headers: { cookie, "x-forwarded-for": "203.0.113.7" }, body: JSON.stringify({ baseUrl: liveUrl, apiKey: "fake-secret-200" }) });
  check("private address from another machine", '400 {"error":"URL not allowed"}', `${far.status} ${await far.text()}`);
  check("not an address", "400", (await callRust("POST", "/api/provider-nodes", JSON.stringify({ name: "a", prefix: "b", apiType: "chat", baseUrl: "file:///etc" }))).slice(0, 3));

  // ---- routes checked on the Rust side alone: the original would call another server or a provider
  check("batch model test of no account", '404 {"error":"Connection not found"}', await callRust("POST", "/api/providers/none/test-models"));
  check("an unknown model list address", '400 {"error":"Unknown model list address"}', await callRust("GET", `/api/providers/suggested-models?type=opencode-go&url=${encodeURIComponent(liveUrl)}`));
  check("reset of no account", '404 {"error":"Connection not found"}', await callRust("POST", "/api/usage/none/claude-reset", "{}"));
  check("credits of no account", '404 {"error":"Connection not found"}', await callRust("GET", "/api/usage/none/codex-reset-credits"));
  check("catalog status", "200", (await callRust("GET", "/api/models/catalog-sync")).slice(0, 3));
  check("import without a token", '400 {"error":"Access token is required"}', await callRust("POST", "/api/oauth/codex/import-token", "{}"));
  for (const [method, url] of [["GET", "/api/usage/history"], ["POST", "/api/usage/none/claude-reset"], ["POST", "/api/usage/none/codex-reset-credits"], ["POST", `/api/providers/${good.id}/test-models`], ["GET", "/api/providers/suggested-models"], ["GET", "/api/providers/kilo/free-models"], ["POST", "/api/oauth/codex/import-token"], ["POST", "/api/oauth/codex/bulk-import"], ["GET", "/api/models/catalog-sync"]]) {
    check(`${method} ${url} needs the login`, "401", String((await realFetch(base + url, { method })).status));
  }

  // ---- password change: the same answers, then the new password opens the dashboard
  const [second, third] = [secret(), secret()];
  const signIn = async (text) => (await realFetch(`${base}/api/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ password: text }) })).status;
  check("a wrong first password", "401", (await callRust("PATCH", "/api/settings", JSON.stringify({ newPassword: second, currentPassword: "wrong" }))).slice(0, 3));
  for (const body of [{ newPassword: second, currentPassword: "" }, { newPassword: third }, { newPassword: third, currentPassword: "wrong" }, { newPassword: third, currentPassword: second }, { newPassword: "", currentPassword: undefined, requireLogin: true }]) {
    const text = JSON.stringify(body.newPassword ? body : { requireLogin: true });
    const [node, rust] = [normal(await callNode("PATCH", "/api/settings", text)), normal(await callRust("PATCH", "/api/settings", text))];
    check(`password change ${Object.keys(body)} ${node.slice(0, 3)}`, node, rust);
    check("no hash in the answer", "false", String(rust.includes("$2")));
  }
  // ---- backup: the same file, and each side reads it back
  const nodeRoute = routes["settings/database"];
  const askNode = async (headers) => { const answer = await nodeRoute.GET(new Request("http://localhost/", { headers })); return `${answer.status} ${await answer.text()}`; };
  const askRust = async (headers) => { const answer = await realFetch(`${base}/api/settings/database`, { headers: { cookie, ...headers } }); return `${answer.status} ${await answer.text()}`; };
  check("backup needs the password", await askNode({}), await askRust({}));
  check("backup refuses a wrong password", await askNode({ "x-9r-password": "x" }), await askRust({ "x-9r-password": "x" }));
  check("a made-up CLI token is no password", "401", (await askRust({ "x-9r-cli-token": "x" })).slice(0, 3));
  const [nodeFile, rustFile] = [await askNode({ "x-9r-password": third }), await askRust({ "x-9r-password": third })];
  check("backup", normal(nodeFile), normal(rustFile));
  const restore = (body) => callRust("POST", "/api/settings/database", JSON.stringify(body));
  const backup = JSON.parse(rustFile.slice(4));
  for (const [name, body] of [["no backup", { password: third }], ["a list", { password: third, settings: {}, providerConnections: 5 }]]) check(`import refuses ${name}`, "400", (await restore(body)).slice(0, 3));
  check("import needs the password", "401", (await restore(backup)).slice(0, 3));
  const bad = { ...backup, password: third, apiKeys: [{ id: "k", key: "k", access: 5 }] };
  check("import refuses a bad key", "400", (await restore(bad)).slice(0, 3));
  check("a refused import changes nothing", rustFile, await askRust({ "x-9r-password": third }));
  await callRust("DELETE", "/api/models/alias?alias=luna");
  await callRust("POST", "/api/combos", JSON.stringify({ name: "gone", models: [] }));
  const big = "x".repeat(2 * 1024 * 1024);
  check("import", '200 {"success":true}', await restore({ ...backup, note: big, password: third }));
  check("import brings everything back", rustFile, await askRust({ "x-9r-password": third }));
  check("what was there before is kept", "true 600", `${readFileSync(path.join(rustDir, "before-import.json"), "utf8").includes('"gone"')} ${(statSync(path.join(rustDir, "before-import.json")).mode & 0o777).toString(8)}`);
  check("an unknown saver can be switched off", "200", (await callRust("PATCH", "/api/settings", JSON.stringify({ requireLogin: true }))).slice(0, 3));
  check("only the new password opens", "401 401 200", [await signIn(password), await signIn(second), await signIn(third)].join(" "));
  check("combo presets say why", "501", (await callRust("GET", "/api/combos/presets?source=claude")).slice(0, 3));

  // ---- deliberately stricter than the original
  for (const [method, url, body] of [["PATCH", "/api/settings", { reaAllowEnabled: true }], ["PATCH", "/api/settings", { currentPassword: "x" }], ["PATCH", "/api/settings", { password: "x" }],
    ["PATCH", "/api/settings", { comboStrategy: "fallback", codexAutoPing: {} }], ["PUT", one, { proxyPoolId: "pool-x" }], ["PUT", one, { providerSpecificData: { baseUrl: "http://127.0.0.1" } }]]) {
    check(`refused ${JSON.stringify(body)}`, "501", (await callRust(method, url, JSON.stringify(body))).slice(0, 3));
  }
  for (const url of ["/api/settings", "/api/usage/stats", "/api/usage/keys", "/api/usage/request-details", "/api/pricing", "/api/settings/database", "/api/tunnel/status", one, `${one}/models`]) {
    check(`no session ${url}`, "401", String((await realFetch(base + url)).status));
  }

  // ---- what both sides saved
  await new Promise((done) => { server.once("exit", done); server.kill("SIGTERM"); });
  const { DatabaseSync } = await import("node:sqlite");
  const rustDb = new DatabaseSync(path.join(rustDir, "db/data.sqlite"), { readOnly: true });
  for (const query of ["SELECT data FROM settings", "SELECT id, provider, name, priority, isActive, data FROM providerConnections ORDER BY provider, name", "SELECT scope, key, value FROM kv ORDER BY scope, key"]) {
    check(query, normal(JSON.stringify(db.all(query))), normal(JSON.stringify(rustDb.prepare(query).all())));
  }
  rustDb.close();
} catch (error) {
  failed += 1;
  print(`BROKEN ${error.stack}`);
} finally {
  server?.kill("SIGKILL");
  live.close();
}
print(`DASHBOARD ${failed ? "FAIL" : "PASS"} ${passed}/${passed + failed}`);
process.exit(failed ? 1 : 0);
