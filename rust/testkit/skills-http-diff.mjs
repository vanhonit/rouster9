// What the agent skills (skills/*/SKILL.md) tell an AI to ask first: /v1/models/{kind}, one model,
// /v1/models/info and /v1/audio/voices. The original routes against the standalone Rust server, on
// copies of one database. Every key is made up and nothing leaves this machine.
// Usage (from rust/testkit, after `cargo build` in rust/app):
//   node --no-warnings --import ./b1-loader-register.mjs skills-http-diff.mjs [--selftest]
import { spawn } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { randomBytes } from "node:crypto";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const scratch = mkdtempSync(path.join(os.tmpdir(), "skills-http-diff-"));
const selftest = process.argv.includes("--selftest");
const port = 20447;
const base = `http://127.0.0.1:${port}`;
const secret = () => randomBytes(24).toString("hex");
const shared = { API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(), JWT_SECRET: secret(), INITIAL_PASSWORD: secret() };
const nodeDir = path.join(scratch, "node");
mkdirSync(nodeDir, { recursive: true });
writeFileSync(path.join(nodeDir, "machine-id"), "skills-http-diff-machine", { mode: 0o600 });
for (const name of Object.keys(process.env)) if (/_proxy$/i.test(name)) delete process.env[name];
Object.assign(process.env, shared, { HOME: scratch, DATA_DIR: nodeDir });
const realFetch = globalThis.fetch;
const print = (text) => process.stdout.write(`${text}\n`);

// The Edge voice list: refused once per side, then served.
const edgeVoices = [
  { ShortName: "vi-VN-HoaiMyNeural", FriendlyName: "Microsoft HoaiMy Online (Natural) - Vietnamese (Vietnam)", Locale: "vi-VN", Gender: "Female" },
  { ShortName: "en-US-GuyNeural", FriendlyName: "Microsoft Guy Online (Natural) - English (United States)", Locale: "en-US", Gender: "Male" },
  { ShortName: "zh-CN-liaoning-XiaobeiNeural", Locale: "zh-CN-liaoning", Gender: "Female" },
  { ShortName: "vi-VN-NamMinhNeural", FriendlyName: "", Locale: "vi-VN", Gender: "Male" },
];
let edgeStatus = 503;
const upstream = http.createServer((request, response) => {
  response.writeHead(edgeStatus, { "content-type": "application/json" });
  response.end(edgeStatus === 200 ? JSON.stringify(edgeVoices) : "busy");
});
await new Promise((done) => upstream.listen(0, "127.0.0.1", done));
const upstreamPort = upstream.address().port;

