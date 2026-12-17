// Node side of the E3 RTK harness: run the ORIGINAL compressMessages (open-sse/rtk/index.js) over
// every corpus row and print one JSON line per row: {id, ret, body, warns}. `body` is the body
// AFTER the call (compressMessages mutates in place), `ret` its answer (stats or null), `warns`
// every console.warn line it printed (arguments joined by one space, as the console does).
//   node rust/testkit/e3-rtk-node-probe.mjs CORPUS OUT
import { readFileSync, writeFileSync } from "node:fs";
import { compressMessages } from "../../open-sse/rtk/index.js";
import { autoDetectFilter, detectFilter } from "../../open-sse/rtk/autodetect.js";

const [corpus, out] = process.argv.slice(2);
if (!corpus || !out) {
  console.error("usage: node rust/testkit/e3-rtk-node-probe.mjs CORPUS OUT");
  process.exit(2);
}
let warns = [];
console.warn = (...args) => warns.push(args.map(String).join(" "));
const lines = [];
for (const text of readFileSync(corpus, "utf8").split("\n")) {
  if (!text) continue;
  const row = JSON.parse(text);
  // A `detect` row answers the function names detectFilter / autoDetectFilter pick
  // (open-sse/rtk/autodetect.js:33-39), or null.
  if (typeof row.detect === "string") {
    const detect = detectFilter(row.detect);
    const auto = autoDetectFilter(row.detect);
    lines.push(JSON.stringify({ id: row.id, detect: detect ? detect.name : null, auto: auto ? auto.name : null }));
    continue;
  }
  warns = [];
  const ret = compressMessages(row.body, row.enabled);
  lines.push(JSON.stringify({ id: row.id, ret: ret ?? null, body: row.body ?? null, warns }));
}
writeFileSync(out, lines.join("\n") + "\n");
