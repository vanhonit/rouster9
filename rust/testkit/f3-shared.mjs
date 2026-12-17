// F3 shared oracle runtime and recorders. ADR-042: impure seams are explicit trace rows.
import * as f2 from "./f2-shared.mjs";
export * from "./f2-shared.mjs";
export const F3 = globalThis.__F3 = globalThis.__F3 || { scenario: null, trace: f2.F2.trace };
export const trace = (obj) => f2.trace(obj);
export const textDecoder = new TextDecoder();
export function resetF3(scenario) {
  F3.scenario = scenario;
  f2.resetRuntime({ clockStart: scenario.clockStart ?? 0, seed: scenario.seed ?? 1, tlsReady: Boolean(scenario.tlsReady), upstream: scenario.upstream ?? [] });
}
const args = (fn, a) => ({ ev: "usage", fn, args: f2.enc([...a]) });
const noop = () => undefined;
export const usage = Object.fromEntries(["trackPendingRequest","appendRequestLog","saveRequestDetail","saveRequestUsage","saveUsageStats"].map(fn => [fn, (...a) => { trace(args(fn, a)); return { catch: noop }; }]));
export function recorderLogger() {
  const row = (level, a) => trace({ ev: "rlog", level, args: f2.enc(a) });
  const log = {};
  for (const level of ["info","warn","error","debug"]) log[level] = (...a) => row(level, a);
  for (const name of ["line","errorLine","logClientRawRequest","logRawRequest","logTargetRequest","logError","logProviderResponse","appendProviderChunk","appendOpenAIChunk","logConvertedResponse","appendConvertedChunk"]) log[name] = (...a) => row(name, a);
  log.fmtThink = (...a) => { row("fmtThink", a); return null; };
  log.tagForSession = () => "F3";
  log.nextTag = () => "F3";
  return log;
}
export function responseFromStep(step) {
  const headers = new Headers(step.headers || { "content-type": step.sse ? "text/event-stream" : "application/json" });
  if (step.status === 204 || step.status === 205 || step.status === 304) return new Response(null, { status: step.status, headers });
  const chunks = step.chunks || [step.body ?? ""];
  const stream = new ReadableStream({ start(c) { for (const x of chunks) c.enqueue(new TextEncoder().encode(String(x))); c.close(); } });
  return new Response(stream, { status: step.status ?? 200, headers });
}
export async function drive(promise) {
  return f2.drive(promise);
}
