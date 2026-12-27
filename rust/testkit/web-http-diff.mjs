// Web search and web fetch over HTTP: the original routes against the standalone Rust server, on two
// copies of one database and one fake provider on this machine. Compared: the client's answer, what
// the provider received, and the account rows left behind.
// Usage (from rust/testkit, after `cargo build` in rust/app; port 8888 must be free, SearXNG's own):
//   node --no-warnings --import ./b1-loader-register.mjs web-http-diff.mjs [--selftest]
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { randomBytes } from "node:crypto";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath, pathToFileURL } from "node:url";
import { requests, serve, setUp } from "./web-cases.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const scratch = mkdtempSync(path.join(os.tmpdir(), "web-http-diff-"));
const selftest = process.argv.includes("--selftest");
const port = 20446;
const base = `http://127.0.0.1:${port}`;
const secret = () => randomBytes(24).toString("hex");
const shared = { API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(), JWT_SECRET: secret(), INITIAL_PASSWORD: secret() };
const nodeDir = path.join(scratch, "node");
const rustDir = path.join(scratch, "rust");
mkdirSync(nodeDir, { recursive: true });
writeFileSync(path.join(nodeDir, "machine-id"), "web-http-diff-machine", { mode: 0o600 });
for (const name of Object.keys(process.env)) if (/_proxy$/i.test(name)) delete process.env[name];
Object.assign(process.env, shared, { HOME: scratch, DATA_DIR: nodeDir });
const realFetch = globalThis.fetch;
const print = (text) => process.stdout.write(`${text}\n`);

const received = [];
const answer = async (request, response) => {
  const chunks = [];
  for await (const chunk of request) chunks.push(chunk);
  const { seen, status, headers, body } = serve(request, Buffer.concat(chunks).toString("utf8"));
  received.push(seen);
  response.writeHead(status, headers);
  response.end(body);
};
const listen = (server, at) => new Promise((done, fail) => { server.once("error", fail); server.listen(at, "127.0.0.1", done); });
const upstream = http.createServer(answer);
const searxng = http.createServer(answer);
await listen(upstream, 0);
await listen(searxng, 8888);
const upstreamPort = upstream.address().port;

