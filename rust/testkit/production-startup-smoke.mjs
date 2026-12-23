// Production startup smoke (ADR-054, rust/PRODUCTION.md P1). Runs the real production
// startup — the Rust front door with `NROUTER_RUN_MODE=production` spawning the REAL Next
// standalone `custom-server.js` as its child — against a fresh, disposable environment:
//
// - generated random credentials (never the test secrets, never known defaults),
// - a fresh isolated HOME and DATA_DIR under rust/testkit/.scratch/production-smoke,
// - a loopback-only public port >= 20231 (never 20127/20128, never the existing production),
// - an allowlisted environment: nothing is inherited except PATH/TMPDIR/locale, so no
//   operator credentials, no test markers, no replay journal, no fallback log reach the run,
// - no mock upstream and no FRONT_DOOR_SHARED_SANDBOX anywhere.
//
// Asserts the real /api/health (Rust edge), a Node fallback route (the deferred /api/version
// and a Next-authored 404 through the proxy), that both processes share the same sqlite path,
// and a bounded SIGTERM shutdown with no orphan processes. No database is copied: the data
// directory starts empty and is migrated by the production startup itself.
//
// Usage: node rust/testkit/production-startup-smoke.mjs
//   NROUTER_SMOKE_BINARY          the front-door binary (default: newest build of
//                                 rust/target/debug or rust/app/target/debug record-launcher)
//   NROUTER_SMOKE_STANDALONE_DIR  the Next standalone distribution
//                                 (default: <repo>/.next/standalone)
import { spawn, execFile } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, readFileSync, rmSync, statSync } from "node:fs";
import { mkdir, open, readdir } from "node:fs/promises";
import { createServer, connect } from "node:net";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import process from "node:process";

const root = resolve(fileURLToPath(import.meta.url), "../../..");
const scratch = join(root, "rust/testkit/.scratch/production-smoke");
const run = join(scratch, `run-${process.pid}-${Date.now()}`);
const home = join(run, "home");
const data = join(run, "data");
const publicPortMinimum = 20231;
const neverPorts = [20127, 20128];
const readinessTimeoutMs = 90_000;
const shutdownTimeoutMs = 25_000;

let failures = 0;
let child = null;
function pass(name, detail) {
  console.log(`PASS ${name}: ${detail}`);
}
function fail(name, detail) {
  failures += 1;
  console.log(`FAIL ${name}: ${detail}`);
}
const sleep = ms => new Promise(resolveTimeout => setTimeout(resolveTimeout, ms));

async function fetchOrTimeout(url, options = {}, timeoutMs = 15_000) {
  const response = await fetch(url, {
    ...options,
    signal: AbortSignal.timeout(timeoutMs),
    redirect: "manual",
  });
  const text = await response.text();
  return { response, text };
}

function runCommand(command, args, timeoutMs = 10_000) {
  return new Promise(resolveCommand => {
    execFile(command, args, { timeout: timeoutMs }, (error, stdout, stderr) => {
      resolveCommand({ error, stdout: String(stdout), stderr: String(stderr) });
    });
  });
}

// The Node child renames its process (`next-server (vN)`), so it is found through its
// parent: pgrep -P of the front door's pid, with a ps scan as the fallback.
async function findChildPid(frontDoorPid) {
  const { stdout } = await runCommand("pgrep", ["-P", String(frontDoorPid)]);
  const direct = stdout
    .split("\n")
    .map(line => Number(line.trim()))
    .find(pid => Number.isFinite(pid) && pid > 0);
  if (direct) return direct;
  const list = await listProcesses();
  const entry = list.find(
    item => item.ppid === frontDoorPid && /(custom-server\.js|next-server)/.test(item.command),
  );
  return entry ? entry.pid : null;
}

async function freePublicPort() {
  for (let port = publicPortMinimum; port <= publicPortMinimum + 200; port += 1) {
    if (neverPorts.includes(port)) continue;
    const free = await new Promise(resolvePort => {
      const server = createServer();
      server.once("error", () => resolvePort(false));
      server.once("listening", () => server.close(() => resolvePort(true)));
      server.listen(port, "127.0.0.1");
    });
    if (free) return port;
  }
  throw new Error(`no free port above ${publicPortMinimum - 1}`);
}

async function tailFile(path, lines = 15) {
  try {
    const text = await (await open(path, "r")).readFile("utf8");
    return text.split("\n").slice(-lines).join("\n");
  } catch {
    return "(no output captured)";
  }
}

function randomSecret(bytes = 32) {
  return randomBytes(bytes).toString("hex");
}

