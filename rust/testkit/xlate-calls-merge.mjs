// Merge the worker files of xlate-capture.mjs into what the port's proofs read:
//   rust/testkit/inputs/<crate>.jsonl   {"fn", "args"} per translator file, deduplicated, at most 60
//                                       per function: the inputs of `rust-anything record`
//   rust/testkit/calls/<crate>.jsonl    {"fn", "args", "after", "result"}: the ORIGINAL's answer to
//                                       every kept call (after = the arguments once the call
//                                       returned): the corpus of a hand harness (ADR-037)
// The hub open-sse/translator/index.js is nr-translator-index. A row whose arguments hold a
// function, a stream or an error marker is left out (nothing can replay it) and counted.
//   node rust/testkit/xlate-calls-merge.mjs <out-dir>
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const repo = new URL("../../", import.meta.url).pathname;
const out = process.argv[2];
const CAP = 60;
const UNRECORDABLE = /"\$(function|stream|error|depth)"/;
const HUB = "open-sse/translator/index.js";
const jsFiles = (dir) => readdirSync(dir).filter((name) => name.endsWith(".js")).sort();
const callFiles = readdirSync(out).filter((name) => name.startsWith("calls-") && name.endsWith(".jsonl")).sort();
const rows = [];
for (const name of callFiles) {
  for (const line of readFileSync(join(out, name), "utf8").split("\n")) {
    if (line.trim()) rows.push(JSON.parse(line));
  }
}
if (!rows.length) {
  console.error("no worker rows: the capture wrote nothing");
  process.exit(1);
}

const byFile = new Map();
for (const row of rows) {
  if (!byFile.has(row.file)) byFile.set(row.file, new Map());
  const functions = byFile.get(row.file);
  if (!functions.has(row.fn)) functions.set(row.fn, []);
  functions.get(row.fn).push(row);
}

const files = [HUB,
  ...jsFiles(join(repo, "open-sse/translator/request")).map((f) => `open-sse/translator/request/${f}`),
  ...jsFiles(join(repo, "open-sse/translator/response")).map((f) => `open-sse/translator/response/${f}`)];
const crateOf = (file) => `nr-${file.replace("open-sse/", "").replace("translator/", "").replace(/\//g, "-").replace(/\.js$/, "")}`;
const zero = [];
let inputs = 0;
let corpus = 0;
mkdirSync(join(repo, "rust", "testkit", "calls"), { recursive: true });
for (const file of files) {
  const functions = byFile.get(file);
  const crate = crateOf(file);
  if (!functions) {
    zero.push(file);
    continue;
  }
  const inputLines = [];
  const callLines = [];
  for (const [fn, calls] of functions) {
    const unique = new Map();
    let dropped = 0;
    for (const call of calls) {
      const text = JSON.stringify(call.args);
      if (UNRECORDABLE.test(text)) {
        dropped += 1;
        continue;
      }
      if (!unique.has(text) && unique.size < CAP) unique.set(text, call);
    }
    for (const call of unique.values()) {
      inputLines.push(JSON.stringify({ fn, args: call.args }));
      callLines.push(JSON.stringify({ fn, args: call.args, after: call.after, result: call.result }));
    }
    console.log(`${file} ${fn}: ${calls.length} captured, ${unique.size} kept, ${dropped} dropped`);
  }
  if (file !== HUB) {
    writeFileSync(join(repo, "rust", "testkit", "inputs", `${crate}.jsonl`), inputLines.length ? `${inputLines.join("\n")}\n` : "");
    inputs += inputLines.length;
  }
  writeFileSync(join(repo, "rust", "testkit", "calls", `${crate}.jsonl`), callLines.length ? `${callLines.join("\n")}\n` : "");
  corpus += callLines.length;
}
console.log(`inputs: ${inputs} rows into rust/testkit/inputs; corpus: ${corpus} rows into rust/testkit/calls`);
console.log(`ZERO-CALL FILES (hand inputs needed): ${zero.length ? zero.join(", ") : "none"}`);
