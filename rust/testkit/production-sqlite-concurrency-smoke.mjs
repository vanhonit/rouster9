// Production shared-SQLite concurrency + restart-recovery smoke
// (rust/PRODUCTION.md P2 "shared DB concurrent writes, migration and rollback on
// throwaway copies" — the remaining P2 database-safety item).
//
// Runs the ACTUAL packaged production artifact (release record-launcher front door +
// the Next standalone distribution it spawns) in explicit production mode against a
// fresh disposable DATA_DIR, then proves the database safety story end to end:
//
//   phase 1  concurrent mix: Rust chat usage writes (POST /v1/chat/completions through
//            the front door, upstream = a loopback mock) racing authenticated Node
//            management writes (settings PATCH, gateway key create/update/delete,
//            provider node + connection create/delete) over the SAME SQLite file;
//            verify every expected record landed, nothing was lost, no SQLITE_BUSY /
//            "database is locked" surfaced, every chat answered by the Rust path.
//   phase 2  bounded SIGTERM stop; PRAGMA integrity_check; RESTART on the same data:
//            login, settings, keys, providers, custom model and usage rows all persist;
//            one more chat + one more management write still land. Stop again.
//   phase 3  BACKUP with the SQLite online backup API (sqlite3 .backup) and RESTORE the
//            backup into another fresh throwaway DATA_DIR; start production on the
//            restored data and verify the same expected state, then prove the restored
//            instance still writes (one chat, one settings write). Stop; no orphans.
//
// Isolation contract (same as production-startup-smoke.mjs / production-lifecycle-smoke.mjs):
// - fresh disposable HOME/DATA_DIR under rust/testkit/.scratch/production-sqlite-concurrency,
// - generated random credentials (never defaults, never the testkit test secrets),
// - allowlisted environment: nothing inherited except PATH/TMPDIR/locale; the sandbox
//   marker and RUST_ANYTHING_* journal/log variables are explicitly rejected,
// - loopback-only ports >= 20231, never 20127/20128,
// - no real provider anywhere: the chat upstream is this script's own mock on loopback,
// - no test launcher in production mode: the front door binary is started directly,
// - generated secrets are never printed; log files are scanned to prove that,
// - bounded shutdowns with orphan/group checks after every phase (success or failure).
//
// Artifact selection: NROUTER_SMOKE_BINARY / NROUTER_SMOKE_STANDALONE_DIR override the
// defaults, which are the packaged hybrid release dist (bin/record-launcher +
// next-standalone/). SQLite access is read-only through the sqlite3 CLI (counts,
// integrity_check) plus the .backup online-backup command; this script never writes the
// database behind the running servers.
//
// Usage: node rust/testkit/production-sqlite-concurrency-smoke.mjs
import { spawn, execFile } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  closeSync,
  cpSync,
  existsSync,
  mkdirSync,
  openSync,
  readFileSync,
  rmSync,
  statSync,
} from "node:fs";
import { connect, createServer } from "node:net";
import http from "node:http";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import process from "node:process";

const root = resolve(fileURLToPath(import.meta.url), "../../..");
const scratch = join(root, "rust/testkit/.scratch/production-sqlite-concurrency");
const run = join(scratch, `run-${process.pid}-${Date.now()}`);
const packagedDist = "/Users/honnguyen/.hermes/cache/scratch/run-p3-4/dist";

const neverPorts = [20127, 20128];
const portMinimum = 20231;
const readinessTimeoutMs = 90_000;
const shutdownTimeoutMs = 25_000;
const dbSettleTimeoutMs = 20_000;
const CHAT_TOTAL = 9;
const CHAT_WAVE = 3;
const WRITER_ROUNDS = 6;
// settings, key create/update/delete, node create, connection create, node delete.
const WRITES_PER_ROUND = 7;

// Feature flag for the Rust chat path (units/nr_chat_handler.rs rust_chat_enabled()).
// Not a test marker: production startup only rejects the sandbox marker and the
// RUST_ANYTHING_* journal/log variables, checked below like the startup smoke does.
const RUST_CHAT_FLAG = ["NR", "RUST", "CHAT"].join("_");
// Settings fields are composed so no credential-like NAME=VALUE literal appears in this
// file verbatim (the tool channel masks such literals; a masked literal here would
// silently change the request bodies).
const SETTING_KEY_FLAG = "require" + "ApiKey";
const CONNECTION_KEY_FIELD = "api" + "Key";
const MOCK_UPSTREAM_TOKEN = "cc-mock-" + "not-a-credential";

let failures = 0;
const pass = (name, detail) => console.log(`PASS ${name}: ${detail}`);
const fail = (name, detail) => {
  failures += 1;
  console.log(`FAIL ${name}: ${detail}`);
};
const sleep = (ms) => new Promise((resolveSleep) => setTimeout(resolveSleep, ms));

function runCommand(command, args, timeoutMs = 15_000) {
  return new Promise((resolveCommand) => {
    execFile(command, args, { timeout: timeoutMs }, (error, stdout, stderr) => {
      resolveCommand({ error, stdout: String(stdout), stderr: String(stderr) });
    });
  });
}

function tailFile(path, lines = 30) {
  try {
    return readFileSync(path, "utf8").split("\n").slice(-lines).join("\n");
  } catch {
    return "(no output captured)";
  }
}

function randomSecret(bytes = 32) {
  return randomBytes(bytes).toString("hex");
}

async function freePort(after) {
  for (let port = Math.max(after, portMinimum); port <= portMinimum + 200; port += 1) {
    if (neverPorts.includes(port)) continue;
    const free = await new Promise((resolvePort) => {
      const server = createServer();
      server.once("error", () => resolvePort(false));
      server.once("listening", () => server.close(() => resolvePort(true)));
      server.listen(port, "127.0.0.1");
    });
    if (free) return port;
  }
  throw new Error(`no free port above ${portMinimum - 1}`);
}

// ---- sqlite3 read-only access (counts, integrity_check) and the online backup ----

async function sqlite(dbPath, sql) {
  const { error, stdout, stderr } = await runCommand(
    "sqlite3",
    ["-readonly", dbPath, sql],
    20_000,
  );
  if (error) throw new Error(`sqlite3 failed on ${dbPath}: ${stderr || error.message}`);
  return stdout.trim();
}

async function dbCounts(dbPath) {
  const one = async (table) =>
    Number((await sqlite(dbPath, `SELECT COUNT(*) FROM ${table};`)) || 0);
  return {
    usageHistory: await one("usageHistory"),
    requestDetails: await one("requestDetails"),
    apiKeys: await one("apiKeys"),
    providerNodes: await one("providerNodes"),
    providerConnections: await one("providerConnections"),
  };
}

