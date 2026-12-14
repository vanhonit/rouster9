// Launch an isolated original server for rust-anything HTTP recording.
import { cp, mkdir, readdir, rm, writeFile } from "node:fs/promises";
import { spawn, execFileSync } from "node:child_process";
import process from "node:process";

const root = "/Users/honnguyen/Workspace/9router";
const node = "/Users/honnguyen/.nvm/versions/node/v24.19.0/bin/node";
const scratch = `${root}/rust/testkit/.scratch/record`;
const template = `${root}/rust/testkit/.scratch/seed-template`;
const port = process.env.PORT || "20231";
// The Rust front door (front-door-launcher.mjs) starts with its own isolated sandbox and opens
// the data directory itself before this server boots (ADR-030: one SQLite file, the Rust side
// first). With FRONT_DOOR_SHARED_SANDBOX=1 this launcher keeps the HOME and DATA_DIR it was
// given instead of making its own, so both servers see one state. The paths are checked: a
// shared sandbox outside the testkit scratch root is refused before anything is started.
const shared = process.env.FRONT_DOOR_SHARED_SANDBOX === "1";
const scratchRoot = `${root}/rust/testkit/.scratch`;
if (shared) {
  const inside = value => typeof value === "string" && value.startsWith(`${scratchRoot}/`);
  if (!inside(process.env.DATA_DIR) || !inside(process.env.HOME)) {
    console.error("record-launcher: a shared sandbox must lie under the testkit scratch root");
    process.exit(2);
  }
}
const data = shared ? process.env.DATA_DIR : `${scratch}/data-${process.pid}`;
const home = shared ? process.env.HOME : `${scratch}/home-${process.pid}`;
const mockUrl = "http://127.0.0.1:20240/health";

async function cleanOldRuns() {
  await mkdir(scratch, { recursive: true });
  for (const name of await readdir(scratch)) {
    if (/^(data|home)-\\d+$/.test(name)) {
      await rm(`${scratch}/${name}`, { recursive: true, force: true });
    }
  }
}

async function ensureTemplate() {
  if (process.env.REBUILD_TEMPLATE === "1") {
    await rm(template, { recursive: true, force: true });
  }
  try {
    await readdir(template);
  } catch {
    execFileSync(node, [`${root}/rust/testkit/build-seed-template.mjs`], {
      stdio: "inherit",
      env: process.env,
    });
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

// The mock this launcher starts is a child like the server and never outlives the launcher:
// a detached one stayed behind after a replay and kept port 20240 (EXIT_WITH_PARENT makes
// the mock exit by itself if this launcher is killed without a signal reaching it).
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

if (!shared) {
  await cleanOldRuns();
  await ensureTemplate();
  await rm(data, { recursive: true, force: true });
  await mkdir(home, { recursive: true });
  await cp(template, data, { recursive: true });
}
await ensureMock();
await mkdir(`${scratch}`, { recursive: true });
await writeFile(`${scratch}/current.json`, JSON.stringify({ data, home, port }));
process.env.HOME = home;
process.env.DATA_DIR = data;
process.env.PORT = port;
process.env.HOSTNAME = "127.0.0.1";
process.env.NODE_ENV = "production";
process.env.JWT_SECRET = "TEST-JWT-ONLY-000000000000000000000000";
process.env.INITIAL_PASSWORD = "TEST-PASSWORD-ONLY";
process.env.API_KEY_SECRET = "TEST-API-SECRET-ONLY";
process.env.MACHINE_ID_SALT = "TEST-SALT-ONLY";
process.env.REQUIRE_API_KEY = "false";
process.env.NEXT_PUBLIC_BASE_URL = `http://127.0.0.1:${port}`;
process.env.NO_PROXY = "127.0.0.1,localhost";
process.env.NPM_REGISTRY_URL = "http://127.0.0.1:20240/npm";
const npmRegistryStub = `${root}/rust/testkit/npm-registry-stub.mjs`;
process.env.NODE_OPTIONS = `${process.env.NODE_OPTIONS ? `${process.env.NODE_OPTIONS} ` : ""}--import=${npmRegistryStub}`;
process.env.HTTP_PROXY = "";
process.env.HTTPS_PROXY = "";
process.env.ALL_PROXY = "";
const serverPath = `${root}/.next/standalone/custom-server.js`;
const child = spawn(node, [serverPath], { stdio: "inherit", env: process.env });
let stopping = false;
const stop = signal => {
  if (stopping) return;
  stopping = true;
  mockChild?.kill(signal);
  child.kill(signal);
};
process.on("SIGTERM", () => stop("SIGTERM"));
process.on("SIGINT", () => stop("SIGINT"));
await new Promise(resolve => child.once("exit", (code, signal) => {
  process.removeAllListeners("SIGTERM");
  process.removeAllListeners("SIGINT");
  mockChild?.kill("SIGTERM");
  resolve(process.exitCode = code ?? (signal ? 1 : 0));
}));
process.exit(process.exitCode);
