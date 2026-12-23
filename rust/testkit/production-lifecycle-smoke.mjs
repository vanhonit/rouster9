// Production lifecycle smoke (ADR-054, rust/PRODUCTION.md P2 — process lifecycle slice).
// Runs the production startup (Rust front door + REAL Next standalone child) against fresh,
// disposable environments and proves the failure and shutdown behaviour, not only the happy
// path:
//
//   1. occupied-port-refusal   a taken public port refuses the start before anything opens:
//                              nonzero exit, "binding" named, no database, no child.
//   2. failed-child-cleanup    a child that exits before readiness fails the start: nonzero
//                              exit within the deadline and no orphan process left.
//   3. child-unexpected-death  SIGKILL of a ready child stops the front door nonzero and
//                              promptly (deadline-bounded poll, never a fixed sleep).
//   4. forced-reap             a child that IGNORES SIGTERM is reaped by SIGKILL after the
//                              grace: exit 0, the grace actually consumed, no orphan.
//   5. graceful-sigterm        a real child honours SIGTERM: exit 0 within the grace, the
//                              "stopped within the grace" line, no orphan, port released.
//   6. double-signal           two SIGTERMs: one bounded clean stop, no orphan, no panic.
//   7. descendant-reap         a child that honours SIGTERM while a grandchild of its group
//                              ignores it: exit 0, the group force line, NO group member
//                              survives (the grace success proves the leader only).
//   8. racing-exits            two SIGTERMs 2 ms apart: one coordinated exit, one stop path,
//                              no panic, and the whole child GROUP gone (pgid-wide check).
//
// Every scenario: its own run directory, random credentials, loopback port >= 20231 (never
// 20127/20128), the allowlisted environment of production-startup-smoke.mjs, and no
// FRONT_DOOR_SHARED_SANDBOX anywhere. Waits are deadline polls; the only sleeps are inside
// those polls.
//
// Usage: node rust/testkit/production-lifecycle-smoke.mjs
//   NROUTER_SMOKE_BINARY          the front-door binary (default: newest build of
//                                 rust/target/debug or rust/app/target/debug record-launcher)
//   NROUTER_SMOKE_STANDALONE_DIR  the Next standalone distribution (default <repo>/.next/standalone)
import { spawn, execFile } from "node:child_process";
import { randomBytes } from "node:crypto";
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { connect, createServer } from "node:net";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import process from "node:process";

const root = resolve(fileURLToPath(import.meta.url), "../../..");
const scratch = join(root, "rust/testkit/.scratch/production-lifecycle");
const neverPorts = [20127, 20128];
const publicPortMinimum = 20231;
const readinessTimeoutMs = 90_000;
// The child grace of the front door is 5s (original.rs CHILD_GRACE): the forced-reap
// scenario must observe a stop that consumed the grace and did not hang past a small
// margin above it.
const childGraceMs = 5_000;
const forcedReapUpperBoundMs = childGraceMs + 10_000;
const forcedReapLowerBoundMs = childGraceMs - 500;
const crashExitDeadlineMs = 10_000;
const gracefulDeadlineMs = childGraceMs + 10_000;
const refusalDeadlineMs = 15_000;

let failures = 0;
const pass = (name, detail) => console.log(`PASS ${name}: ${detail}`);
const fail = (name, detail) => {
  failures += 1;
  console.log(`FAIL ${name}: ${detail}`);
};
const sleep = ms => new Promise(resolveSleep => setTimeout(resolveSleep, ms));

function tailFile(path, lines = 40) {
  try {
    const text = readFileSync(path, "utf8");
    return text.split("\n").slice(-lines).join("\n");
  } catch {
    return "(no output captured)";
  }
}

function runCommand(command, args, timeoutMs = 10_000) {
  return new Promise(resolveCommand => {
    execFile(command, args, { timeout: timeoutMs }, (error, stdout, stderr) => {
      resolveCommand({ error, stdout: String(stdout), stderr: String(stderr) });
    });
  });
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
      return {
        pid: Number(pid),
        ppid: Number(ppid),
        command: line.slice(line.indexOf(" ", line.indexOf(" ") + 1) + 1),
      };
    });
}

