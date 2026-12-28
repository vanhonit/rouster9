// Fusion and smart combos over HTTP: the original chat route against the standalone Rust server, on
// two copies of one database and one fake provider on this machine. Compared: the client's answer,
// what every model and the router received, and the usage saved.
// Usage (from rust/testkit, after `cargo build` in rust/app):
//   node --no-warnings --import ./b1-loader-register.mjs combo-http-diff.mjs [--selftest]
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { randomBytes } from "node:crypto";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const scratch = mkdtempSync(path.join(os.tmpdir(), "combo-http-diff-"));
const selftest = process.argv.includes("--selftest");
const port = 20447;
const base = `http://127.0.0.1:${port}`;
const secret = () => randomBytes(24).toString("hex");
const shared = { API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(), JWT_SECRET: secret(), INITIAL_PASSWORD: secret() };
const nodeDir = path.join(scratch, "node");
const rustDir = path.join(scratch, "rust");
mkdirSync(nodeDir, { recursive: true });
writeFileSync(path.join(nodeDir, "machine-id"), "combo-http-diff-machine", { mode: 0o600 });
for (const name of Object.keys(process.env)) if (/_proxy$/i.test(name)) delete process.env[name];
Object.assign(process.env, shared, { HOME: scratch, DATA_DIR: nodeDir });
const realFetch = globalThis.fetch;
const print = (text) => process.stdout.write(`${text}\n`);

// ---------------------------------------------------------------- the fake provider
const received = [];
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const usage = { prompt_tokens: 3, completion_tokens: 4, total_tokens: 7 };
function decide(body) {
  const { state } = body;
  const pick = (name, confidence) => ({ answers: { route: { choice: `${name}/m`, confidence, probabilities: { [`${name}/m`]: confidence } } } });
  if (state.includes("router down")) return [503, { error: { message: "down" } }];
  if (state.includes("router odd")) return [200, { answers: {} }];
  const name = ["one", "two", "three"].find((word) => state.includes(`pick ${word}`));
  return [200, name ? pick(name, state.includes("unsure") ? 0.5 : 0.9) : pick("stranger", 0.9)];
}
const upstream = http.createServer(async (request, response) => {
  const chunks = [];
  for await (const chunk of request) chunks.push(chunk);
  const body = JSON.parse(Buffer.concat(chunks).toString("utf8"));
  const router = request.url.endsWith("/systemone");
  const { authorization } = request.headers;
  const session = (request.headers["x-opencode-session"] ?? "").replace(/^ses_[0-9a-f]{12}[0-9A-Za-z]{14}$/, "SESSION");
  received.push(JSON.stringify({ url: request.url, authorization, body, ...(router && { session, agent: request.headers["x-opencode-client"] }) }));
  const json = (status, value) => { response.writeHead(status, { "content-type": "application/json" }); response.end(JSON.stringify(value)); };
  if (router) return json(...decide(body));
  const name = request.url.split("/")[1];
  if (name === "bad") return json(401, { error: { message: "no such key" } });
  if (name === "slow") await wait(900);
  const content = name === "empty" ? "" : `words of ${name}`;
  const common = { id: "chatcmpl-1", created: 1700000000, model: "m" };
  if (!body.stream) return json(200, { ...common, object: "chat.completion", choices: [{ index: 0, message: { role: "assistant", content }, finish_reason: "stop" }], usage });
  response.writeHead(200, { "content-type": "text/event-stream" });
  const chunk = (delta, finish_reason, extra) => response.write(`data: ${JSON.stringify({ ...common, object: "chat.completion.chunk", choices: [{ index: 0, delta, finish_reason }], ...extra })}\n\n`);
  chunk({ role: "assistant", content }, null);
  chunk({}, "stop", { usage });
  return response.end("data: [DONE]\n\n");
});
await new Promise((done) => upstream.listen(0, "127.0.0.1", done));
const upstreamPort = upstream.address().port;
const local = `http://127.0.0.1:${upstreamPort}`;