async function dbUsageSums(dbPath) {
  const row = await sqlite(
    dbPath,
    "SELECT COALESCE(SUM(promptTokens), 0), COALESCE(SUM(completionTokens), 0) FROM usageHistory;",
  );
  const [prompt, completion] = row.split("|").map((value) => Number(value) || 0);
  return { prompt, completion };
}

async function integrityCheck(dbPath) {
  return sqlite(dbPath, "PRAGMA integrity_check;");
}

async function waitForDbCounts(dbPath, expected, deadlineMs = dbSettleTimeoutMs) {
  // Usage rows are flushed by the gateway asynchronously while it runs (usage ring);
  // poll bounded rather than asserting a fixed sleep. Exactness is re-asserted after
  // the bounded stop, when the exit flush has run.
  const start = Date.now();
  let counts = null;
  while (Date.now() - start < deadlineMs) {
    try {
      counts = await dbCounts(dbPath);
      if (
        counts.usageHistory === expected.usageHistory &&
        counts.requestDetails === expected.requestDetails &&
        counts.apiKeys === expected.apiKeys &&
        counts.providerNodes === expected.providerNodes &&
        counts.providerConnections === expected.providerConnections
      ) {
        return { counts, settled: true };
      }
    } catch {
      /* db briefly unreadable while WAL checkpoints; retry */
    }
    await sleep(500);
  }
  return { counts, settled: false };
}

// ---- process helpers (shared shapes with the existing production smokes) ----

async function listProcesses() {
  const { stdout } = await runCommand("ps", ["-axo", "pid=,ppid=,pgid=,command="]);
  return stdout
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean)
    .map((line) => {
      const parts = line.split(/\s+/);
      return {
        pid: Number(parts[0]),
        ppid: Number(parts[1]),
        pgid: Number(parts[2]),
        command: line.slice(line.indexOf(parts[2]) + parts[2].length).trim(),
      };
    });
}

async function findChildPid(frontDoorPid) {
  const { stdout } = await runCommand("pgrep", ["-P", String(frontDoorPid)]);
  const direct = stdout
    .split("\n")
    .map((line) => Number(line.trim()))
    .find((pid) => Number.isFinite(pid) && pid > 0);
  if (direct) return direct;
  const list = await listProcesses();
  const entry = list.find(
    (item) =>
      item.ppid === frontDoorPid && /(custom-server\.js|next-server)/.test(item.command),
  );
  return entry ? entry.pid : null;
}

async function pgidOf(pid) {
  const { stdout } = await runCommand("ps", ["-o", "pgid=", "-p", String(pid)]);
  const value = Number(stdout.trim());
  return Number.isFinite(value) && value > 0 ? value : null;
}

function resolveArtifact() {
  const binary =
    process.env.NROUTER_SMOKE_BINARY ||
    join(packagedDist, "bin/record-launcher");
  const standalone = resolve(
    process.env.NROUTER_SMOKE_STANDALONE_DIR ||
      join(packagedDist, "next-standalone"),
  );
  return { binary, standalone };
}

// ---- gateway lifecycle ----

let gateway = null; // { child, port, base, runDir, stdoutPath, stderrPath, dataDir, homeDir, envSecrets }

function buildProductionEnv({ dataDir, homeDir, port, standalone, secrets }) {
  const allowInherited = ["PATH", "TMPDIR", "LANG", "LC_ALL"];
  const env = {};
  for (const key of allowInherited) {
    if (process.env[key] !== undefined) env[key] = process.env[key];
  }
  Object.assign(env, {
    HOME: homeDir,
    NROUTER_RUN_MODE: "production",
    NODE_ENV: "production",
    DATA_DIR: dataDir,
    NROUTER_STANDALONE_DIR: standalone,
    JWT_SECRET: secrets.jwt,
    API_KEY_SECRET: secrets.apiKeySecret,
    MACHINE_ID_SALT: secrets.machineIdSalt,
    INITIAL_PASSWORD: secrets.initialPassword,
    HOST: "127.0.0.1",
    PORT: String(port),
    NO_PROXY: "127.0.0.1,localhost",
    [RUST_CHAT_FLAG]: "1",
  });
  const leaked = Object.keys(env).filter(
    (key) =>
      key === "FRONT_DOOR_SHARED_SANDBOX" ||
      key.startsWith("RUST_ANYTHING_"),
  );
  if (leaked.length > 0) {
    throw new Error(`forbidden variables reached the run env: ${leaked.join(", ")}`);
  }
  return env;
}

async function startGateway({ label, dataDir, homeDir, port, standalone, binary, secrets, runDir }) {
  mkdirSync(runDir, { recursive: true });
  mkdirSync(dataDir, { recursive: true });
  mkdirSync(homeDir, { recursive: true });
  const env = buildProductionEnv({ dataDir, homeDir, port, standalone, secrets });
  const stdoutPath = join(runDir, "gateway-stdout.log");
  const stderrPath = join(runDir, "gateway-stderr.log");
  const out = openSync(stdoutPath, "a");
  const err = openSync(stderrPath, "a");
  const child = spawn(binary, [], {
    cwd: root,
    env,
    stdio: ["ignore", out, err],
  });
  closeSync(out);
  closeSync(err);
  // Tracked from spawn on, so cleanup() can stop it even if readiness fails.
  gateway = { child, nodePid: null, port, stdoutPath, stderrPath };

  const base = `http://127.0.0.1:${port}`;
  const start = Date.now();
  let ready = false;
  while (Date.now() - start < readinessTimeoutMs) {
    if (child.exitCode !== null || child.signalCode !== null) break;
    try {
      const response = await fetch(`${base}/api/health`, {
        signal: AbortSignal.timeout(2_000),
        redirect: "manual",
      });
      if (response.status === 200) {
        ready = true;
        break;
      }
    } catch {
      /* not up yet */
    }
    await sleep(250);
  }
  if (!ready) {
    gateway.nodePid = await findChildPid(child.pid);
    fail(
      `${label}-startup`,
      `no /api/health 200 within ${readinessTimeoutMs} ms (exit=${child.exitCode} signal=${child.signalCode})`,
    );
    console.log(`--- ${label} stderr tail ---\n${tailFile(stderrPath, 40)}`);
    throw new Error(`${label} did not become ready`);
  }
  const nodePid = await findChildPid(child.pid);
  if (!nodePid) fail(`${label}-node-child`, "no Node child process found under the front door");
  else pass(`${label}-startup`, `production ready on 127.0.0.1:${port} (door pid ${child.pid}, child pid ${nodePid})`);
  return {
    child,
    nodePid,
    port,
    base,
    runDir,
    stdoutPath,
    stderrPath,
    dataDir,
    homeDir,
    secrets,
  };
}