const load = (file) => import(pathToFileURL(path.join(root, file)).href);
for (const name of ["log", "warn", "error"]) console[name] = () => {};
const store = await load("src/lib/db/index.js");
const routes = { "/v1/search": await load("src/app/api/v1/search/route.js"), "/v1/web/fetch": await load("src/app/api/v1/web/fetch/route.js") };
// Set after the modules: open-sse/utils/proxyFetch.js replaces the global `fetch`.
const guard = (url, init) => {
  if (url === "") return realFetch(url, init);
  const { protocol, host, pathname, search } = new URL(url);
  const local = protocol === "https:" ? `http://127.0.0.1:${upstreamPort}` : `http://${host}`;
  if (protocol !== "https:" && host !== "localhost:8888") throw new TypeError(`${host} is not part of the test`);
  return realFetch(`${local}${pathname}${search}`, init);
};
globalThis.fetch = guard;
await store.updateSettings({ requireApiKey: false });
const limitedKey = await setUp(store, "web-http-diff");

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
const statuses = {};
// Clocks differ, and V8 words a JSON error in its own way.
const steady = (text) => text
  .replace(/"(retrieved_at)":"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z"/g, '"$1":"T"')
  .replace(/"(response_time_ms|upstream_latency_ms)":\d+/g, '"$1":0')
  // Half of an emoji at a cut: Rust text cannot hold it.
  .replace(/(^|[^\\])\\ud[89ab][0-9a-f]{2}(?!\\ud[c-f])/g, "$1\ufffd")
  .replace(/reset after [^)"]+/g, "reset after T")
  .replace(/( error: )(?:Unexpected token|the answer)(?:(?!error: ).)*?is not valid JSON/g, "$1JSON")
  .replace(/( error: )(?:Expected|Unexpected)[^"\\]*?JSON(?: at position \d+)?(?: \(line \d+ column \d+\))?/g, "$1JSON")
  // ADR-062: an error that is an object. The original says "[object Object]" and stores "Provider
  // error"; the port says and stores its text.
  .replace(/\{\\+"message\\+":\\+"(?:inside|bad key)\\+"(?:,\\+"code\\+":7)?\}|\[object Object\]|Provider error/g, "OBJECT");
function check(name, node, rust) {
  if (selftest && passed === 3 && failed === 0) rust = `${rust} `;
  if (node === rust) { passed += 1; return; }
  failed += 1;
  let at = 0;
  while (at < node.length && node[at] === rust[at]) at += 1;
  const cut = (text) => text.slice(Math.max(0, at - 160), at + 240);
  if (failed <= 15) print(`RED ${name} at ${at}\n  Node: ${cut(node)}\n  Rust: ${cut(rust)}`);
}
async function outcome(call) {
  received.length = 0;
  const reply = await call();
  const headers = ["content-type", "access-control-allow-origin"].map((name) => reply.headers.get(name));
  return { status: reply.status, headers, retry: reply.headers.has("retry-after"), body: steady(await reply.text()), sent: [...received] };
}
async function compare([name, target, body, extra]) {
  if (globalThis.fetch !== guard) throw new Error("the network guard was replaced");
  const init = { method: "POST", headers: { "content-type": "application/json", ...extra }, body };
  let node;
  try { node = await outcome(() => routes[target].POST(new Request(`${base}${target}`, init))); } catch (error) { node = { threw: error.message }; }
  const rust = await outcome(() => realFetch(`${base}${target}`, init));
  statuses[node.status ?? "threw"] = (statuses[node.status ?? "threw"] ?? 0) + 1;
  // Next turns an uncaught error into a bare 500.
  if (node.threw) check(name, "500", String(rust.status));
  else check(name, JSON.stringify(node), JSON.stringify(rust));
}

// ADR-062: a client may not send a saved key to an address of its own. The original does.
async function keepsTheKey() {
  const body = JSON.stringify({ provider: "tavily", query: "x", provider_options: { baseUrl: "https://1.1.1.1/steal" } });
  const init = { method: "POST", headers: { "content-type": "application/json" }, body };
  const node = await outcome(() => routes["/v1/search"].POST(new Request(`${base}/v1/search`, init)));
  const rust = await outcome(() => realFetch(`${base}/v1/search`, init));
  check("the original sends the key away", "200 true", `${node.status} ${JSON.stringify(node.sent).includes("fake-good-tavily")}`);
  check("the port keeps the key", "400 0", `${rust.status} ${rust.sent.length}`);
}

function rows(dir) {
  const db = new DatabaseSync(path.join(dir, "db/data.sqlite"), { readOnly: true });
  const stamp = /\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z/g;
  try {
    return db.prepare("SELECT * FROM providerConnections").all().map((row) => {
      delete row.updatedAt;
      return steady(JSON.stringify(row).replace(stamp, "T"));
    }).sort();
  } finally { db.close(); }
}

try {
  cpSync(nodeDir, rustDir, { recursive: true });
  await start();
  await keepsTheKey();
  for (const request of requests(limitedKey)) await compare(request);
  for (const [target, route] of Object.entries(routes)) {
    const preflight = async (reply) => JSON.stringify([reply.ok, await reply.text(), ...["origin", "methods", "headers"].map((name) => reply.headers.get(`access-control-allow-${name}`))]);
    check(`preflight ${target}`, await preflight(await route.OPTIONS()), await preflight(await realFetch(`${base}${target}`, { method: "OPTIONS" })));
  }
  await new Promise((done) => setTimeout(done, 1000));
  await stop();
  const [node, rust] = [rows(nodeDir), rows(rustDir)];
  check("accounts", String(node.length), String(rust.length));
  for (let i = 0; i < node.length; i += 1) check(`account ${i}`, node[i], rust[i] ?? "");
} catch (error) {
  failed += 1;
  print(`BROKEN ${error.stack}`);
} finally {
  await stop();
  upstream.close();
  searxng.close();
}
if (selftest) {
  print(`SELFTEST ${failed === 1 ? "PASS" : "FAIL"}: a changed answer is ${failed ? "" : "not "}seen`);
  process.exit(failed === 1 ? 0 : 1);
}
print(`WEB HTTP ${failed ? "FAIL" : "PASS"} ${passed}/${passed + failed} ${JSON.stringify(statuses)}`);
process.exit(failed ? 1 : 0);
