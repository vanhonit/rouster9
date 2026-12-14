// vitest setupFile (runs in every worker): the writer the wrapped exports call.
import { appendFileSync, mkdirSync } from "node:fs";

const dir = process.env.XCAP_OUT;
if (!dir) throw new Error("XCAP_OUT is not set: run through rust/testkit/xlate-capture.mjs");
mkdirSync(dir, { recursive: true });
const file = `${dir}/calls-${process.pid}.jsonl`;

// A value as JSON; what JSON cannot hold becomes a marker so the row stays readable.
function enc(value, depth = 0) {
  if (value === undefined) return { $undefined: true };
  if (value === null || typeof value === "string" || typeof value === "boolean") return value;
  if (typeof value === "number") return Number.isFinite(value) ? value : String(value);
  if (typeof value === "bigint") return { $bigint: String(value) };
  if (typeof value === "function") return { $function: value.name || "anonymous" };
  if (typeof value === "symbol") return { $symbol: String(value) };
  if (depth > 12) return { $depth: true };
  if (Array.isArray(value)) return value.map((item) => enc(item, depth + 1));
  if (value instanceof Map) return { $map: [...value].map(([k, v]) => [enc(k, depth + 1), enc(v, depth + 1)]) };
  if (value instanceof Set) return { $set: [...value].map((item) => enc(item, depth + 1)) };
  if (typeof value.pipe === "function" || typeof ReadableStream === "function" && value instanceof ReadableStream) {
    return { $stream: true };
  }
  const out = {};
  let seen = 0;
  for (const key of Object.keys(value)) {
    seen += 1;
    if (seen > 2000) break;
    try {
      out[key] = enc(value[key], depth + 1);
    } catch {
      out[key] = { $error: true };
    }
  }
  return out;
}

globalThis.__xcap = (path, fn, args, result) => {
  // `after`: the arguments once the call returned, for a function that changes what it was given.
  const row = {
    file: path.slice(path.indexOf("open-sse/")),
    fn,
    args: args.map((arg) => enc(arg)),
    after: args.map((arg) => enc(arg)),
    result: enc(result),
  };
  appendFileSync(file, `${JSON.stringify(row)}\n`);
};
