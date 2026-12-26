// The media endpoints over HTTP: the original handlers against the standalone Rust server, on two
// copies of one database and one fake provider on this machine. Compared: the client's answer, what
// the provider received, and the usage and account rows left behind. Every key is made up.
// Usage (from rust/testkit, after `cargo build` in rust/app):
//   node --no-warnings --import ./b1-loader-register.mjs media-http-diff.mjs [--selftest]
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { randomBytes } from "node:crypto";
import http from "node:http";
import https from "node:https";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath, pathToFileURL } from "node:url";
import { chatgpt, imageRequests, setUpImages } from "./media-cases/images-http.mjs";
import { setUpSpeech, speechRequests, speechService } from "./media-cases/speech-http.mjs";
import { transcriber, transcriptionRequests } from "./media-cases/transcription-http.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const scratch = mkdtempSync(path.join(os.tmpdir(), "media-http-diff-"));
const selftest = process.argv.includes("--selftest");
const port = 20448;
const base = `http://127.0.0.1:${port}`;
const secret = () => randomBytes(24).toString("hex");
const shared = { API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(), JWT_SECRET: secret(), INITIAL_PASSWORD: secret() };
const nodeDir = path.join(scratch, "node");
const rustDir = path.join(scratch, "rust");
mkdirSync(nodeDir, { recursive: true });
writeFileSync(path.join(nodeDir, "machine-id"), "media-http-diff-machine", { mode: 0o600 });
Object.assign(process.env, shared, { HOME: scratch, DATA_DIR: nodeDir });
// A proxy of this shell would carry requests past the guards below.
for (const name of Object.keys(process.env)) if (/_proxy$/i.test(name)) delete process.env[name];
const realFetch = globalThis.fetch;
const print = (text) => process.stdout.write(`${text}\n`);

// The fake provider: the account's key chooses the answer.
const received = [];
const vector = { object: "list", model: "embed-1", data: [{ object: "embedding", index: 0, embedding: [0.5, 1e-7, 1] }] };
const answers = {
  good: [200, { ...vector, usage: { prompt_tokens: 5, total_tokens: 5 } }],
  uncounted: [200, vector],
  inexact: [200, { ...vector, usage: { prompt_tokens: 5, total_tokens: 9 } }],
  limited: [429, { error: { message: "slow down" } }],
  refused: [401, { error: { message: "bad key" } }],
  broken: [500, { error: { message: "it broke" } }],
  invalid: [400, { error: { message: "input is too long" } }],
  html: [200, "<html>not json</html>"],
};
const upstream = http.createServer(async (request, response) => {
  const chunks = [];
  for await (const chunk of request) chunks.push(chunk);
  const raw = Buffer.concat(chunks);
  const body = raw.toString("utf8");
  const service = transcriber(request, raw) ?? speechService(request, body);
  if (service) {
    received.push(service.seen);
    response.writeHead(service.status, service.headers);
    response.end(service.body);
    return;
  }
  if (request.url.startsWith("/backend-api/")) {
    const { seen, answer: [status, type, text] } = chatgpt(request, body);
    received.push(seen);
    response.writeHead(status, { "content-type": type });
    response.end(text);
    return;
  }
  const { authorization = "" } = request.headers;
  received.push([request.method, request.url, authorization, request.headers["content-type"], body]);
  const [status, answer] = answers[authorization.split("fake-")[1]?.split("-")[0]] ?? [404, {}];
  response.writeHead(status, { "content-type": "application/json" });
  response.end(typeof answer === "string" ? answer : JSON.stringify(answer));
});
await new Promise((done) => upstream.listen(0, "127.0.0.1", done));
const upstreamPort = upstream.address().port;
const upstreamUrl = `http://127.0.0.1:${upstreamPort}/v1`;

const load = (file) => import(pathToFileURL(path.join(root, file)).href);
console.log = () => {};
console.warn = () => {};
console.error = () => {};
const store = await load("src/lib/db/index.js");
const routes = {
  "/v1/embeddings": await load("src/app/api/v1/embeddings/route.js"),
  "/v1/images/generations": await load("src/app/api/v1/images/generations/route.js"),
  "/v1/audio/speech": await load("src/app/api/v1/audio/speech/route.js"),
  "/v1/audio/transcriptions": await load("src/app/api/v1/audio/transcriptions/route.js"),
};