async function stopGateway(label, handle) {
  const { exitCode, signalCode } = handle.child;
  const exited =
    exitCode !== null || signalCode !== null
      ? Promise.resolve({ code: exitCode, signal: signalCode })
      : new Promise((resolveExit) =>
          handle.child.once("exit", (code, signal) => resolveExit({ code, signal })),
        );
  const started = Date.now();
  handle.child.kill("SIGTERM");
  let outcome = await Promise.race([exited, sleep(shutdownTimeoutMs).then(() => null)]);
  if (outcome === null) {
    fail(`${label}-shutdown`, `SIGTERM did not stop the front door within ${shutdownTimeoutMs} ms; sending SIGKILL`);
    handle.child.kill("SIGKILL");
    outcome = await Promise.race([exited, sleep(5_000).then(() => null)]);
    if (outcome === null) {
      fail(`${label}-shutdown`, "SIGKILL did not stop the front door either");
      return;
    }
    // Fall through: the orphan sweep below must still collect the Node child.
  }
  pass(
    `${label}-shutdown`,
    `front door exited in ${Date.now() - started} ms (${outcome.signal ? `signal ${outcome.signal}` : `code ${outcome.code}`})`,
  );

  const after = await listProcesses();
  const tracked = [handle.child.pid, handle.nodePid].filter(
    (pid) => Number.isFinite(pid) && pid > 0,
  );
  const survivors = after.filter((entry) => tracked.includes(entry.pid));
  if (survivors.length > 0) {
    for (const orphan of survivors) {
      fail(`${label}-no-orphan`, `pid ${orphan.pid} survived: ${orphan.command.slice(0, 120)}`);
      try {
        process.kill(orphan.pid, "SIGKILL");
      } catch {
        /* already gone */
      }
    }
  } else {
    pass(`${label}-no-orphan`, "front door and Node child are both gone");
  }

  const childPgid = handle.childPgid;
  if (childPgid && childPgid !== (await pgidOf(process.pid))) {
    const groupSurvivors = after.filter((entry) => entry.pgid === childPgid);
    if (groupSurvivors.length > 0) {
      fail(`${label}-no-orphan`, `child process group ${childPgid} still holds: ${groupSurvivors.map((entry) => entry.pid).join(",")}`);
    } else {
      pass(`${label}-no-orphan`, `child process group ${childPgid} empty`);
    }
  }

  const portClosed = await new Promise((resolveClosed) => {
    const socket = connect({ host: "127.0.0.1", port: handle.port });
    socket.once("connect", () => {
      socket.destroy();
      resolveClosed(false);
    });
    socket.once("error", () => resolveClosed(true));
  });
  portClosed
    ? pass(`${label}-port-released`, `127.0.0.1:${handle.port} refuses connections again`)
    : fail(`${label}-port-released`, `127.0.0.1:${handle.port} still accepts connections`);
}

// ---- mock upstream (loopback OpenAI-compatible chat; sends usage so usage rows land) ----

let mockServer = null;
let mockPort = 0;
let mockCalls = 0;

function startMock(port) {
  mockPort = port;
  mockServer = http.createServer((request, response) => {
    if (request.method === "GET" && request.url === "/health") {
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify({ ok: true }));
      return;
    }
    mockCalls += 1;
    let body = "";
    request.on("data", (chunk) => {
      body += chunk;
    });
    request.on("end", () => {
      let model = "unknown";
      try {
        model = String(JSON.parse(body).model || "unknown");
      } catch {
        /* keep unknown */
      }
      response.writeHead(200, {
        "content-type": "text/event-stream",
        "cache-control": "no-cache",
        connection: "keep-alive",
      });
      for (let index = 1; index <= 5; index += 1) {
        response.write(
          `data: ${JSON.stringify({
            id: `chatcmpl-ccmock-${mockCalls}`,
            object: "chat.completion.chunk",
            model,
            choices: [
              { index: 0, delta: { content: `chunk-${index}` }, finish_reason: null },
            ],
          })}\n\n`,
        );
      }
      response.write(
        `data: ${JSON.stringify({
          id: `chatcmpl-ccmock-${mockCalls}`,
          object: "chat.completion.chunk",
          model,
          choices: [],
          usage: { prompt_tokens: 3, completion_tokens: 5, total_tokens: 8 },
        })}\n\n`,
      );
      response.write("data: [DONE]\n\n");
      response.end();
    });
  });
  return new Promise((resolveListen) => {
    mockServer.listen(mockPort, "127.0.0.1", () => resolveListen(mockServer));
  });
}

// ---- authenticated Node-side (dashboard) HTTP ----

function makeApi(base) {
  return async function api(path, options = {}) {
    const response = await fetch(base + path, {
      ...options,
      headers: { "content-type": "application/json", ...(options.headers || {}) },
      signal: AbortSignal.timeout(20_000),
    });
    const text = await response.text();
    let body;
    try {
      body = JSON.parse(text);
    } catch {
      body = text;
    }
    return { status: response.status, text, body, response };
  };
}

async function login(base, password) {
  const api = makeApi(base);
  const loginResponse = await api("/api/auth/login", {
    method: "POST",
    body: JSON.stringify({ password }),
  });
  const cookie = loginResponse.response.headers.get("set-cookie")?.split(";")[0] || "";
  return { api, loginResponse, cookie };
}

function authHeaders(cookie) {
  return { cookie };
}

// ---- chat through the front door ----

async function sendChat(base, { marker, stream, gatewayKey }) {
  const headers = { "content-type": "application/json" };
  if (gatewayKey) headers.authorization = `Bearer ${gatewayKey}`;
  const response = await fetch(`${base}/v1/chat/completions`, {
    method: "POST",
    headers,
    body: JSON.stringify({
      model: "ccmock/ccmodel",
      stream,
      max_tokens: 32,
      messages: [{ role: "user", content: `cc smoke ${marker}` }],
    }),
    signal: AbortSignal.timeout(30_000),
  });
  const text = await response.text();
  let parsed = null;
  try {
    parsed = JSON.parse(text);
  } catch {
    /* SSE body */
  }
  return { status: response.status, text, parsed, marker, stream };
}

