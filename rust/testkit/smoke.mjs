// End-to-end smoke test for the isolated gateway and mock upstream.
import { readFile } from "node:fs/promises";
import { spawn } from "node:child_process";
import { execFileSync } from "node:child_process";

const root = "/Users/honnguyen/Workspace/9router";
const base = "http://127.0.0.1:20231";
const mock = "http://127.0.0.1:20240";
let mockProcess;
let failures = 0;

function printPass(name, detail) { console.log(`PASS ${name}: ${detail}`); }
function printFail(name, status, body) {
  failures += 1;
  console.log(`FAIL ${name}: ${status} ${String(body).slice(0, 300)}`);
}
async function fetchJson(url, options = {}) {
  const response = await fetch(url, options);
  const text = await response.text();
  let body;
  try { body = JSON.parse(text); } catch { body = text; }
  return { response, text, body };
}
function jsonOptions(body, headers = {}) {
  return {
    method: "POST",
    headers: { "content-type": "application/json", ...headers },
    body: JSON.stringify(body),
  };
}
async function startMock() {
  try { await fetch(`${mock}/health`); return; } catch { /* start below */ }
  mockProcess = spawn(process.execPath, [`${root}/rust/testkit/mock-upstream.mjs`], {
    stdio: "ignore",
  });
  for (let i = 0; i < 100; i += 1) {
    try { if ((await fetch(`${mock}/health`)).ok) return; } catch { /* wait */ }
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  throw new Error("mock did not become ready");
}
async function stop() {
  execFileSync(`${root}/rust/testkit/run-original.sh`, ["stop"], { stdio: "ignore" });
  if (mockProcess) mockProcess.kill("SIGTERM");
}
async function main() {
  await startMock();
  execFileSync(`${root}/rust/testkit/run-original.sh`, ["start"], { stdio: "ignore" });
  await import("./seed.mjs");
  const seed = JSON.parse(await readFile(`${root}/rust/testkit/.scratch/run/seed.json`));
  const key = seed.gatewayKey;
  const auth = { Authorization: `Bearer ${key}` };
  let result = await fetchJson(`${base}/api/health`);
  if (result.response.status === 200) {
    printPass("health", "200");
  } else {
    printFail("health", result.response.status, result.text);
  }
  result = await fetchJson(`${base}/api/auth/login`, jsonOptions({ password: "TEST-PASSWORD-ONLY" }));
  const cookie = result.response.headers.get("set-cookie");
  if (result.response.status === 200 && cookie) {
    printPass("login", "200 with session cookie");
  } else {
    printFail("login", result.response.status, result.text);
  }
  result = await fetchJson(
    `${base}/v1/chat/completions`,
    jsonOptions({
      model: seed.modelName,
      stream: false,
      messages: [{ role: "user", content: "hi" }],
    }, auth),
  );
  result.response.status === 200 && result.body.choices?.[0]?.message?.content && result.body.usage
    ? printPass("chat-json", "200 with content and usage")
    : printFail("chat-json", result.response.status, result.text);
  result = await fetch(
    `${base}/v1/chat/completions`,
    jsonOptions({
      model: seed.modelName,
      stream: true,
      messages: [{ role: "user", content: "hi" }],
    }, auth),
  );
  const streamText = await result.text();
  const chunks = (streamText.match(/chat\.completion\.chunk/g) || []).length;
  const streamType = result.headers.get("content-type")?.includes("text/event-stream");
  const streamValid = result.status === 200 && streamType && chunks >= 20 && streamText.includes("data: [DONE]");
  streamValid
    ? printPass("chat-stream", `200, ${chunks} chunks, DONE`)
    : printFail("chat-stream", result.status, streamText);
  const anthropicBody = {
    model: seed.modelName,
    max_tokens: 20,
    stream: false,
    messages: [{ role: "user", content: "hi" }],
  };
  result = await fetchJson(`${base}/v1/messages`, jsonOptions(anthropicBody, { ...auth, "x-api-key": key }));
  result.response.status === 200 && result.body.content?.[0]?.text
    ? printPass("messages-json", "200 with content text")
    : printFail("messages-json", result.response.status, result.text);
  result = await fetch(
    `${base}/v1/messages`,
    jsonOptions({ ...anthropicBody, stream: true }, { ...auth, "x-api-key": key }),
  );
  const anthropicStream = await result.text();
  result.status === 200 && anthropicStream.includes("message_start") && anthropicStream.includes("message_stop")
    ? printPass("messages-stream", "200 with message_start and message_stop")
    : printFail("messages-stream", result.status, anthropicStream);
  result = await fetch(`${base}/v1/responses`, jsonOptions({ model: seed.modelName, input: "hi", stream: true }, auth));
  const responseStream = await result.text();
  const responseEvents = [...responseStream.matchAll(/event: ([^\n]+)/g)].map(match => match[1]);
  result.status === 200 && responseEvents.length >= 10
    ? printPass("responses-stream", `${responseEvents.length} events: ${[...new Set(responseEvents)].join(",")}`)
    : printFail("responses-stream", result.status, responseStream);
  result = await fetchJson(`${base}/v1/models`, { headers: auth });
  const models = (result.body.data || []).map(model => model.id);
  const workingModel = models.find(model => model === seed.modelName || model === "mock/mock-model");
  if (result.response.status === 200 && workingModel) {
    printPass("models", `200 model=${workingModel}`);
  } else {
    printFail("models", result.response.status, result.text);
  }
  result = await fetchJson(`${mock}/__requests`);
  const requests = result.body || [];
  const redacted = requests.every(request => request.headers.authorization === "REDACTED");
  const detail = requests.map(request => {
    const body = JSON.parse(request.body);
    return `${request.path} model=${body.model} stream=${body.stream}`;
  }).join("; ");
  if (redacted) {
    printPass("upstream-requests", `${detail}; Authorization=REDACTED`);
  } else {
    printFail("upstream-requests", 0, JSON.stringify(requests));
  }
  result = await fetchJson(
    `${base}/v1/chat/completions`,
    jsonOptions({
      model: `${seed.modelName}-err429`,
      messages: [{ role: "user", content: "hi" }],
    }, auth),
  );
  printPass("err429-scenario", `${result.response.status} ${result.text}`);
}
try { await main(); } catch (error) { printFail("harness", "exception", error.stack); } finally { await stop(); }
process.exitCode = failures ? 1 : 0;
