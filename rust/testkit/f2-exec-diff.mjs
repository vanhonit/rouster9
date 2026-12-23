#!/usr/bin/env node
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { dirname, join, resolve } from "node:path";

const repo = resolve(dirname(new URL(import.meta.url).pathname), "../..");
const heavy = join(repo, "rust/testkit/heavy.sh");
// A worker's private copy of the crate, and a comparison of the answer half alone (what was read,
// logged, waited for and returned) while the request half of an executor is still a stub.
const manifest = process.env.F2_MANIFEST || "rust/nr-executors/Cargo.toml";
const answerOnly = process.env.F2_ANSWER_ONLY === "1";
const scratch = join(process.env.HERMES_SCRATCH_DIR || join(process.env.HOME, ".hermes/cache/scratch"));
const arg = process.argv[2];
const selftest = arg === "--selftest";
const modeArg = arg === "methods" ? "methods" : "scenario";
const explicitScenario = arg && arg !== "--selftest" && arg !== "methods";
const scenarioDir = join(repo, "rust/testkit/f2-scenarios");
const input = modeArg === "methods"
  ? join(repo, "rust/testkit/f2-calls/base-pure.json")
  : join(scenarioDir, `${explicitScenario ? arg : "smoke-ok"}.json`);

function scenarioFiles() {
  return readdirSync(scenarioDir)
    .filter((name) => name.endsWith(".json"))
    .sort()
    .map((name) => join(scenarioDir, name));
} 

function scenarioName(path) {
  return readFileSync(path, "utf8") && JSON.parse(readFileSync(path, "utf8")).name;
} 

function runScenario(path, runDir) {
  const name = scenarioName(path);
  const nodeOut = join(runDir, `${name}-node.jsonl`);
  const rustOut = join(runDir, `${name}-rust.jsonl`);
  runNode("scenario", path, nodeOut);
  const rust = spawnSync("bash", rustArgs("scenario", path, rustOut), { cwd: repo, encoding: "utf8", timeout: 240000 });
  if (rust.status !== 0) {
    return { name, rows: lines(nodeOut).rows.length, error: (rust.stderr || "").trim() || `Rust probe exited ${rust.status}` };
  }
  const difference = firstDifference(nodeOut, rustOut);
  return { name, rows: lines(nodeOut).rows.length, difference };
} 

function fail(message) {
  console.error(`F2 harness error: ${message}`);
  process.exitCode = 2;
}

function run(command, args, label) {
  const result = spawnSync(command, args, { cwd: repo, encoding: "utf8", timeout: 240000 });
  if (result.error) throw new Error(`${label}: ${result.error.message}`);
  if (result.status !== 0) {
    throw new Error(`${label} exited ${result.status}: ${(result.stderr || "").trim()}`);
  }
}

function lines(path) {
  const text = readFileSync(path, "utf8");
  if (!text) throw new Error(`empty output: ${path}`);
  if (!text.endsWith("\n")) throw new Error(`JSONL output lacks final newline: ${path}`);
  const rows = text.split("\n").slice(0, -1);
  if (rows.length === 0) throw new Error(`zero output rows: ${path}`);
  for (const [index, row] of rows.entries()) {
    if (!row) throw new Error(`empty JSONL row ${index + 1}: ${path}`);
    try { JSON.parse(row); } catch (error) {
      throw new Error(`invalid JSONL row ${index + 1} in ${path}: ${error.message}`);
    }
  }
  return { text, rows };
}

function answerRows(rows) {
  if (!answerOnly) return rows;
  return rows.map((row) => JSON.parse(row))
    .filter((row) => row.ev !== "fetch" && !(row.ev === "dbg" && /( → https|^execute start)/.test(row.msg)))
    .map((row) => JSON.stringify(row.ok ? { ...row, url: 0, headers: 0, transformedBody: 0 } : row));
}

// A session id the original generates (`randomUUID() + Date.now()`) is random: number the ids of
// each side by first appearance. Which calls share one is proved by session-store-diff.mjs.
function numberedRows(path) {
  const seen = new Map();
  return answerRows(lines(path).rows).map((row) => row.replace(
    /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\d{13}/g,
    (id) => seen.get(id) ?? (seen.set(id, `gen#${seen.size + 1}`), seen.get(id)),
  ));
}

function firstDifference(leftPath, rightPath) {
  const left = numberedRows(leftPath);
  const right = numberedRows(rightPath);
  const count = Math.max(left.length, right.length);
  for (let index = 0; index < count; index++) {
    if (left[index] !== right[index]) {
      return { index, node: left[index] ?? "<missing>", rust: right[index] ?? "<missing>" };
    }
  }
  return null;
}

function nodeArgs(mode, input, output) {
  return [heavy, "--", "node", "--import", "./rust/testkit/f2-loader-register.mjs", "--import", "./rust/testkit/crypto-global-register.mjs", "rust/testkit/f2-node-probe.mjs", mode, input, output];
}

