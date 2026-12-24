// The console page: the same chats through the original handler and the standalone Rust server, then
// the lines both console pages would show; then the page's routes (list, live stream, clear, login).
// The gateway is a fake on this machine and every credential is generated for this run.
// Usage (from rust/testkit, after `cargo build` in rust/app):
//   node --no-warnings --import ./b1-loader-register.mjs console-log-diff.mjs [--selftest]
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const scratch = mkdtempSync(path.join(os.tmpdir(), "console-log-"));
const selftest = process.argv.includes("--selftest");
const secret = () => randomBytes(24).toString("hex");
const password = secret();
const shared = { API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(), JWT_SECRET: secret(), INITIAL_PASSWORD: password };
const [nodeDir, rustDir] = ["node", "rust"].map((name) => {
  const dir = path.join(scratch, name);
  mkdirSync(path.join(dir, "db"), { recursive: true });
  writeFileSync(path.join(dir, "machine-id"), "console-log-machine", { mode: 0o600 });
  return dir;
});
Object.assign(process.env, shared, { HOME: scratch, DATA_DIR: nodeDir, NODE_ENV: "production" });
delete process.env.LOG_LEVEL;
const print = (text) => process.stdout.write(`${text}\n`);
for (const name of ["log", "info", "warn", "error", "debug"]) console[name] = () => {};
const realFetch = globalThis.fetch;
const load = (file) => import(pathToFileURL(path.join(root, file)).href);
const pause = (ms) => new Promise((done) => setTimeout(done, ms));

let passed = 0;
let failed = 0;
function check(name, node, rust) {
  [node, rust] = [node, rust].map((value) => (typeof value === "string" ? value : JSON.stringify(value, null, 1)));
  if (selftest && passed === 1 && failed === 0) rust = `${rust} `;
  if (node === rust) { passed += 1; return; }
  failed += 1;
  print(`RED ${name}\n  Node: ${node}\n  Rust: ${rust}`);
}
// The clock and the durations differ between two runs.
const plain = (line) => line.replace(/^\[\d\d:\d\d:\d\d\]/, "[TIME]").replace(/\b\d+ms\b/g, "0ms").replace(/\b\d+(\.\d+)?s\b/g, "0s");

const gateway = http.createServer((request, answer) => {
  let body = "";
  request.on("data", (part) => { body += part; }).on("end", () => {
    const { model, stream } = JSON.parse(body);
    if (model === "broken") {
      answer.writeHead(400, { "content-type": "application/json" });
      return answer.end(JSON.stringify({ error: { message: "bad thing", type: "invalid_request_error" } }));
    }
    const usage = { prompt_tokens: 11, completion_tokens: 3, total_tokens: 14 };
    const head = { id: "x", created: 1, model };
    if (!stream) {
      answer.writeHead(200, { "content-type": "application/json" });
      return answer.end(JSON.stringify({ ...head, object: "chat.completion", choices: [{ index: 0, message: { role: "assistant", content: "fine" }, finish_reason: "stop" }], usage }));
    }
    answer.writeHead(200, { "content-type": "text/event-stream" });
    for (const [delta, finish, more] of [[{ role: "assistant", content: "fi" }, null], [{ content: "ne" }, null], [{}, "stop", { usage }]]) {
      answer.write(`data: ${JSON.stringify({ ...head, object: "chat.completion.chunk", choices: [{ index: 0, delta, finish_reason: finish }], ...more })}\n\n`);
    }
    answer.end("data: [DONE]\n\n");
  });
}).listen(0, "127.0.0.1");
await new Promise((ready) => gateway.once("listening", ready));