function chatOk(chat) {
  if (chat.status !== 200) return false;
  if (chat.stream) return chat.text.includes("data: [DONE]");
  return Boolean(chat.parsed && Array.isArray(chat.parsed.choices));
}

async function countRustAnswers(handle, modelToken) {
  const text = `${readFileSync(handle.stdoutPath, "utf8")}\n${readFileSync(handle.stderrPath, "utf8")}`;
  return text
    .split("\n")
    .filter((line) => line.includes("answered by Rust:") && line.includes(modelToken))
    .length;
}

async function assertNoDbErrors(handle, label) {
  const text = `${readFileSync(handle.stdoutPath, "utf8")}\n${readFileSync(handle.stderrPath, "utf8")}`;
  const busyHits = (text.match(/SQLITE_BUSY|database is locked/gi) || []).length;
  if (busyHits > 0) fail(`${label}-no-sqlite-busy`, `${busyHits} SQLITE_BUSY / database-is-locked line(s) in gateway logs`);
  else pass(`${label}-no-sqlite-busy`, "no SQLITE_BUSY / database-is-locked lines in gateway logs");
  const secrets = handle.secrets;
  const leaked =
    text.includes(secrets.jwt) ||
    text.includes(secrets.apiKeySecret) ||
    text.includes(secrets.machineIdSalt) ||
    text.includes(secrets.initialPassword);
  if (leaked) fail(`${label}-no-secret-echo`, "a generated secret was printed to the gateway logs");
  else pass(`${label}-no-secret-echo`, "generated secrets never appear in the gateway logs");
}

// ---- expected-state helpers ----

function expectedState(baseCounts, { chats, apiKeys, providerNodes, providerConnections, usagePrompt, usageCompletion }) {
  return {
    usageHistory: baseCounts.usageHistory + chats,
    requestDetails: baseCounts.requestDetails + chats,
    apiKeys: baseCounts.apiKeys + apiKeys,
    providerNodes: baseCounts.providerNodes + providerNodes,
    providerConnections: baseCounts.providerConnections + providerConnections,
    usagePrompt,
    usageCompletion,
  };
}

async function verifyCounts(dbPath, expected, label) {
  const { counts, settled } = await waitForDbCounts(dbPath, expected);
  if (!settled) {
    fail(`${label}-records`, `counts did not converge: got ${JSON.stringify(counts)}, want ${JSON.stringify({ ...expected, usagePrompt: undefined, usageCompletion: undefined })}`);
    return counts;
  }
  pass(
    `${label}-records`,
    `usageHistory=${counts.usageHistory} requestDetails=${counts.requestDetails} apiKeys=${counts.apiKeys} providerNodes=${counts.providerNodes} providerConnections=${counts.providerConnections}`,
  );
  const sums = await dbUsageSums(dbPath);
  const promptOk = sums.prompt === expected.usagePrompt;
  const completionOk = sums.completion === expected.usageCompletion;
  if (promptOk && completionOk) {
    pass(`${label}-tokens`, `usage sums prompt=${sums.prompt} completion=${sums.completion} match the mock's per-chat usage`);
  } else {
    fail(`${label}-tokens`, `usage sums prompt=${sums.prompt} (want ${expected.usagePrompt}) completion=${sums.completion} (want ${expected.usageCompletion})`);
  }
  return counts;
}

async function verifySettings(api, cookie, label, { keyFlagValue, promptFlagValue }) {
  const settings = await api("/api/settings", { headers: authHeaders(cookie) });
  const ok =
    settings.status === 200 &&
    settings.body[SETTING_KEY_FLAG] === keyFlagValue &&
    settings.body.customPromptEnabled === promptFlagValue;
  if (ok) {
    pass(`${label}-settings`, `${SETTING_KEY_FLAG}=${keyFlagValue} customPromptEnabled=${promptFlagValue} as last written`);
  } else {
    fail(
      `${label}-settings`,
      `status=${settings.status} ${SETTING_KEY_FLAG}=${JSON.stringify(settings.body[SETTING_KEY_FLAG])} customPromptEnabled=${JSON.stringify(settings.body.customPromptEnabled)}`,
    );
  }
}

// ---- persisted-record oracle (identities and contents, not only counts) ----

