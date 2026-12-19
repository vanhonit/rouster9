// Shared by the A3 harness pieces (rust/testkit/a3-*.mjs): the fake clock, the canonical value
// encoding, the fake modules and the error shape. The Rust probe mirrors each of these
// (rust/nr-db/examples/probe.rs); the two must stay in step.

// ---------------------------------------------------------------- fake clock
// Each `Date.now()` and each `new Date()` (no arguments) advances by one tick: the port calls
// its clock in the same places, so both sides see the same instants. `advance(ms)` moves it.
export const FAKE_START = Number(process.env.A3_FAKE_NOW || 1796915000000);
const clock = { now: FAKE_START - 1, tick: 1 };
const timers = new Map();
let nextTimerId = 1;
let randomIndex = 0;
const toInt32 = (value) => {
  const n = Number(value);
  if (!Number.isFinite(n) || n === 0) return 0;
  const u = Math.trunc(n) % 2 ** 32;
  return u >= 2 ** 31 ? u - 2 ** 32 : u;
};
export const advance = (ms) => {
  const target = clock.now + Number(ms || 0);
  while (true) {
    const due = [...timers.entries()].filter(([, t]) => t.due <= target)
      .sort((a, b) => a[1].due - b[1].due || a[1].order - b[1].order)[0];
    if (!due) break;
    const [id, timer] = due;
    timers.delete(id);
    clock.now = Math.max(clock.now, timer.due);
    timer.fn();
  }
  clock.now = Math.max(clock.now, target);
  return clock.now;
};
export function installFakeTimers() {
  globalThis.setTimeout = (fn, delay) => {
    const id = nextTimerId++;
    const n = toInt32(delay);
    // Node's setTimeout returns a Timeout object: `refresh()` re-arms it at now + delay
    // (usageRepo.js:218 calls `timer.refresh?.()`), a fired or cleared id does nothing.
    const handle = {
      __id: id,
      unref() {},
      refresh() {
        const timer = timers.get(id);
        if (timer) timer.due = clock.now + Math.max(0, n);
        return handle;
      },
    };
    timers.set(id, { due: clock.now + Math.max(0, n), order: id, fn });
    return handle;
  };
  globalThis.clearTimeout = (handle) => {
    const id = typeof handle === "number" ? handle : handle?.__id;
    if (id != null) timers.delete(id);
  };
  const realRandom = Math.random;
  Math.random = () => {
    randomIndex = (randomIndex % 35) + 1;
    if (process.env.A3_DEBUG_CLOCK === "1") {
      // The call site, as the Rust probe prints it (`A3_RAND`): the first frame inside src/.
      Error.stackTraceLimit = 60;
      const line = String(new Error().stack).split("\n").find((l) => /[\\/]src[\\/]/.test(l) && !/a3-|node:/.test(l));
      process.stderr.write(`A3_RAND ${randomIndex} ${line?.trim() ?? "?"}\n`);
    }
    return randomIndex / 36;
  };
  void realRandom;
} 
export const nowTick = () => {
  clock.now += clock.tick;
  if (process.env.A3_DEBUG_CLOCK === "1") {
    // The call site, as the Rust probe prints it (`A3_TICK`): the first frame inside src/.
    Error.stackTraceLimit = 60;
    const line = String(new Error().stack).split("\n").find((l) => /[\\/]src[\\/]/.test(l) && !/a3-|node:/.test(l));
    process.stderr.write(`A3_TICK ${clock.now} ${line?.trim() ?? "?"}\n`);
  }
  return clock.now;
};

export function installFakeDate() {
  const RealDate = Date;
  class FakeDate extends RealDate {
    constructor(...args) {
      if (args.length === 0) super(nowTick());
      else super(...args);
    }
    static now() { return nowTick(); }
  }
  globalThis.Date = FakeDate;
}