// ---------------------------------------------------------------- the original
const load = (file) => import(pathToFileURL(path.join(root, file)).href);
for (const name of ["log", "warn", "error", "info", "debug"]) console[name] = () => {};
const store = await load("src/lib/db/index.js");
const route = await load("src/app/api/v1/chat/completions/route.js");
// Set after the modules: open-sse/utils/proxyFetch.js replaces the global `fetch`.
const guard = (url, init) => {
  const { protocol, host, pathname } = new URL(url);
  if (protocol === "https:" && host === "opencode.ai") return realFetch(`${local}${pathname}`, init);
  if (host !== `127.0.0.1:${upstreamPort}`) throw new TypeError(`${host} is not part of the test`);
  return realFetch(url, init);
};
globalThis.fetch = guard;

const members = ["one", "two", "three", "bad", "slow", "empty"];
for (const name of members) {
  const id = `openai-compatible-${name}`;
  const baseUrl = `${local}/${name}/v1`;
  await store.createProviderConnection({ provider: id, authType: "apikey", name: id, apiKey: `fake-key-${name}`, isActive: true, priority: 1, providerSpecificData: { baseUrl } });
  await store.createProviderNode({ id, type: "openai-compatible", name: id, apiType: "chat", prefix: name, baseUrl });
}
await store.createProviderConnection({ provider: "nace", authType: "apikey", name: "nace", apiKey: "fake-key-nace", isActive: true, priority: 1, providerSpecificData: { baseUrl: `${local}/nace` } });
const strategies = {};
const combo = async (name, models, own) => {
  await store.createCombo({ name, models: models.map((model) => `${model}/m`) });
  strategies[name] = own;
};
const fusion = (extra) => ({ fallbackStrategy: "fusion", ...extra });
const smart = (extra) => ({ fallbackStrategy: "smart", ...extra });
await combo("panel", ["one", "two", "three"], fusion());
await combo("panel-judge", ["one", "two"], fusion({ judgeModel: "three/m" }));
await combo("panel-bad", ["bad", "two", "three"], fusion({ judgeModel: "one/m" }));
await combo("panel-one-left", ["bad", "two"], fusion());
await combo("panel-none", ["bad", "empty"], fusion());
await combo("panel-single", ["two"], fusion());
await combo("panel-slow", ["one", "two", "slow"], fusion({ fusionTuning: { stragglerGraceMs: 100 } }));
await combo("route", ["one", "two", "three"], smart());
await combo("route-strict", ["one", "two", "three"], smart({ smartPolicy: "strict" }));
await combo("route-turn", ["one", "two", "three"], smart({ smartPolicy: "per-turn" }));
await combo("route-own", ["one", "two", "three"], smart({ routerModel: "nace/drex" }));
await combo("route-unknown", ["one", "two"], smart({ routerModel: "nobody/x" }));
await combo("route-no-router", ["one", "two"], smart({ routerModel: "one/m" }));
await combo("route-bad", ["bad", "two"], smart({ smartPolicy: "strict" }));
await store.updateSettings({ requireApiKey: false, comboStrategies: strategies });

// ---------------------------------------------------------------- the port
let server;
async function start() {
  const env = { PATH: process.env.PATH, ...shared, HOME: scratch, NROUTER_RUN_MODE: "standalone", NR_RUST_CHAT: "1", MODEL_CATALOG_SYNC: "off", NROUTER_TEST_UPSTREAM_PORT: String(upstreamPort), NODE_ENV: "production", DATA_DIR: rustDir, HOST: "127.0.0.1", PORT: String(port) };
  server = spawn(path.join(root, "rust/app/target/debug/record-launcher"), [], { env, stdio: "ignore" });
  for (let i = 0; i < 80; i += 1) {
    try { if ((await realFetch(`${base}/api/health`)).ok) return; } catch { /* starting */ }
    await wait(250);
  }
  throw new Error("the Rust server did not start");
}
async function stop() {
  if (!server || server.exitCode !== null) return;
  await new Promise((done) => { server.once("exit", done); server.kill("SIGTERM"); });
}

