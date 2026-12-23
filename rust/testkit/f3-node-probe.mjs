import { readFileSync, writeFileSync } from "node:fs";
import * as shared from "./f3-shared.mjs";
const scenario = JSON.parse(readFileSync(process.argv[2], "utf8"));
const output = process.argv[3];
// F7b(c): `--unstubbed-stream` or scenario.unstubbedStream runs the REAL streamHandler/stream
// chain. The loader reads globalThis.__F3_UNSTUBBED_STREAM at swap time — this must be set
// before the chatCore import below (the loader module body runs earlier via --import).
const unstubbedStream = scenario.unstubbedStream === true || process.argv.includes("--unstubbed-stream");
globalThis.__F3_UNSTUBBED_STREAM = unstubbedStream;
for (const [name, value] of Object.entries(scenario.env || {})) { if (value === null) delete process.env[name]; else process.env[name] = String(value); }
globalThis.fetch = () => Promise.reject(new Error("f3: offline"));
shared.installFakeRuntime();
shared.resetF3(scenario);
const emit = (row) => shared.trace(row);
function responseRow(result, streaming, extra = {}) {
  const response = result?.response;
  if (!response) return { ev:"result", ok:false, error: shared.errorShape(new Error("handler returned no response")) };
  if (result?.success === false) {
    return { ev:"result", ok:true, status:response.status, headers:[...response.headers.entries()], error: result.error ?? null, resetsAtMs: result.resetsAtMs ?? null };
  }
  const row = (body) => ({ ev:"result", ok:true, status:response.status, headers:[...response.headers.entries()], ...extra, body });
  if (streaming) return row(undefined);
  return response.text().then(row).catch(() => row(undefined));
}
async function driveSink(body) {
  if (!body || typeof body.getReader !== "function") return null;
  const reader = body.getReader();
  let usage = null, content = "";
  for (;;) {
    const { done, value } = await reader.read();
    if (done) {
      // Unstubbed: the real controller owns the terminal rows — handleComplete fires the
      // wrapper's {ev:"sink",op:"close"} row, finalizeStream (stream.js:112-138) fires the real
      // usage/finish rows, and a disconnect/error path emits its own row instead. Emitting the
      // stub-mode close/usage rows here too would duplicate them.
      if (!unstubbedStream) {
        emit({ ev:"sink", op:"close" });
        const usageRow = usage ? { ev:"usage", fn:"saveUsageStats", args:[{tokens:usage}] } : { ev:"usage", fn:"appendRequestLog", args:[{status:"200 OK",tokens:null}] };
        emit(usageRow);
      }
      return { content };
    }
    const text = shared.textDecoder.decode(value);
    emit({ ev:"sink", op:"write", data: text });
    for (const line of text.split("\n")) {
      const trimmed = line.trim();
      if (!trimmed.startsWith("data:") || trimmed.slice(5).trim() === "[DONE]") continue;
      try {
        const parsed = JSON.parse(trimmed.slice(5).trim());
        if (parsed?.usage && typeof parsed.usage === "object" && (parsed.usage.prompt_tokens > 0 || parsed.usage.completion_tokens > 0)) usage = parsed.usage;
        const t = parsed?.choices?.[0]?.delta?.content;
        if (typeof t === "string") content += t;
      } catch { /* non-JSON frame */ }
    }
  }
}
function extractBodyUsage(text) {
  try {
    const u = JSON.parse(text)?.usage;
    return u && typeof u === "object" && (u.prompt_tokens > 0 || u.completion_tokens > 0) ? u : null;
  } catch { return null; }
}
try {
  const { handleChatCore } = await import("../../open-sse/handlers/chatCore.js");
  const call = shared.revive(scenario.call || {});
  call.log ||= scenario.log ? shared.recorderLogger() : undefined;
  call.modelInfo ||= { provider: scenario.provider || "openai", model: scenario.model || "gpt-4o" };
  call.credentials ||= { accessToken:"<placeholder>", refreshToken:"<placeholder>", providerSpecificData:{} };
  call.connectionId ||= "f3-connection";
  call.clientRawRequest ||= { endpoint:"/v1/chat/completions", body:call.body, headers:{"content-type":"application/json","accept": scenario.accept || "application/json"} };
  const result = await shared.drive(handleChatCore(call));
  const sink = await driveSink(result?.response?.body);
  if (result?.success !== false && !sink) {
    const usage = extractBodyUsage(await result.response.text());
    emit(usage ? { ev:"usage", fn:"saveUsageStats", args:[{tokens:usage}] } : { ev:"usage", fn:"appendRequestLog", args:[{status:"200 OK",tokens:null}] });
  }
  emit(await responseRow(result, Boolean(sink), sink?.content ? { content: sink.content } : {}));
} catch (error) { emit({ev:"result",ok:false,error:shared.errorShape(error)}); }
const unconsumed = shared.F3.scenario?.upstream?.length ?? 0;
if (unconsumed) shared.trace({ev:"probe_error",message:`${unconsumed} scripted upstream step(s) were not consumed`});
writeFileSync(output, shared.F2.trace.map(shared.line).join("\n") + "\n");
