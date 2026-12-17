// Generates the executor map of `open-sse/executors/index.js` (ADR-042, ADR-019: generated and
// explicit, never copied by hand) as one raw-string table for `rust/nr-executors`:
//   node --import ./rust/testkit/alias-loader.mjs rust/tools/generate-executor-registry.mjs [out.rs]
// The map is a module-private object literal of `key: new ClassName(...)` lines, so it is read
// from the source text; `rust/testkit/f2-exec-diff.mjs` proves the table against the LIVE module
// (`getExecutor(id).constructor.name`, `hasSpecializedExecutor(id)` for every key and every
// provider id). The output is deterministic: run it twice and compare before replacing the file.
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const source = readFileSync(path.join(repo, "open-sse/executors/index.js"), "utf8");
const body = source.slice(source.indexOf("const executors = {"), source.indexOf("};", source.indexOf("const executors = {")));
const entries = [];
const lineRe = /^\s*(?:"([^"]+)"|'([^']+)'|([A-Za-z_$][\w$]*))\s*:\s*new\s+([A-Za-z_$][\w$]*)\s*\(/;
for (const line of body.split("\n")) {
  const match = lineRe.exec(line);
  if (!match) continue;
  entries.push([match[1] ?? match[2] ?? match[3], match[4]]);
}
if (entries.length < 40) throw new Error(`generate-executor-registry: read ${entries.length} entries; the map of index.js changed shape`);
const table = {};
for (const [key, className] of entries) {
  if (key in table) throw new Error(`generate-executor-registry: duplicate key ${key}`);
  table[key] = className;
}
const json = JSON.stringify(table);
const hashes = "#".repeat(1 + Math.max(0, ...(json.match(/"+/g) || [""]).map((run) => run.length)));
const out = `//! The executor map of \`open-sse/executors/index.js\` (\`const executors = {...}\`), dumped by
//! \`rust/tools/generate-executor-registry.mjs\` (ADR-042, ADR-019). Read it through
//! \`special_executors()\`; never hand-copy a value. \`rust/testkit/f2-exec-diff.mjs\` proves the table
//! against the live module for every key and every provider id.

pub const EXECUTORS: &str = r${hashes}"${json}"${hashes};
`;
const target = process.argv[2] ?? path.join(repo, "rust/nr-executors/src/registry/data.rs");
writeFileSync(target, out);
console.log(`generate-executor-registry: ${entries.length} keys → ${path.relative(process.cwd(), target)}`);
