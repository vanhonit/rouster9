// Standalone guard differential (ADR-055): the same requests to the ORIGINAL Next standalone
// server and to the Rust standalone, each on its own fresh DATA_DIR with the same generated
// secrets. A refusal or redirect must match in status, body, location and mimo Set-Cookie. An
// admitted request must be admitted by both; its body is not compared (Rust answers 501 for an
// unported route). No request that would start a tunnel, a process or a shutdown is ever sent
// with valid access.
// Usage: node rust/testkit/standalone-guard-diff.mjs
//   NROUTER_SMOKE_BINARY, NROUTER_SMOKE_STANDALONE_DIR override the two builds.
import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, openSync, rmSync } from "node:fs";
import { request } from "node:http";
import { createServer } from "node:net";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(fileURLToPath(import.meta.url), "../../..");
const binary = process.env.NROUTER_SMOKE_BINARY ?? join(root, "rust/target/debug/record-launcher");
const fallbackBinary = join(root, "rust/app/target/debug/record-launcher");
const nodeDir = process.env.NROUTER_SMOKE_STANDALONE_DIR
  ?? join(homedir(), ".hermes/cache/scratch/run-p3-5/dist/next-standalone");
const run = join(root, "rust/testkit/.scratch/standalone-guard-diff", `run-${process.pid}-${Date.now()}`);
const secret = () => randomBytes(32).toString("hex");
const password = randomBytes(16).toString("base64url");
const shared = {
  NODE_ENV: "production", JWT_SECRET: secret(), API_KEY_SECRET: secret(), MACHINE_ID_SALT: secret(),
  INITIAL_PASSWORD: password, NO_PROXY: "127.0.0.1,localhost",
};
const children = [];
let failures = 0;

async function freePort(from) {
  for (let port = from; port < from + 200; port += 1) {
    const free = await new Promise(done => {
      const server = createServer();
      server.once("error", () => done(false));
      server.once("listening", () => server.close(() => done(true)));
      server.listen(port, "127.0.0.1");
    });
    if (free) return port;
  }
  throw new Error(`no free port from ${from}`);
}

function send(port, { method = "GET", path, headers = {}, body }) {
  return new Promise((done, failed) => {
    const req = request({ host: "127.0.0.1", port, method, path, headers, timeout: 20000 }, res => {
      const chunks = [];
      res.on("data", chunk => chunks.push(chunk));
      res.on("end", () => done({ status: res.statusCode, headers: res.headers, body: Buffer.concat(chunks).toString() }));
    });
    req.on("timeout", () => req.destroy(new Error("timeout")));
    req.on("error", failed);
    req.end(body);
  });
}

async function start(name, command, args, cwd, port, extra) {
  const home = join(run, name, "home");
  const data = join(run, name, "data");
  mkdirSync(home, { recursive: true });
  mkdirSync(data, { recursive: true });
  const log = openSync(join(run, `${name}.log`), "w");
  const env = { PATH: "/usr/bin:/bin:/usr/sbin:/sbin", ...shared, HOME: home, DATA_DIR: data, PORT: String(port), ...extra };
  const child = spawn(command, args, { cwd, env, stdio: ["ignore", log, log] });
  children.push(child);
  for (let i = 0; i < 240 && child.exitCode === null; i += 1) {
    try { if ((await send(port, { path: "/api/health" })).status === 200) return; } catch { /* not up */ }
    await new Promise(wait => setTimeout(wait, 250));
  }
  throw new Error(`${name} did not start; see ${run}/${name}.log`);
}

async function login(port) {
  const answer = await send(port, {
    method: "POST", path: "/api/auth/login", headers: { "content-type": "application/json" },
    body: JSON.stringify({ password }),
  });
  const line = [].concat(answer.headers["set-cookie"] ?? []).find(cookie => cookie.startsWith("auth_token="));
  if (answer.status !== 200 || !line) throw new Error(`login on ${port}: ${answer.status}`);
  return line.split(";")[0];
}

const refusedBody = /Unauthorized|Local only|API key required for remote/;
// What the guard did, seen from outside. The port differs between the two servers.
function verdict(answer, port) {
  const redirect = answer.status >= 300 && answer.status < 400;
  const refused = (answer.status === 401 || answer.status === 403) && refusedBody.test(answer.body);
  const mimo = [].concat(answer.headers["set-cookie"] ?? []).filter(cookie => cookie.startsWith("9r_mimo_login="));
  if (!redirect && !refused) return { admitted: true, mimo };
  return {
    status: answer.status, mimo, body: refused ? answer.body : "",
    type: refused ? answer.headers["content-type"] : "",
    location: (answer.headers.location ?? "").replaceAll(`:${port}`, ":PORT"),
  };
}