// Both sides ask this machine instead of the providers; anything else that leaves it is an error. Set after
// the modules are loaded: open-sse/utils/proxyFetch.js replaces the global `fetch` with its own.
globalThis.fetch = (url, init) => {
  const address = String(url).replace(/^https:\/\/(chatgpt\.com|www\.bing\.com|translate\.google\.com)\//, `http://127.0.0.1:${upstreamPort}/`);
  if (!address.startsWith("http://127.0.0.1:")) throw new TypeError(`fetch failed: ${new URL(address).host} is not part of the test`);
  return realFetch(address, init);
};
const guard = globalThis.fetch;
// open-sse/handlers/codexStt.js does not use `fetch`.
const tlsGuard = (url, options, done) => {
  const { host, pathname } = new URL(url);
  if (host !== "chatgpt.com") throw new TypeError(`${host} is not part of the test`);
  return http.request(`http://127.0.0.1:${upstreamPort}${pathname}`, options, done);
};
https.request = tlsGuard;
https.get = () => { throw new TypeError("https.get is not part of the test"); };

// One provider per scenario, so a locked account never changes the next one.
const scenarios = {
  ok: ["good"],
  uncounted: ["uncounted"],
  inexact: ["inexact"],
  next: ["limited", "good"],
  refusednext: ["refused", "good"],
  limited: ["limited"],
  alllimited: ["limited", "limited"],
  refused: ["refused"],
  broken: ["broken"],
  invalid: ["invalid", "good"],
  html: ["html"],
  empty: [],
};
for (const [name, keys] of Object.entries(scenarios)) {
  const id = `openai-compatible-${name}`;
  await store.createProviderNode({ id, type: "openai-compatible", name, prefix: name, apiType: "chat", baseUrl: upstreamUrl });
  for (const [index, kind] of keys.entries()) {
    await store.createProviderConnection({
      provider: id, authType: "apikey", name: `account-${index}`, apiKey: `fake-${kind}-${name}-${index}`,
      isActive: true, priority: index + 1, providerSpecificData: { baseUrl: upstreamUrl },
    });
  }
}
await store.updateSettings({ requireApiKey: false });
const machine = "media-http-diff";
const open = await store.createApiKey("open", machine);
const allowed = await store.createApiKey("allowed", machine);
await store.updateApiKey(allowed.id, { access: { restricted: true, allow: ["ok/embed-1"] } });
const denied = await store.createApiKey("denied", machine);
await store.updateApiKey(denied.id, { access: { restricted: true, allow: ["ok/other"] } });

const pictures = await setUpImages(store, machine);
await setUpSpeech(store);

const ask = (model, extra) => JSON.stringify({ model, input: "hello", ...extra });
const bearer = (key) => ({ authorization: `Bearer ${key}` });
const requests = [
  ["bad json", "{bad"], ["empty body", ""], ["number body", "5"], ["list body", "[]"], ["no model", "{}"],
  ["empty model", ask("")], ["no input", '{"model":"ok/embed-1"}'], ["empty input", ask("ok/embed-1", { input: "" })],
  ["empty list", ask("ok/embed-1", { input: [] })], ["odd input", ask("ok/embed-1", { input: { a: 1 } })],
  ["ok", ask("ok/embed-1")], ["ok list", ask("ok/embed-1", { input: ["a", "é 漢"], dimensions: 256, encoding_format: "base64", user: "u" })],
  ["full id", ask("openai-compatible-ok/embed-1")], ["slashes", ask("ok/org/embed-1")],
  ...Object.keys(scenarios).slice(1).map((name) => [name, ask(`${name}/embed-1`)]),
  ["still limited", ask("alllimited/embed-1")],
  ["not an embedding provider", ask("claude/claude-sonnet-4-5")], ["no provider", ask("nobody/embed-1")],
  ["key open", ask("ok/embed-1"), bearer(open.key)], ["key allowed", ask("ok/embed-1"), bearer(allowed.key)],
  ["key denied", ask("ok/embed-1"), bearer(denied.key)], ["key denied by x-api-key", ask("ok/embed-1"), { "x-api-key": denied.key }],
  ["key unknown", ask("ok/embed-1"), bearer("fake-unknown")],
  ...imageRequests(pictures),
  ...speechRequests(pictures),
  ...transcriptionRequests(pictures),
];
const locked = [
  ["required: none", ask("ok/embed-1")], ["required: unknown", ask("ok/embed-1"), bearer("fake-unknown")],
  ["required: open", ask("ok/embed-1"), bearer(open.key)], ["required: denied", ask("ok/embed-1"), bearer(denied.key)],
  ["required: before the model", "{}"], ["required: image", JSON.stringify({ model: "cx/gpt-image-2.5", prompt: "a cat" }), {}, "/v1/images/generations"],
];

let server;
async function start() {
  const env = { PATH: process.env.PATH, ...shared, HOME: scratch, NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off", NROUTER_TEST_UPSTREAM_PORT: String(upstreamPort), NODE_ENV: "production", DATA_DIR: rustDir, HOST: "127.0.0.1", PORT: String(port) };
  server = spawn(path.join(root, "rust/app/target/debug/record-launcher"), [], { env, stdio: "ignore" });
  for (let i = 0; i < 80; i += 1) {
    try { if ((await realFetch(`${base}/api/health`)).ok) return; } catch { /* starting */ }
    await new Promise((done) => setTimeout(done, 250));
  }
  throw new Error("the Rust server did not start");
}
async function stop() {
  if (!server || server.exitCode !== null) return;
  await new Promise((done) => { server.once("exit", done); server.kill("SIGTERM"); });
}

let passed = 0;
let failed = 0;
function check(name, node, rust) {
  if (selftest && passed === 3 && failed === 0) rust = `${rust} `;
  if (node === rust) passed += 1;
  else { failed += 1; print(`RED ${name}\n  Node: ${node}\n  Rust: ${rust}`); }
}

// The wait of a locked account is counted at the moment of each call.
const waits = (text) => text.replace(/reset after [^)"]+/g, "reset after T");
// The time of an image the port or the original dates itself, and the clock of the progress events.
const times = (text) => text.replace(/"created":(?!1699999999)\d+/g, '"created":T');
const shown = ["content-type", "access-control-allow-origin", "content-disposition", "cache-control", "x-usage-prompt-tokens", "x-usage-total-tokens", "access-control-expose-headers"];
async function outcome(call) {
  received.length = 0;
  const answer = await call();
  const headers = shown.map((name) => answer.headers.get(name));
  headers.push(answer.headers.has("retry-after"));
  return JSON.stringify({ status: answer.status, headers, body: times(waits(Buffer.from(await answer.arrayBuffer()).toString("latin1"))), sent: [...received] });
}
async function compare([name, body, extra = {}, target = "/v1/embeddings"]) {
  if (globalThis.fetch !== guard || https.request !== tlsGuard) throw new Error("the network guard was replaced");
  const init = { method: "POST", headers: { "content-type": "application/json", ...extra }, body };
  const node = await outcome(() => routes[target.split("?")[0]].POST(new Request(`${base}${target}`, init)));
  const rust = await outcome(() => realFetch(`${base}${target}`, init));
  if (name === "image: combo live") return onlyOneImage(name, JSON.parse(node), JSON.parse(rust));
  check(name, node, rust);
}

// ADR-061: the original takes a finished live image for an empty answer and has the next member make
// it again. The port stops at the first one. Accepted only when the second image is the whole
// difference, in the requests here and in the saved usage below.
let madeTwice = null;
function onlyOneImage(name, node, rust) {
  check(`${name}: requests`, "2 and 1", `${node.sent.length} and ${rust.sent.length}`);
  madeTwice = JSON.parse(node.sent[1][4]).model;
  check(name, JSON.stringify({ ...node, sent: node.sent.slice(0, 1) }), JSON.stringify(rust));
}
function withoutSecondImage(node, rust) {
  const left = [...rust];
  const extra = node.filter((row) => {
    const at = left.indexOf(row);
    if (at >= 0) left.splice(at, 1);
    return at < 0;
  });
  check("usage of the second image", `1 ${madeTwice}`, `${extra.length} ${extra[0] && JSON.parse(extra[0]).model}`);
  if (extra.length) node.splice(node.lastIndexOf(extra[0]), 1);
}

const stamp = /\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z/g;
function rows(dir, table, skip) {
  const db = new DatabaseSync(path.join(dir, "db/data.sqlite"), { readOnly: true });
  try {
    return db.prepare(`SELECT * FROM ${table}`).all().map((row) => {
      for (const name of skip) delete row[name];
      return JSON.stringify(row).replace(stamp, "T");
    }).sort();
  } finally { db.close(); }
}

try {
  cpSync(nodeDir, rustDir, { recursive: true });
  await start();
  for (const request of requests) await compare(request);
  const preflight = async (answer) => JSON.stringify([answer.ok, await answer.text(), ...["origin", "methods", "headers"].map((name) => answer.headers.get(`access-control-allow-${name}`))]);
  for (const [target, route] of Object.entries(routes)) check(`preflight ${target}`, await preflight(await route.OPTIONS()), await preflight(await realFetch(`${base}${target}`, { method: "OPTIONS" })));
  await stop();
  await store.updateSettings({ requireApiKey: true });
  const settings = new DatabaseSync(path.join(rustDir, "db/data.sqlite"));
  const source = new DatabaseSync(path.join(nodeDir, "db/data.sqlite"), { readOnly: true });
  const { data } = source.prepare("SELECT data FROM settings").get();
  settings.prepare("UPDATE settings SET data = ?").run(data);
  source.close();
  settings.close();
  await start();
  for (const request of locked) await compare(request);
  await new Promise((done) => setTimeout(done, 1500));
  await stop();
  for (const [table, skip] of [["usageHistory", ["id", "timestamp"]], ["providerConnections", ["updatedAt"]]]) {
    const [node, rust] = [rows(nodeDir, table, skip), rows(rustDir, table, skip)];
    if (table === "usageHistory") withoutSecondImage(node, rust);
    check(`${table} count (${node.length})`, String(node.length), String(rust.length));
    for (let i = 0; i < Math.max(node.length, rust.length); i += 1) check(`${table} ${i}`, node[i], rust[i]);
  }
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
print(`MEDIA HTTP ${failed ? "FAIL" : "PASS"} ${passed}/${passed + failed}`);
process.exit(failed ? 1 : 0);