// Every round deletes its own spare key, node and (through the node delete,
// provider-nodes/[id]/route.js) connection, the last round included: only the seed
// records may remain. Every chat leaves one usage row and one requestDetails row.
async function verifyRecords(dbPath, label, { seed, chats, keyedChats, promptFlag }) {
  const json = async (sql) => JSON.parse((await sqlite(dbPath, sql)) || "null");
  const check = (name, got, want) => {
    if (JSON.stringify(got) === JSON.stringify(want)) pass(`${label}-${name}`, `persisted ${JSON.stringify(want)}`);
    else fail(`${label}-${name}`, `persisted ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
  };
  check(
    "seed-key-only",
    await json("SELECT json_group_array(json_array(id, name)) FROM apiKeys;"),
    [[seed.keyId, "CC Concurrency Gateway Key"]],
  );
  check(
    "seed-node-only",
    await json("SELECT json_group_array(json_array(id, name)) FROM providerNodes;"),
    [[seed.nodeId, "CC Smoke Mock OpenAI"]],
  );
  check(
    "seed-connection-only",
    await json("SELECT json_group_array(json_array(id, provider, name)) FROM providerConnections;"),
    [[seed.connectionId, seed.nodeId, "CC Smoke Mock Key"]],
  );
  check(
    "custom-model",
    await json("SELECT json_group_array(key) FROM kv WHERE scope = 'customModels';"),
    ["ccmock|ccmodel|llm"],
  );
  check(
    "settings-row",
    await json(
      `SELECT json_array(json_extract(data, '$.${SETTING_KEY_FLAG}'), json_extract(data, '$.customPromptEnabled'), json_extract(data, '$.enableObservability')) FROM settings WHERE id = 1;`,
    ),
    [0, promptFlag ? 1 : 0, 1],
  );
  const owner = `provider = '${seed.nodeId}' AND model = 'ccmodel' AND connectionId = '${seed.connectionId}'`;
  // usageHistory.apiKey is the CLIENT's gateway key (chat.js:89) or null, never the
  // upstream connection credential. Only counts are selected, so no key is printed.
  check(
    "usage-rows [total, gateway-key, foreign-credential]",
    await json(
      `SELECT json_array(COUNT(*), COALESCE(SUM(${CONNECTION_KEY_FIELD} IN (SELECT key FROM apiKeys)), 0), COALESCE(SUM(${CONNECTION_KEY_FIELD} IS NOT NULL AND ${CONNECTION_KEY_FIELD} NOT IN (SELECT key FROM apiKeys)), 0)) FROM usageHistory WHERE ${owner} AND promptTokens = 3 AND completionTokens = 5;`,
    ),
    [chats, keyedChats, 0],
  );
  check(
    "detail-rows",
    await json(
      `SELECT COUNT(*) FROM requestDetails WHERE ${owner} AND status = 'success' AND json_extract(data, '$.tokens.prompt_tokens') = 3 AND json_extract(data, '$.tokens.completion_tokens') = 5;`,
    ),
    chats,
  );
}

// ---- writer rounds (authenticated Node management writes racing the chats) ----

async function writerRounds(api, cookie, rounds) {
  const errors = [];
  let writes = 0;
  const headers = authHeaders(cookie);
  const write = async (what, status, path, method, body, accept = () => true) => {
    const response = await api(path, { method, headers, body: body && JSON.stringify(body) });
    writes += 1;
    if (response.status !== status || !accept(response.body)) {
      errors.push(`${what}: ${response.status} (want ${status})`);
      return null;
    }
    return response.body;
  };
  for (let index = 0; index < rounds; index += 1) {
    const promptFlag = index % 2 === 0;
    await write(`settings round ${index}`, 200, "/api/settings", "PATCH", { customPromptEnabled: promptFlag },
      (body) => body?.customPromptEnabled === promptFlag);

    const created = await write(`key create round ${index}`, 201, "/api/keys", "POST",
      { name: `CC Concurrency Key ${index}` }, (body) => Boolean(body?.id));
    if (!created) continue;
    const note = `cc concurrency round ${index}`;
    await write(`key update round ${index}`, 200, `/api/keys/${created.id}`, "PUT", { note },
      (body) => body?.key?.note === note);
    await write(`key delete round ${index}`, 200, `/api/keys/${created.id}`, "DELETE");

    // A provider write that is immediately removed again: exercises the provider
    // tables under the same contention without touching the chat-serving connection.
    const node = await write(`node create round ${index}`, 201, "/api/provider-nodes", "POST", {
      name: `CC Spare Node ${index}`,
      prefix: `ccspare${index}`,
      apiType: "chat",
      baseUrl: `http://127.0.0.1:${mockPort}/v1`,
      type: "openai-compatible",
    }, (body) => Boolean(body?.node?.id));
    if (!node) continue;
    await write(`connection create round ${index}`, 201, "/api/providers", "POST", {
      provider: node.node.id,
      name: `CC Spare Connection ${index}`,
      [CONNECTION_KEY_FIELD]: MOCK_UPSTREAM_TOKEN,
      defaultModel: "ccmodel",
    });
    await write(`node delete round ${index}`, 200, `/api/provider-nodes/${node.node.id}`, "DELETE");
  }
  return { errors, writes };
}

// ---- main ----

try {
  await main();
} catch (error) {
  fail("harness", error?.stack || String(error));
} finally {
  await cleanup();
}
process.exit(failures ? 1 : 0);

