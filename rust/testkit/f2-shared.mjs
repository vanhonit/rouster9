// Shared by the F2 harness pieces (rust/testkit/f2-*.mjs): the fake runtime of the Node probe
// (a clock that ticks 1 ms per read, fake setTimeout / clearTimeout fired in due-time order, a
// seeded Math.random), the scripted upstream, the canonical value encoding and the error shape.
// The Rust probe mirrors each of these (rust/nr-executors/examples/f2_exec_probe.rs); the two
// must stay in step. ADR-042.

// ---------------------------------------------------------------- value encoding
// One JSON text per line, key order kept (ADR-022). The Rust side builds a serde_json::Value with
// `preserve_order` and prints it through the JS number encoder of nr-jsw.
export function enc(v, seen = new Set()) {
  if (v === undefined) return { $undefined: true };
  if (v === null || typeof v === "boolean" || typeof v === "string") return v;
  if (typeof v === "number") {
    if (Number.isNaN(v)) return { $num: "NaN" };
    if (v === Infinity) return { $num: "Infinity" };
    if (v === -Infinity) return { $num: "-Infinity" };
    if (Object.is(v, -0)) return 0;
    return v;
  }
  if (typeof v === "bigint") return { $bigint: String(v) };
  if (typeof v === "function") return { $function: v.name || "anonymous" };
  if (typeof v === "symbol") return { $symbol: String(v) };
  if (v instanceof Error) return { $error: { name: v.name, message: v.message } };
  if (v instanceof Date) return { $date: v.getTime() };
  if (v instanceof Map) return { $map: [...v].map(([k, x]) => [enc(k, seen), enc(x, seen)]) };
  if (v instanceof Set) return { $set: [...v].map((x) => enc(x, seen)) };
  if (typeof v === "object" && typeof v.entries === "function" && typeof v.get === "function" && typeof v.has === "function") {
    return { $headers: [...v.entries()] };
  }
  if (Array.isArray(v)) return v.map((x) => enc(x, seen));
  if (typeof v === "object") {
    if (seen.has(v)) return { $cycle: true };
    seen.add(v);
    const out = {};
    for (const k of Object.keys(v)) out[k] = enc(v[k], seen);
    // A repeated reference is ordinary JSON structure, not a cycle. Only an ancestor reference
    // is cyclic; removing on unwind makes the encoding independent of object identity.
    seen.delete(v);
    return out;
  }
  return String(v);
}

export const line = (obj) => JSON.stringify(obj);

// The marker of an `undefined` argument in a JSON calls file becomes real `undefined`.
export function revive(v) {
  if (Array.isArray(v)) return v.map(revive);
  if (v && typeof v === "object") {
    if (Object.keys(v).length === 1 && "$undefined" in v) return undefined;
    const out = {};
    for (const k of Object.keys(v)) out[k] = revive(v[k]);
    return out;
  }
  return v;
}

export function errorShape(e) {
  return { name: e?.name ?? "Error", message: e?.message ?? String(e) };
}

// ---------------------------------------------------------------- fake runtime
export const F2 = (globalThis.__F2 = globalThis.__F2 || {
  trace: [],
  upstream: [],
  tlsReady: false,
  clock: { ms: 0 },
  timers: new Map(),
  nextTimerId: 1,
  virtualNow: 0,
  randomState: 0,
});

export function resetRuntime({ clockStart, seed, tlsReady = false, upstream = [] }) {
  F2.trace.length = 0;
  F2.upstream.length = 0;
  F2.upstream.push(...upstream);
  F2.tlsReady = tlsReady;
  F2.clock.ms = clockStart;
  F2.timers.clear();
  F2.nextTimerId = 1;
  F2.virtualNow = 0;
  F2.randomState = seed >>> 0;
}

export const trace = (obj) => { F2.trace.push(obj); };

// mulberry32, the generator of rust-anything's clock pin and of nr-xlate-shared's rng.rs.
export function nextRandom() {
  F2.randomState = (F2.randomState + 0x6d2b79f5) >>> 0;
  let t = Math.imul(F2.randomState ^ (F2.randomState >>> 15), F2.randomState | 1);
  t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}

const RealDate = Date;
class FakeDate extends RealDate {
  constructor(...args) {
    if (args.length === 0) super(F2.clock.ms += 1);
    else super(...args);
  }
  static now() { return F2.clock.ms += 1; }
}