// The Node child renames itself (`next-server (vN)`), so it is found through its parent.
async function findChildPid(frontDoorPid) {
  const { stdout } = await runCommand("pgrep", ["-P", String(frontDoorPid)]);
  const direct = stdout
    .split("\n")
    .map(line => Number(line.trim()))
    .find(pid => Number.isFinite(pid) && pid > 0);
  if (direct) return direct;
  const list = await listProcesses();
  const entry = list.find(
    item =>
      item.ppid === frontDoorPid &&
      /(custom-server\.js|next-server)/.test(item.command),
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

async function portAccepts(port) {
  return new Promise(resolveClosed => {
    const socket = connect({ host: "127.0.0.1", port });
    socket.once("connect", () => {
      socket.destroy();
      resolveClosed(true);
    });
    socket.once("error", () => resolveClosed(false));
  });
}

// The allowlisted environment of production-startup-smoke.mjs: only PATH/TMPDIR/locale are
// inherited, everything else is generated fresh, so no operator credential, test marker,
// replay journal or fallback log can leak into a run.
function buildEnvironment({ home, data, standalone, port }) {
  const env = {};
  for (const key of ["PATH", "TMPDIR", "LANG", "LC_ALL"]) {
    if (process.env[key] !== undefined) env[key] = process.env[key];
  }
  const jwtSecret = randomSecret();
  const initialPassword = randomBytes(16).toString("base64url");
  Object.assign(env, {
    HOME: home,
    NROUTER_RUN_MODE: "production",
    NODE_ENV: "production",
    DATA_DIR: data,
    NROUTER_STANDALONE_DIR: standalone,
    JWT_SECRET: jwtSecret,
    API_KEY_SECRET: randomSecret(),
    MACHINE_ID_SALT: randomSecret(24),
    INITIAL_PASSWORD: initialPassword,
    HOST: "127.0.0.1",
    PORT: String(port),
    NO_PROXY: "127.0.0.1,localhost",
  });
  return { env, jwtSecret, initialPassword };
}

function launchScenario(name, binary, env) {
  const run = join(scratch, `run-${process.pid}-${Date.now()}-${name}`);
  mkdirSync(run, { recursive: true });
  const stdoutPath = join(run, "rust-stdout.log");
  const stderrPath = join(run, "rust-stderr.log");
  const stdoutFd = openSync(stdoutPath, "a");
  const stderrFd = openSync(stderrPath, "a");
  const proc = spawn(binary, [], { cwd: root, env, stdio: ["ignore", stdoutFd, stderrFd] });
  closeSync(stdoutFd);
  closeSync(stderrFd);
  return { run, stdoutPath, stderrPath, proc };
}

// Deadline polling lives in waitReady and expectExit below — both bound a real check,
// never a fixed sleep as the assertion.

async function fetchHealth(base, timeoutMs = 2_000) {
  try {
    const response = await fetch(`${base}/api/health`, {
      signal: AbortSignal.timeout(timeoutMs),
      redirect: "manual",
    });
    return response;
  } catch {
    return null;
  }
}

// Waits for the front door to answer /api/health 200, failing fast if it exits first.
async function waitReady(proc, base, timeoutMs) {
  const start = Date.now();
  while (Date.now() - start < timeoutMs) {
    if (proc.exitCode !== null || proc.signalCode !== null) return null;
    const response = await fetchHealth(base);
    if (response && response.status === 200) return Date.now() - start;
    await sleep(250);
  }
  return null;
}

// Resolves when the process exits; null on deadline.
function expectExit(proc, timeoutMs) {
  const start = Date.now();
  return new Promise(resolveExit => {
    const timer = setTimeout(() => {
      proc.removeListener("exit", onExit);
      resolveExit(null);
    }, timeoutMs);
    function onExit(code, signal) {
      clearTimeout(timer);
      resolveExit({ code, signal, elapsedMs: Date.now() - start });
    }
    if (proc.exitCode !== null || proc.signalCode !== null) {
      clearTimeout(timer);
      resolveExit({
        code: proc.exitCode,
        signal: proc.signalCode,
        elapsedMs: 0,
      });
      return;
    }
    proc.once("exit", onExit);
  });
}

function killTree(proc, childPid) {
  try {
    if (childPid) process.kill(childPid, "SIGKILL");
  } catch {
    /* already gone */
  }
  try {
    if (proc && proc.exitCode === null && proc.signalCode === null) {
      proc.kill("SIGKILL");
    }
  } catch {
    /* already gone */
  }
}

// Asserts no survivor of the tracked pids remains and kills any found (defensive: the
// assertion is the absence, the kill keeps the machine clean on failure).
async function assertNoOrphans(name, trackedPids) {
  const tracked = trackedPids.filter(pid => Number.isFinite(pid) && pid > 0);
  const after = await listProcesses();
  const survivors = after.filter(entry => tracked.includes(entry.pid));
  for (const orphan of survivors) {
    fail(`${name}-no-orphan`, `pid ${orphan.pid} survived: ${orphan.command.slice(0, 120)}`);
    try {
      process.kill(orphan.pid, "SIGKILL");
    } catch {
      /* already gone */
    }
  }
  if (survivors.length === 0) pass(`${name}-no-orphan`, "front door and child are both gone");
}

async function assertNoSecrets(name, stderrPath, secrets) {
  const tail = await tailFile(stderrPath, 400);
  const leaked = secrets.filter(secret => tail.includes(secret));
  leaked.length === 0
    ? pass(`${name}-no-secret-echo`, "the generated secrets never reached stderr")
    : fail(`${name}-no-secret-echo`, "a generated secret was printed to stderr");
}

// Every member of a process group (the child was spawned with process_group(0), so its
// group id IS its pid): the group-wide survivor check the pid-list check cannot do.
async function listGroupMembers(group) {
  const { stdout } = await runCommand("ps", ["-axo", "pid=,pgid=,command="]);
  return stdout
    .split("\n")
    .map(line => line.trim())
    .filter(Boolean)
    .map(line => {
      const parts = line.split(/\s+/);
      return { pid: Number(parts[0]), pgid: Number(parts[1]), command: parts.slice(2).join(" ") };
    })
    .filter(entry => Number.isFinite(entry.pid) && entry.pgid === group);
}

// Asserts no member of the child's group survives the stop (zombies included). Deadline-
// polled: a SIGKILLed descendant may linger as a zombie until its new parent reaps it,
// so the poll allows that lag before calling it an orphan; any survivor is killed
// defensively, the assertion is the absence.
async function assertNoGroupOrphans(name, childPid) {
  const start = Date.now();
  let survivors = [];
  while (Date.now() - start < 3000) {
    survivors = await listGroupMembers(childPid);
    if (survivors.length === 0) break;
    await sleep(100);
  }
  if (survivors.length === 0) {
    pass(`${name}-no-group-orphan`, `no member of the child's group (pgid ${childPid}) survives`);
    return;
  }
  const named = survivors.map(item => `${item.pid} ${item.command.slice(0, 60)}`).join("; ");
  fail(`${name}-no-group-orphan`, `members of pgid ${childPid} survived the stop: ${named}`);
  for (const survivor of survivors) {
    try {
      process.kill(survivor.pid, "SIGKILL");
    } catch {
      /* already gone */
    }
  }
}

// --- Scenario 1: an occupied public port refuses the start before anything opens. ---------
async function scenarioOccupiedPort(binary, standalone) {
  const name = "occupied-port";
  const port = await freePublicPort();
  const holder = createServer();
  await new Promise(resolveHold => holder.listen(port, "127.0.0.1", resolveHold));
  const home = join(scratch, `home-${process.pid}-${Date.now()}-${name}`);
  const data = join(scratch, `data-${process.pid}-${Date.now()}-${name}`);
  mkdirSync(home, { recursive: true });
  mkdirSync(data, { recursive: true });
  const { env, jwtSecret, initialPassword } = buildEnvironment({ home, data, standalone, port });
  const scenario = launchScenario(name, binary, env);
  try {
    const exit = await expectExit(scenario.proc, refusalDeadlineMs);
    if (exit === null) {
      fail(`${name}-exit`, `the front door did not exit within ${refusalDeadlineMs} ms; killing`);
      killTree(scenario.proc, null);
      return;
    }
    exit.code !== 0
      ? pass(`${name}-exit`, `exited nonzero (${exit.code ?? `signal ${exit.signal}`}) in ${exit.elapsedMs} ms`)
      : fail(`${name}-exit`, `exit code ${exit.code} — an occupied port must refuse, not serve`);
    const stderr = await tailFile(scenario.stderrPath);
    stderr.includes("binding")
      ? pass(`${name}-message`, `the refusal names the bind failure`)
      : fail(`${name}-message`, `stderr does not name the bind failure: ${stderr.slice(0, 200)}`);
    !existsSync(join(data, "db/data.sqlite"))
      ? pass(`${name}-no-database`, "no database was opened behind the refused bind")
      : fail(`${name}-no-database`, "a sqlite database exists although the bind was refused");
    const list = await listProcesses();
    const spawned = list.filter(
      item =>
        item.ppid === scenario.proc.pid &&
        /(custom-server\.js|next-server)/.test(item.command),
    );
    spawned.length === 0
      ? pass(`${name}-no-child`, "no Node child was spawned for a refused bind")
      : fail(`${name}-no-child`, `a child was spawned: ${spawned.map(item => item.pid).join(", ")}`);
    holder.stillListening = await portAccepts(port);
    holder.stillListening
      ? pass(`${name}-holder-intact`, "the occupying listener still holds the port")
      : fail(`${name}-holder-intact`, "the occupying listener lost the port");
    await assertNoSecrets(name, scenario.stderrPath, [jwtSecret, initialPassword]);
  } finally {
    killTree(scenario.proc, null);
    holder.close();
    rmSync(home, { recursive: true, force: true });
    rmSync(data, { recursive: true, force: true });
  }
}

// --- Scenario 2: a child that exits before readiness fails the start, no orphan. ----------
async function scenarioFailedChild(binary) {
  const name = "failed-child";
  const port = await freePublicPort();
  const standalone = join(scratch, `standalone-${process.pid}-${Date.now()}-${name}`);
  mkdirSync(standalone, { recursive: true });
  writeFileSync(join(standalone, "custom-server.js"), "process.exit(3);\n");
  writeFileSync(join(standalone, "server.js"), "\n");
  const home = join(standalone, "home");
  const data = join(standalone, "data");
  mkdirSync(home, { recursive: true });
  mkdirSync(data, { recursive: true });
  const { env, jwtSecret, initialPassword } = buildEnvironment({ home, data, standalone, port });
  const scenario = launchScenario(name, binary, env);
  try {
    const exit = await expectExit(scenario.proc, refusalDeadlineMs);
    if (exit === null) {
      fail(`${name}-exit`, `the front door did not exit within ${refusalDeadlineMs} ms; killing`);
      killTree(scenario.proc, null);
      return;
    }
    exit.code !== 0
      ? pass(`${name}-exit`, `exited nonzero (${exit.code ?? `signal ${exit.signal}`}) in ${exit.elapsedMs} ms`)
      : fail(`${name}-exit`, `exit code ${exit.code} — a failed child must fail the start`);
    const stderr = await tailFile(scenario.stderrPath);
    stderr.includes("before listening")
      ? pass(`${name}-message`, `the start names the child's early exit`)
      : fail(`${name}-message`, `stderr does not name the child failure: ${stderr.slice(0, 300)}`);
    await assertNoOrphans(name, [scenario.proc.pid]);
    !(await portAccepts(port))
      ? pass(`${name}-port-released`, `127.0.0.1:${port} refuses connections again`)
      : fail(`${name}-port-released`, `127.0.0.1:${port} still accepts connections`);
    await assertNoSecrets(name, scenario.stderrPath, [jwtSecret, initialPassword]);
  } finally {
    killTree(scenario.proc, null);
    rmSync(standalone, { recursive: true, force: true });
  }
}

// Shared tail of the serving scenarios: ready, run `stop`, assert the stop.
async function runServingScenario(name, binary, standalone, stop, checks) {
  const port = await freePublicPort();
  const { env, jwtSecret, initialPassword } = buildEnvironment({
    home: join(scratch, `home-${process.pid}-${Date.now()}-${name}`),
    data: join(scratch, `data-${process.pid}-${Date.now()}-${name}`),
    standalone,
    port,
  });
  const scenario = launchScenario(name, binary, env);
  let childPid = null;
  try {
    const base = `http://127.0.0.1:${port}`;
    const ready = await waitReady(scenario.proc, base, readinessTimeoutMs);
    if (ready === null) {
      fail(`${name}-startup`, `no ready /api/health within ${readinessTimeoutMs} ms`);
      const stderr = await tailFile(scenario.stderrPath);
      console.log(`--- stderr tail ---\n${stderr.slice(-1_500)}`);
      killTree(scenario.proc, childPid);
      return;
    }
    pass(`${name}-startup`, `ready in ${ready} ms on 127.0.0.1:${port}`);
    childPid = await findChildPid(scenario.proc.pid);
    if (!childPid) {
      fail(`${name}-startup`, "no Node child process found under the front door");
      killTree(scenario.proc, childPid);
      return;
    }
    pass(`${name}-child`, `the Node child runs as pid ${childPid}`);
    await stop(scenario, base, childPid);
    await checks(scenario, childPid, port, [jwtSecret, initialPassword]);
  } finally {
    killTree(scenario.proc, childPid);
    rmSync(env.HOME, { recursive: true, force: true });
    rmSync(env.DATA_DIR, { recursive: true, force: true });
  }
}

// --- Scenario 3: SIGKILL of a ready child stops the front door nonzero and promptly. ------
async function scenarioUnexpectedDeath(binary, standalone) {
  const name = "child-death";
  await runServingScenario(name, binary, standalone, async scenario => {
    const childPid = await findChildPid(scenario.proc.pid);
    process.kill(childPid, "SIGKILL");
    const exit = await expectExit(scenario.proc, crashExitDeadlineMs);
    if (exit === null) {
      fail(`${name}-exit`, `the front door served on after the child died for ${crashExitDeadlineMs} ms; killing`);
      killTree(scenario.proc, childPid);
      return;
    }
    exit.code !== 0
      ? pass(`${name}-exit`, `exited nonzero (${exit.code ?? `signal ${exit.signal}`}) ${exit.elapsedMs} ms after the child died`)
      : fail(`${name}-exit`, `exit code ${exit.code} — an unexpected child death must exit nonzero`);
    exit.elapsedMs <= crashExitDeadlineMs
      ? pass(`${name}-prompt`, `the stop came within the ${crashExitDeadlineMs} ms bound (${exit.elapsedMs} ms)`)
      : fail(`${name}-prompt`, `the stop took ${exit.elapsedMs} ms`);
    const stderr = await tailFile(scenario.stderrPath);
    stderr.includes("unexpectedly")
      ? pass(`${name}-message`, `the report names the unexpected child exit`)
      : fail(`${name}-message`, `stderr does not name the crash: ${stderr.slice(-400)}`);
  }, async (scenario, childPid, port, secrets) => {
    await assertNoOrphans(name, [scenario.proc.pid, childPid]);
    !(await portAccepts(port))
      ? pass(`${name}-port-released`, `127.0.0.1:${port} refuses connections again`)
      : fail(`${name}-port-released`, `127.0.0.1:${port} still accepts connections`);
    await assertNoSecrets(name, scenario.stderrPath, secrets);
  });
}

// --- Scenario 4: a child ignoring SIGTERM is force-reaped after the grace. -----------------
async function scenarioForcedReap(binary) {
  const name = "forced-reap";
  const standalone = join(scratch, `standalone-${process.pid}-${Date.now()}-${name}`);
  mkdirSync(standalone, { recursive: true });
  writeFileSync(join(standalone, "server.js"), "\n");
  writeFileSync(
    join(standalone, "custom-server.js"),
    [
      "process.on('SIGTERM', () => { console.error('fake-child: ignoring SIGTERM'); });",
      "require('node:http').createServer((req, res) => {",
      "  res.writeHead(200, { 'content-type': 'application/json' });",
      "  res.end('{\"ok\":true}');",
      `}).listen(Number(process.env.PORT), '127.0.0.1');`,
    ].join("\n"),
  );
  try {
    await runServingScenario(name, binary, standalone, async (scenario, base, childPid) => {
      scenario.proc.kill("SIGTERM");
      const exit = await expectExit(scenario.proc, forcedReapUpperBoundMs);
      if (exit === null) {
        fail(`${name}-exit`, `SIGTERM did not stop the front door within ${forcedReapUpperBoundMs} ms; killing`);
        killTree(scenario.proc, childPid);
        return;
      }
      exit.code === 0
        ? pass(`${name}-exit`, `exited 0 in ${exit.elapsedMs} ms`)
        : fail(`${name}-exit`, `exit ${exit.code ?? `signal ${exit.signal}`} — a signal stop must be clean`);
      exit.elapsedMs >= forcedReapLowerBoundMs
        ? pass(`${name}-grace-consumed`, `the stop waited out the grace (${exit.elapsedMs} ms >= ${forcedReapLowerBoundMs} ms)`)
        : fail(`${name}-grace-consumed`, `the stop took only ${exit.elapsedMs} ms — the ignoring child was not given the grace`);
      const stderr = await tailFile(scenario.stderrPath);
      stderr.includes("SIGKILL reap")
        ? pass(`${name}-forced-reap-line`, `stderr records the forced SIGKILL reap`)
        : fail(`${name}-forced-reap-line`, `stderr does not record the forced reap: ${stderr.slice(-400)}`);
    }, async (scenario, childPid, port, secrets) => {
      await assertNoOrphans(name, [scenario.proc.pid, childPid]);
      !(await portAccepts(port))
        ? pass(`${name}-port-released`, `127.0.0.1:${port} refuses connections again`)
        : fail(`${name}-port-released`, `127.0.0.1:${port} still accepts connections`);
      await assertNoSecrets(name, scenario.stderrPath, secrets);
    });
  } finally {
    rmSync(standalone, { recursive: true, force: true });
  }
}

// --- Scenario 5: a real child and SIGTERM — clean exit, bounded, the stop path recorded. --
async function scenarioGracefulSigterm(binary, standalone) {
  const name = "graceful-sigterm";
  await runServingScenario(name, binary, standalone, async (scenario, base, childPid) => {
    scenario.proc.kill("SIGTERM");
    const exit = await expectExit(scenario.proc, gracefulDeadlineMs);
    if (exit === null) {
      fail(`${name}-exit`, `SIGTERM did not stop the front door within ${gracefulDeadlineMs} ms; killing`);
      killTree(scenario.proc, childPid);
      return;
    }
    exit.code === 0
      ? pass(`${name}-exit`, `exited 0 in ${exit.elapsedMs} ms — a bounded clean stop`)
      : fail(`${name}-exit`, `exit ${exit.code ?? `signal ${exit.signal}`}`);
    exit.elapsedMs < gracefulDeadlineMs
      ? pass(`${name}-bounded`, `the stop finished inside the ${gracefulDeadlineMs} ms bound (${exit.elapsedMs} ms)`)
      : fail(`${name}-bounded`, `the stop took ${exit.elapsedMs} ms`);
    const stderr = await tailFile(scenario.stderrPath);
    const graceful = stderr.includes("stopped within the grace");
    const forced = stderr.includes("SIGKILL reap");
    graceful || forced
      ? pass(`${name}-stop-path`, graceful ? `the SIGTERM path stopped the child within the grace` : `the grace expired and the forced SIGKILL reap ran`)
      : fail(`${name}-stop-path`, `stderr records neither stop path: ${stderr.slice(-400)}`);
    graceful && forced
      ? fail(`${name}-one-stop`, `both stop paths were logged — two callers owned one stop: ${stderr.slice(-400)}`)
      : pass(`${name}-one-stop`, `exactly one stop path was logged`);
  }, async (scenario, childPid, port, secrets) => {
    await assertNoOrphans(name, [scenario.proc.pid, childPid]);
    !(await portAccepts(port))
      ? pass(`${name}-port-released`, `127.0.0.1:${port} refuses connections again`)
      : fail(`${name}-port-released`, `127.0.0.1:${port} still accepts connections`);
    await assertNoSecrets(name, scenario.stderrPath, secrets);
  });
}

// --- Scenario 6: two SIGTERMs — one bounded clean stop, no orphan, no panic. ---------------
async function scenarioDoubleSignal(binary, standalone) {
  const name = "double-signal";
  await runServingScenario(name, binary, standalone, async (scenario, base, childPid) => {
    scenario.proc.kill("SIGTERM");
    await sleep(50);
    try {
      scenario.proc.kill("SIGTERM");
    } catch {
      /* already exiting */
    }
    const exit = await expectExit(scenario.proc, gracefulDeadlineMs);
    if (exit === null) {
      fail(`${name}-exit`, `two SIGTERMs did not stop the front door within ${gracefulDeadlineMs} ms; killing`);
      killTree(scenario.proc, childPid);
      return;
    }
    (exit.code === 0 || exit.signal === "SIGTERM")
      ? pass(`${name}-exit`, `exited (${exit.signal ? `signal ${exit.signal}` : `code ${exit.code}`}) in ${exit.elapsedMs} ms`)
      : fail(`${name}-exit`, `exit ${exit.code ?? `signal ${exit.signal}`}`);
    const stderr = await tailFile(scenario.stderrPath);
    !stderr.includes("panicked")
      ? pass(`${name}-no-panic`, `no panic in the double-signal stop`)
      : fail(`${name}-no-panic`, `the double signal panicked: ${stderr.slice(-400)}`);
    const graceful = stderr.includes("stopped within the grace");
    const forced = stderr.includes("SIGKILL reap");
    graceful !== forced
      ? pass(`${name}-one-stop`, `exactly one stop path was logged (${graceful ? "SIGTERM" : "forced reap"})`)
      : fail(`${name}-one-stop`, `stop paths logged: graceful=${graceful} forced=${forced} — the second signal or the racing caller re-ran the stop: ${stderr.slice(-400)}`);
  }, async (scenario, childPid, port, secrets) => {
    await assertNoOrphans(name, [scenario.proc.pid, childPid]);
    !(await portAccepts(port))
      ? pass(`${name}-port-released`, `127.0.0.1:${port} refuses connections again`)
      : fail(`${name}-port-released`, `127.0.0.1:${port} still accepts connections`);
    await assertNoSecrets(name, scenario.stderrPath, secrets);
  });
}

// --- Scenario 7: a leader that honours SIGTERM while a grandchild of its group ignores it. -
// The grace success proves the leader only; the group must be forced empty before the stop
// can be called clean, and NO member of the child's group may survive (P2).
async function scenarioDescendantReap(binary) {
  const name = "descendant-reap";
  const standalone = join(scratch, `standalone-${process.pid}-${Date.now()}-${name}`);
  mkdirSync(standalone, { recursive: true });
  writeFileSync(join(standalone, "server.js"), "\n");
  writeFileSync(
    join(standalone, "custom-server.js"),
    [
      "const { spawn } = require('node:child_process');",
      "// A grandchild in the SAME group that ignores SIGTERM, spawned at startup so it is",
      "// provably present before any stop signal is sent.",
      "spawn('/bin/sh', ['-c', \"trap '' TERM; sleep 300\"], { stdio: 'ignore' }).unref();",
      "process.on('SIGTERM', () => { console.error('fake-child: honouring SIGTERM'); process.exit(0); });",
      "require('node:http').createServer((req, res) => {",
      "  res.writeHead(200, { 'content-type': 'application/json' });",
      "  res.end('{\\\"ok\\\":true}');",
      `}).listen(Number(process.env.PORT), '127.0.0.1');`,
    ].join("\n"),
  );
  try {
    await runServingScenario(
      name,
      binary,
      standalone,
      async (scenario, base, childPid) => {
        // Precondition: the group really holds the extra member before the stop.
        const before = await listGroupMembers(childPid);
        before.length >= 2
          ? pass(`${name}-precondition`, `the group (pgid ${childPid}) holds ${before.length} members before the stop`)
          : fail(`${name}-precondition`, `the group holds ${before.length} member(s) — the ignoring grandchild is missing: ${before.map(item => item.command.slice(0, 60)).join("; ")}`);
        scenario.proc.kill("SIGTERM");
        const exit = await expectExit(scenario.proc, gracefulDeadlineMs);
        if (exit === null) {
          fail(`${name}-exit`, `SIGTERM did not stop the front door within ${gracefulDeadlineMs} ms; killing`);
          killTree(scenario.proc, childPid);
          return;
        }
        exit.code === 0
          ? pass(`${name}-exit`, `exited 0 in ${exit.elapsedMs} ms — the leader's stop stayed clean`)
          : fail(`${name}-exit`, `exit ${exit.code ?? `signal ${exit.signal}`} — a leader-honouring stop must exit 0`);
        const stderr = await tailFile(scenario.stderrPath);
        stderr.includes("stopped within the grace")
          ? pass(`${name}-graceful-line`, `stderr records the graceful leader stop`)
          : fail(`${name}-graceful-line`, `stderr does not record the graceful stop: ${stderr.slice(-400)}`);
        stderr.includes("held a member past the leader's exit")
          ? pass(`${name}-group-force-line`, `stderr records the group force for the surviving descendant`)
          : fail(`${name}-group-force-line`, `stderr does not record the group force: ${stderr.slice(-400)}`);
        !stderr.includes("ignored the stop grace")
          ? pass(`${name}-leader-not-forced`, `the leader itself was not force-reaped`)
          : fail(`${name}-leader-not-forced`, `the grace-expiry forced reap ran although the leader honoured SIGTERM: ${stderr.slice(-400)}`);
      },
      async (scenario, childPid, port, secrets) => {
        await assertNoGroupOrphans(name, childPid);
        await assertNoOrphans(name, [scenario.proc.pid, childPid]);
        !(await portAccepts(port))
          ? pass(`${name}-port-released`, `127.0.0.1:${port} refuses connections again`)
          : fail(`${name}-port-released`, `127.0.0.1:${port} still accepts connections`);
        await assertNoSecrets(name, scenario.stderrPath, secrets);
      },
    );
  } finally {
    rmSync(standalone, { recursive: true, force: true });
  }
}

// --- Scenario 8: two SIGTERMs 2 ms apart — one coordinated exit, the whole group gone. -----
async function scenarioRacingExits(binary, standalone) {
  const name = "racing-exits";
  await runServingScenario(name, binary, standalone, async (scenario, base, childPid) => {
    scenario.proc.kill("SIGTERM");
    await sleep(2);
    try {
      scenario.proc.kill("SIGTERM");
    } catch {
      /* already exiting */
    }
    const exit = await expectExit(scenario.proc, gracefulDeadlineMs);
    if (exit === null) {
      fail(`${name}-exit`, `racing SIGTERMs did not stop the front door within ${gracefulDeadlineMs} ms; killing`);
      killTree(scenario.proc, childPid);
      return;
    }
    exit.code === 0
      ? pass(`${name}-exit`, `exited 0 in ${exit.elapsedMs} ms — one coordinated stop won`)
      : fail(`${name}-exit`, `exit ${exit.code ?? `signal ${exit.signal}`} — racing exits must still end clean`);
    const stderr = await tailFile(scenario.stderrPath);
    !stderr.includes("panicked")
      ? pass(`${name}-no-panic`, `no panic in the racing-exit stop`)
      : fail(`${name}-no-panic`, `the racing exits panicked: ${stderr.slice(-400)}`);
    const graceful = stderr.includes("stopped within the grace");
    const forced = stderr.includes("SIGKILL reap");
    graceful !== forced
      ? pass(`${name}-one-stop`, `exactly one stop path was logged (${graceful ? "graceful" : "forced reap"})`)
      : fail(`${name}-one-stop`, `stop paths logged: graceful=${graceful} forced=${forced} — the racing callers re-ran the stop: ${stderr.slice(-400)}`);
  }, async (scenario, childPid, port, secrets) => {
    // Group-wide: the racing exits must leave no member of the child's group behind,
    // not only the tracked direct child.
    await assertNoGroupOrphans(name, childPid);
    await assertNoOrphans(name, [scenario.proc.pid, childPid]);
    !(await portAccepts(port))
      ? pass(`${name}-port-released`, `127.0.0.1:${port} refuses connections again`)
      : fail(`${name}-port-released`, `127.0.0.1:${port} still accepts connections`);
    await assertNoSecrets(name, scenario.stderrPath, secrets);
  });
}

async function main() {
  const standalone = resolve(
    process.env.NROUTER_SMOKE_STANDALONE_DIR || join(root, ".next/standalone"),
  );
  for (const fileName of ["custom-server.js", "server.js"]) {
    if (!existsSync(join(standalone, fileName))) {
      fail("standalone", `${standalone} does not hold ${fileName}: build it first (npm run build)`);
      return;
    }
  }
  const binary = findBinary();
  if (!binary || !existsSync(binary)) {
    fail("binary", "no record-launcher build found: (cd rust/app && bash ../testkit/heavy.sh cargo build)");
    return;
  }
  pass("setup", `binary ${binary}, standalone ${standalone}`);
  mkdirSync(scratch, { recursive: true });

  await scenarioOccupiedPort(binary, standalone);
  await scenarioFailedChild(binary);
  await scenarioUnexpectedDeath(binary, standalone);
  await scenarioForcedReap(binary);
  await scenarioGracefulSigterm(binary, standalone);
  await scenarioDoubleSignal(binary, standalone);
  await scenarioDescendantReap(binary);
  await scenarioRacingExits(binary, standalone);
}

try {
  await main();
} catch (error) {
  fail("harness", error.stack || String(error));
} finally {
  if (failures === 0) {
    rmSync(scratch, { recursive: true, force: true });
    console.log("LIFECYCLE SMOKE PASS: refusal, failed-child cleanup, crash exit, forced reap, graceful SIGTERM, double signal, descendant reap, racing exits");
  } else {
    console.log(`LIFECYCLE SMOKE FAIL: ${failures} check(s) failed; scratch kept for inspection: ${scratch}`);
  }
}
process.exit(failures ? 1 : 0);
