// Compare the clock reads of the two sides of one scenario (A3_DEBUG_CLOCK=1). The fake clock
// advances 1 ms per read, so a timestamp that differs means one side read the clock a
// different number of times; this prints the reads per call site for each side.
// Usage: node rust/testkit/a3-debug-clock.mjs <scenario>
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { DatabaseSync } from "node:sqlite";
import { loadScenarioFiles } from "./a3-scenarios/_load.mjs";

const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const scratch = "/Users/honnguyen/.hermes/cache/scratch/a3-debug-clock";
const name = process.argv[2];
const probe = process.env.NR_DB_PROBE || path.join(repo, "rust/nr-db/target/debug/examples/probe");

// The inline scenarios are defined inside a3-diff.mjs; read them without running the harness
// (the same way a3-debug-run.mjs does).
const src = fs.readFileSync(path.join(testkit, "a3-diff.mjs"), "utf8");
const start = src.indexOf("const SCENARIOS = [");
const body = src.slice(start);
let depth = 0;
let end = -1;
for (let i = body.indexOf("["); i < body.length; i++) {
  if (body[i] === "[") depth++;
  else if (body[i] === "]") {
    depth--;
    if (depth === 0) {
      end = i + 1;
      break;
    }
  }
}
const decl = body.slice(0, end);
const prelude = src.slice(src.indexOf("const MIGRATION_OPS"), start);
// eslint-disable-next-line no-new-func
const { scenarios: inline, w, seedOldSchema } = new Function(
  "fs",
  "path",
  "DatabaseSync",
  `${prelude}\n${decl.replace("const SCENARIOS =", "const __inline =")};\nreturn { scenarios: __inline, w, seedOldSchema };`,
)(fs, path, DatabaseSync);
const scenarios = [...inline, ...(await loadScenarioFiles({ w, seedOldSchema }))];
const scn = scenarios.find((s) => s.name === name);
if (!scn) {
  console.error(`unknown scenario ${name}`);
  process.exit(2);
}

function run(side) {
  const root = path.join(scratch, `${name}-${side}-${Date.now()}`);
  fs.mkdirSync(path.join(root, "home", ".9router"), { recursive: true });
  scn.setup?.(path.join(root, "home", ".9router"));
  const env = {
    PATH: process.env.PATH,
    HOME: path.join(root, "home"),
    TMPDIR: root,
    TZ: "UTC",
    DATA_DIR: path.join(root, "home", ".9router"),
    HEADROOM_URL: "http://fake-headroom:8787",
    CLOUD_URL: "https://fake.cloud.example",
    A3_FAKE_NOW: "1796915000000",
    A3_DEBUG_CLOCK: "1",
  };
  const config = { ops: scn.ops, trace: path.join(root, "trace.jsonl"), results: path.join(root, "results.jsonl") };
  const cfg = path.join(root, "probe-config.json");
  fs.writeFileSync(cfg, JSON.stringify(config));
  const r =
    side === "rust"
      ? spawnSync(probe, [cfg], { cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 28 })
      : spawnSync(
          process.execPath,
          [
            "--disable-warning=MODULE_TYPELESS_PACKAGE_JSON",
            "--import",
            path.join(testkit, "a3-loader-register.mjs"),
            path.join(testkit, "a3-node-probe.mjs"),
            JSON.stringify(config),
          ],
          { cwd: repo, env, encoding: "utf8", maxBuffer: 1 << 28 },
        );
  if (r.status !== 0) throw new Error(`${side} probe exited ${r.status}: ${String(r.stderr).slice(0, 300)}`);
  // node:  `A3_TICK <ms> at <function> (file...)` / `A3_RAND <n> <function> (file...)`;
  // rust:  `A3_TICK <ms> <n>: <path::function>` / `A3_RAND <v> <n>: <path::function>`.
  // A read is listed as `T:<site>`, a Math.random() call as `R:<site>`.
  return String(r.stderr)
    .split("\n")
    .filter((l) => l.startsWith("A3_TICK ") || l.startsWith("A3_RAND "))
    .map((l) => {
      const kind = l.startsWith("A3_RAND ") ? "R:" : "T:";
      const at = / at (\S+)/.exec(l);
      if (at) return kind + at[1];
      const rs = /\d+: (\S+)/.exec(l);
      return kind + (rs ? rs[1].replace(/^nr_db::repos::/, "") : "?");
    });
}

function table(label, reads) {
  const count = new Map();
  for (const r of reads) count.set(r, (count.get(r) || 0) + 1);
  console.log(`${label}: ${reads.length} reads`);
  for (const [site, n] of [...count].sort((a, b) => b[1] - a[1])) console.log(`  ${String(n).padStart(4)}  ${site}`);
}

table("node", run("node"));
const rustReads = run("rust");
table("rust", rustReads);
if (process.argv.includes("--seq")) {
  // The reads in order, side by side: a mismatch in COUNT shows up as a shift from here on.
  // The same function has different names on the two sides (`getActiveRequests` /
  // `usage_repo::get_active_requests`): compare the last path segment, letters and digits only.
  const key = (s) => {
    // `T:` / `R:` (read / random) stay part of the key; the site is compared by its last segment.
    const rest = s.slice(2);
    const leaf = rest.includes("/") ? rest.slice(rest.lastIndexOf("/") + 1) : rest.split("::").pop();
    return s.slice(0, 2) + leaf.replace(/[^a-z0-9]/gi, "").toLowerCase();
  };
  const nodeReads = run("node");
  for (let i = 0; i < Math.max(nodeReads.length, rustReads.length); i++) {
    const a = nodeReads[i] ?? "-";
    const b = rustReads[i] ?? "-";
    console.log(`${String(i + 1).padStart(4)}  ${key(a) === key(b) ? "  " : "!!"}  ${a}  |  ${b}`);
  }
}