// ---------------------------------------------------------------- canonical encoding
// A value as one JSON text, identical on both sides:
// - an integral number prints as an integer, a non-integral float as {"$f": "<JS String(n)>"},
//   a non-finite number as {"$f": "NaN" | "Infinity" | "-Infinity"};
// - `undefined` is null at the top level and inside arrays, and drops an object key;
// - object keys keep insertion order (no integer-like keys are used in the scenarios);
// - the `undefined` marker {"$undefined":true} passes through as that object.
export function encode(v) {
  let out = "";
  const walk = (x, depth) => {
    if (depth > 64) throw new Error("encode: too deep");
    if (x === null || x === undefined) return void (out += "null");
    switch (typeof x) {
      case "number": {
        if (!Number.isFinite(x)) return void (out += `{"$f":${JSON.stringify(String(x))}}`);
        if (Number.isInteger(x)) return void (out += String(x));
        return void (out += `{"$f":${JSON.stringify(String(x))}}`);
      }
      case "boolean": return void (out += String(x));
      case "bigint": return void (out += `{"$bigint":${JSON.stringify(String(x))}}`);
      case "string": return void (out += JSON.stringify(x));
      case "function": return void (out += `{"$fn":true}`);
      case "object": break;
      default: return void (out += "null");
    }
    if (Array.isArray(x)) {
      out += "[";
      for (let i = 0; i < x.length; i++) {
        if (i) out += ",";
        walk(x[i], depth + 1);
      }
      return void (out += "]");
    }
    const keys = Object.keys(x);
    out += "{";
    let first = true;
    for (const k of keys) {
      if (x[k] === undefined) continue;
      if (!first) out += ",";
      first = false;
      out += `${JSON.stringify(k)}:`;
      walk(x[k], depth + 1);
    }
    out += "}";
  };
  walk(v, 0);
  return out;
}

// ---------------------------------------------------------------- console / errors
// `console.log("a", obj)` → ["a", <obj>]: strings as typed, an Error by type and code, anything
// else in the canonical encoding of the results (migrate.js logs the rows it dropped).
export function consoleArgs(args) {
  return args.map((a) => {
    if (typeof a === "string") return a;
    if (a instanceof Error) return a.code ? `[object Error:${a.code}]` : `[object Error]`;
    return JSON.parse(encode(a));
  });
}

// A thrown error as the results file records it: name, code, message, then own properties.
export function errorObject(e) {
  const out = { name: e?.name ?? "Error" };
  if (e?.code !== undefined) out.code = e.code;
  out.message = String(e?.message ?? e);
  for (const k of Object.keys(e ?? {})) if (!(k in out)) out[k] = e[k];
  return out;
}

// ---------------------------------------------------------------- fake modules
// Stands in for src/shared/utils/apiKey.js (not ported yet). Same function in the Rust probe.
export function generateApiKeyWithMachine(machineId) {
  return { key: `sk-fake-${machineId}-0000000000000000000000000000`, displayName: "FAKE****0000" };
}

// Stands in for open-sse/providers/pricing.js + catalogOverride.js. Same values in the Rust probe.
export const PROVIDER_PRICING = {
  fakeprov: { "fake-model": { prompt_tokens: 1, completion_tokens: 2 }, other: { prompt_tokens: 5 } },
};
export function getPricingForModel(provider, model) {
  if (provider === "fakeprov" && model === "fake-model") return { prompt_tokens: 1, completion_tokens: 2 };
  if (model === "free-model") return 0;
  return null;
}
export function isFreeModel(model) { return model === "free-model"; }
export function getCatalogPricing(provider, model) {
  return provider === "catprov" && model === "cat-model" ? { prompt_tokens: 9, completion_tokens: 9, source: "catalog" } : null;
}
export function calculateCostFromTokens(tokens, pricing) {
  const p = tokens?.prompt_tokens || 0, c = tokens?.completion_tokens || 0;
  const pp = pricing?.prompt_tokens || 0, cp = pricing?.completion_tokens || 0;
  return p * pp + c * cp;
}