const user = [{ role: "user", content: "hi" }];
const tool = { type: "function", function: { name: "t", description: "d", parameters: { type: "object", properties: {} } } };
const chats = [
  ["a chat", { model: "own/m", stream: false, messages: user }],
  ["a chat with tools and thinking", { model: "own/m", stream: false, messages: [...user, { role: "assistant", content: "yes" }, ...user], tools: [tool, { ...tool, function: { ...tool.function, name: "u" } }], reasoning_effort: "high" }],
  ["a stream", { model: "own/m", stream: true, messages: user }],
  ["one conversation", { model: "own/m", stream: false, messages: user }, { "x-session-id": "conversation-one" }],
  ["another conversation", { model: "own/m", stream: false, messages: user }, { "x-session-id": "conversation-2" }],
  ["a refused chat", { model: "own/broken", stream: false, messages: user }],
  ["no model", { stream: false, messages: user }],
  ["no account", { model: "openai/gpt-5", stream: false, messages: user }],
  ["no key", { model: "own/m", stream: false, messages: user }, { authorization: "" }],
  ["a wrong key", { model: "own/m", stream: false, messages: user }, { authorization: "Bearer sk-wrong" }],
];

let server;
try {
  const lib = await load("src/lib/db/index.js");
  const { getAdapter } = await load("src/lib/db/driver.js");
  const own = "openai-compatible-chat-own";
  const data = { prefix: "own", apiType: "chat", baseUrl: `http://127.0.0.1:${gateway.address().port}/v1`, nodeName: "Own" };
  await lib.createProviderNode({ id: own, type: "openai-compatible", name: "Own", ...data });
  await lib.createProviderConnection({ provider: own, authType: "apikey", name: "main", apiKey: "fake-secret", isActive: true, testStatus: "active", providerSpecificData: data });
  await lib.createCombo({ name: "team", kind: "llm", models: ["own/m", "own/other"] });
  await lib.updateSettings({ requireApiKey: true });
  const { key } = await lib.createApiKey("test", "console-log-machine");
  const db = await getAdapter();
  db.exec(`VACUUM INTO '${path.join(rustDir, "db/data.sqlite").replaceAll("'", "''")}'`);

  const probe = http.createServer().listen(0, "127.0.0.1");
  await new Promise((ready) => probe.once("listening", ready));
  const { port } = probe.address();
  await new Promise((done) => probe.close(done));
  const base = `http://127.0.0.1:${port}`;
  const env = { PATH: process.env.PATH, ...shared, HOME: scratch, NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off", NODE_ENV: "production", DATA_DIR: rustDir, HOST: "127.0.0.1", PORT: String(port) };
  if (process.env.TZ) env.TZ = process.env.TZ;
  server = spawn(path.join(root, "rust/app/target/debug/record-launcher"), [], { env, stdio: "ignore" });
  const up = () => realFetch(`${base}/api/health`).then((answer) => answer.ok, () => false);
  for (let i = 0; i < 80 && !(await up()); i += 1) await pause(250);
  const json = { "content-type": "application/json" };
  const login = await realFetch(`${base}/api/auth/login`, { method: "POST", headers: json, body: JSON.stringify({ password }) });
  if (!login.ok) throw new Error(`login ${login.status}`);
  const cookie = login.headers.get("set-cookie").split(";")[0];
  const logs = "/api/translator/console-logs";
  const rustPage = async (method = "GET") => (await realFetch(base + logs, { method, headers: { cookie } })).json();

  const buffer = await load("src/lib/consoleLogBuffer.js");
  const { handleChat } = await load("src/sse/handlers/chat.js");
  buffer.initConsoleLogCapture();

  // ---- the same chats, the same lines
  const play = async (send, body, more) => {
    const headers = { ...json, authorization: `Bearer ${key}`, ...more };
    if (!headers.authorization) delete headers.authorization;
    const answer = await send({ method: "POST", headers, body: JSON.stringify(body) });
    await answer.text();
    await pause(250);
    return answer.status;
  };
  const compare = async (name, body, more) => {
    buffer.clearConsoleLogs();
    await rustPage("DELETE");
    const node = await play((init) => handleChat(new Request("http://localhost/v1/chat/completions", init)), body, more);
    const rust = await play((init) => realFetch(`${base}/v1/chat/completions`, init), body, more);
    const [nodeLines, rustLines] = [buffer.getConsoleLogs(), (await rustPage()).logs];
    if (process.argv.includes("--show")) print(`${name}\n  ${rustLines.join("\n  ")}`);
    return [[node, ...nodeLines.map(plain)], [rust, ...rustLines.map(plain)]];
  };
  // Without a session the original colors by a random id, so only "one request, one dot" is compared.
  const oneDot = (lines) => {
    const dots = new Set(lines.map((line) => /^\[TIME\] ([🟢🔵🟣🟡🟠🔴⚪🟤]) /u.exec(line)?.[1]).filter(Boolean));
    return dots.size === 1 ? lines.map((line) => line.replace([...dots][0], "DOT")) : lines;
  };
  for (const [name, body, more] of chats) {
    const both = await compare(name, body, more);
    check(name, ...(more?.["x-session-id"] ? both : both.map(([status, ...lines]) => [status, ...oneDot(lines)])));
  }
  // Rust does not write every line of a combo: its first ones must be the original's.
  const [node, rust] = await compare("a combo", { model: "team", stream: false, messages: user });
  check("a combo", node.slice(0, 3), rust.slice(0, 3));

  // ---- the page itself
  await rustPage("DELETE");
  check("an empty page", { success: true, logs: [] }, await rustPage());
  const wrong = () => play((init) => realFetch(`${base}/v1/chat/completions`, init), chats[0][1], { authorization: "Bearer sk-wrong" });
  await wrong();
  const stop = new AbortController();
  const live = await realFetch(`${base}${logs}/stream`, { headers: { cookie }, signal: stop.signal });
  check("the stream's headers", ["text/event-stream", "no-cache, no-transform", "no"], ["content-type", "cache-control", "x-accel-buffering"].map((name) => live.headers.get(name)));
  let text = "";
  const reading = (async () => { for await (const part of live.body) text += Buffer.from(part).toString(); })().catch(() => {});
  const events = () => text.split("\n\n").filter((event) => event.startsWith("data: ")).map((event) => JSON.parse(event.slice(6)));
  const line = "[TIME] ⚠️  [AUTH] Invalid API key (requireApiKey=true)";
  await pause(300);
  check("the lines so far come first", [["init", line]], events().map(({ type, logs }) => [type, ...logs.map(plain)]));
  await wrong();
  check("a new line comes by itself", ["lines", line], [events().at(-1).type, ...(events().at(-1).lines ?? []).map(plain)]);
  await rustPage("DELETE");
  await pause(300);
  check("clearing tells the open page", { type: "clear" }, events().at(-1));
  await Promise.all(Array.from({ length: 230 }, wrong));
  check("the last 200 lines are kept", 200, (await rustPage()).logs.length);
  check("the open page got every line", 230, events().slice(3).flatMap((event) => event.lines ?? []).length);
  for (const [method, url] of [["GET", logs], ["DELETE", logs], ["GET", `${logs}/stream`]]) {
    check(`${method} ${url} needs the login`, 401, (await realFetch(base + url, { method })).status);
  }
  check("no secret in the lines", false, [key, password, "fake-secret"].some((value) => text.includes(value)));

  // ---- an open page does not hold the stop of the server up
  const started = Date.now();
  const gone = new Promise((done) => server.once("exit", done));
  server.kill("SIGTERM");
  await gone;
  check("the server stops with a page open", true, Date.now() - started < 5000);
  stop.abort();
  await reading;
} catch (error) {
  failed += 1;
  print(`BROKEN ${error.stack}`);
} finally {
  server?.kill("SIGTERM");
  gateway.close();
}
print(`CONSOLE LOG ${failed ? "FAIL" : "PASS"} ${passed}/${passed + failed}`);
process.exit(failed ? 1 : 0);
