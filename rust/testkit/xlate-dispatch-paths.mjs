// Print the first differing JSON paths with both values for one route of the composition corpus.
// Usage (same preloads as xlate-dispatch-diff.mjs):
//   CALLS_FILE=rust/testkit/calls/<file>.jsonl node <preloads> rust/testkit/xlate-dispatch-paths.mjs <from:to> [max]
import { execFileSync } from "node:child_process";

const [pair, maxArg] = process.argv.slice(2);
const out = execFileSync(process.execPath, [
  ...process.execArgv,
  new URL("./xlate-dispatch-debug.mjs", import.meta.url).pathname,
  pair, "request", String(maxArg || 3),
], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
const rows = [];
let cur = {};
for (const line of out.split("\n")) {
  if (line.startsWith("ARGS")) cur = { args: line.slice(5) };
  if (line.startsWith("JS  ")) cur.js = JSON.parse(line.slice(5));
  if (line.startsWith("RUST")) { cur.rust = JSON.parse(line.slice(5)); rows.push(cur); }
}
const walk = (a, b, path, acc) => {
  if (acc.length >= 6 || JSON.stringify(a) === JSON.stringify(b)) return;
  if (a && b && typeof a === "object" && typeof b === "object" && Array.isArray(a) === Array.isArray(b)) {
    const keys = [...new Set([...Object.keys(a), ...Object.keys(b)])];
    if (!Array.isArray(a) && JSON.stringify(Object.keys(a)) !== JSON.stringify(Object.keys(b))) {
      acc.push(`${path} KEY ORDER js=${Object.keys(a).join(",")} rust=${Object.keys(b).join(",")}`);
    }
    for (const k of keys) walk(a[k], b[k], `${path}.${k}`, acc);
    return;
  }
  acc.push(`${path}\n    js   ${JSON.stringify(a)?.slice(0, 400)}\n    rust ${JSON.stringify(b)?.slice(0, 400)}`);
};
for (const row of rows) {
  const acc = [];
  walk(row.js, row.rust, "$", acc);
  console.log("ARGS", row.args.slice(0, 600));
  for (const line of acc) console.log("  ", line);
}
