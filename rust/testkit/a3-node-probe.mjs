// Node side of the A3 differential harness: runs the ORIGINAL DB layer (read-only, the driver
// instrumented by a3-loader.mjs) over an op list and records what it does.
//
// Usage: node --import ./a3-loader-register.mjs a3-node-probe.mjs '<config-json>'
// Config: {"ops": [...], "trace": "<file>", "results": "<file>"}
// Output contract (identical in rust/nr-db/examples/probe.rs):
//   trace:   one JSON object per line: {"m":"run|get|all|exec","sql","p","r"|"e"} for adapter
//            calls and {"c":"log|warn|error","args":[...]} for console calls, in call order;
//   results: one JSON object per op: {"i","call","out":{"v":..} | null | {"e":..}}.
// Ops: {"call":"init"} opens the adapter (the migration runs here, as on a real boot);
//      {"call":"advance","args":[ms]}; {"call":"<repo fn>","args":[..],"as":"var"} where a
//      string argument "$var.path" reads an earlier result.
import { appendFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const testkit = path.dirname(fileURLToPath(import.meta.url));
const config = JSON.parse(process.argv[2] || "{}");
process.env.A3_TRACE = config.trace;
const shared = await import(pathToFileURL(path.join(testkit, "a3-shared.mjs")).href);
const { encode, consoleArgs, errorObject, advance } = shared;
shared.installFakeTimers();
const runtimeTimers = new Map();
let nextRuntimeTimer = 1;
// The pending handle of usageRepo.js:215-220, held by its opaque `pending#N` id: numbered by
// first successful `trackPendingStart`, exactly as the Rust dispatcher numbers its own.
const pendingHandles = new Map();
let nextPendingHandle = 0;
// The test hooks use the real `process` listeners: the ported code registers its own with
// `process.on`, and `processEmit` must run those too (then lets pending promises settle).
const hookHandlers = new Map();
const runtimeOps = {
  timerSet(args) {
    const [delay, label, nestedDelay] = args;
    const id = nextRuntimeTimer++;
    const handle = setTimeout(() => {
      console.log("timer", label, Date.now());
      if (nestedDelay !== undefined) {
        setTimeout(() => console.log("timer", `${label}-child`, Date.now()), nestedDelay);
      }
    }, delay);
    runtimeTimers.set(id, handle);
    return id;
  },
  timerClear(args) { clearTimeout(runtimeTimers.get(args[0])); return undefined; },
  hookOn(args) {
    const [event, label] = args;
    const handler = () => console.log("hook", event, label);
    process.on(event, handler);
    const list = hookHandlers.get(event) ?? [];
    list.push(handler);
    hookHandlers.set(event, list);
    return undefined;
  },
  hookOff(args) {
    for (const handler of hookHandlers.get(args[0]) ?? []) process.off(args[0], handler);
    hookHandlers.delete(args[0]);
    return undefined;
  },
  processEmit: async (args) => {
    process.emit(args[0]);
    await new Promise((resolve) => setImmediate(resolve));
    return undefined;
  },
  random: (args) => Array.from({ length: args[0] ?? 0 }, () => Math.random().toString(36)),
  clockNow: () => Date.now(),
  // usageRepo.js:169-221 against the original: `trackPendingStart` calls it with started=true
  // and keeps the handle; `finish(failed)` / `touch()` run on the stored handle.
  trackPendingStart(args) {
    const handle = repos.trackPendingRequest(args[0], args[1], args[2], true);
    const id = `pending#${++nextPendingHandle}`;
    pendingHandles.set(id, handle);
    return id;
  },
  pendingFinish(args) {
    const handle = pendingHandles.get(args[0]);
    if (!handle) throw new Error(`unknown handle ${args[0]}`);
    handle.finish(args[1]);
    return undefined;
  },
  pendingTouch(args) {
    const handle = pendingHandles.get(args[0]);
    if (!handle) throw new Error(`unknown handle ${args[0]}`);
    handle.touch();
    return undefined;
  },
  activeProviders() {
    return repos.getActiveProviders();
  },
};
writeFileSync(config.trace, "");
for (const method of ["log", "warn", "error"]) {
  const orig = console[method].bind(console);
  console[method] = (...args) => {
    appendFileSync(config.trace, encode({ c: method, args: consoleArgs(args) }) + "\n");
    orig(...args);
  };
}
shared.installFakeDate();

const load = (rel) => import(pathToFileURL(path.join(testkit, "../..", rel)).href);
// The barrel, then the individual modules: a few exports (mergeWithDefaults, the kv / meta
// helpers) are not re-exported by index.js.
const repos = Object.assign(
  {},
  await load("src/lib/db/index.js"),
  await load("src/lib/db/repos/settingsRepo.js"),
  await load("src/lib/db/repos/connectionsRepo.js"),
  await load("src/lib/db/repos/nodesRepo.js"),
  await load("src/lib/db/repos/proxyPoolsRepo.js"),
  await load("src/lib/db/repos/apiKeysRepo.js"),
  await load("src/lib/db/repos/combosRepo.js"),
  await load("src/lib/db/repos/aliasRepo.js"),
  await load("src/lib/db/repos/disabledModelsRepo.js"),
  await load("src/lib/db/repos/pricingRepo.js"),
);
// usageRepo emits its events on a module-level EventEmitter: every emit is a trace line, so the
// port is compared on them even with no listener attached.
{
  const emitter = globalThis._statsEmitter;
  const original = emitter.emit.bind(emitter);
  emitter.emit = (name, ...rest) => {
    appendFileSync(config.trace, encode({ c: "event", args: [name] }) + "\n");
    return original(name, ...rest);
  };
}

const vars = new Map();
const resolve = (v) => {
  if (typeof v === "string" && v.startsWith("$")) {
    const [head, ...rest] = v.slice(1).split(".");
    let cur = vars.get(head);
    for (const part of rest) cur = cur == null ? undefined : cur[part];
    return cur;
  }
  if (Array.isArray(v)) return v.map(resolve);
  if (v && typeof v === "object") {
    if (Object.keys(v).length === 1 && v.$undefined === true) return undefined;
    return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, resolve(x)]));
  }
  return v;
};

const results = [];
for (const [i, op] of config.ops.entries()) {
  let out;
  try {
    if (op.call === "init") {
      await (await load("src/lib/db/driver.js")).getAdapter();
      out = null;
    } else if (op.call === "advance") {
      advance(resolve(op.args?.[0]));
      out = null;
    } else if (runtimeOps[op.call]) {
      out = await runtimeOps[op.call](op.args?.map(resolve) ?? []);
      out = out === undefined ? null : { v: out };
    } else if (op.call === "dump") {
      out = null; // the harness dumps the file itself (a3-dump.mjs)
    } else {
      const fn = repos[op.call];
      if (typeof fn !== "function") throw new Error(`NOT_PORTED ${op.call}`);
      const r = await fn(...(op.args ?? []).map(resolve));
      out = r === undefined ? null : { v: r };
    }
  } catch (e) {
    out = { e: errorObject(e) };
  }
  if (op.as) vars.set(op.as, out && out.v ? out.v : null);
  results.push(encode({ i, call: op.call, out }));
  // An operation may start work it does not await (a buffered write): let every promise it
  // queued settle before the next operation, as the synchronous port finishes it at once.
  await new Promise((resolve) => setImmediate(resolve));
}
writeFileSync(config.results, results.join("\n") + "\n");
// Leaves without running the `exit` hooks the ported code may have registered: the scenario
// runs them itself with `processEmit`.
process.reallyExit(0);
