#!/usr/bin/env node
// A2 differential harness (ADR-024): runs the ORIGINAL modules (a2-node-probe.mjs) and the Rust
// crate (rust/nr-paths/examples/probe.rs) side by side, one fresh sandbox per side and scenario,
// and compares results, stderr, the files left behind and their modes.
//
// ADR-015: ids, hashes of ids and secrets are compared in memory only. The report says
// equal / differs / random (shape ok), never a value.
//
// Usage: node rust/testkit/a2-diff.mjs [--selftest] [--keep] [--only <scenario>]
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const crate = path.join(repo, "rust/nr-paths");
const scratch = "/Users/honnguyen/.hermes/cache/scratch/a2-diff";
const args = process.argv.slice(2);
const selftest = args.includes("--selftest");
const keep = args.includes("--keep");
const only = args.includes("--only") ? args[args.indexOf("--only") + 1] : null;

// ---- ops (indexes matter: ID_OPS are never printed) --------------------------------------
const OPS = [
  { op: "init" }, { op: "paths" }, { op: "ensureDirs" },
  { op: "consistent" }, { op: "consistent", salt: "" }, { op: "consistent", salt: "x" },
  { op: "consistent", salt: "9r-cli-auth" }, { op: "raw" }, { op: "machine" },
  { op: "osse" }, { op: "osse", salt: "" }, { op: "osse", salt: "x" }, { op: "isBrowser" },
];
const CLI_AUTH_OP = 6;
const ID_OPS = new Set([3, 4, 5, 6, 7, 8, 9, 10, 11]);
const SECRET_FILES = new Set(["machine-id", "auth/cli-secret"]);

// ---- scenarios ----------------------------------------------------------------------------
const FAKE_ID = "  fake-raw-id-0001\n";
const FAKE_SECRET = "ab".repeat(32);
const w = (root, rel, data, mode = 0o644) => {
  const f = path.join(root, rel);
  fs.mkdirSync(path.dirname(f), { recursive: true });
  fs.writeFileSync(f, data, { mode });
};
const SCENARIOS = [
  { name: "unset", env: () => ({}) },
  { name: "empty", env: () => ({ DATA_DIR: "" }) },
  { name: "home-empty", env: () => ({ DATA_DIR: "", HOME: "" }) },
  { name: "relative", env: () => ({ DATA_DIR: "./rel/../data" }) },
  { name: "nested-new", env: (r) => ({ DATA_DIR: path.join(r, "a/b/c") }) },
  { name: "existing", setup: (r) => fs.mkdirSync(path.join(r, "data")), env: (r) => ({ DATA_DIR: path.join(r, "data") }) },
  { name: "trailing-slash", env: (r) => ({ DATA_DIR: path.join(r, "data") + "//" }) },
  { name: "is-a-file", setup: (r) => w(r, "datafile", "x"), env: (r) => ({ DATA_DIR: path.join(r, "datafile") }) },
  { name: "under-a-file", setup: (r) => w(r, "datafile", "x"), env: (r) => ({ DATA_DIR: path.join(r, "datafile/sub") }) },
  { name: "unwritable-parent", setup: (r) => { fs.mkdirSync(path.join(r, "ro")); fs.chmodSync(path.join(r, "ro"), 0o500); },
    env: (r) => ({ DATA_DIR: path.join(r, "ro/data") }) },
  { name: "seeded-id", setup: (r) => w(r, "data/machine-id", FAKE_ID), env: (r) => ({ DATA_DIR: path.join(r, "data") }) },
  { name: "seeded-id-blank", setup: (r) => w(r, "data/machine-id", "   \n"), env: (r) => ({ DATA_DIR: path.join(r, "data") }) },
  { name: "seeded-secret", secretSeeded: true,
    setup: (r) => { w(r, "data/machine-id", FAKE_ID); w(r, "data/auth/cli-secret", FAKE_SECRET + "\n", 0o600); },
    env: (r) => ({ DATA_DIR: path.join(r, "data") }) },
  { name: "seeded-secret-blank",
    setup: (r) => { w(r, "data/machine-id", FAKE_ID); w(r, "data/auth/cli-secret", " \n"); },
    env: (r) => ({ DATA_DIR: path.join(r, "data") }) },
  { name: "env-salt", setup: (r) => w(r, "data/machine-id", FAKE_ID),
    env: (r) => ({ DATA_DIR: path.join(r, "data"), MACHINE_ID_SALT: "fake-env-salt" }) },
  { name: "readonly-datadir", setup: (r) => { fs.mkdirSync(path.join(r, "data")); fs.chmodSync(path.join(r, "data"), 0o500); },
    env: (r) => ({ DATA_DIR: path.join(r, "data") }) },
];