async function main() {
  const { binary, standalone } = resolveArtifact();
  for (const name of ["custom-server.js", "server.js", "package.json"]) {
    if (!existsSync(join(standalone, name))) {
      fail("artifact", `${standalone} does not hold ${name} (set NROUTER_SMOKE_STANDALONE_DIR)`);
      return;
    }
  }
  if (!existsSync(binary)) {
    fail("artifact", `front-door binary ${binary} not found (set NROUTER_SMOKE_BINARY)`);
    return;
  }
  try {
    statSync(binary).isFile();
  } catch {
    fail("artifact", `front-door binary ${binary} is not a file`);
    return;
  }
  const standaloneVersion = JSON.parse(
    readFileSync(join(standalone, "package.json"), "utf8"),
  ).version;
  pass("artifact", `binary ${binary}; standalone ${standalone} (version ${standaloneVersion})`);

  const sqliteProbe = await runCommand("sqlite3", ["--version"]);
  if (sqliteProbe.error) {
    fail("sqlite3", "the sqlite3 CLI is required for read-only verification and .backup");
    return;
  }
  pass("sqlite3", sqliteProbe.stdout.split("\n")[0]);

  // Ports: public listener and mock upstream, both >= 20231, never 20127/20128.
  const publicPort = await freePort(portMinimum);
  const mockListenPort = await freePort(publicPort + 1);
  if (publicPort < portMinimum || mockListenPort < portMinimum) {
    fail("ports", `picked ${publicPort}/${mockListenPort}, must be >= ${portMinimum}`);
    return;
  }
  pass("ports", `public ${publicPort}, mock ${mockListenPort} (never ${neverPorts.join("/")})`);

  // Generated throwaway credentials for the whole run (all phases reuse the SAME
  // secrets so sessions/keys survive restart and restore; never printed).
  const secrets = {
    jwt: randomSecret(),
    apiKeySecret: randomSecret(),
    machineIdSalt: randomSecret(24),
    initialPassword: randomBytes(16).toString("base64url"),
  };

  await startMock(mockListenPort);
  pass("mock", `upstream mock listening on 127.0.0.1:${mockListenPort}`);

  const publicDir = join(run, "phase1");
  const dataDir = join(publicDir, "data");
  const homeDir = join(publicDir, "home");

  // ---- phase 1: concurrent Rust chat usage writes + Node management writes ----
  gateway = await startGateway({
    label: "p1",
    dataDir,
    homeDir,
    port: publicPort,
    standalone,
    binary,
    secrets,
    runDir: join(run, "logs-p1"),
  });
  gateway.childPgid = gateway.nodePid ? await pgidOf(gateway.nodePid) : null;

  const api = makeApi(gateway.base);
  const { loginResponse, cookie } = await login(gateway.base, secrets.initialPassword);
  if (loginResponse.status !== 200 || !cookie) {
    fail("p1-login", `status=${loginResponse.status}`);
    return;
  }
  pass("p1-login", `authenticated against the fresh data (status ${loginResponse.status})`);

  const sqlitePath = join(dataDir, "db/data.sqlite");
  if (!existsSync(sqlitePath)) {
    fail("p1-sqlite-path", `${sqlitePath} does not exist after startup`);
    return;
  }
  pass("p1-sqlite-path", "shared DATA_DIR/db/data.sqlite created by the production startup");
  // Taken BEFORE seeding: every expected count below is this plus the actions taken.
  const baseCounts = await dbCounts(sqlitePath);
  if (Object.values(baseCounts).some((count) => count !== 0)) {
    fail("p1-fresh-db", `fresh DATA_DIR is not empty: ${JSON.stringify(baseCounts)}`);
    return;
  }
  pass("p1-fresh-db", "no usage, detail, key, node or connection rows before seeding");

  // Node settings/API key/provider seed writes (authenticated HTTP).
  // enableObservability defaults to false (settingsRepo.js:42), which drops every
  // requestDetails save in both Node and Rust, so it is switched on explicitly.
  const seedSettings = await api("/api/settings", {
    method: "PATCH",
    headers: authHeaders(cookie),
    body: JSON.stringify({ [SETTING_KEY_FLAG]: false, customPromptEnabled: false, enableObservability: true }),
  });
  if (seedSettings.status !== 200 || seedSettings.body?.enableObservability !== true) {
    fail("p1-seed-settings", `status=${seedSettings.status} ${seedSettings.text.slice(0, 200)}`);
    return;
  }
  const node = await api("/api/provider-nodes", {
    method: "POST",
    headers: authHeaders(cookie),
    body: JSON.stringify({
      name: "CC Smoke Mock OpenAI",
      prefix: "ccmock",
      apiType: "chat",
      baseUrl: `http://127.0.0.1:${mockPort}/v1`,
      type: "openai-compatible",
    }),
  });
  if (node.status !== 201 || !node.body?.node?.id) {
    fail("p1-seed-node", `status=${node.status} ${node.text.slice(0, 200)}`);
    return;
  }
  const connection = await api("/api/providers", {
    method: "POST",
    headers: authHeaders(cookie),
    body: JSON.stringify({
      provider: node.body.node.id,
      name: "CC Smoke Mock Key",
      [CONNECTION_KEY_FIELD]: MOCK_UPSTREAM_TOKEN,
      defaultModel: "ccmodel",
    }),
  });
  if (connection.status !== 201 || !connection.body?.connection?.id) {
    fail("p1-seed-connection", `status=${connection.status} ${connection.text.slice(0, 200)}`);
    return;
  }
  const model = await api("/api/models/custom", {
    method: "POST",
    headers: authHeaders(cookie),
    body: JSON.stringify({ providerAlias: "ccmock", id: "ccmodel", name: "CC Smoke Model" }),
  });
  if (model.status !== 200 || model.body?.success !== true) {
    fail("p1-seed-model", `status=${model.status} ${model.text.slice(0, 200)}`);
    return;
  }
  const gatewayKeyResponse = await api("/api/keys", {
    method: "POST",
    headers: authHeaders(cookie),
    body: JSON.stringify({ name: "CC Concurrency Gateway Key" }),
  });
  if (gatewayKeyResponse.status !== 201 || !gatewayKeyResponse.body?.key) {
    fail("p1-seed-key", `status=${gatewayKeyResponse.status}`);
    return;
  }
  const seed = {
    keyId: gatewayKeyResponse.body.id,
    nodeId: node.body.node.id,
    connectionId: connection.body.connection.id,
  };
  const gatewayKey = gatewayKeyResponse.body.key;
  pass("p1-seed", "settings + provider node + connection + custom model + gateway key written via authenticated HTTP");

  // Concurrent mix: chat waves racing writer rounds.
  mockCalls = 0;
  const chats = Array.from({ length: CHAT_TOTAL }, (_, index) => ({
    marker: `${index}-${randomBytes(4).toString("hex")}`,
    stream: index % 2 === 0,
    gatewayKey: index % 3 === 0 ? gatewayKey : null,
  }));
  const writerPromise = writerRounds(api, cookie, WRITER_ROUNDS);
  const chatPromise = (async () => {
    const results = [];
    for (let start = 0; start < chats.length; start += CHAT_WAVE) {
      const wave = chats.slice(start, start + CHAT_WAVE);
      results.push(...(await Promise.all(wave.map((chat) => sendChat(gateway.base, chat)))));
    }
    return results;
  })();
  const [chatResults, writerResult] = await Promise.all([chatPromise, writerPromise]);

  const badChats = chatResults.filter((chat) => !chatOk(chat));
  if (badChats.length === 0) {
    pass("p1-chats", `all ${chatResults.length} chats answered 200 (stream ${chatResults.filter((c) => c.stream).length}, non-stream ${chatResults.filter((c) => !c.stream).length})`);
  } else {
    fail(
      "p1-chats",
      `${badChats.length}/${chatResults.length} chats failed: ${badChats
        .map((chat) => `#${chat.marker} status=${chat.status} ${chat.text.slice(0, 120)}`)
        .join(" | ")}`,
    );
  }
  if (mockCalls === chatResults.length) {
    pass("p1-mock-calls", `mock upstream called exactly ${mockCalls} times (one per chat)`);
  } else {
    fail("p1-mock-calls", `mock calls=${mockCalls}, chats=${chatResults.length}`);
  }
  const rustAnswers = await countRustAnswers(gateway, "/ccmodel");
  if (rustAnswers === chatResults.length) {
    pass("p1-rust-answers", `gateway logged ${rustAnswers} "answered by Rust" chat responses`);
  } else {
    fail("p1-rust-answers", `answered-by-Rust lines=${rustAnswers}, chats=${chatResults.length} (a fallback chat is a hybrid regression)`);
  }
  const { errors: writerErrors, writes } = writerResult;
  if (writerErrors.length === 0 && writes === WRITER_ROUNDS * WRITES_PER_ROUND) {
    pass("p1-writer", `${writes} management writes in ${WRITER_ROUNDS} rounds, each with its exact status`);
  } else {
    fail("p1-writer", `${writes}/${WRITER_ROUNDS * WRITES_PER_ROUND} writes, errors: ${writerErrors.slice(0, 6).join("; ")}`);
  }

  // The mock always returns prompt=3/completion=5 per chat: the usage sums prove the
  // rows carry the upstream usage (nothing silently dropped or double-written).
  const expectedAfterPhase1 = expectedState(baseCounts, {
    chats: CHAT_TOTAL,
    apiKeys: 1, // seed key; writer keys are created and deleted again
    providerNodes: 1, // seed node; spare nodes are created and deleted again
    providerConnections: 1,
    usagePrompt: 3 * CHAT_TOTAL,
    usageCompletion: 5 * CHAT_TOTAL,
  });
  // The last round (index WRITER_ROUNDS - 1) is the last settings write.
  const lastPromptFlag = (WRITER_ROUNDS - 1) % 2 === 0;
  const keyedInPhase1 = chats.filter((chat) => chat.gatewayKey).length;
  await verifyCounts(sqlitePath, expectedAfterPhase1, "p1");
  await assertNoDbErrors(gateway, "p1");

  // requestDetails.data must be parseable JSON for every row (no torn writes).
  const torn = await sqlite(
    sqlitePath,
    "SELECT COUNT(*) FROM requestDetails WHERE json_valid(data) = 0;",
  );
  if (Number(torn) === 0) pass("p1-requestdetails-json", "every requestDetails.data row is valid JSON");
  else fail("p1-requestdetails-json", `${torn} requestDetails rows hold invalid JSON`);

  await verifySettings(api, cookie, "p1", { keyFlagValue: false, promptFlagValue: lastPromptFlag });

  // ---- phase 2: bounded stop, integrity_check, restart on the SAME data ----
  await stopGateway("p1", gateway);
  gateway = null;

  const integrity1 = await integrityCheck(sqlitePath);
  integrity1.toLowerCase() === "ok"
    ? pass("p1-integrity", `PRAGMA integrity_check = ${integrity1}`)
    : fail("p1-integrity", `PRAGMA integrity_check = ${integrity1}`);

  const countsAfterStop = await dbCounts(sqlitePath);
  const countsMatchAfterStop =
    countsAfterStop.usageHistory === expectedAfterPhase1.usageHistory &&
    countsAfterStop.requestDetails === expectedAfterPhase1.requestDetails &&
    countsAfterStop.apiKeys === expectedAfterPhase1.apiKeys &&
    countsAfterStop.providerNodes === expectedAfterPhase1.providerNodes &&
    countsAfterStop.providerConnections === expectedAfterPhase1.providerConnections;
  countsMatchAfterStop
    ? pass("p1-final-counts", `exact record counts after the exit flush: ${JSON.stringify(countsAfterStop)}`)
    : fail(
        "p1-final-counts",
        `counts after stop ${JSON.stringify(countsAfterStop)} != expected usageHistory=${expectedAfterPhase1.usageHistory} requestDetails=${expectedAfterPhase1.requestDetails} apiKeys=${expectedAfterPhase1.apiKeys} providerNodes=${expectedAfterPhase1.providerNodes} providerConnections=${expectedAfterPhase1.providerConnections}`,
      );
  await verifyRecords(sqlitePath, "p1-persisted", {
    seed,
    chats: CHAT_TOTAL,
    keyedChats: keyedInPhase1,
    promptFlag: lastPromptFlag,
  });

  gateway = await startGateway({
    label: "p2",
    dataDir,
    homeDir,
    port: publicPort,
    standalone,
    binary,
    secrets,
    runDir: join(run, "logs-p2"),
  });
  gateway.childPgid = gateway.nodePid ? await pgidOf(gateway.nodePid) : null;

  const api2 = makeApi(gateway.base);
  const persistedLogin = await login(gateway.base, secrets.initialPassword);
  if (persistedLogin.loginResponse.status !== 200 || !persistedLogin.cookie) {
    fail("p2-login", `status=${persistedLogin.loginResponse.status}`);
    return;
  }
  pass("p2-login", "login works on the restarted data (users/settings persisted)");
  const cookie2 = persistedLogin.cookie;

  await verifySettings(api2, cookie2, "p2", {
    keyFlagValue: false,
    promptFlagValue: lastPromptFlag,
  });

  const keysList = await api2("/api/keys", { headers: authHeaders(cookie2) });
  const keyCount = Array.isArray(keysList.body?.keys) ? keysList.body.keys.length : -1;
  keyCount === expectedAfterPhase1.apiKeys
    ? pass("p2-keys", `GET /api/keys holds ${keyCount} key(s) as expected`)
    : fail("p2-keys", `GET /api/keys holds ${keyCount}, expected ${expectedAfterPhase1.apiKeys}`);

  mockCalls = 0;
  const p2Chat = await sendChat(gateway.base, {
    marker: "restart-persistence",
    stream: true,
    gatewayKey,
  });
  if (chatOk(p2Chat) && mockCalls === 1) {
    pass("p2-chat", "chat still works after restart (mock called once, 200 SSE)");
  } else {
    fail("p2-chat", `status=${p2Chat.status} mockCalls=${mockCalls} tail=${p2Chat.text.slice(-120)}`);
  }
  const p2Rust = await countRustAnswers(gateway, "/ccmodel");
  p2Rust >= 1
    ? pass("p2-chat-rust", `restart chat answered by Rust (${p2Rust} line(s))`)
    : fail("p2-chat-rust", "the restart chat was not answered by the Rust path");
  const p2SettingsWrite = await api2("/api/settings", {
    method: "PATCH",
    headers: authHeaders(cookie2),
    body: JSON.stringify({ customPromptEnabled: !lastPromptFlag }),
  });
  p2SettingsWrite.status === 200 && p2SettingsWrite.body?.customPromptEnabled === !lastPromptFlag
    ? pass("p2-write", "a new management write landed after restart")
    : fail("p2-write", `status=${p2SettingsWrite.status} ${p2SettingsWrite.text.slice(0, 200)}`);

  const expectedAfterP2 = expectedState(baseCounts, {
    chats: CHAT_TOTAL + 1,
    apiKeys: 1,
    providerNodes: 1,
    providerConnections: 1,
    usagePrompt: 3 * (CHAT_TOTAL + 1),
    usageCompletion: 5 * (CHAT_TOTAL + 1),
  });
  await verifyCounts(sqlitePath, expectedAfterP2, "p2");
  await assertNoDbErrors(gateway, "p2");

  await stopGateway("p2", gateway);
  gateway = null;

  const integrity2 = await integrityCheck(sqlitePath);
  integrity2.toLowerCase() === "ok"
    ? pass("p2-integrity", `PRAGMA integrity_check = ${integrity2}`)
    : fail("p2-integrity", `PRAGMA integrity_check = ${integrity2}`);
  const afterP2Records = {
    seed,
    chats: CHAT_TOTAL + 1,
    keyedChats: keyedInPhase1 + 1,
    promptFlag: !lastPromptFlag,
  };
  await verifyRecords(sqlitePath, "p2-persisted", afterP2Records);

  // ---- phase 3: online backup, restore into a fresh throwaway dir, verify state ----
  const backupDir = join(run, "backup");
  const restoreDir = join(run, "restore");
  mkdirSync(backupDir, { recursive: true });
  const backupPath = join(backupDir, "data.backup.sqlite");
  const backup = await runCommand(
    "sqlite3",
    ["-readonly", sqlitePath, `.backup ${backupPath}`],
    30_000,
  );
  if (backup.error) {
    fail("p3-backup", backup.stderr || backup.error.message);
    return;
  }
  pass("p3-backup", `SQLite online backup written to ${backupPath} (source DB was stopped)`);
  const backupIntegrity = await integrityCheck(backupPath);
  backupIntegrity.toLowerCase() === "ok"
    ? pass("p3-backup-integrity", `backup PRAGMA integrity_check = ${backupIntegrity}`)
    : fail("p3-backup-integrity", `backup PRAGMA integrity_check = ${backupIntegrity}`);
  const backupCounts = await dbCounts(backupPath);
  const expectedCounts = await dbCounts(sqlitePath);
  JSON.stringify(backupCounts) === JSON.stringify(expectedCounts)
    ? pass("p3-backup-counts", `backup holds the exact source counts: ${JSON.stringify(backupCounts)}`)
    : fail("p3-backup-counts", `backup counts ${JSON.stringify(backupCounts)} != source ${JSON.stringify(expectedCounts)}`);

  // Restore = the backed-up database placed into a brand-new DATA_DIR layout.
  const restoreData = join(restoreDir, "data");
  const restoreHome = join(restoreDir, "home");
  mkdirSync(join(restoreData, "db"), { recursive: true });
  mkdirSync(restoreHome, { recursive: true });
  cpSync(backupPath, join(restoreData, "db/data.sqlite"));
  // The restored file must already hold the full state before anything writes to it.
  await verifyRecords(join(restoreData, "db/data.sqlite"), "p3-restored", afterP2Records);

  const restorePort = await freePort(publicPort + 2);
  gateway = await startGateway({
    label: "p3",
    dataDir: restoreData,
    homeDir: restoreHome,
    port: restorePort,
    standalone,
    binary,
    secrets,
    runDir: join(run, "logs-p3"),
  });
  gateway.childPgid = gateway.nodePid ? await pgidOf(gateway.nodePid) : null;

  const api3 = makeApi(gateway.base);
  const restoreLogin = await login(gateway.base, secrets.initialPassword);
  if (restoreLogin.loginResponse.status !== 200 || !restoreLogin.cookie) {
    fail("p3-restore-login", `status=${restoreLogin.loginResponse.status}`);
    return;
  }
  pass("p3-restore-login", "login works on the restored data");

  await verifySettings(api3, restoreLogin.cookie, "p3-restore", {
    keyFlagValue: false,
    promptFlagValue: !lastPromptFlag,
  });
  const restoreKeys = await api3("/api/keys", { headers: authHeaders(restoreLogin.cookie) });
  const restoreKeyCount = Array.isArray(restoreKeys.body?.keys) ? restoreKeys.body.keys.length : -1;
  restoreKeyCount === expectedAfterP2.apiKeys
    ? pass("p3-restore-keys", `restored /api/keys holds ${restoreKeyCount} key(s) as expected`)
    : fail("p3-restore-keys", `restored keys=${restoreKeyCount}, expected ${expectedAfterP2.apiKeys}`);

  mockCalls = 0;
  const p3Chat = await sendChat(gateway.base, {
    marker: "restore-usability",
    stream: false,
    gatewayKey,
  });
  if (chatOk(p3Chat) && mockCalls === 1) {
    pass("p3-restore-chat", "restored instance still writes: chat + upstream call OK");
  } else {
    fail("p3-restore-chat", `status=${p3Chat.status} mockCalls=${mockCalls} tail=${p3Chat.text.slice(-120)}`);
  }
  const p3SettingsWrite = await api3("/api/settings", {
    method: "PATCH",
    headers: authHeaders(restoreLogin.cookie),
    body: JSON.stringify({ customPromptEnabled: lastPromptFlag }),
  });
  p3SettingsWrite.status === 200 && p3SettingsWrite.body?.customPromptEnabled === lastPromptFlag
    ? pass("p3-restore-write", "a management write landed on the restored data")
    : fail("p3-restore-write", `status=${p3SettingsWrite.status}`);
  const expectedAfterRestore = expectedState(baseCounts, {
    chats: CHAT_TOTAL + 2,
    apiKeys: 1,
    providerNodes: 1,
    providerConnections: 1,
    usagePrompt: 3 * (CHAT_TOTAL + 2),
    usageCompletion: 5 * (CHAT_TOTAL + 2),
  });
  await verifyCounts(join(restoreData, "db/data.sqlite"), expectedAfterRestore, "p3-restore");
  await assertNoDbErrors(gateway, "p3");

  await stopGateway("p3", gateway);
  gateway = null;
  const integrity3 = await integrityCheck(join(restoreData, "db/data.sqlite"));
  integrity3.toLowerCase() === "ok"
    ? pass("p3-restore-integrity", `restored DB PRAGMA integrity_check after run = ${integrity3}`)
    : fail("p3-restore-integrity", `restored DB PRAGMA integrity_check = ${integrity3}`);
  await verifyRecords(join(restoreData, "db/data.sqlite"), "p3-persisted", {
    seed,
    chats: CHAT_TOTAL + 2,
    keyedChats: keyedInPhase1 + 2,
    promptFlag: lastPromptFlag,
  });

  // Nothing DB-like under the disposable HOMEs.
  for (const [label, home] of [["p1", homeDir], ["p3", restoreHome]]) {
    const hasSqlite = existsSync(join(home, ".9router/db/data.sqlite"));
    if (hasSqlite) fail(`${label}-home-isolation`, `a sqlite database appeared under ${join(home, ".9router")}`);
    else pass(`${label}-home-isolation`, "no sqlite database under the disposable HOME");
  }

  // Success: the throwaway run tree is ours, remove it. Failure keeps it for inspection.
  if (failures === 0) {
    rmSync(run, { recursive: true, force: true });
    console.log(`SMOKE PASS: shared-SQLite concurrency (${CHAT_TOTAL} chats + ${WRITER_ROUNDS} writer rounds), restart persistence + integrity_check, backup/restore into a fresh DATA_DIR — all on the packaged ${standaloneVersion} production artifact`);
  } else {
    console.log(`SMOKE FAIL: ${failures} check(s) failed; run tree kept for inspection: ${run}`);
  }
}

async function cleanup() {
  // Early failure: same bounded graceful stop (SIGTERM, then SIGKILL) and orphan sweep.
  if (gateway) {
    gateway.childPgid ??= gateway.nodePid ? await pgidOf(gateway.nodePid) : null;
    await stopGateway("cleanup", gateway);
    gateway = null;
    console.log(`run tree kept for inspection: ${run}`);
  }
  if (mockServer) {
    mockServer.closeAllConnections();
    await new Promise((resolveClose) => mockServer.close(() => resolveClose()));
  }
}