export function installFakeRuntime() {
  globalThis.Date = FakeDate;
  Math.random = nextRandom;
  globalThis.setTimeout = (fn, delay = 0, ...args) => {
    const id = F2.nextTimerId++;
    const n = Number(delay);
    const ms = Number.isFinite(n) ? Math.trunc(n) : 0;
    const due = F2.virtualNow + Math.max(0, ms);
    F2.timers.set(id, { id, fn, args, due });
    trace({ ev: "timer", op: "set", id, ms: due - F2.virtualNow });
    return id;
  };
  globalThis.clearTimeout = (id) => {
    if (F2.timers.delete(id)) trace({ ev: "timer", op: "clear", id });
  };
}

const flushMicrotasks = async () => {
  for (let i = 0; i < 25; i++) await new Promise((resolve) => setImmediate(resolve));
};

// Runs `promise` to the end: whenever only fake timers are pending, the earliest due timer fires
// (ties by creation order), which is what paused tokio time does on the Rust side.
export async function drive(promise) {
  let state = "pending";
  promise.then(() => { state = "resolved"; }, () => { state = "rejected"; });
  while (state === "pending") {
    await flushMicrotasks();
    if (state !== "pending") break;
    const next = [...F2.timers.values()].sort((a, b) => a.due - b.due || a.id - b.id)[0];
    if (!next) throw new Error("f2: the executor is pending and no timer is scheduled (deadlock)");
    F2.timers.delete(next.id);
    F2.virtualNow = Math.max(F2.virtualNow, next.due);
    trace({ ev: "timer", op: "fire", id: next.id });
    next.fn(...next.args);
  }
  return promise;
}

// ---------------------------------------------------------------- scripted upstream
// A body in several reads. A chunk is `{ text }`, `{ b64 }` (raw bytes, to cut a character in two),
// `{ error }` (the read rejects) or `{ stall: true }` (the read never answers); `advanceMs` moves
// the clock before the chunk arrives. Each chunk is made when it is read, and both are traced.
function chunkedBody(step) {
  let next = 0;
  return new ReadableStream({
    async pull(controller) {
      const chunk = step.chunks[next++];
      if (!chunk) { trace({ ev: "read", done: true }); controller.close(); return; }
      if (chunk.advanceMs) F2.clock.ms += chunk.advanceMs;
      trace({ ev: "read", chunk: next });
      if (chunk.stall) { await new Promise(() => {}); return; }
      if (chunk.error) { controller.error(new Error(chunk.error)); return; }
      controller.enqueue(chunk.b64 ? new Uint8Array(Buffer.from(chunk.b64, "base64")) : new TextEncoder().encode(chunk.text));
    },
  }, { highWaterMark: 0 });
}

// Stands for `proxyAwareFetch` (open-sse/utils/proxyFetch.js): records the call and answers the
// next scripted step. A step is `{ status, headers, body }`, `{ throw: name, message }` or
// `{ hang: true }` (never sends headers; rejects with the signal's reason when it aborts).
export async function scriptedFetch(url, options = {}, proxyOptions = null) {
  // base.js supplies a plain insertion-ordered object; preserve that order in the trace.
  const headers = Object.entries(options.headers || {});
  trace({
    ev: "fetch",
    method: options.method,
    url: String(url),
    headers,
    body: options.body === undefined ? undefined : options.body,
    proxy: proxyOptions,
    direct: Boolean(options.directFetch),
  });
  const step = F2.upstream.shift();
  if (!step) throw new Error(`f2: no scripted upstream step left for ${url}`);
  if (step.hang) {
    await new Promise((_resolve, reject) => {
      if (options.signal?.aborted) { reject(options.signal.reason); return; }
      options.signal?.addEventListener("abort", () => reject(options.signal.reason), { once: true });
    });
  }
  if (step.throw) {
    const error = new Error(step.message);
    if (step.name) error.name = step.name;
    if (step.cause) error.cause = step.cause;
    throw error;
  }
  trace({ ev: "upstream", status: step.status, headers: step.headers || {} });
  const responseHeaders = new Headers(step.headers || {});
  if (step.status === 204 || step.status === 205 || step.status === 304) {
    return new Response(null, { status: step.status, headers: responseHeaders });
  }
  const stream = step.chunks ? chunkedBody(step) : new ReadableStream({
    start(controller) { controller.enqueue(new TextEncoder().encode(step.body ?? "")); controller.close(); },
  });
  return new Response(stream, { status: step.status, headers: responseHeaders });
}
