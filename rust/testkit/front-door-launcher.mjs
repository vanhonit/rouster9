// Launch the Rust front door in an isolated sandbox for
// `rust-anything app replay . --build "node rust/testkit/front-door-launcher.mjs"`.
//
// WHY THIS EXISTS (incident 2026-12-12): the replay harness gives a build only PORT. A bare
// front door inherited the real HOME and, before `Database::start()` refused it, opened the
// user's real database. Under test the front door is started through this launcher ONLY:
// a fresh HOME and a fresh DATA_DIR seeded from the template, the test secrets, the mock
// upstream, and the Node original on the SAME data directory (ADR-030: one SQLite file, the
// Rust side opens first, so a route the front door answers sees the state the original wrote).
import { cp, mkdir, readdir, realpath, rm, stat, writeFile } from "node:fs/promises";
import { spawn, spawnSync } from "node:child_process";
import { dirname } from "node:path";
import process from "node:process";

const root = "/Users/honnguyen/Workspace/9router";
const node = "/Users/honnguyen/.nvm/versions/node/v24.19.0/bin/node";
const scratchRoot = `${root}/rust/testkit/.scratch`;
const scratch = `${scratchRoot}/front-door`;
const template = `${scratchRoot}/seed-template`;
const binary = process.env.FRONT_DOOR_BINARY || `${root}/rust/app/target/debug/record-launcher`;
// `Database::start()` prints this code when DATA_DIR is unset (rust/app/src/db.rs): a binary
// built before that refusal existed must never be started, with or without a sandbox.
const refusalMarker = "ERR_DATA_DIR_UNSET";
const port = process.env.PORT || "20232";
const data = `${scratch}/data-${process.pid}`;
const home = `${scratch}/home-${process.pid}`;
const mockUrl = "http://127.0.0.1:20240/health";

function refuse(message) {
  console.error(`front-door-launcher: ${message}`);
  process.exit(2);
}

// Guard 1: the sandbox this launcher hands out lies under the testkit scratch root (resolved,
// so a symlink cannot lead elsewhere).
await mkdir(scratch, { recursive: true });
if (!(await realpath(scratch)).startsWith(`${await realpath(scratchRoot)}/`)) {
  refuse(`${scratch} is not under ${scratchRoot}`);
}

// Guard 2: only a front door that refuses the default data directory is started.
const built = await stat(binary).catch(() => null);
if (!built) refuse(`build the front door first: (cd rust/app && cargo build)`);
const markers = spawnSync("grep", ["-c", refusalMarker, binary], { encoding: "utf8" });
if (Number(markers.stdout?.trim()) < 1) {
  refuse(`${binary} does not carry the DATA_DIR refusal (${refusalMarker}): rebuild rust/app`);
}

// Guard 3: the seed template exists (building it needs the whole testkit, see README.md).
if (!(await stat(template).catch(() => null))) {
  refuse(`seed template missing: node ${root}/rust/testkit/build-seed-template.mjs`);
}

async function cleanOldRuns() {
  await mkdir(scratch, { recursive: true });
  for (const name of await readdir(scratch)) {
    if (/^(data|home)-\d+$/.test(name)) {
      await rm(`${scratch}/${name}`, { recursive: true, force: true });
    }
  }
}

async function wait(url, timeout = 15000) {
  const deadline = Date.now() + timeout;
  while (Date.now() < deadline) {
    try {
      const response = await fetch(url);
      if (response.ok) return;
    } catch {}
    await new Promise(resolve => setTimeout(resolve, 25));
  }
  throw new Error(`timeout waiting for ${url}`);
}

// The mock this launcher starts is a child like the front door and never outlives the launcher
// (EXIT_WITH_PARENT makes it exit by itself if this launcher is killed without a signal).
let mockChild = null;

async function ensureMock() {
  try {
    await wait(mockUrl, 250);
    return;
  } catch {}
  mockChild = spawn(node, [`${root}/rust/testkit/mock-upstream.mjs`], {
    stdio: "ignore",
    env: { ...process.env, EXIT_WITH_PARENT: "1" },
  });
  await wait(mockUrl);
}

await cleanOldRuns();
await mkdir(home, { recursive: true });
await cp(template, data, { recursive: true });
await ensureMock();
await writeFile(`${scratch}/current.json`, JSON.stringify({ data, home, port }));

process.env.PATH = `${dirname(node)}:${process.env.PATH}`;
process.env.HOME = home;
process.env.DATA_DIR = data;
process.env.PORT = port;
process.env.HOSTNAME = "127.0.0.1";
process.env.NODE_ENV = "production";
process.env.FRONT_DOOR_SHARED_SANDBOX = "1";
process.env.JWT_SECRET = "TEST-JWT-ONLY-000000000000000000000000";
process.env.INITIAL_PASSWORD = "TEST-PASSWORD-ONLY";
process.env.API_KEY_SECRET = "TEST-API-SECRET-ONLY";
process.env.MACHINE_ID_SALT = "TEST-SALT-ONLY";
process.env.REQUIRE_API_KEY = "false";
process.env.NEXT_PUBLIC_BASE_URL = `http://127.0.0.1:${port}`;
process.env.NO_PROXY = "127.0.0.1,localhost";
process.env.NPM_REGISTRY_URL = "http://127.0.0.1:20240/npm";
process.env.HTTP_PROXY = "";
process.env.HTTPS_PROXY = "";
process.env.ALL_PROXY = "";

// Guard 4: the environment handed to the front door names the sandbox, never the real home.
if (process.env.HOME === "/Users/honnguyen" || !process.env.DATA_DIR?.startsWith(scratch)) {
  refuse("the sandbox environment is not isolated");
}

const child = spawn(binary, [], { stdio: "inherit", env: process.env });
let stopping = false;
const stop = signal => {
  if (stopping) return;
  stopping = true;
  mockChild?.kill(signal);
  child.kill(signal);
};
process.on("SIGTERM", () => stop("SIGTERM"));
process.on("SIGINT", () => stop("SIGINT"));
const code = await new Promise(resolve => child.once("exit", (code, signal) => {
  process.removeAllListeners("SIGTERM");
  process.removeAllListeners("SIGINT");
  mockChild?.kill("SIGTERM");
  resolve(code ?? (signal ? 1 : 0));
}));
process.exit(code);