// ---- running one side ---------------------------------------------------------------------
// `--disable-warning`: Node warns that the repo's package.json has no "type" when it loads the
// ESM sources directly; the bundled app never prints it, so it is harness noise, not behaviour.
const nodeProbe = (ops) => [process.execPath, ["--disable-warning=MODULE_TYPELESS_PACKAGE_JSON",
  "--import", path.join(testkit, "alias-loader.mjs"),
  path.join(testkit, "a2-node-probe.mjs"), JSON.stringify(ops)]];
const rustBin = path.join(crate, "target/debug/examples/probe");
const rustProbe = (ops) => [rustBin, [JSON.stringify(ops)]];

function runSide(scn, root, probe) {
  fs.mkdirSync(path.join(root, "home"), { recursive: true });
  scn.setup?.(root);
  // A clean environment: nothing of this shell's DATA_DIR / MACHINE_ID_SALT leaks in.
  const env = { PATH: process.env.PATH, HOME: path.join(root, "home"), TMPDIR: root, ...scn.env(root) };
  const [cmd, argv] = probe(OPS);
  const r = spawnSync(cmd, argv, { cwd: root, env, encoding: "utf8", timeout: 60_000 });
  let parsed = null;
  try { parsed = JSON.parse(r.stdout); } catch { /* reported below */ }
  return { status: r.status, signal: r.signal, stdout: r.stdout, stderr: r.stderr ?? "", parsed, tree: walk(root) };
}

function walk(root) {
  const out = new Map();
  const visit = (dir) => {
    for (const name of fs.readdirSync(dir).sort()) {
      const full = path.join(dir, name);
      const rel = path.relative(root, full);
      const st = fs.lstatSync(full);
      const type = st.isDirectory() ? "d" : st.isFile() ? "f" : st.isSymbolicLink() ? "l" : "?";
      const entry = { type, mode: (st.mode & 0o777).toString(8) };
      if (type === "f") entry.content = fs.readFileSync(full, "utf8");
      out.set(rel, entry);
      if (type === "d") { try { visit(full); } catch (e) { entry.unreadable = e.code; } }
    }
  };
  visit(root);
  return out;
}

function unlock(dir) {
  if (!fs.existsSync(dir)) return;
  const st = fs.lstatSync(dir);
  if (!st.isDirectory()) return;
  fs.chmodSync(dir, 0o700);
  for (const name of fs.readdirSync(dir)) unlock(path.join(dir, name));
}

// ---- comparing ----------------------------------------------------------------------------
const rootless = (v, root) =>
  typeof v === "string" ? v.split(root).join("<ROOT>")
    : Array.isArray(v) ? v.map((x) => rootless(x, root))
      : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, rootless(x, root)]))
        : v;
const shape = (v) => (typeof v === "string" ? `${v.length} chars${/^[0-9a-f]+$/.test(v) ? " hex" : ""}` : typeof v);

function compare(scn, a, b, rootA, rootB) {
  const checks = {};
  const randomCli = !scn.secretSeeded;

  checks.exit = a.status === b.status && a.signal === b.signal
    ? "PASS" : `FAIL exit ${a.status}/${a.signal} vs ${b.status}/${b.signal}`;

  // Guard: once init succeeded, every op of the original must succeed except ensureDirs
  // (it may fail on purpose). Two sides failing the same way would otherwise "match".
  const orig = a.parsed?.results ?? [];
  const broken = orig[0] && "ok" in orig[0]
    ? orig.map((r, i) => ("err" in r && i !== 2 ? `#${i} ${OPS[i].op} ${r.err.name}` : null)).filter(Boolean)
    : [];
  if (broken.length) checks.exit = `FAIL original errored (harness broken?): ${broken.join(", ")}`;

  if (!a.parsed || !b.parsed) {
    checks.results = `FAIL unparsable stdout (${a.parsed ? "ok" : "node"} / ${b.parsed ? "ok" : "rust"})`;
  } else {
    const ra = rootless(a.parsed.results, rootA);
    const rb = rootless(b.parsed.results, rootB);
    const problems = [];
    const randoms = [];
    if (ra.length !== rb.length) problems.push(`${ra.length} vs ${rb.length} results`);
    for (let i = 0; i < Math.min(ra.length, rb.length); i++) {
      const [x, y] = [ra[i], rb[i]];
      const label = `#${i} ${OPS[i].op}${"salt" in OPS[i] ? `(${JSON.stringify(OPS[i].salt)})` : ""}`;
      if (ID_OPS.has(i) && "ok" in x && "ok" in y) {
        if (x.ok === y.ok) continue;
        if (i === CLI_AUTH_OP && randomCli && shape(x.ok) === shape(y.ok)) { randoms.push(label); continue; }
        problems.push(`${label}: differs (${shape(x.ok)} vs ${shape(y.ok)})`);
      } else if (JSON.stringify(x) !== JSON.stringify(y)) {
        problems.push(`${label}: ${JSON.stringify(x)} vs ${JSON.stringify(y)}`);
      }
    }
    checks.results = problems.length ? `FAIL ${problems.join("; ")}`
      : randoms.length ? `PASS (random (shape ok): ${randoms.join(", ")})` : "PASS";
  }

  const ea = rootless(a.stderr, rootA).trimEnd();
  const eb = rootless(b.stderr, rootB).trimEnd();
  checks.stderr = ea === eb ? "PASS" : `FAIL ${JSON.stringify(ea.slice(0, 160))} vs ${JSON.stringify(eb.slice(0, 160))}`;

  const problems = [];
  const randoms = [];
  for (const rel of new Set([...a.tree.keys(), ...b.tree.keys()])) {
    const [x, y] = [a.tree.get(rel), b.tree.get(rel)];
    if (!x || !y) { problems.push(`${rel}: only in ${x ? "node" : "rust"}`); continue; }
    if (x.type !== y.type || x.mode !== y.mode) { problems.push(`${rel}: ${x.type}${x.mode} vs ${y.type}${y.mode}`); continue; }
    if (x.content === y.content) continue;
    const base = [...SECRET_FILES].find((s) => rel.endsWith(s));
    if (base === "auth/cli-secret" && randomCli && /^[0-9a-f]{64}$/.test(x.content) && /^[0-9a-f]{64}$/.test(y.content)) {
      randoms.push(rel); continue;
    }
    problems.push(base ? `${rel}: content differs (${shape(x.content)} vs ${shape(y.content)})`
      : `${rel}: content ${JSON.stringify(rootless(x.content, rootA).slice(0, 60))} vs ${JSON.stringify(rootless(y.content, rootB).slice(0, 60))}`);
  }
  checks.tree = problems.length ? `FAIL ${problems.join("; ")}`
    : randoms.length ? `PASS (random (shape ok): ${randoms.join(", ")})` : "PASS";
  return checks;
}