function findBinary() {
  const override = process.env.NROUTER_SMOKE_BINARY;
  if (override) return override;
  for (const candidate of [
    join(root, "rust/target/debug/record-launcher"),
    join(root, "rust/app/target/debug/record-launcher"),
    join(root, "rust/target/release/record-launcher"),
    join(root, "rust/app/target/release/record-launcher"),
  ]) {
    try {
      statSync(candidate);
      return candidate;
    } catch {
      /* try the next */
    }
  }
  return null;
}

async function listProcesses() {
  const { stdout } = await runCommand("ps", ["-axo", "pid=,ppid=,command="]);
  return stdout
    .split("\n")
    .map(line => line.trim())
    .filter(Boolean)
    .map(line => {
      const [pid, ppid] = line.split(/\s+/);
      return { pid: Number(pid), ppid: Number(ppid), command: line.slice(line.indexOf(" ", line.indexOf(" ") + 1) + 1) };
    });
}

function processEnvironment(pid) {
  // The environment of our own processes: macOS `ps -wwE` prints it after the command,
  // Linux has /proc/<pid>/environ.
  if (process.platform === "darwin") {
    return runCommand("ps", ["-wwE", "-p", String(pid), "-o", "command="]).then(
      ({ stdout }) => stdout,
    );
  }
  try {
    return Promise.resolve(readFileSync(`/proc/${pid}/environ`, "utf8").replaceAll("\0", " "));
  } catch {
    return Promise.resolve("");
  }
}

