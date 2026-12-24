// The Token Saver routes (/api/headroom/**, /api/pxpipe/**): the original handlers against the
// standalone Rust server, then one live chat through every saver that needs no Claude account.
// Headroom, Python and the PXPipe package are fakes in a temporary home: nothing is installed and
// nothing leaves this machine. POST /api/pxpipe/install is never called: it would run the real npm.
// Usage (from rust/testkit, after `cargo build` in rust/app):
//   node --no-warnings --import ./b1-loader-register.mjs saver-routes-diff.mjs [--selftest]
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import fs, { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const scratch = mkdtempSync(path.join(os.tmpdir(), "saver-routes-"));
const selftest = process.argv.includes("--selftest");
const print = (text) => process.stdout.write(`${text}\n`);
for (const folder of ["/usr/local/bin", "/opt/homebrew/bin", ...["3.10", "3.11", "3.12", "3.13"].map((version) => `/Library/Frameworks/Python.framework/Versions/${version}/bin`)]) {
  if (existsSync(path.join(folder, "headroom"))) {
    print("SAVER ROUTES NOT RUN: a real Headroom comes before the fake one on this machine");
    process.exit(2);
  }
}
const freePort = () => new Promise((done) => {
  const probe = http.createServer().listen(0, "127.0.0.1", () => {
    const { port } = probe.address();
    probe.close(() => done(port));
  });
});
const pause = (ms) => new Promise((done) => setTimeout(done, ms));
const [port, headroomPort] = [await freePort(), await freePort()];
const base = `http://127.0.0.1:${port}`;
const headroomUrl = `http://127.0.0.1:${headroomPort}`;
const secret = () => randomBytes(24).toString("hex");
const password = secret();
const shared = { API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(), JWT_SECRET: secret(), INITIAL_PASSWORD: password };

// ---- the fakes
const bin = path.join(scratch, ".local/bin");
mkdirSync(bin, { recursive: true });
const program = (name, text) => writeFileSync(path.join(bin, name), `#!${process.execPath}\n${text}`, { mode: 0o755 });
const installHeadroom = () => {
  program("headroom", `
const http = require("node:http");
const args = process.argv.slice(2);
if (process.env.JWT_SECRET && process.env.NROUTER_RUN_MODE) process.exit(9);
http.createServer((request, answer) => {
  let body = "";
  request.on("data", (part) => { body += part; }).on("end", () => {
    const send = (kind, text, status = 200) => { answer.writeHead(status, { "content-type": kind }); answer.end(text); };
    if (request.url === "/dashboard") return send("text/html", "<script>fetch('/stats');fetch('/stats-history?x=1');fetch('/health');fetch('/transformations/feed');fetch('/other')</script>");
    if (request.url === "/v1/compress") {
      const messages = JSON.parse(body).messages.map((message) => ({ ...message, content: message.content.replace("LONG ".repeat(200), "short ") }));
      return send("application/json", JSON.stringify({ messages, tokens_before: 300, tokens_after: 100, tokens_saved: 200 }));
    }
    if (request.url === "/missing") return send("text/plain", "none", 404);
    send("application/json", JSON.stringify({ url: request.url, args, cookie: Boolean(request.headers.cookie) }));
  });
}).listen(Number(args[2]), "127.0.0.1");
`);
  // Answers for pip as well, so no real package is ever touched.
  program("python3", `
const args = process.argv.slice(2).join(" ");
if (args === "--version") console.log("Python 3.13.1");
else if (args.startsWith("-m pip list")) console.log(JSON.stringify([{ name: "Headroom-AI", version: "1.2.3" }, { name: "torch", version: "2" }]));
else console.log("fake pip\\n\\n" + args);
`);
};
const installPxpipe = (dir) => {
  const folder = path.join(dir, "pxpipe/node_modules/pxpipe-proxy");
  mkdirSync(path.join(folder, "dist/core"), { recursive: true });
  writeFileSync(path.join(folder, "package.json"), JSON.stringify({ name: "pxpipe-proxy", version: "0.9.1", type: "module" }));
  writeFileSync(path.join(folder, "dist/core/library.js"), "console.log('noise');\nexport const transformAnthropicMessages = async ({ body }) => ({ applied: false, reason: 'below_min', body });\n");
};
const day = 86_400_000;
const now = Date.now();
const event = (ago, more) => JSON.stringify({ ts: now - ago, provider: "claude", model: "m", ...more });
const done = (ago, saved) => event(ago, { applied: true, reason: "applied", tokensBeforeEst: 900, tokensAfterEst: 900 - saved, tokensSavedEst: saved, imageCount: 2, durationMs: 31 });
const events = [done(60_000, 333), event(50_000, { applied: false, reason: "timeout" }), event(40_000, { applied: false, reason: "below_threshold" }), "{broken", "", done(day, 100), done(8 * day, 7), event(3 * day, { applied: false, reason: "transform_error" }), done(45 * day, 5)];
const dataDir = (name) => {
  const dir = path.join(scratch, name);
  for (const folder of ["db", "pxpipe", "headroom"]) mkdirSync(path.join(dir, folder), { recursive: true });
  writeFileSync(path.join(dir, "machine-id"), "saver-routes-machine", { mode: 0o600 });
  writeFileSync(path.join(dir, "pxpipe/events.jsonl"), `${events.slice(0, 5).join("\n")}\n`);
  writeFileSync(path.join(dir, "pxpipe/events.jsonl.1"), `${events.slice(5).join("\n")}\n`);
  writeFileSync(path.join(dir, "pxpipe/install.log"), "one\n\ntwo é\n");
  return dir;
};
const [nodeDir, rustDir] = [dataDir("node"), dataDir("rust")];
Object.assign(process.env, shared, { HOME: scratch, DATA_DIR: nodeDir });
delete process.env.HEADROOM_URL;
const realFetch = globalThis.fetch;
const load = (file) => import(pathToFileURL(path.join(root, file)).href);
for (const name of ["log", "warn", "error"]) console[name] = () => {};
// The original closes the Headroom log twice: at the end of the start (process.js:107), then again
// when the proxy exits (process.js:99). By then the number can belong to any other file or socket
// of this process, so the second close is counted and left out.
let doubleCloses = 0;
const logs = new Set();
const { openSync, closeSync } = fs;
fs.openSync = (file, ...more) => {
  const opened = openSync(file, ...more);
  if (String(file).startsWith(path.join(nodeDir, "headroom"))) logs.add(opened);
  return opened;
};
fs.closeSync = (opened) => {
  if (!logs.delete(opened) && new Error().stack.includes("headroom/process.js")) { doubleCloses += 1; return; }
  closeSync(opened);
};

let passed = 0;
let failed = 0;
function check(name, node, rust) {
  if (selftest && passed === 3 && failed === 0) rust = `${rust} `;
  if (node === rust) { passed += 1; return; }
  failed += 1;
  let at = 0;
  while (at < node.length && node[at] === rust[at]) at += 1;
  const cut = (text) => text.slice(Math.max(0, at - 100), at + 200);
  print(`RED ${name}\n  Node: ${cut(node)}\n  Rust: ${cut(rust)}`);
}
// Key order is not compared: the page reads names.
const sorted = (value) => {
  if (Array.isArray(value)) return value.map(sorted);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.keys(value).sort().map((key) => [key, sorted(value[key])]));
};
const normal = (status, text) => {
  let shown = text;
  try { shown = JSON.stringify(sorted(JSON.parse(text))); } catch { /* not JSON: compared as it is */ }
  return `${status} ${shown}`.replaceAll(nodeDir, "DATA").replaceAll(rustDir, "DATA")
    .replace(/"(pid|managedPid)":\d+/g, '"$1":"PID"').replace(/"loadedAt":\d+/g, '"loadedAt":"T"').replace(/"uptimeMs":\d+/g, '"uptimeMs":0')
    .replace(/"\d+ms \(/g, '"0ms (').replace(/,?"cookie":(true|false)/g, "");
};

const install = "install the fakes";
const steps = [
  ["GET", "/api/headroom/status"], ["POST", "/api/headroom/start"], ["POST", "/api/headroom/stop"],
  ["POST", "/api/headroom/extras", { extras: ["ml"] }],
  ["GET", "/api/pxpipe/status"], ["GET", "/api/pxpipe/health"], ["POST", "/api/pxpipe/start"], ["POST", "/api/pxpipe/restart"],
  ["GET", "/api/pxpipe/stats"], ["GET", "/api/pxpipe/stats?limit=2"], ["GET", "/api/pxpipe/logs"], ["GET", "/api/pxpipe/logs?limit=3"], ["GET", "/api/pxpipe/logs?limit=x"],
  [install],
  ["GET", "/api/headroom/status"], ["GET", "/api/headroom/extras"], ["DELETE", "/api/headroom/extras", { extras: ["proxy", 5] }], ["DELETE", "/api/headroom/extras"],
  ["POST", "/api/headroom/extras", { extras: ["ml", "--evil", "code"] }], ["GET", "/api/headroom/extras?log=1"],
  ["DELETE", "/api/headroom/extras", { extras: ["ml"] }], ["GET", "/api/headroom/extras?log=1"],
  ["POST", "/api/headroom/start"], ["POST", "/api/headroom/start"], ["GET", "/api/headroom/status"],
  ["GET", "/api/headroom/proxy/dashboard"], ["GET", "/api/headroom/proxy/stats?a=1"], ["GET", "/api/headroom/proxy/missing"],
  ["POST", "/api/headroom/restart"], ["POST", "/api/headroom/stop"], ["POST", "/api/headroom/stop"],
  ["GET", "/api/pxpipe/status"], ["GET", "/api/pxpipe/health"], ["GET", "/api/pxpipe/status"], ["POST", "/api/pxpipe/stop"], ["POST", "/api/pxpipe/stop"],
  ["POST", "/api/pxpipe/start"], ["POST", "/api/pxpipe/restart"], ["GET", "/api/pxpipe/status"],
];

const pids = new Set();
// Not with fetch: this asks a server that is going away, and Node 24's fetch throws outside the
// request (setTypeOfService EINVAL) when the connection closes at once.
const isUp = () => new Promise((done) => {
  http.get(`${headroomUrl}/health`, { agent: false }, (answer) => { answer.resume(); done(answer.statusCode === 200); }).on("error", () => done(false));
});
async function play(call, dir) {
  const answers = [];
  for (const [method, url, body] of steps) {
    if (method === install) { installHeadroom(); installPxpipe(dir); continue; }
    answers.push(await call(method, url, body && JSON.stringify(body)));
    const file = path.join(dir, "headroom/proxy.pid");
    if (existsSync(file)) pids.add(Number(readFileSync(file, "utf8")));
    if (url.endsWith("/stop")) for (let i = 0; i < 30 && await isUp(); i += 1) await pause(100);
  }
  return answers;
}

let server;
const seen = [];
const upstream = http.createServer((request, answer) => {
  let body = "";
  request.on("data", (part) => { body += part; }).on("end", () => {
    seen.push(body);
    answer.writeHead(200, { "content-type": "application/json" });
    answer.end(JSON.stringify({ id: "x", object: "chat.completion", created: 1, model: "m", choices: [{ index: 0, message: { role: "assistant", content: "fine" }, finish_reason: "stop" }], usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 } }));
  });
}).listen(0, "127.0.0.1");
await new Promise((ready) => upstream.once("listening", ready));

try {
  const routes = {};
  for (const name of ["headroom/status", "headroom/start", "headroom/stop", "headroom/restart", "headroom/extras", "headroom/proxy/[...path]", "pxpipe/status", "pxpipe/health", "pxpipe/stats", "pxpipe/logs", "pxpipe/start", "pxpipe/restart", "pxpipe/stop"]) {
    routes[name] = await load(`src/app/api/${name}/route.js`);
  }
  const lib = await load("src/lib/db/index.js");
  const { getAdapter } = await load("src/lib/db/driver.js");
  const own = "openai-compatible-chat-savers";
  const data = { prefix: "own", apiType: "chat", baseUrl: `http://127.0.0.1:${upstream.address().port}/v1`, nodeName: "Own" };
  await lib.createProviderNode({ id: own, type: "openai-compatible", name: "Own", ...data });
  await lib.createProviderConnection({ provider: own, authType: "apikey", name: "own", apiKey: "fake-secret", isActive: true, testStatus: "active", providerSpecificData: data });
  await lib.updateSettings({ headroomUrl, headroomCodeAware: true, headroomKompress: false, pxpipeAutoInstall: false });
  const db = await getAdapter();
  db.exec(`VACUUM INTO '${path.join(rustDir, "db/data.sqlite").replaceAll("'", "''")}'`);

  const fromNode = await play(async (method, url, body) => {
    const name = url.split("?")[0].slice("/api/".length);
    const [, rest] = /^headroom\/proxy\/(.+)$/.exec(name) ?? [];
    const request = new Request(`http://localhost${url}`, { method, body });
    const answer = await routes[rest ? "headroom/proxy/[...path]" : name][method](request, { params: Promise.resolve({ path: rest?.split("/") }) });
    return normal(answer.status, await answer.text());
  }, nodeDir);

  // The Rust side starts without the fakes as well.
  const { renameSync } = await import("node:fs");
  for (const name of ["headroom", "python3"]) renameSync(path.join(bin, name), path.join(scratch, `${name}.old`));
  const env = { PATH: process.env.PATH, ...shared, HOME: scratch, NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off", NODE_ENV: "production", DATA_DIR: rustDir, HOST: "127.0.0.1", PORT: String(port) };
  if (process.env.TZ) env.TZ = process.env.TZ;
  server = spawn(path.join(root, "rust/app/target/debug/record-launcher"), [], { env, stdio: "ignore" });
  for (let i = 0; i < 80 && !(await realFetch(`${base}/api/health`).then((answer) => answer.ok, () => false)); i += 1) await pause(250);
  const json = { "content-type": "application/json" };
  const login = await realFetch(`${base}/api/auth/login`, { method: "POST", headers: json, body: JSON.stringify({ password }) });
  if (!login.ok) throw new Error(`login ${login.status}`);
  const cookie = login.headers.get("set-cookie").split(";")[0];
  const raw = async (method, url, body) => {
    const answer = await realFetch(base + url, { method, body, headers: { cookie } });
    return [answer.status, await answer.text()];
  };
  const fromRust = await play(async (method, url, body) => normal(...await raw(method, url, body)), rustDir);
  steps.filter(([method]) => method !== install).forEach(([method, url, body], at) => {
    check(`${at} ${method} ${url} ${body ? JSON.stringify(body) : ""}`, fromNode[at], fromRust[at]);
  });

  // ---- stricter than the original
  // Paths that start programs answer 403 before the login is asked for (dashboardGuard.js:215).
  const localOnly = (url) => ["start", "stop", "proxy"].some((name) => url.startsWith(`/api/headroom/${name}`));
  for (const [method, url] of steps) if (url) check(`no session ${method} ${url}`, localOnly(url) ? "403" : "401", String((await realFetch(base + url, { method })).status));
  await raw("POST", "/api/headroom/start");
  const [, stats] = await raw("GET", "/api/headroom/proxy/stats");
  check("Headroom does not get the session", "false", String(JSON.parse(stats).cookie));
  const stranger = spawn("/bin/sleep", ["60"]);
  const pidFile = path.join(rustDir, "headroom/proxy.pid");
  const real = readFileSync(pidFile, "utf8");
  writeFileSync(pidFile, String(stranger.pid));
  check("a stranger's process is not stopped", "409 null", `${(await raw("POST", "/api/headroom/stop"))[0]} ${stranger.exitCode ?? stranger.signalCode}`);
  stranger.kill();
  writeFileSync(pidFile, real);

  // ---- the settings, then a chat with the savers on
  const change = async (body) => (await raw("PATCH", "/api/settings", JSON.stringify(body)))[0];
  for (const [status, body] of [
    [501, { reaAllowEnabled: true }], [400, { headroomUrl: "file:///etc" }], [400, { customPrompt: 5 }], [400, { customPromptConfig: { active: "x", presets: [] } }],
    [400, { customPromptConfig: { active: "a", presets: [{ name: "a", system: "s", pairs: [{ user: "u", assistant: " " }] }] } }],
    [200, { headroomEnabled: true, cavemanEnabled: true, cavemanLevel: "lite", ponytailEnabled: true, ponytailLevel: "lite", customPromptEnabled: true, pxpipeEnabled: true, customPromptConfig: { active: "a", presets: [{ name: "a", system: "MY OWN PROMPT", pairs: [{ user: "hi", assistant: "hello" }] }] } }],
  ]) check(`settings ${JSON.stringify(body).slice(0, 60)}`, String(status), String(await change(body)));
  const { key } = JSON.parse((await raw("POST", "/api/keys", JSON.stringify({ name: "test" })))[1]);
  const auth = { authorization: `Bearer ${key}` };
  const chat = async (headers = {}) => {
    seen.length = 0;
    const body = JSON.stringify({ model: "own/m", stream: false, messages: [{ role: "user", content: `${"LONG ".repeat(200)}question` }] });
    const answer = await realFetch(`${base}/v1/chat/completions`, { method: "POST", headers: { ...json, ...auth, ...headers }, body });
    const text = await answer.text();
    if (!answer.ok || seen.length !== 1) throw new Error(`chat ${answer.status} ${seen.length} ${text.slice(0, 300)}`);
    return JSON.parse(seen[0]).messages;
  };
  const { CAVEMAN_PROMPTS } = await load("open-sse/rtk/cavemanPrompts.js");
  const { PONYTAIL_PROMPTS } = await load("open-sse/rtk/ponytailPrompt.js");
  const example = [{ role: "user", content: "hi" }, { role: "assistant", content: "hello" }];
  const system = (...parts) => ({ role: "system", content: parts.join("\n\n") });
  check("a chat with every saver", JSON.stringify([system(CAVEMAN_PROMPTS.lite, PONYTAIL_PROMPTS.lite, "MY OWN PROMPT"), ...example, { role: "user", content: "short question" }]), JSON.stringify(await chat()));
  const long = { role: "user", content: `${"LONG ".repeat(200)}question` };
  check("the client's header leaves only the own prompt", JSON.stringify([system("MY OWN PROMPT"), ...example, long]), JSON.stringify(await chat({ "x-9router-token-saver": "off" })));
  await raw("POST", "/api/headroom/stop");
  check("without Headroom the chat goes on", JSON.stringify(long), JSON.stringify((await chat()).at(-1)));
} catch (error) {
  failed += 1;
  print(`BROKEN ${error.stack}`);
} finally {
  server?.kill("SIGTERM");
  upstream.close();
  if (await isUp()) for (const pid of pids) try { process.kill(pid, "SIGKILL"); } catch { /* gone already */ }
}
if (doubleCloses) print(`note: the original closed the Headroom log twice ${doubleCloses} time(s) (process.js:99)`);
print(`SAVER ROUTES ${failed ? "FAIL" : "PASS"} ${passed}/${passed + failed}`);
process.exit(failed ? 1 : 0);