// ---- main -----------------------------------------------------------------------------------
function runAll(label, probeB, corrupt = false) {
  const runRoot = path.join(scratch, `${Date.now()}-${process.pid}-${label}`);
  const rows = [];
  try {
    for (const scn of SCENARIOS.filter((s) => !only || s.name === only)) {
      const rootA = path.join(runRoot, scn.name, "node");
      const rootB = path.join(runRoot, scn.name, "rust");
      const a = runSide(scn, rootA, nodeProbe);
      const b = runSide(scn, rootB, probeB);
      if (corrupt && b.parsed?.results?.[1]?.ok) b.parsed.results[1].ok.DB_DIR += "-corrupted";
      rows.push({ scenario: scn.name, ...compare(scn, a, b, rootA, rootB) });
    }
  } finally {
    unlock(runRoot);
    if (!keep) fs.rmSync(runRoot, { recursive: true, force: true });
  }
  return rows;
}

function table(title, rows) {
  const cols = ["results", "stderr", "tree", "exit"];
  const lines = [`## ${title}`, "", `| scenario | ${cols.join(" | ")} |`, `|---|${cols.map(() => "---").join("|")}|`];
  for (const r of rows) lines.push(`| ${r.scenario} | ${cols.map((c) => r[c].replaceAll("|", "\\|")).join(" | ")} |`);
  const fails = rows.flatMap((r) => cols.filter((c) => r[c].startsWith("FAIL")));
  lines.push("", `${rows.length} scenarios, ${rows.length * cols.length - fails.length} checks PASS, ${fails.length} FAIL`);
  return { text: lines.join("\n"), fails: fails.length };
}

fs.mkdirSync(scratch, { recursive: true });
const out = ["# A2 differential report", "", "Generated by `node rust/testkit/a2-diff.mjs`. No id, hash or secret value is printed (ADR-015).", ""];
let failed = false;
if (selftest) {
  const same = table("Self-test: original vs original (must all PASS)", runAll("self", nodeProbe));
  const bad = table("Self-test: one corrupted result (must FAIL)", runAll("corrupt", nodeProbe, true).slice(0, 1));
  out.push(same.text, "", bad.text);
  failed = same.fails !== 0 || bad.fails === 0;
  out.push("", failed ? "SELFTEST FAILED" : "SELFTEST PASSED");
} else {
  const b = spawnSync("cargo", ["build", "--quiet", "--example", "probe"], { cwd: crate, encoding: "utf8" });
  if (b.status !== 0) { console.error(b.stderr); process.exit(2); }
  const real = table("Original vs Rust", runAll("real", rustProbe));
  out.push(real.text);
  failed = real.fails !== 0;
}
const report = out.join("\n") + "\n";
process.stdout.write(report);
if (!selftest && !only) fs.writeFileSync(path.join(testkit, "a2-diff-report.md"), report);
process.exit(failed ? 1 : 0);
