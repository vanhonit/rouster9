// The live usage stream of the standalone Rust server, driven by a real chat through a fake
// provider on this machine: the first events, the change while the chat runs, the new totals, and a
// stop with the page still open. Usage: node --no-warnings rust/testkit/live-usage-check.mjs
import { spawn } from "node:child_process";
import { randomBytes, randomUUID } from "node:crypto";
import { mkdtempSync } from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const scratch = mkdtempSync(path.join(os.tmpdir(), "live-usage-"));
const port = 20450;
const base = `http://127.0.0.1:${port}`;
const secret = () => randomBytes(24).toString("hex");
const password = secret();
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
let bad = 0;
const check = (name, ok, detail = "") => { bad += ok ? 0 : 1; console.log(`${ok ? "ok " : "RED"} ${name} ${ok ? "" : detail}`); };
const upstream = http.createServer((request, answer) => {
  request.resume().on("end", async () => {
    await sleep(700);
    answer.setHeader("content-type", "application/json");
    answer.end(JSON.stringify({ id: "c", object: "chat.completion", created: 1, model: "m", choices: [{ index: 0, message: { role: "assistant", content: "hi" }, finish_reason: "stop" }], usage: { prompt_tokens: 1234, completion_tokens: 56, total_tokens: 1290 } }));
  });
}).listen(0, "127.0.0.1");
await new Promise((done) => upstream.once("listening", done));
const server = spawn(path.join(root, "rust/app/target/debug/record-launcher"), [], {
  stdio: "ignore",
  env: { PATH: process.env.PATH, HOME: scratch, DATA_DIR: scratch, NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off", NODE_ENV: "production", HOST: "127.0.0.1", PORT: String(port), INITIAL_PASSWORD: password, JWT_SECRET: secret(), API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret() },
});
const stopped = new Promise((done) => server.once("exit", done));
try {
  for (let i = 0; i < 80; i += 1) { if (await fetch(`${base}/api/health`).then((a) => a.ok, () => false)) break; await sleep(250); }
  const login = await fetch(`${base}/api/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ password }) });
  const cookie = login.headers.get("set-cookie").split(";")[0];
  const post = (url, body, headers = { cookie }) => fetch(base + url, { method: "POST", headers: { "content-type": "application/json", ...headers }, body: JSON.stringify(body) });
  const { key } = await (await post("/api/keys", { name: "live" })).json();
  const provider = `openai-compatible-chat-${randomUUID()}`;
  const db = new DatabaseSync(path.join(scratch, "db/data.sqlite"));
  const insert = (table, row) => db.prepare(`INSERT INTO ${table} (${Object.keys(row)}) VALUES (${Object.keys(row).map(() => "?")})`).run(...Object.values(row));
  const now = new Date().toISOString();
  const own = { prefix: "fake", apiType: "chat", baseUrl: `http://127.0.0.1:${upstream.address().port}/v1` };
  insert("providerNodes", { id: provider, type: "openai-compatible", name: "fake", data: JSON.stringify(own), createdAt: now, updatedAt: now });
  insert("providerConnections", { id: "c1", provider, authType: "apikey", name: "fake", priority: 1, isActive: 1, data: JSON.stringify({ apiKey: "fake", testStatus: "active", providerSpecificData: own }), createdAt: now, updatedAt: now });
  db.close();

  check("no session", (await fetch(`${base}/api/usage/stream`)).status === 401);
  const events = [];
  const open = await fetch(`${base}/api/usage/stream`, { headers: { cookie } });
  check("event stream", open.headers.get("content-type") === "text/event-stream");
  const reading = (async () => {
    let text = "";
    try {
      for await (const chunk of open.body.pipeThrough(new TextDecoderStream())) {
        text += chunk;
        for (let at = text.indexOf("\n\n"); at >= 0; at = text.indexOf("\n\n")) {
          const block = text.slice(0, at);
          text = text.slice(at + 2);
          const data = block.split("\n").find((line) => line.startsWith("data: "));
          if (data) events.push({ kind: block.startsWith("event: activity") ? "activity" : "stats", data: JSON.parse(data.slice(6)), at: Date.now() });
        }
      }
    } catch { /* cut off by the stop */ }
  })();
  await sleep(600);
  check("first events", events[0]?.kind === "activity" && events[0].data.length === 0 && events[1]?.kind === "stats" && events[1].data.totalRequests === 0, JSON.stringify(events).slice(0, 300));
  const before = events.length;
  const chat = await post("/v1/chat/completions", { model: "fake/m", stream: false, messages: [{ role: "user", content: "hi" }] }, { authorization: `Bearer ${key}` });
  const answered = Date.now();
  check("chat", chat.status === 200, await chat.text());
  await sleep(1500);
  const fresh = events.slice(before);
  check("busy while the chat runs", fresh.some((e) => e.kind === "activity" && e.data.includes(provider) && e.at < answered), JSON.stringify(fresh.map((e) => e.kind)));
  check("idle afterwards", fresh.filter((e) => e.kind === "activity").at(-1)?.data.length === 0);
  const last = fresh.filter((e) => e.kind === "stats").at(-1)?.data;
  check("new totals", last?.totalRequests === 1 && last?.totalPromptTokens === 1234, JSON.stringify(last)?.slice(0, 300));
  const tried = async (model) => (await post("/api/models/test", { model })).json();
  const works = await tried("fake/m");
  check("model test", works.ok === true && works.status === 200 && works.latencyMs >= 700, JSON.stringify(works));
  const unknown = await tried("nobody/m");
  check("model test of an unknown provider", unknown.ok === false && unknown.error.startsWith("HTTP "), JSON.stringify(unknown));
  const asked = Date.now();
  server.kill("SIGTERM");
  await stopped;
  check("stops with the page open", Date.now() - asked < 3000, `${Date.now() - asked} ms`);
  await reading;
} catch (error) {
  check("run", false, error.stack);
} finally {
  server.kill("SIGKILL");
  upstream.close();
}
console.log(`LIVE USAGE ${bad ? "FAIL" : "PASS"}`);
process.exit(bad ? 1 : 0);