const load = (file) => import(pathToFileURL(path.join(root, file)).href);
console.log = () => {};
console.warn = () => {};
const store = await load("src/lib/db/index.js");
const { AI_PROVIDERS, ALIAS_TO_ID } = await load("src/shared/constants/providers.js");
const { PROVIDER_MODELS } = await load("open-sse/config/providerModels.js");
const models = await load("src/app/api/v1/models/[...model]/route.js");
const info = await load("src/app/api/v1/models/info/route.js");
const voices = await load("src/app/api/v1/audio/voices/route.js");
// Set after the modules: open-sse/utils/proxyFetch.js replaces the global `fetch`.
const guard = (url, init) => {
  const address = String(url).replace(/^https:\/\/speech\.platform\.bing\.com\//, `http://127.0.0.1:${upstreamPort}/`);
  if (!address.startsWith("http://127.0.0.1:")) throw new TypeError("fetch failed");
  return realFetch(address, init);
};
globalThis.fetch = guard;

let server;
async function start(state) {
  const dir = path.join(scratch, state);
  cpSync(nodeDir, dir, { recursive: true });
  const env = { PATH: process.env.PATH, ...shared, HOME: scratch, NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off", NROUTER_TEST_UPSTREAM_PORT: String(upstreamPort), NODE_ENV: "production", DATA_DIR: dir, HOST: "127.0.0.1", PORT: String(port) };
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
const shown = ["content-type", "access-control-allow-origin", "access-control-allow-methods", "access-control-allow-headers"];
async function outcome(answer) {
  return JSON.stringify([answer.status, shown.map((name) => answer.headers.get(name)), await answer.text()]);
}
async function compare(name, target, call, init = {}) {
  if (globalThis.fetch !== guard) throw new Error("the network guard was replaced");
  const node = await outcome(await call(new Request(`${base}${target}`, init)));
  let rust = await outcome(await realFetch(`${base}${target}`, init));
  if (selftest && passed === 3 && failed === 0) rust = `${rust} `;
  const status = JSON.parse(node)[0];
  statuses[status] = (statuses[status] ?? 0) + 1;
  if (node === rust) { passed += 1; return; }
  failed += 1;
  let at = 0;
  while (node[at] === rust[at]) at += 1;
  const cut = (text) => text.slice(Math.max(0, at - 120), at + 200);
  if (failed <= 12) print(`RED ${name} at ${at}\n  Node: ${cut(node)}\n  Rust: ${cut(rust)}`);
}
const KINDS = ["image", "tts", "stt", "embedding", "image-to-text", "web"];
const one = (id, headers) => {
  const parts = id.split("/");
  const target = `/v1/models/${parts.map(encodeURIComponent).join("/")}`;
  return compare(`model ${id}`, target, (request) => models.GET(request, { params: Promise.resolve({ model: parts }) }), { headers });
};
const lists = async (state, headers) => { for (const kind of KINDS) await compare(`${state} ${kind}`, `/v1/models/${kind}`, (request) => models.GET(request, { params: Promise.resolve({ model: [kind] }) }), { headers }); };
const about = (query) => compare(`info ${query}`, `/v1/models/info${query}`, info.GET);
const spoken = (query) => compare(`voices ${query}`, `/v1/audio/voices${query}`, voices.GET);

try {
  const seed = await import("./skills-cases.mjs");
  // OpenCode's list is fetched live; a chosen list keeps both sides off the network.
  await store.createProviderConnection({ provider: "opencode", authType: "apikey", name: "oc", apiKey: "fake-oc", isActive: false, providerSpecificData: { enabledModels: ["big-pickle"] } });
  await start("static");
  await lists("static");
  for (const id of ["cx/gpt-5.5", "nobody/x", "nope"]) await one(id);
  for (const query of seed.infoQueries({ AI_PROVIDERS, ALIAS_TO_ID, PROVIDER_MODELS })) await about(query);
  for (const query of ["", "?provider=nobody", "?provider=edge-tts"]) await spoken(query);
  edgeStatus = 200;
  for (const query of ["?provider=edge-tts", "?provider=edge-tts&lang=vi", "?provider=edge-tts&lang=xx", "?provider=edge-tts&lang=", "?provider=local-device", "?provider=local-device&lang=en"]) await spoken(query);
  for (const [target, route] of [["/v1/models/image", models], ["/v1/models/info", info], ["/v1/audio/voices", voices]]) await compare(`preflight ${target}`, target, route.OPTIONS, { method: "OPTIONS" });
  await stop();

  const key = await seed.connectEverything(store, AI_PROVIDERS, PROVIDER_MODELS);
  await start("connected");
  await lists("connected");
  const limited = { authorization: `Bearer ${key}` };
  await lists("limited key", limited);
  for (const id of ["team", "my combo", "oc/big-pickle", "cx/gpt-5.5", "cx/gpt-image-2.5", "nobody/x"]) await one(id);
  for (const id of ["cx/gpt-5.5", "oc/big-pickle"]) await one(id, limited);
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
print(`SKILLS HTTP ${failed ? "FAIL" : "PASS"} ${passed}/${passed + failed} ${JSON.stringify(statuses)}`);
process.exit(failed ? 1 : 0);
