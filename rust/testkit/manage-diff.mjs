// API keys and combos, the original route handlers against the standalone Rust server over HTTP,
// then the spending limits and expiry of a key on the chat path. Two fresh data directories; every
// key is generated for this run and no provider is contacted.
// Usage (from rust/testkit, after `cargo build` in rust/app):
//   node --no-warnings --import ./b1-loader-register.mjs manage-diff.mjs [--selftest]
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { randomBytes } from "node:crypto";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const scratch = mkdtempSync(path.join(os.tmpdir(), "manage-diff-"));
const selftest = process.argv.includes("--selftest");
const port = 20447;
const base = `http://127.0.0.1:${port}`;
const secret = () => randomBytes(24).toString("hex");
const password = secret();
const shared = { API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(), JWT_SECRET: secret(), INITIAL_PASSWORD: password };
const dataDir = (name) => {
  const dir = path.join(scratch, name);
  mkdirSync(dir, { recursive: true });
  writeFileSync(path.join(dir, "machine-id"), "manage-diff-machine", { mode: 0o600 });
  return dir;
};
Object.assign(process.env, shared, { HOME: scratch, DATA_DIR: dataDir("node") });
const realFetch = globalThis.fetch;
const load = (file) => import(pathToFileURL(path.join(root, file)).href);
const { getAdapter } = await load("src/lib/db/driver.js");
const db = await getAdapter();
const routes = {
  keys: await load("src/app/api/keys/route.js"),
  key: await load("src/app/api/keys/[id]/route.js"),
  combos: await load("src/app/api/combos/route.js"),
  combo: await load("src/app/api/combos/[id]/route.js"),
  providers: await load("src/app/api/providers/route.js"),
  provider: await load("src/app/api/providers/[id]/route.js"),
};
const { parseApiKey } = await load("src/shared/utils/apiKey.js");
const keysRepo = await load("src/lib/db/repos/apiKeysRepo.js");
const settingsRepo = await load("src/lib/db/repos/settingsRepo.js");
const keyAccess = await load("src/sse/services/keyAccess.js");
console.log = () => {};
console.warn = () => {};
const print = (text) => process.stdout.write(`${text}\n`);

let server;
let cookie = "";
async function start(dir) {
  const env = { PATH: process.env.PATH, ...shared, HOME: scratch, NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off", NODE_ENV: "production", DATA_DIR: dir, HOST: "127.0.0.1", PORT: String(port) };
  if (process.env.TZ) env.TZ = process.env.TZ;
  server = spawn(path.join(root, "rust/app/target/debug/record-launcher"), [], { env, stdio: "ignore" });
  for (let i = 0; i < 80; i += 1) {
    try { if ((await realFetch(`${base}/api/health`)).ok) break; } catch { /* starting */ }
    await new Promise((done) => setTimeout(done, 250));
  }
  const login = await realFetch(`${base}/api/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ password }) });
  if (!login.ok) throw new Error(`login ${login.status}`);
  cookie = login.headers.get("set-cookie").split(";")[0];
}
const stop = () => new Promise((done) => { server.once("exit", done); server.kill("SIGTERM"); });

let passed = 0;
let failed = 0;
function check(name, node, rust) {
  if (selftest && passed === 3 && failed === 0) rust = `${rust} `;
  if (node === rust) passed += 1;
  else { failed += 1; print(`RED ${name}\n  Node: ${node}\n  Rust: ${rust}`); }
}

const callNode = async (method, url, body) => {
  const [, , kind, id] = url.split("/");
  const handler = routes[id ? kind.slice(0, -1) : kind][method];
  const request = new Request(`http://localhost${url}`, { method, body });
  const answer = await handler(request, { params: Promise.resolve({ id }) });
  return { status: answer.status, text: await answer.text() };
};
const callRust = async (method, url, body) => {
  const answer = await realFetch(base + url, { method, body, headers: { cookie } });
  return { status: answer.status, text: await answer.text() };
};
// Ids and creation times are made on each side; keys must pass the original's own checksum.
const normal = (names, text) => text
  .replace(/"(sk-[^"]+)"/g, (_, key) => (parseApiKey(key)?.isNewFormat ? '"KEY"' : '"BAD KEY"'))
  .replace(/"(createdAt|updatedAt)":"[^"]+Z"/g, '"$1":"T"')
  .replace(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}/g, (id) => names.get(id) ?? "ID?");