function rustArgs(mode, input, output) {
  const probeArgs = mode === "methods" ? [mode, input, output] : [input, output];
  return ["rust/testkit/heavy.sh", "--", "cargo", "run", "--quiet", "--manifest-path", manifest, "--example", "f2_exec_probe", "--", ...probeArgs];
}

function runNode(mode, input, output) {
  run("bash", nodeArgs(mode, input, output), "Node original");
}

function runRust(mode, input, output) {
  run("bash", rustArgs(mode, input, output), "Rust probe");
}

function assertNodeDeterministic(mode, input, first, second, runDir) {
  runNode(mode, input, first);
  runNode(mode, input, second);
  if (lines(first).text !== lines(second).text) throw new Error(`Node ${mode} corpus is not deterministic`);
  const mutated = join(runDir, `${mode}-mutated.jsonl`);
  const original = lines(first).text;
  // Keep the mutation valid JSONL; method rows have an id while scenario rows begin with an event.
  const changed = original
    .replace("\"id\":\"", "\"id\":\"mutated-")
    .replace("\"ev\":\"", "\"ev\":\"mutated-")
    .replace("\"ok\":true", "\"ok\":false");
  if (changed === original) throw new Error(`${mode} selftest could not find a JSON byte to mutate`);
  writeFileSync(mutated, changed);
  if (!firstDifference(first, mutated)) throw new Error(`${mode} selftest mutation was not detected`);
}

function main() {
  if (modeArg !== "scenario" && modeArg !== "methods") throw new Error(`unknown mode ${modeArg}`);
  const runDir = join(scratch, `f2-diff-${Date.now()}-${process.pid}`);
  mkdirSync(runDir, { recursive: true });
  if (selftest) {
    assertNodeDeterministic("methods", join(repo, "rust/testkit/f2-calls/base-pure.json"), join(runDir, "methods.jsonl"), join(runDir, "methods-2.jsonl"), runDir);
    const methodsRust = spawnSync("bash", rustArgs("methods", join(repo, "rust/testkit/f2-calls/base-pure.json"), join(runDir, "methods-rust.jsonl")), { cwd: repo, encoding: "utf8", timeout: 240000 });
    if (methodsRust.status !== 0) throw new Error(`Rust methods probe failed: ${(methodsRust.stderr || "").trim()}`);
    if (firstDifference(join(runDir, "methods.jsonl"), join(runDir, "methods-rust.jsonl"))) {
      throw new Error("Rust methods probe differs from Node corpus");
    }
    assertNodeDeterministic("scenario", join(scenarioDir, "smoke-ok.json"), join(runDir, "scenario.jsonl"), join(runDir, "scenario-2.jsonl"), runDir);
    assertNodeDeterministic("scenario", join(scenarioDir, "retry-502-then-200.json"), join(runDir, "retry.jsonl"), join(runDir, "retry-2.jsonl"), runDir);
    const unknown = join(runDir, "unknown.json");
    writeFileSync(unknown, JSON.stringify({ name: "unknown" }));
    const bad = spawnSync("bash", rustArgs("scenario", unknown, join(runDir, "unknown.jsonl")), { cwd: repo, encoding: "utf8", timeout: 240000 });
    if (bad.status === 0) throw new Error("unknown scenario incorrectly succeeded");
    console.log("SELFTEST PASS");
    return;
  }
  if (modeArg === "scenario" && !explicitScenario) {
    const files = scenarioFiles();
    let passed = 0;
    for (const file of files) {
      const result = runScenario(file, runDir);
      if (!result.difference && !result.error) {
        passed++;
        console.log(`PASS ${result.name} (${result.rows} rows)`);
      } else {
        const detail = result.error
          ? `Rust: ${result.error.includes("unsupported scenario") ? "unknown-to-Rust scenario: " : ""}${result.error}`
          : `Node: ${result.difference.node} | Rust: ${result.difference.rust}`;
        const row = result.difference ? result.difference.index + 1 : "probe";
        console.log(`RED ${result.name} row ${row}: ${detail}`);
      }
    }
    console.log(`F2 SCENARIOS ${passed}/${files.length} PASS`);
    if (passed !== files.length) process.exitCode = 1;
    return;
  }
  const nodeOut = join(runDir, "node.jsonl");
  const rustOut = join(runDir, "rust.jsonl");
  runNode(modeArg, input, nodeOut);
  const rust = spawnSync("bash", rustArgs(modeArg, input, rustOut), { cwd: repo, encoding: "utf8", timeout: 240000 });
  if (rust.status !== 0) {
    throw new Error(`Rust probe exited ${rust.status}: ${(rust.stderr || "").trim()}`);
  }
  const difference = firstDifference(nodeOut, rustOut);
  if (!difference) {
    console.log(`F2 ${modeArg.toUpperCase()} PASS`);
    console.log(`all ${lines(nodeOut).rows.length} rows match`);
    return;
  }
  console.log(`F2 ${modeArg.toUpperCase()} RED baseline`);
  console.log(`first difference: row ${difference.index + 1}`);
  console.log(`Node: ${difference.node}`);
  console.log(`Rust: ${difference.rust}`);
  process.exitCode = 1;
}

try { main(); } catch (error) { fail(error.message); }
