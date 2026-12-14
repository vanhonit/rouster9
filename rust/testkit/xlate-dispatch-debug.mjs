// Debug helper: print the first differing rows of one pair from xlate-dispatch-diff.mjs, with both
// sides' values at the differing paths. Usage:
//   node --import ./rust/testkit/alias-loader.mjs --import ./rust/testkit/crypto-global-register.mjs \
//     rust/testkit/xlate-dispatch-debug.mjs <from:to> <request|response> [max]
import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const [pair, direction, maxArg] = process.argv.slice(2);
const [from, to] = pair.split(":");
const max = Number(maxArg || 2);
const repo = new URL("../../", import.meta.url).pathname;
const NOW_MS = 1700000000000;
const SEED = 20261214;
process.env.RUST_ANYTHING_NOW_MS = String(NOW_MS);
process.env.RUST_ANYTHING_SEED = String(SEED);
const RealDate = Date;
class PinnedDate extends RealDate {
  constructor(...args) {
    if (args.length === 0) super(NOW_MS);
    else super(...args);
  }
  static now() { return NOW_MS; }
}
globalThis.Date = PinnedDate;
let caseNo = 0;
const pin = () => {
  let state = SEED >>> 0;
  Math.random = () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), state | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  process.env.RUST_ANYTHING_CASE = String(++caseNo);
};
const rust = createRequire(import.meta.url)(join(repo, "rust/nr-translator-index/index.cjs"));
const js = await import(new URL("../../open-sse/translator/index.js", import.meta.url));
const enc = v => JSON.parse(JSON.stringify(v, (k, x) => x instanceof Map ? { $map: [...x] } : x instanceof Set ? { $set: [...x] } : x === undefined ? { $undefined: true } : x));
const revive = v => Array.isArray(v) ? v.map(revive) : v && typeof v === "object"
  ? (Object.keys(v).length === 1 && "$map" in v) ? new Map(v.$map.map(([k, x]) => [revive(k), revive(x)]))
  : (Object.keys(v).length === 1 && "$set" in v) ? new Set(v.$set.map(revive))
  : (Object.keys(v).length === 1 && "$undefined" in v) ? undefined
  : Object.fromEntries(Object.entries(v).map(([k, x]) => [k, revive(x)])) : v;
const clone = v => revive(enc(v));
const files = {
  request: `rust/testkit/calls/nr-request-${from}-to-${to}.jsonl`,
};
const file = process.env.CALLS_FILE || files[direction];
const rows = readFileSync(join(repo, file), "utf8").split("\n").filter(Boolean).map(JSON.parse);
let shown = 0;
for (const row of rows) {
  const raw = row.args.map(revive);
  let a, b, aa, bb;
  if (direction === "request") {
    aa = clone(raw[1]); bb = clone(raw[1]);
    pin(); a = js.translateRequest(from, to, raw[0] ?? "test-model", aa);
    pin(); b = rust.translateRequest(from, to, raw[0] ?? "test-model", bb);
  } else {
    pin();
    const state = raw.length > 1 && raw[1] !== undefined ? raw[1] : js.initState(from);
    const sa = clone(state), sb = clone(state);
    pin(); a = js.translateResponse(to, from, clone(raw[0]), sa);
    pin(); b = rust.translateResponse(to, from, clone(raw[0]), sb);
    aa = sa; bb = sb;
  }
  const A = JSON.stringify(enc({ result: a, args: aa }));
  const B = JSON.stringify(enc({ result: b, args: bb }));
  if (A === B) continue;
  console.log("ARGS", JSON.stringify(row.args).slice(0, 1500));
  console.log("JS  ", A.slice(0, 2500));
  console.log("RUST", B.slice(0, 2500));
  if (++shown >= max) break;
}
