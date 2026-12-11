// Debug helper: run ONE side of a3-diff.mjs over one scenario, keep the sandbox, and print a
// compact view of the results (one line per op: call → value / error).
// Usage: node rust/testkit/a3-debug-run.mjs <scenario> [node|rust] [--full] [--out <dir>]
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { DatabaseSync } from "node:sqlite";
import { loadScenarioFiles } from "./a3-scenarios/_load.mjs";

const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const argv = process.argv.slice(2);
const [name, side = "node"] = argv;
const full = argv.includes("--full");
const out = argv.includes("--out") ? argv[argv.indexOf("--out") + 1] : path.join("/Users/honnguyen/.hermes/cache/scratch/a3-debug", `${name}-${side}-${Date.now()}`);

// The scenario table lives in a3-diff.mjs; read it without running the harness.
const src = fs.readFileSync(path.join(testkit, "a3-diff.mjs"), "utf8");
const cut = (s, n) => (s.length > n ? s.slice(0, n) + "…" : s);

async function findScenario() {
  const start = src.indexOf("const SCENARIOS = [");
  // Evaluate the definitions in a sandbox that stubs the harness' own dependencies.
  const body = src.slice(start);
  let depth = 0, end = -1;
  for (let i = body.indexOf("["); i < body.length; i++) {
    if (body[i] === "[") depth++;
    else if (body[i] === "]") { depth--; if (depth === 0) { end = i + 1; break; } }
  }
  const decl = body.slice(0, end);
  const prelude = src.slice(src.indexOf("const MIGRATION_OPS"), start);
  // The prelude defines the fixtures and `w` itself; only Node's built-ins are injected.
  // eslint-disable-next-line no-new-func
  return new Function("fs", "path", "DatabaseSync", `${prelude}\n${decl.replace("const SCENARIOS =", "const __inline =")};\nreturn { scenarios: __inline, w, seedOldSchema };`)(fs, path, DatabaseSync);
}

const { scenarios: inline, w, seedOldSchema } = await findScenario();
const scenarios = [...inline, ...(await loadScenarioFiles({ w, seedOldSchema }))];
const scn = scenarios.find((s) => s.name === name);
if (!scn) { console.error(`unknown scenario ${name}; have: ${scenarios.map((s) => s.name).join(", ")}`); process.exit(2); }
const root = path.join(out, side);
fs.mkdirSync(path.join(root, "home", ".9router"), { recursive: true });
scn.setup?.(path.join(root, "home", ".9router"));
const env = {
  PATH: process.env.PATH, HOME: path.join(root, "home"), TMPDIR: root, TZ: "UTC",
  DATA_DIR: path.join(root, "home", ".9router"),
  HEADROOM_URL: "http://fake-headroom:8787", CLOUD_URL: "https://fake.cloud.example", A3_FAKE_NOW: "1796915000000",
  A3_DEBUG_CLOCK: process.env.A3_DEBUG_CLOCK || "0",
};
const config = { ops: scn.ops, trace: path.join(root, "trace.jsonl"), results: path.join(root, "results.jsonl") };
let r;
if (side === "rust") {
  const cfg = path.join(root, "probe-config.json");
  fs.writeFileSync(cfg, JSON.stringify(config));
  r = spawnSync(process.env.NR_DB_PROBE || path.join(repo, "rust/nr-db/target/debug/examples/probe"), [cfg], { cwd: repo, env, encoding: "utf8" });
} else {
  r = spawnSync(process.execPath, ["--disable-warning=MODULE_TYPELESS_PACKAGE_JSON", "--import", path.join(testkit, "a3-loader-register.mjs"), path.join(testkit, "a3-node-probe.mjs"), JSON.stringify(config)], { cwd: repo, env, encoding: "utf8" });
}
console.log(`${side} probe exit ${r.status}  sandbox ${out}`);
// `--stderr-all`: the whole stderr (every clock read with its call site when A3_DEBUG_CLOCK=1).
if (r.stderr.trim()) console.log("--- stderr\n" + (argv.includes("--stderr-all") ? r.stderr : cut(r.stderr, 1500)));
if (r.status !== 0) process.exit(1);
const lines = fs.readFileSync(config.results, "utf8").trim().split("\n").map((l) => JSON.parse(l));
const kinds = { v: 0, null: 0, e: 0 };
for (const l of lines) {
  const o = l.out;
  let text;
  if (o === null) { kinds.null++; text = "undefined/null"; }
  else if (o.e) { kinds.e++; text = `ERR ${cut(JSON.stringify(o.e), full ? 4000 : 200)}`; }
  else { kinds.v++; text = cut(JSON.stringify(o.v), full ? 4000 : 200); }
  console.log(`${String(l.i).padStart(3)} ${l.call.padEnd(28)} ${text}`);
}
console.log(`-- ${lines.length} ops: ${kinds.v} values, ${kinds.null} undefined, ${kinds.e} errors`);
console.log(`trace: ${fs.readFileSync(config.trace, "utf8").split("\n").filter(Boolean).length} lines`);