const xff = { "x-forwarded-for": "203.0.113.7" };
const SESSION = "SESSION";
const cases = [
  ["keys, no cookie", { path: "/api/keys" }],
  ["keys, bad cookie", { path: "/api/keys", headers: { cookie: "auth_token=forged" } }],
  ["keys, session", { path: "/api/keys", headers: { cookie: SESSION } }],
  ["keys, session through a proxy", { path: "/api/keys", headers: { cookie: SESSION, ...xff } }],
  ["settings, no cookie", { path: "/api/settings" }],
  ["unknown api route, no cookie", { path: "/api/__probe" }],
  ["shutdown, no cookie", { method: "POST", path: "/api/shutdown" }],
  ["database export, no cookie", { path: "/api/settings/database" }],
  ["tunnel, no cookie", { method: "POST", path: "/api/tunnel/enable" }],
  ["tunnel, session, proxied", { method: "POST", path: "/api/tunnel/enable", headers: { cookie: SESSION, ...xff } }],
  ["tunnel, session, foreign origin", { method: "POST", path: "/api/tunnel/enable", headers: { cookie: SESSION, origin: "https://evil.example" } }],
  ["models, local", { path: "/v1/models" }],
  ["models, proxied", { path: "/v1/models", headers: xff }],
  ["models, proxied, unknown key", { path: "/v1/models", headers: { ...xff, authorization: "Bearer sk-unknown" } }],
  ["models, proxied, unknown query key", { path: "/v1/models?key=sk-unknown", headers: xff }],
  ["models, foreign origin", { path: "/v1/models", headers: { origin: "https://evil.example" } }],
  ["models, forged proof", { path: "/v1/models", headers: { ...xff, "x-9r-real-ip": "127.0.0.1", "x-9r-peer-token": "forged" } }],
  ["chat, proxied", { method: "POST", path: "/v1/chat/completions", headers: { ...xff, "content-type": "application/json" }, body: "not json" }],
  ["root", { path: "/" }],
  ["dashboard, no cookie", { path: "/dashboard" }],
  ["dashboard, bad cookie", { path: "/dashboard/keys?x=1", headers: { cookie: "auth_token=forged" } }],
  ["dashboard, session", { path: "/dashboard", headers: { cookie: SESSION } }],
  ["require-login is public", { path: "/api/settings/require-login", headers: xff }],
  ["keys, forged mimo cookie", { path: "/api/keys", headers: { cookie: "9r_mimo_login=forged" } }],
  ["status, forged mimo cookie", { path: "/api/auth/status", headers: { cookie: "9r_mimo_login=forged" } }],
];

try {
  const rustBinary = existsSync(binary) ? binary : fallbackBinary;
  const nodePort = await freePort(20450);
  const rustPort = await freePort(nodePort + 1);
  await start("node", process.execPath, ["custom-server.js"], nodeDir, nodePort, { HOSTNAME: "127.0.0.1" });
  await start("rust", rustBinary, [], root, rustPort, { HOST: "127.0.0.1", NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off" });
  const sessions = { [nodePort]: await login(nodePort), [rustPort]: await login(rustPort) };
  const ask = async (port, spec) => {
    const headers = { ...spec.headers };
    if (headers.cookie === SESSION) headers.cookie = sessions[port];
    return verdict(await send(port, { ...spec, headers }), port);
  };
  for (const [name, spec] of cases) {
    const node = JSON.stringify(await ask(nodePort, spec));
    const rust = JSON.stringify(await ask(rustPort, spec));
    if (node === rust) console.log(`SAME ${name}: ${node}`);
    else { failures += 1; console.log(`DIFF ${name}\n  node ${node}\n  rust ${rust}`); }
  }
  console.log("normalised: the port in location; not compared: bodies of admitted requests");
} catch (error) {
  failures += 1;
  console.log(`FAIL harness: ${error.stack ?? error}`);
} finally {
  for (const child of children) {
    if (child.exitCode !== null) continue;
    const exited = new Promise(done => child.once("exit", done));
    child.kill("SIGTERM");
    const timer = setTimeout(() => child.kill("SIGKILL"), 15000);
    await exited;
    clearTimeout(timer);
  }
}
console.log(failures ? `GUARD DIFF FAIL: ${failures}; logs in ${run}` : `GUARD DIFF PASS: ${cases.length} requests`);
if (!failures) rmSync(run, { recursive: true, force: true });
process.exit(failures ? 1 : 0);