const fakeKey = (name) => `fake-provider-key-${name}`;
const long = "x".repeat(101);
const steps = [
  ["GET", "/api/keys"], ["GET", "/api/combos"],
  ["POST", "/api/keys", { name: "first" }, "k1"],
  ["POST", "/api/keys", { name: "é 漢 \"q\"" }, "k2"],
  ["POST", "/api/keys", { name: "usd", limit: { type: "usd", value: 5, reset: "monthly" } }, "k3"],
  ["POST", "/api/keys", { name: "tok", limit: { type: "tokens", value: "1e6", reset: "daily" }, expiresAt: "2030-01-31" }, "k4"],
  ["POST", "/api/keys", { name: "week", limit: { type: "usd", value: 0.25, reset: "weekly" }, expiresAt: "2020-01-31T10:00:00+07:00" }, "k5"],
  ["POST", "/api/keys", { name: "nolimit", limit: null, expiresAt: "" }, "k6"],
  ...[{}, { name: "" }, 5, [], { name: "a", limit: 5 }, { name: "a", limit: {} }, { name: "a", limit: [] },
    { name: "a", limit: { type: "usd", value: 1, reset: "yearly" } },
    ...[0, -1, "x", null, 1000001, undefined, true].map((value) => ({ name: "a", limit: { type: "usd", value, reset: "never" } })),
    { name: "a", limit: { type: "tokens", value: 1.5, reset: "never" } },
    { name: "a", expiresAt: 5 }, { name: "a", expiresAt: "soon" }, { name: "a", expiresAt: "2030-13-01" }].map((body) => ["POST", "/api/keys", body]),
  ["POST", "/api/keys", "{bad"], ["POST", "/api/keys", null], ["POST", "/api/combos", "{bad"], ["POST", "/api/combos", null],
  ["GET", "/api/keys"], ["GET", "/api/keys/$k3"], ["GET", "/api/keys/none"],
  ...[{ isActive: false }, { name: "  renamed  ", note: " hi " }, { note: "" }, { note: null }, { access: { restricted: true, allow: ["team", " team ", "cx/a"] } },
    { limit: null }, { limit: { type: "tokens", value: 10, reset: "never" }, expiresAt: "2031-05-05T00:00:00Z" }, {},
    { name: " " }, { name: 5 }, { name: long }, { note: 5 }, { note: long.repeat(5) }, { access: 5 }, { access: { restricted: 1 } }, { access: { restricted: true, x: 1 } }, { limit: 5 },
  ].map((body) => ["PUT", "/api/keys/$k1", body]),
  ["PUT", "/api/keys/none", { name: "a" }], ["PUT", "/api/keys/$k1", "{bad"],
  ["DELETE", "/api/keys/$k2"], ["DELETE", "/api/keys/$k2"], ["GET", "/api/keys"],
  ["POST", "/api/combos", { name: "team", models: ["cx/gpt-6-luna", "openai/gpt-4o"] }, "c1"],
  ["POST", "/api/combos", { name: "A_b-1.x" }, "c2"],
  ["POST", "/api/combos", { name: "web", models: ["exa"], kind: "webSearch" }, "c3"],
  ...[{}, { name: "" }, { name: "has space" }, { name: "a/b" }, { name: "é" }, { name: "team" }, { name: "x\n" }].map((body) => ["POST", "/api/combos", body]),
  ["GET", "/api/combos/$c1"], ["GET", "/api/combos/none"],
  ...[{ models: ["cx/gpt-6-luna"] }, { name: "team" }, { name: "crew" }, { name: "web" }, { name: "b d" }, { kind: "x" }, {}].map((body) => ["PUT", "/api/combos/$c1", body]),
  ["PUT", "/api/combos/none", { models: [] }], ["PUT", "/api/combos/$c1", "{bad"],
  ["DELETE", "/api/combos/$c2"], ["DELETE", "/api/combos/$c2"], ["GET", "/api/combos"],
  ["GET", "/api/providers"],
  ["POST", "/api/providers", { provider: "glm", name: "main", apiKey: fakeKey("glm") }, "p1"],
  ["POST", "/api/providers", { provider: "glm", name: "main", apiKey: fakeKey("other") }],
  ["POST", "/api/providers", { provider: "glm", name: "main", apiKey: fakeKey("new"), allowOverwrite: true }],
  ["POST", "/api/providers", { provider: "glm", name: "second", apiKey: fakeKey("two"), priority: 3 }, "p2"],
  ["POST", "/api/providers", { provider: " openrouter ", displayName: "é", apiKey: fakeKey("or") }, "p3"],
  ["POST", "/api/providers", { provider: "deepseek", name: "ds", apiKey: fakeKey("ds") }, "p4"],
  ...[{}, { provider: "nonsense", apiKey: "x" }, { provider: "glm" }, { provider: "glm", apiKey: "" }].map((body) => ["POST", "/api/providers", body]),
  ["POST", "/api/providers", "{bad"], ["GET", "/api/providers"],
  ["DELETE", "/api/providers/$p2"], ["DELETE", "/api/providers/$p2"], ["GET", "/api/providers"],
];

