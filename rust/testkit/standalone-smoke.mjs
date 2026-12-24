// Standalone ADR-055 smoke. Uses isolated scratch HOME/DATA_DIR and generated secrets.
// Proves the Rust-only front door never starts Node or admits a remote chat caller.
// Usage: node rust/testkit/standalone-smoke.mjs
import { spawn, execFile } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, readFileSync, rmSync, statSync } from "node:fs";
import { mkdir, open } from "node:fs/promises";
import { createServer } from "node:net";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import process from "node:process";

const root = resolve(fileURLToPath(import.meta.url), "../../..");
const run = join(root, "rust/testkit/.scratch/standalone-smoke", `run-${process.pid}-${Date.now()}`);
const home = join(run, "home");
const data = join(run, "data");
const neverPorts = new Set([20127, 20128]);
let failures = 0;
let child = null;
function pass(name, detail) { console.log(`PASS ${name}: ${detail}`); }
function fail(name, detail) { failures += 1; console.log(`FAIL ${name}: ${detail}`); }
function command(bin, args, timeout = 10000) {
  return new Promise(resolveCommand => execFile(bin, args, { timeout }, (error, stdout, stderr) => resolveCommand({ error, stdout: String(stdout), stderr: String(stderr) })));
}
async function freePort() {
  for (let port = 20231; port < 20432; port += 1) {
    if (neverPorts.has(port)) continue;
    const free = await new Promise(resolveFree => {
      const server = createServer();
      server.once("error", () => resolveFree(false));
      server.once("listening", () => server.close(() => resolveFree(true)));
      server.listen(port, "127.0.0.1");
    });
    if (free) return port;
  }
  throw new Error("no free port >= 20231");
}
async function fetchText(url, options = {}) {
  const response = await fetch(url, { ...options, redirect: "manual", signal: AbortSignal.timeout(5000) });
  return { response, text: await response.text() };
}
function secret(bytes = 32) { return randomBytes(bytes).toString("hex"); }
function binaryPath() {
  const override = process.env.NROUTER_SMOKE_BINARY;
  const candidates = override ? [override] : [join(root, "rust/app/target/debug/record-launcher"), join(root, "rust/target/debug/record-launcher")];
  return candidates.find(path => { try { statSync(path); return true; } catch { return false; } });
}
async function main() {
  const binary = binaryPath();
  if (!binary || !existsSync(binary)) { fail("binary", "record-launcher build not found"); return; }
  await mkdir(home, { recursive: true });
  await mkdir(data, { recursive: true });
  const port = await freePort();
  const env = {};
  for (const key of ["TMPDIR", "LANG", "LC_ALL"]) if (process.env[key] !== undefined) env[key] = process.env[key];
  // The front door runs with a PATH that holds no node binary: a start that needs Node must fail.
  env.PATH = "/usr/bin:/bin:/usr/sbin:/sbin";
  if (env.PATH.split(":").some(dir => existsSync(join(dir, "node")))) { fail("no-node-path", "a system directory holds a node binary"); return; }
  pass("no-node-path", "the front door's PATH holds no node binary");
  const secrets = [secret(), secret(), secret(24), randomBytes(16).toString("base64url")];
  Object.assign(env, { HOME: home, NROUTER_RUN_MODE: "standalone", MODEL_CATALOG_SYNC: "off", NODE_ENV: "production", DATA_DIR: data, JWT_SECRET: secrets[0], API_KEY_SECRET: secrets[1], MACHINE_ID_SALT: secrets[2], INITIAL_PASSWORD: secrets[3], HOST: "127.0.0.1", PORT: String(port), NO_PROXY: "127.0.0.1,localhost" });
  if (Object.keys(env).some(key => key.startsWith("RUST_ANYTHING_") || key === "FRONT_DOOR_SHARED_SANDBOX")) { fail("env-allowlist", "forbidden variable present"); return; }
  pass("env-allowlist", `${Object.keys(env).length} variables, generated secrets`);
  const stdoutPath = join(run, "stdout.log");
  const stderrPath = join(run, "stderr.log");
  const stdout = await open(stdoutPath, "w");
  const stderr = await open(stderrPath, "w");
  child = spawn(binary, [], { cwd: root, env, stdio: ["ignore", stdout.fd, stderr.fd] });
  await stdout.close(); await stderr.close();
  const base = `http://127.0.0.1:${port}`;
  let ready = false;
  for (let i = 0; i < 360 && child.exitCode === null; i += 1) {
    try { if ((await fetchText(`${base}/api/health`)).response.status === 200) { ready = true; break; } } catch { /* not up */ }
    await new Promise(resolveSleep => setTimeout(resolveSleep, 250));
  }
  if (!ready) { fail("startup", "no health response"); return; }
  pass("startup", `standalone on 127.0.0.1:${port} (pid ${child.pid})`);
  const health = await fetchText(`${base}/api/health`);
  health.response.status === 200 && health.text === '{"ok":true}' ? pass("health", `200 ${health.text}`) : fail("health", `${health.response.status} ${health.text}`);
  const version = await fetchText(`${base}/api/version`);
  const versionBody = JSON.parse(version.text);
  const sourceVersion = JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version;
  version.response.status === 200 && versionBody.currentVersion === sourceVersion && versionBody.hasUpdate === false && versionBody.latestVersion === null ? pass("version", `200 currentVersion=${versionBody.currentVersion}`) : fail("version", `${version.response.status} ${version.text}`);
  // The guard answers before the port gap, so the 501 is visible only with a session.
  const refused = '{"error":"Unauthorized"}';
  for (const [name, headers] of [["guard-no-cookie", {}], ["guard-bad-cookie", { cookie: "auth_token=forged" }]]) {
    const answer = await fetchText(`${base}/api/__standalone_probe`, { headers });
    answer.response.status === 401 && answer.text === refused ? pass(name, `401 ${answer.text}`) : fail(name, `${answer.response.status} ${answer.text}`);
  }
  const login = await fetchText(`${base}/api/auth/login`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ password: secrets[3] }) });
  const session = login.response.headers.getSetCookie().find(line => line.startsWith("auth_token="))?.split(";")[0] ?? "";
  login.response.status === 200 && session ? pass("login", "200 with a session cookie") : fail("login", `${login.response.status}`);
  if (session) secrets.push(session.slice("auth_token=".length));
  const unknown = await fetchText(`${base}/api/__standalone_probe`, { headers: { cookie: session } });
  let unknownBody; try { unknownBody = JSON.parse(unknown.text); } catch { unknownBody = null; }
  unknown.response.status === 501 && typeof unknownBody?.error === "string" && unknownBody.code === "rust_port_gap" ? pass("unported-route", `501 ${unknown.text}`) : fail("unported-route", `${unknown.response.status} ${unknown.text}`);
  const remote = await fetchText(`${base}/v1/chat/completions?key=fake-query-value`, { method: "POST", headers: { "content-type": "application/json", "x-forwarded-for": "203.0.113.7" }, body: "not json" });
  remote.response.status === 401 && remote.text === '{"error":"API key required for remote API access"}' ? pass("remote-chat", "401 exact guard refusal before body parsing") : fail("remote-chat", `${remote.response.status} ${remote.text}`);
  const ps = await command("ps", ["-axo", "pid=,ppid=,command="]);
  const rows = ps.stdout.split("\n").filter(line => line.trim());
  const descendants = rows.filter(line => Number(line.trim().split(/\s+/)[1]) === child.pid);
  descendants.length === 0 ? pass("no-child", "front door has no child processes") : fail("no-child", descendants.join(" | "));
  const sqlite = join(data, "db/data.sqlite");
  const lsof = await command("lsof", ["-w", "-Fn", sqlite]);
  const holders = lsof.stdout.split("\n").filter(line => line.startsWith("p")).map(line => Number(line.slice(1)));
  const uniqueHolders = [...new Set(holders)];
  uniqueHolders.length === 1 && uniqueHolders[0] === child.pid ? pass("sqlite-owner", `only pid ${child.pid} holds sqlite`) : fail("sqlite-owner", `holders=${uniqueHolders.join(",") || "none"}`);
  const exited = new Promise(resolveExit => child.once("exit", (code, signal) => resolveExit({ code, signal })));
  child.kill("SIGTERM");
  const outcome = await Promise.race([exited, new Promise(resolveTimeout => setTimeout(() => resolveTimeout(null), 25000))]);
  outcome?.code === 0 ? pass("sigterm", "exit 0") : fail("sigterm", outcome ? `code=${outcome.code} signal=${outcome.signal}` : "timeout");
  const integrity = await command("sqlite3", [sqlite, "PRAGMA integrity_check;"]);
  integrity.stdout.trim() === "ok" ? pass("integrity", "integrity_check=ok") : fail("integrity", integrity.stdout || integrity.stderr || "sqlite3 unavailable");
  const logs = `${await (await open(stdoutPath, "r")).readFile("utf8")}\n${await (await open(stderrPath, "r")).readFile("utf8")}`;
  secrets.every(value => !logs.includes(value)) ? pass("no-secrets", "generated secrets absent from logs") : fail("no-secrets", "generated secret found in logs");
}
try { await main(); } catch (error) { fail("harness", error.stack || String(error)); }
finally {
  if (child && child.exitCode === null && child.signalCode === null) { child.kill("SIGKILL"); failures += 1; console.log("FAIL cleanup: killed front door after harness error"); }
  if (failures === 0) { rmSync(run, { recursive: true, force: true }); console.log("SMOKE PASS: standalone health/version, no child, port gaps, remote chat refusal, sqlite integrity, clean shutdown"); }
  else console.log(`SMOKE FAIL: ${failures} check(s) failed; run directory kept: ${run}`);
}
process.exit(failures ? 1 : 0);
