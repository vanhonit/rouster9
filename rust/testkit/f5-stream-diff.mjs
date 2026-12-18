#!/usr/bin/env node
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { join, resolve } from "node:path";

const repo = resolve(new URL("../..", import.meta.url).pathname);
const dir = join(repo, "rust/testkit/f5-scenarios");
const scratch = process.env.HERMES_SCRATCH_DIR;
if (!scratch) throw new Error("HERMES_SCRATCH_DIR is required");
mkdirSync(scratch, { recursive: true });
const run = mkdtempSync(join(scratch, "f5-run-"));
const files = () => readdirSync(dir).filter((x) => x.endsWith(".json")).sort();
const node = (input, out) => spawnSync("bash", [join(repo, "rust/testkit/heavy.sh"), "--", "node", "--import", "./rust/testkit/f3-loader-register.mjs", "--import", "./rust/testkit/crypto-global-register.mjs", "rust/testkit/f5-node-probe.mjs", input, out], { cwd: repo, encoding: "utf8" });
const rust = (input, out) => spawnSync("bash", [join(repo, "rust/testkit/heavy.sh"), "--", "cargo", "run", "--quiet", "--manifest-path", "rust/nr-chat-core/Cargo.toml", "--example", "f5_stream_probe", "--", input, out], { cwd: repo, encoding: "utf8" });
const rows = (path) => {
  const text = readFileSync(path, "utf8");
  if (!text.trim()) throw new Error(`empty trace: ${path}`);
  return text.trim().split("\n");
};
const checked = (result, label) => {
  if (result.error || result.status !== 0) {
    throw new Error(`${label} failed (status ${result.status}): ${result.error || result.stderr || result.stdout}`);
  }
};
const sameNotPorted = (a, b) => a.length === 1 && b.length === 1 && a[0].includes("NOT_PORTED") && a[0] === b[0];

function main() {
  const list = files();
  const seen = new Map();
  for (const file of list) {
    const scenario = JSON.parse(readFileSync(join(dir, file), "utf8"));
    if (scenario.name !== file.slice(0, -5)) throw new Error(`name does not match filename: ${file}`);
    const { name, ...content } = scenario;
    const signature = JSON.stringify(content);
    if (seen.has(signature)) throw new Error(`duplicate scenario content: ${seen.get(signature)} and ${file}`);
    seen.set(signature, file);
  }
  if (list.length !== 8) throw new Error(`expected 8 scenarios, found ${list.length}`);
  if (process.argv.includes("--selftest")) {
    for (const file of list) {
      const input = join(dir, file);
      const a = join(run, `${file}.a`);
      const b = join(run, `${file}.b`);
      checked(node(input, a), `Node probe A ${file}`);
      checked(node(input, b), `Node probe B ${file}`);
      if (readFileSync(a, "utf8") !== readFileSync(b, "utf8")) throw new Error(`non-deterministic ${file}`);
      const mutated = JSON.parse(readFileSync(input, "utf8"));
      mutated.chunks[0] = typeof mutated.chunks[0] === "string" ? `${mutated.chunks[0]} ` : [0];
      const mutatedPath = join(run, `${file}.mutated.json`);
      writeFileSync(mutatedPath, JSON.stringify(mutated));
      const c = join(run, `${file}.c`);
      checked(node(mutatedPath, c), `Node mutated probe ${file}`);
      if (readFileSync(a, "utf8") === readFileSync(c, "utf8")) throw new Error(`mutation not detected: ${file}`);
    }
    console.log("SELFTEST PASS");
    return;
  }
  let pass = 0;
  for (const file of list) {
    const scenario = JSON.parse(readFileSync(join(dir, file), "utf8"));
    const a = join(run, `${scenario.name}.node`);
    const b = join(run, `${scenario.name}.rust`);
    checked(node(join(dir, file), a), `Node probe ${file}`);
    checked(rust(join(dir, file), b), `Rust probe ${file}`);
    const nr = rows(a);
    const rr = rows(b);
    const k = nr.findIndex((row, index) => row !== rr[index]);
    if (k < 0 && nr.length === rr.length && !sameNotPorted(nr, rr)) {
      pass += 1;
      console.log(`PASS ${scenario.name} (${nr.length} rows)`);
    } else {
      const index = k < 0 ? Math.min(nr.length, rr.length) : k;
      console.log(`RED ${scenario.name} row ${index + 1}: Node: ${nr[index] || "<missing>"} | Rust: ${rr[index] || "<missing>"}`);
    }
  }
  console.log(`F5 SCENARIOS ${pass}/${list.length} PASS`);
  if (pass === list.length) console.log("F5 PASS");
  else { console.log("F5 RED baseline"); process.exitCode = 1; }
}
main();
