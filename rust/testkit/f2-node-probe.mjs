// Method corpus inputs use plain JSON shapes only; no marker revival beyond $undefined.
// The Node side of the F2 harness (ADR-042): runs the ORIGINAL executors of open-sse/ with the
// fake runtime and the scripted upstream of f2-shared.mjs, and prints one JSON line per answer
// or per trace event. The Rust side is rust/nr-executors/examples/f2_exec_probe.rs; the two
// print the same lines for the same input. Run by f2-exec-diff.mjs as
//   node --import ./f2-loader-register.mjs --import ./crypto-global-register.mjs f2-node-probe.mjs methods <calls.json> <out.jsonl>
//   node --import ./f2-loader-register.mjs --import ./crypto-global-register.mjs f2-node-probe.mjs scenario <scenario.json> <out.jsonl>
// One scenario per process: the environment of a scenario (`FETCH_CONNECT_TIMEOUT_MS`) is read by
// the original when its module loads, so it is set before the import.
import { readFileSync, writeFileSync } from "node:fs";
import * as shared from "./f2-shared.mjs";

const mode = process.argv[2];
const input = JSON.parse(readFileSync(process.argv[3], "utf8"));
const outputPath = process.argv[4];

// Offline before any import: nothing in these units may reach the network.
globalThis.fetch = () => Promise.reject(new Error("f2: offline"));

if (mode === "scenario") {
  for (const [name, value] of Object.entries(input.env || {})) {
    if (value === null) delete process.env[name];
    else process.env[name] = String(value);
  }
}

shared.installFakeRuntime();

const out = [];
// Scenario mode keeps one ordered sequence: the recorder events of the shims and the probe's own
// events (log lines, the caller's abort, the result) all go through F2.trace.
const emit = (obj) => {
  if (mode === "scenario") shared.F2.trace.push(obj);
  else out.push(shared.line(obj));
};

function makeExecutor(call, BaseExecutor, DefaultExecutor) {
  let executor;
  if (call.exec === "base") executor = new BaseExecutor(call.provider, shared.revive(call.config));
  else executor = new DefaultExecutor(call.provider);
  if (call.configPatch) executor.config = { ...executor.config, ...shared.revive(call.configPatch) };
  return executor;
}

if (mode === "methods") {
  const { BaseExecutor } = await import("../../open-sse/executors/base.js");
  const { DefaultExecutor } = await import("../../open-sse/executors/default.js");
  const index = await import("../../open-sse/executors/index.js");
  shared.resetRuntime({ clockStart: input.clockStart, seed: input.seed });
  for (const call of input.calls) {
    const row = { id: call.id };
    const args = shared.revive(call.args ?? []);
    try {
      shared.F2.tlsReady = Boolean(call.tlsReady);
      let result;
      if (call.method === "getExecutor") result = index.getExecutor(...args)?.constructor?.name;
      else if (call.method === "hasSpecializedExecutor") result = index.hasSpecializedExecutor(...args);
      else {
        const executor = makeExecutor(call, BaseExecutor, DefaultExecutor);
        result = executor[call.method](...args);
      }
      if (result && typeof result?.then === "function") result = await result;
      row.after = args.map((a) => shared.enc(a));
      row.ok = shared.enc(result);
    } catch (error) {
      row.after = args.map((a) => shared.enc(a));
      row.err = shared.errorShape(error);
    }
    emit(row);
  }
} else if (mode === "scenario") {
  const scenario = input;
  const { BaseExecutor } = await import("../../open-sse/executors/base.js");
  const { DefaultExecutor } = await import("../../open-sse/executors/default.js");
  shared.resetRuntime({
    clockStart: scenario.clockStart,
    seed: scenario.seed,
    tlsReady: Boolean(scenario.tlsReady),
    upstream: scenario.upstream ?? [],
  });
  const call = { exec: scenario.exec ?? "default", provider: scenario.provider, config: scenario.config, configPatch: scenario.configPatch };
  // "registry": select the executor the way the app does (index.js getExecutor).
  const executor = call.exec === "registry"
    ? scenario.provider === "claude"
      ? new (await import("../../open-sse/executors/claude.js")).ClaudeExecutor()
      : (await import("../../open-sse/executors/index.js")).getExecutor(scenario.provider)
    : makeExecutor(call, BaseExecutor, DefaultExecutor);
  if (call.exec === "registry" && call.configPatch) executor.config = { ...executor.config, ...shared.revive(call.configPatch) };
  const log = scenario.log
    ? Object.fromEntries(["debug", "info", "warn", "error"].map((level) => [level, (tag, msg) => emit({ ev: "log", level, tag, msg })]))
    : undefined;
  // One entry of `calls` per turn on the same executor (a scenario without it has one turn).
  const turns = (scenario.calls ?? [scenario.args ?? {}]).map((turn) => shared.revive(turn));
  const args = turns[0];
  if (log) for (const turn of turns) turn.log = log;
  if (scenario.signal) {
    const controller = new AbortController();
    const reason = scenario.signal.name === "AbortError"
      ? new DOMException(scenario.signal.message ?? "Aborted", "AbortError")
      : new Error(scenario.signal.message ?? "aborted");
    setTimeout(() => { emit({ ev: "caller_abort", name: reason.name, message: reason.message }); controller.abort(reason); }, scenario.signal.abortAfterMs);
    args.signal = controller.signal;
  }
  if (scenario.args?.directFetch) {
    args.directFetch = async () => { throw new Error("f2: directFetch was called"); };
  }
  const traceResult = (r) => {
    const text = r.response.text();
    return text.then((body) => emit({
      ev: "result",
      ok: true,
      url: r.url,
      headers: r.headers,
      transformedBody: r.transformedBody,
      response: { status: r.response.status, ok: r.response.ok, headers: [...r.response.headers.entries()], body },
    }));
  };
  for (const turn of turns) {
    try {
      const result = await shared.drive(executor.execute(turn));
      await shared.drive(traceResult(result));
      // The Claude executor files a finished answer in the background: let it settle.
      await shared.drive(new Promise((resolve) => setImmediate(resolve)));
    } catch (error) {
      emit({ ev: "result", ok: false, error: shared.errorShape(error) });
    }
  }
  if (shared.F2.upstream.length !== 0) {
    throw new Error(`f2-node-probe: ${shared.F2.upstream.length} scripted upstream step(s) were not consumed`);
  }
} else {
  throw new Error(`f2-node-probe: unknown mode ${mode}`);
}

const lines = mode === "scenario" ? shared.F2.trace.map(shared.line) : out;
writeFileSync(outputPath, lines.join("\n") + (lines.length ? "\n" : ""));
