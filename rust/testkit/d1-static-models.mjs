// D1 differential harness: the ORIGINAL static fallback of buildModelsList(['llm'])
// (route.js 460-475: zero connections) vs the Rust port (rust/nr-catalog examples/d1_static.rs).
//
// Usage (from rust/testkit): node --import ./d1-loader-register.mjs d1-static-models.mjs
// a3-loader-register.mjs is NOT enough: it lacks the `@/models` directory-import hook.
// Output: byte-compare verdict, model counts, first differing entries.
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

if (!process.execArgv.some((arg) => arg.includes("d1-loader-register"))) {
  console.error("Usage (from rust/testkit): node --import ./d1-loader-register.mjs d1-static-models.mjs");
  process.exit(2);
}

const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const scratchRoot = "/Users/honnguyen/.hermes/cache/scratch";
mkdirSync(scratchRoot, { recursive: true });
const realHome = process.env.HOME;
const scratch = mkdtempSync(path.join(scratchRoot, "d1-static-"));

// Isolated environment BEFORE the app modules load: no real credentials or data dir.
process.env.HOME = scratch;
process.env.DATA_DIR = path.join(scratch, "data");
mkdirSync(process.env.DATA_DIR, { recursive: true });
// The a3-loader instruments the DB driver with a trace sink; give it a scratch file.
process.env.A3_TRACE = path.join(scratch, "db-trace.jsonl");

const load = (rel) => import(pathToFileURL(path.join(repo, rel)).href);

const originalFile = path.join(scratch, "original.json");
const rustFile = path.join(scratch, "rust.json");

// (a+c) fresh empty DB: getAdapter() opens it and runs the real migrations; no
// connection rows are created, so getProviderConnections() returns [].
await (await load("src/lib/db/driver.js")).getAdapter();

// (b+d) same @/ module pattern as a3-diff.mjs (via the alias loader hooks).
const route = await load("src/app/api/v1/models/route.js");
const list = await route.buildModelsList(["llm"], { skipDynamicFetch: true });
writeFileSync(originalFile, JSON.stringify({ object: "list", data: list }));

// (e) Rust probe emits the static-fallback response JSON.
const cargo = process.env.CARGO || "cargo";
const run = spawnSync(
  cargo,
  [
    "run",
    "--quiet",
    "--manifest-path",
    path.join(repo, "rust/nr-catalog/Cargo.toml"),
    "--example",
    "d1_static",
    "--",
    rustFile,
  ],
  // The Rust toolchain needs the real HOME (rustup); the probe reads no app data.
  { encoding: "utf8", env: { ...process.env, HOME: realHome } },
);
if (run.status !== 0) {
  console.error(`rust probe failed:\n${run.stdout}\n${run.stderr}`);
  process.exit(1);
}

const originalRaw = readFileSync(originalFile, "utf8");
const rustRaw = readFileSync(rustFile, "utf8");
const original = JSON.parse(originalRaw);
const rust = JSON.parse(rustRaw);

const verdict = { byte_compare: "differ", parse_round_trip: "differ", model_diffs: [] };
if (originalRaw === rustRaw) {
  verdict.byte_compare = "exact";
  verdict.parse_round_trip = "exact";
} else {
  const od = JSON.stringify(original.data);
  const rd = JSON.stringify(rust.data);
  const sameObjects = od === rd;
  const sameKeyOrder =
    original.data.length === rust.data.length &&
    original.data.every(
      (m, i) =>
        rust.data[i] &&
        JSON.stringify(Object.keys(m)) === JSON.stringify(Object.keys(rust.data[i])),
    );
  verdict.parse_round_trip = sameObjects ? (sameKeyOrder ? "equal-with-key-order" : "equal-key-order-differs") : "differ";
  const n = Math.max(original.data.length, rust.data.length);
  for (let i = 0; i < n && verdict.model_diffs.length < 10; i += 1) {
    const a = original.data[i];
    const b = rust.data[i];
    if (JSON.stringify(a) !== JSON.stringify(b)) {
      verdict.model_diffs.push({ index: i, original: a, rust: b });
    }
  }
}

console.log(
  JSON.stringify(
    {
      scratch,
      byte_compare: verdict.byte_compare,
      parse_round_trip: verdict.parse_round_trip,
      original_count: original.data.length,
      rust_count: rust.data.length,
      original_object: original.object,
      rust_object: rust.object,
      model_diffs: verdict.model_diffs,
    },
    null,
    2,
  ),
);
process.exit(verdict.byte_compare === "exact" || verdict.parse_round_trip === "equal-with-key-order" ? 0 : 1);