let passed = 0;
let failed = 0;
const statuses = {};
function check(name, node, rust) {
  if (selftest && passed === 3 && failed === 0) rust = `${rust} `;
  if (node === rust) { passed += 1; return; }
  failed += 1;
  let at = 0;
  while (at < node.length && node[at] === rust[at]) at += 1;
  const cut = (text) => text.slice(Math.max(0, at - 200), at + 260);
  if (failed <= 15) print(`RED ${name} at ${at}\n  Node: ${cut(node)}\n  Rust: ${cut(rust)}`);
}
const steady = (text) => text.replace(/reset after [^)"]+/g, "reset after T");
async function outcome(call, parallel) {
  received.length = 0;
  const reply = await call();
  const body = steady(await reply.text());
  // A late member is still being asked, or its usage saved.
  await wait(parallel ? 150 : 20);
  // The panel is asked at the same time: only the judge has a place of its own.
  const sent = parallel ? [...received].sort() : [...received];
  return { status: reply.status, type: reply.headers.get("content-type"), body, sent };
}
async function compare(name, body, headers = {}) {
  if (globalThis.fetch !== guard) throw new Error("the network guard was replaced");
  const init = { method: "POST", headers: { "content-type": "application/json", ...headers }, body: JSON.stringify(body) };
  const parallel = body.model.startsWith("panel");
  const node = await outcome(() => route.POST(new Request(`${base}/v1/chat/completions`, init)), parallel);
  const rust = await outcome(() => realFetch(`${base}/v1/chat/completions`, init), parallel);
  statuses[node.status] = (statuses[node.status] ?? 0) + 1;
  check(name, JSON.stringify(node), JSON.stringify(rust));
}

const tools = [{ type: "function", function: { name: "look", description: "Looks", parameters: { type: "object", properties: {} } } }];
const say = (model, content, extra = {}) => ({ model, stream: false, messages: [{ role: "user", content }], ...extra });
const history = [{ role: "user", content: "look" }, { role: "assistant", content: null, tool_calls: [{ id: "c1", type: "function", function: { name: "look", arguments: "{}" } }] }, { role: "tool", tool_call_id: "c1", content: "a tree" }, { role: "user", content: "and now?" }];

async function all() {
  for (const stream of [false, true]) {
    for (const model of ["panel", "panel-judge", "panel-bad", "panel-one-left", "panel-none", "panel-single", "panel-slow"]) {
      await compare(`${model} ${stream}`, say(model, "hi", { stream }));
      await compare(`${model} tools ${stream}`, say(model, "", { stream, messages: history, tools, tool_choice: "auto" }));
    }
    for (const model of ["route", "route-strict", "route-turn", "route-own", "route-unknown", "route-no-router"]) {
      const talk = (id, turns) => turns.reduce((before, words, turn) => before.then(() => compare(`${model} ${id} ${turn} ${stream}`, say(model, words, { stream }), { "x-session-id": `${id}-${model}-${stream}` })), Promise.resolve());
      await talk("moves", ["pick two", "pick three", "pick one unsure", "nothing to say", "pick one"]);
      await talk("starts-unsure", ["pick two unsure", "pick two", "router down", "router odd"]);
      await compare(`${model} no session ${stream}`, say(model, "pick three", { stream }));
      await compare(`${model} no session again ${stream}`, say(model, "nothing", { stream }));
      await compare(`${model} tools ${stream}`, say(model, "", { stream, messages: [...history, { role: "user", content: "pick two" }], tools }));
    }
    for (const words of ["nobody", "again"]) await compare(`route-bad ${words} ${stream}`, say("route-bad", words, { stream }), { "x-session-id": `bad-${stream}` });
  }
}

/** Provider, model and tokens of every saved request. */
function rows(dir) {
  const db = new DatabaseSync(path.join(dir, "db/data.sqlite"), { readOnly: true });
  try {
    return db.prepare("SELECT * FROM usageHistory").all().map((row) => JSON.stringify([row.provider, row.model, row.promptTokens, row.completionTokens, row.status, row.endpoint])).sort();
  } finally { db.close(); }
}

try {
  cpSync(nodeDir, rustDir, { recursive: true });
  await start();
  await all();
  await wait(2500);
  await stop();
  const [node, rust] = [rows(nodeDir), rows(rustDir)];
  if (!node.length) throw new Error("the original saved no usage");
  check("usage", JSON.stringify(node), JSON.stringify(rust));
  print(`${node.length} usage rows`);
} catch (error) {
  failed += 1;
  print(`BROKEN ${error.stack}`);
} finally {
  await stop();
  upstream.close();
}
if (selftest) {
  print(`SELFTEST ${failed === 1 ? "PASS" : "FAIL"}: a changed answer is ${failed ? "" : "not "}seen`);
  process.exit(failed === 1 ? 0 : 1);
}
print(`COMBO HTTP ${failed ? "FAIL" : "PASS"} ${passed}/${passed + failed} ${JSON.stringify(statuses)}`);
process.exit(failed ? 1 : 0);