async function main() {
  const standalone = resolve(
    process.env.NROUTER_SMOKE_STANDALONE_DIR || join(root, ".next/standalone"),
  );
  for (const name of ["custom-server.js", "server.js", "package.json"]) {
    if (!existsSync(join(standalone, name))) {
      fail("standalone", `${standalone} does not hold ${name}: build it first (npm run build)`);
      return;
    }
  }
  const standaloneVersion = JSON.parse(
    readFileSync(join(standalone, "package.json"), "utf8"),
  ).version;

  const binary = findBinary();
  if (!binary || !existsSync(binary)) {
    fail("binary", "no record-launcher build found: (cd rust/app && bash ../testkit/heavy.sh cargo build)");
    return;
  }

  await mkdir(home, { recursive: true });
  await mkdir(data, { recursive: true });
  const port = await freePublicPort();
  if (port < publicPortMinimum || neverPorts.includes(port)) {
    fail("port", `picked port ${port}, must be >= ${publicPortMinimum} and never ${neverPorts.join("/")}`);
    return;
  }

  // Allowlist: only these variables may be inherited; everything else the run needs is
  // generated fresh, so no operator credential, test marker, replay journal or fallback log
  // can leak in from the caller's environment.
  const allowInherited = ["PATH", "TMPDIR", "LANG", "LC_ALL"];
  const env = {};
  for (const key of allowInherited) {
    if (process.env[key] !== undefined) env[key] = process.env[key];
  }
  const jwtSecret = randomSecret();
  const apiKeySecret = randomSecret();
  const machineIdSalt = randomSecret(24);
  const initialPassword = randomBytes(16).toString("base64url");
  Object.assign(env, {
    HOME: home,
    NROUTER_RUN_MODE: "production",
    NODE_ENV: "production",
    DATA_DIR: data,
    NROUTER_STANDALONE_DIR: standalone,
    JWT_SECRET: jwtSecret,
    API_KEY_SECRET: apiKeySecret,
    MACHINE_ID_SALT: machineIdSalt,
    INITIAL_PASSWORD: initialPassword,
    HOST: "127.0.0.1",
    PORT: String(port),
    NO_PROXY: "127.0.0.1,localhost",
  });
  const forbidden = ["FRONT_DOOR_SHARED_SANDBOX", "RUST_ANYTHING_FALLBACK_LOG", "RUST_ANYTHING_FALLBACK_JOURNAL"];
  const leaked = Object.keys(env).filter(
    key => forbidden.includes(key) || key.startsWith("RUST_ANYTHING_"),
  );
  if (leaked.length > 0) {
    fail("env-allowlist", `forbidden variables reached the run: ${leaked.join(", ")}`);
    return;
  }
  pass("env-allowlist", `${Object.keys(env).length} variables, secrets generated, no markers or journals`);

  const stdoutPath = join(run, "rust-stdout.log");
  const stderrPath = join(run, "rust-stderr.log");
  const stdoutHandle = await open(stdoutPath, "w");
  const stderrHandle = await open(stderrPath, "w");
  child = spawn(binary, [], { cwd: root, env, stdio: ["ignore", stdoutHandle.fd, stderrHandle.fd] });
  stdoutHandle.close();
  stderrHandle.close();

  const base = `http://127.0.0.1:${port}`;
  let ready = false;
  const start = Date.now();
  while (Date.now() - start < readinessTimeoutMs) {
    if (child.exitCode !== null || child.signalCode !== null) break;
    try {
      const { response } = await fetchOrTimeout(`${base}/api/health`, {}, 2_000);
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
    fail("startup", `the production startup did not answer /api/health within ${readinessTimeoutMs} ms`);
    console.log(`--- rust stderr tail ---\n${await tailFile(stderrPath)}\n--- rust stdout tail ---\n${await tailFile(stdoutPath)}`);
    return;
  }
  pass("startup", `production mode answered on 127.0.0.1:${port} (pid ${child.pid})`);
  const nodePid = await findChildPid(child.pid);
  nodePid
    ? pass("node-child", `the Node child runs as pid ${nodePid}`)
    : fail("node-child", "no Node child process found under the front door");

  const health = await fetchOrTimeout(`${base}/api/health`);
  health.response.status === 200 && health.text === '{"ok":true}'
    ? pass("api-health", `200 ${health.text}`)
    : fail("api-health", `${health.response.status} ${health.text.slice(0, 200)}`);
  const healthHeaders = health.response.headers;
  (healthHeaders.get("access-control-allow-origin") === "*" &&
    (healthHeaders.get("content-type") || "").startsWith("application/json") &&
    (healthHeaders.get("vary") || "").length > 0)
    ? pass("api-health-headers", `cors, content-type, vary present`)
    : fail("api-health-headers", JSON.stringify([...healthHeaders.entries()]));

  const optionsHealth = await fetchOrTimeout(`${base}/api/health`, { method: "OPTIONS" });
  optionsHealth.response.status === 204
    ? pass("api-health-options", "204")
    : fail("api-health-options", `${optionsHealth.response.status}`);

  // Node fallback proofs, both answers the front door never produces itself:
  // - the deferred version route, served by the child with the standalone distribution's
  //   own package metadata, and
  // - an unknown API path, which the child's deny-by-default middleware answers 401 on its
  //   way through the proxy.
  const version = await fetchOrTimeout(`${base}/api/version`);
  let versionBody = null;
  try {
    versionBody = JSON.parse(version.text);
  } catch {
    /* handled below */
  }
  const versionOk =
    version.response.status === 200 &&
    versionBody !== null &&
    versionBody.currentVersion === standaloneVersion &&
    typeof versionBody.hasUpdate === "boolean" &&
    (versionBody.latestVersion === null || typeof versionBody.latestVersion === "string");
  versionOk
    ? pass("node-fallback-version", `200 currentVersion=${versionBody.currentVersion} from the standalone package.json`)
    : fail("node-fallback-version", `${version.response.status} ${version.text.slice(0, 200)} (standalone version ${standaloneVersion})`);

  const probe = await fetchOrTimeout(`${base}/api/__smoke_probe_${randomBytes(8).toString("hex")}`);
  probe.response.status === 401
    ? pass("node-fallback-api", "unwired API path proxied, the child's middleware answered 401")
    : fail("node-fallback-api", `${probe.response.status} ${probe.text.slice(0, 120)}`);
  const pageProbe = await fetchOrTimeout(`${base}/${randomBytes(8).toString("hex")}`);
  pageProbe.response.status === 404
    ? pass("node-fallback-404", "unwired page proxied, Next answered its 404")
    : fail("node-fallback-404", `${pageProbe.response.status} ${pageProbe.text.slice(0, 120)}`);

  // The dashboard route stays with the child as well (informational: any Next-authored
  // redirect or page is fine, the API routes above carry the assertion).
  try {
    const dashboard = await fetchOrTimeout(`${base}/dashboard`, {}, 20_000);
    console.log(`INFO dashboard: ${dashboard.response.status} ${dashboard.response.headers.get("location") || ""}`.trim());
  } catch (error) {
    console.log(`INFO dashboard: unreachable (${error.message})`);
  }

  // Same sqlite path: the production startup migrates `DATA_DIR/db/data.sqlite` itself, the
  // child inherits the very same DATA_DIR/HOME, and nothing DB-like lands under HOME.
  const sqlite = join(data, "db/data.sqlite");
  existsSync(sqlite)
    ? pass("sqlite-path", `${relativeish(sqlite)} created by the startup`)
    : fail("sqlite-path", `${sqlite} does not exist after startup`);
  const homeEntries = await readdir(home).catch(() => []);
  const homeDb = homeEntries.filter(name => name === ".9router");
  if (homeDb.length > 0) {
    const routerHome = join(home, ".9router");
    const hasSqlite = existsSync(join(routerHome, "db/data.sqlite"));
    !hasSqlite
      ? pass("home-isolation", "HOME/.9router holds no sqlite database")
      : fail("home-isolation", `a sqlite database appeared under ${routerHome}`);
  } else {
    pass("home-isolation", "nothing was written under HOME/.9router");
  }

  for (const role of ["front door", "node child"]) {
    const pid = role === "front door" ? child.pid : nodePid;
    if (!pid) {
      fail("same-sqlite-env", `the ${role} process was not found`);
      continue;
    }
    const environment = await processEnvironment(pid);
    const sameData = environment.includes(`DATA_DIR=${data}`);
    const sameHome = environment.includes(`HOME=${home}`);
    sameData && sameHome
      ? pass("same-sqlite-env", `${role} (pid ${pid}) carries the run's DATA_DIR and HOME`)
      : fail("same-sqlite-env", `${role} (pid ${pid}) environment differs: DATA_DIR=${sameData} HOME=${sameHome}`);
  }

  const { stdout: lsofOut } = await runCommand("lsof", ["-w", "-Fn", sqlite]);
  const holders = lsofOut
    .split("\n")
    .filter(line => line.startsWith("p"))
    .map(line => Number(line.slice(1)));
  console.log(
    `INFO sqlite holders: ${holders.length > 0 ? holders.join(",") : "none observed at this instant"}`,
  );

  // Bounded shutdown: SIGTERM, wait, SIGKILL as the last resort, then prove no orphan.
  const exited = new Promise(resolveExit => child.once("exit", (code, signal) => resolveExit({ code, signal })));
  const startedShutdown = Date.now();
  child.kill("SIGTERM");
  let outcome = await Promise.race([
    exited,
    sleep(shutdownTimeoutMs).then(() => null),
  ]);
  const killed = outcome === null;
  if (killed) {
    fail("shutdown", `SIGTERM did not stop the front door within ${shutdownTimeoutMs} ms; sending SIGKILL`);
    child.kill("SIGKILL");
    outcome = await Promise.race([exited, sleep(5_000).then(() => null)]);
    if (outcome === null) fail("shutdown", "SIGKILL did not stop the front door either");
  } else {
    pass("shutdown", `exited after ${Date.now() - startedShutdown} ms (${outcome.signal ? `signal ${outcome.signal}` : `code ${outcome.code}`})`);
  }

  const after = await listProcesses();
  const tracked = [child.pid, nodePid].filter(pid => Number.isFinite(pid) && pid > 0);
  const survivors = after.filter(entry => tracked.includes(entry.pid));
  for (const orphan of survivors) {
    fail("no-orphan", `pid ${orphan.pid} survived: ${orphan.command.slice(0, 120)}`);
    try {
      process.kill(orphan.pid, "SIGKILL");
    } catch {
      /* already gone */
    }
  }
  if (survivors.length === 0) pass("no-orphan", "front door and Node child are both gone");
  const portClosed = await new Promise(resolveClosed => {
    const socket = connect({ host: "127.0.0.1", port });
    socket.once("connect", () => {
      socket.destroy();
      resolveClosed(false);
    });
    socket.once("error", () => resolveClosed(true));
  });
  portClosed
    ? pass("port-released", `127.0.0.1:${port} refuses connections again`)
    : fail("port-released", `127.0.0.1:${port} still accepts connections`);
  const secretsNotPrinted = !(
    (await tailFile(stderrPath, 200)).includes(jwtSecret) ||
    (await tailFile(stderrPath, 200)).includes(initialPassword)
  );
  secretsNotPrinted
    ? pass("no-secret-echo", "the generated secrets never appear in the front door's stderr")
    : fail("no-secret-echo", "a generated secret was printed to stderr");
}

function relativeish(path) {
  return path.startsWith(root) ? path.slice(root.length + 1) : path;
}

try {
  await main();
} catch (error) {
  fail("harness", error.stack || String(error));
} finally {
  if (child && child.exitCode === null && child.signalCode === null) {
    child.kill("SIGKILL");
    console.log("FAIL harness: the front door had to be killed after a harness error");
    failures += 1;
  }
  if (failures === 0) {
    rmSync(run, { recursive: true, force: true });
    console.log("SMOKE PASS: production startup, Node fallbacks, shared sqlite, clean shutdown");
  } else {
    console.log(`SMOKE FAIL: ${failures} check(s) failed; run directory kept for inspection: ${run}`);
  }
}
process.exit(failures ? 1 : 0);