try {
  await start(dataDir("rust"));
  const sides = [[callNode, new Map()], [callRust, new Map()]];
  for (const [method, url, body, save] of steps) {
    const text = body === undefined ? undefined : typeof body === "string" ? body : JSON.stringify(body);
    const answers = [];
    for (const [ask, names] of sides) {
      const own = url.replace(/\$(\w+)/, (_, name) => [...names].find(([, n]) => n === name)[0]);
      const { status, text: answer } = await ask(method, own, text);
      if (save) names.set(JSON.parse(answer).id ?? JSON.parse(answer).connection.id, save);
      answers.push(`${status} ${normal(names, answer)}`);
    }
    check(`${method} ${url} ${text ?? ""}`.slice(0, 160), ...answers);
    if (url.startsWith("/api/providers")) check("no key in the answer", "false", String(answers[1].includes("fake-provider-key")));
  }
  // Deliberately stricter than the original.
  for (const [url, body] of [["/api/providers", { provider: "claude", apiKey: "x" }], ["/api/providers", { provider: "glm", apiKey: "a b" }],
    ["/api/providers", { provider: "glm", apiKey: "x", providerSpecificData: { baseUrl: "http://127.0.0.1" } }], ["/api/keys", { name: 5 }], ["/api/combos", { name: "z", models: "x" }], ["/api/combos", { name: "z", models: [5] }]]) {
    check(`strict ${url}`, "400", String((await callRust("POST", url, JSON.stringify(body))).status));
  }
  const count = await load("src/app/api/v1/messages/count_tokens/route.js");
  const blocks = [{ type: "text", text: "é漢😀" }, { type: "tool_use", id: "x", name: "Read", input: { a: 1.5, b: [true, null, 1e21] } },
    { type: "tool_result", content: [{ type: "text", text: "r" }] }, { type: "thinking", thinking: "hm", signature: "s" }, { type: "image", source: { data: "abc" } }, "s", 5, null];
  for (const body of [{}, [], 5, "x", { messages: "x" }, { messages: [null, 5, "x", {}, { content: "abcde" }, { content: 12 }, { content: { a: "b" } }] },
    { system: "sys", tools: [{ name: "t", input_schema: { type: "object" } }], messages: [{ role: "user", content: blocks }] }].map((b) => JSON.stringify(b)).concat("{bad")) {
    const node = await count.POST(new Request("http://localhost/v1/messages/count_tokens", { method: "POST", body }));
    const rust = await realFetch(`${base}/v1/messages/count_tokens?beta=true`, { method: "POST", body });
    check(`count_tokens ${body}`.slice(0, 120), `${node.status} ${await node.text()}`, `${rust.status} ${await rust.text()}`);
  }
  const open = await realFetch(`${base}/api/keys`, { method: "POST", body: '{"name":"x"}' });
  check("no session", "401", String(open.status));
  await stop();

  // The saved provider rows, credentials included.
  const { DatabaseSync } = await import("node:sqlite");
  const rustDb = new DatabaseSync(path.join(scratch, "rust/db/data.sqlite"), { readOnly: true });
  const query = "SELECT provider, authType, name, email, priority, isActive, data FROM providerConnections ORDER BY provider, name";
  const rows = (list) => JSON.stringify(list.map((row) => ({ ...row, data: Object.entries(JSON.parse(row.data)).sort() })));
  check("saved provider rows", rows(db.all(query)), rows(rustDb.prepare(query).all()));
  rustDb.close();

  // ---- limits on the chat path: one database, seeded by the original, read by both
  await settingsRepo.updateSettings({ requireApiKey: false });
  const now = Date.now();
  const day = 86_400_000;
  const spend = (key, cost, tokens, at) => db.run(
    "INSERT INTO usageHistory(timestamp, provider, model, apiKey, promptTokens, completionTokens, cost, status) VALUES(?, 'p', 'm', ?, ?, 0, ?, 'ok')",
    [new Date(at).toISOString(), key, tokens, cost]);
  const limitCases = [];
  const limited = async (name, limit, expiresAt, spent) => {
    const created = await keysRepo.createApiKey(name, "machine", { limit, expiresAt });
    for (const [cost, tokens, at] of spent) spend(created.key, cost, tokens, at);
    limitCases.push([name, created.key]);
    return created;
  };
  const usd = (value, reset) => ({ type: "usd", value, reset });
  const tokens = (value, reset) => ({ type: "tokens", value, reset });
  await limited("free", null, null, [[999, 999999, now]]);
  await limited("under", usd(5, "never"), null, [[4.99, 1, now]]);
  await limited("total", usd(5, "never"), null, [[2.5, 1, now - 400 * day], [2.505, 1, now]]);
  await limited("exact", usd(1234.5, "never"), null, [[1234.5, 1, now]]);
  for (const reset of ["daily", "weekly", "monthly"]) {
    await limited(`${reset}-over`, tokens(1_250_000, reset), null, [[0, 1_300_000, now]]);
    await limited(`${reset}-old`, tokens(1000, reset), null, [[0, 5000, now - 40 * day], [0, 999, now]]);
  }
  await limited("expired", null, new Date(now - 1000).toISOString(), []);
  await limited("valid", null, new Date(now + day).toISOString(), []);
  const both = await limited("restricted-over", usd(1, "never"), null, [[2, 1, now]]);
  await keysRepo.updateApiKey(both.id, { access: { restricted: true, allow: [] } });
  const copy = path.join(scratch, "limits");
  cpSync(process.env.DATA_DIR, copy, { recursive: true });
  await start(copy);
  const seen = async (answer) => {
    if (!answer || ![401, 403, 429].includes(answer.status)) return ["allowed", 0];
    const headers = ["content-type", "x-should-retry", "access-control-allow-origin"].map((name) => answer.headers.get(name));
    return [JSON.stringify([answer.status, headers, await answer.json()]), Number(answer.headers.get("retry-after"))];
  };
  for (const [name, key] of limitCases) {
    for (const endpoint of ["/v1/chat/completions", "/v1/messages"]) {
      const headers = { authorization: `Bearer ${key}`, "content-type": "application/json" };
      const body = JSON.stringify({ model: "openai/gpt-4o", max_tokens: 5, messages: [{ role: "user", content: "hi" }] });
      const request = new Request(`http://localhost${endpoint}`, { method: "POST", headers, body });
      const [node, nodeRetry] = await seen(await keyAccess.enforceKeyAccess(await keyAccess.getKeyAccessContext(request), "openai/gpt-4o"));
      const [rust, rustRetry] = await seen(await realFetch(base + endpoint, { method: "POST", headers, body }));
      check(`limit ${name} ${endpoint}`, node, rust);
      check(`retry-after ${name} ${endpoint}`, "close", Math.abs(nodeRetry - rustRetry) <= 5 ? "close" : `${nodeRetry} / ${rustRetry}`);
      check(`expected ${name}`, String(/over|total|exact|expired/.test(name)), String(rust !== "allowed"));
    }
  }
} catch (error) {
  failed += 1;
  print(`BROKEN ${error.stack}`);
} finally {
  if (server && server.exitCode === null) await stop();
}
print(`MANAGE ${failed ? "FAIL" : "PASS"} ${passed}/${passed + failed}`);
process.exit(failed ? 1 : 0);
