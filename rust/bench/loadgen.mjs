// Validated Node load generator for the isolated gateway.
import { readFile } from "node:fs/promises";
import { performance } from "node:perf_hooks";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { execFile } from "node:child_process";
import http from "node:http";

const base = "http://127.0.0.1:20231";
const mock = "http://127.0.0.1:20240";
const here = dirname(fileURLToPath(import.meta.url));
const seed = JSON.parse(await readFile(join(here, "../testkit/.scratch/run/seed.json")));
const auth = { Authorization: `Bearer ${seed.gatewayKey}` };
const model = seed.modelName;

function percentile(values, fraction) {
  if (!values.length) return null;
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.ceil(sorted.length * fraction) - 1)];
}
function options(body) {
  return {
    method: "POST",
    headers: { ...auth, "content-type": "application/json" },
    body: JSON.stringify(body),
  };
}
async function configure(body) {
  await fetch(`${mock}/__config`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body),
  });
}
async function request(body, path = "/v1/chat/completions") {
  const start = performance.now();
  const response = await fetch(base + path, options(body));
  const text = await response.text();
  return { response, text, elapsed: performance.now() - start };
}
async function runWorkers(count, worker) {
  let next = 0;
  const results = [];
  async function consume() {
    while (next < count) {
      const index = next++;
      results[index] = await worker();
    }
  }
  await Promise.all(Array.from({ length: Math.min(count, Number(process.env.CONC || count)) }, consume));
  return results;
}
function jsonBody() {
  return { model, stream: false, messages: [{ role: "user", content: "hello" }] };
}
async function jsonMode(conc, count) {
  process.env.CONC = String(conc);
  const wallStart = performance.now();
  const results = await runWorkers(count, async () => {
    try {
      const result = await request(jsonBody());
      let parsed;
      try { parsed = JSON.parse(result.text); } catch { parsed = null; }
      const valid = result.response.status === 200 && Boolean(parsed?.choices?.[0]?.message?.content);
      return { valid, elapsed: result.elapsed };
    } catch { return { valid: false, elapsed: 0 }; }
  });
  const wallSeconds = (performance.now() - wallStart) / 1000;
  const latencies = results.map(result => result.elapsed).filter(Boolean);
  const valid = results.filter(result => result.valid).length;
  const p50 = percentile(latencies, 0.5);
  return {
    mode: "json", concurrency: conc, count, valid: `${valid}/${count} valid`,
    wallSeconds: Number(wallSeconds.toFixed(3)),
    requestsPerSecond: Number((count / wallSeconds).toFixed(1)),
    // Little's law cross-check: concurrency over mean latency must be close to the rate above.
    impliedByLatencyPerSecond: p50 ? Number((conc / (p50 / 1000)).toFixed(1)) : null,
    p50Ms: p50, p95Ms: percentile(latencies, 0.95),
    p99Ms: percentile(latencies, 0.99), errors: count - valid,
  };
}
function parseSse(text) {
  return text.split(/\n\n+/).filter(Boolean).map(block => {
    const data = block.split("\n").find(line => line.startsWith("data: "));
    return data ? data.slice(6) : "";
  });
}
async function streamOne(body, path, expected, exact) {
  const start = performance.now();
  try {
    const response = await fetch(base + path, options(body));
    const reader = response.body?.getReader();
    if (!reader) {
      return { valid: false, elapsed: 0, first: null, seen: 0, readEvents: 0, gap: null };
    }
    let text = "";
    let first = null;
    const times = [];
    while (true) {
      const chunk = await reader.read();
      if (chunk.done) break;
      const at = performance.now();
      if (first === null) first = at;
      times.push(at);
      text += Buffer.from(chunk.value).toString();
    }
    const data = parseSse(text);
    const seen = data.filter(value => value.includes(expected)).length;
    const done = text.includes("data: [DONE]");
    const valid = response.status === 200 && (exact ? seen === exact : seen > 0) &&
      (path === "/v1/chat/completions" ? done : true);
    const elapsed = performance.now() - start;
    const firstAt = first === null ? null : first - start;
    return {
      valid, elapsed, first: firstAt, seen, readEvents: times.length,
      // Mean gap between SSE events: total span over event count, independent of how the
      // bytes happen to be split across read() calls.
      gap: firstAt !== null && seen > 1 ? (elapsed - firstAt) / (seen - 1) : null,
    };
  } catch { return { valid: false, elapsed: 0, first: null, seen: 0, readEvents: 0, gap: null }; }
}
function streamStats(results, conc, extra = {}) {
  const valid = results.filter(result => result.valid).length;
  const first = results.map(result => result.first).filter(value => value !== null);
  const total = results.map(result => result.elapsed).filter(Boolean);
  const gaps = results.map(result => result.gap).filter(value => value !== null);
  const events = results.map(result => result.seen);
  const meanGap = gaps.length ? gaps.reduce((a, b) => a + b, 0) / gaps.length : null;
  return {
    ...extra,
    valid: `${valid}/${conc} valid`,
    eventsMin: events.length ? Math.min(...events) : null,
    eventsMax: events.length ? Math.max(...events) : null,
    readEventsMedian: percentile(results.map(result => result.readEvents), 0.5),
    firstChunkP50Ms: percentile(first, 0.5),
    firstChunkP99Ms: percentile(first, 0.99),
    meanChunkGapMs: meanGap === null ? null : Number(meanGap.toFixed(3)),
    totalP50Ms: percentile(total, 0.5),
    totalP99Ms: percentile(total, 0.99),
    errors: conc - valid,
  };
}
async function streamMode(conc, expectedChunks) {
  process.env.CONC = String(conc);
  const body = { ...jsonBody(), stream: true };
  const results = await runWorkers(
    conc,
    () => streamOne(body, "/v1/chat/completions", "chat.completion.chunk", expectedChunks),
  );
  return streamStats(results, conc, {
    mode: "stream", concurrency: conc, expectedChunks,
  });
}
async function translationMode(name, conc) {
  process.env.CONC = String(conc);
  const path = name === "translate-anthropic" ? "/v1/messages" : "/v1/responses";
  const body = name === "translate-anthropic"
    ? { model, max_tokens: 20, stream: true, messages: [{ role: "user", content: "hello" }] }
    : { model, stream: true, input: "hello" };
  const expected = name === "translate-anthropic" ? "content_block_delta" : "response.output_text.delta";
  const results = await runWorkers(conc, () => streamOne(body, path, expected, null));
  return streamStats(results, conc, { mode: name, concurrency: conc, expectedEvent: expected });
}
async function dashboardMode() {
  const unauthStart = performance.now();
  const unauth = await fetch(`${base}/dashboard`, { redirect: "manual" });
  const unauthBody = await unauth.arrayBuffer();
  const loginStart = performance.now();
  const login = await fetch(`${base}/api/auth/login`, {
    ...options({ password: "TEST-PASSWORD-ONLY" }),
  });
  const loginBody = await login.text();
  const cookie = login.headers.get("set-cookie")?.split(";")[0] || "";
  const dashboardHeaders = { cookie };
  const coldStart = performance.now();
  const cold = await fetch(`${base}/dashboard`, { headers: dashboardHeaders, redirect: "manual" });
  const coldBody = await cold.arrayBuffer();
  const coldHtml = Buffer.from(coldBody).toString();
  const scriptSources = [...coldHtml.matchAll(/<script[^>]+src="([^"]+)"/g)].map(m => m[1]);
  const asset = scriptSources.find(src => src.includes("/_next/static/")) || scriptSources[0] || null;
  const assetColdStart = performance.now();
  const assetCold = asset ? await fetch(base + asset, { headers: dashboardHeaders }) : null;
  if (assetCold) await assetCold.arrayBuffer();
  const assetColdEnd = performance.now();
  const assetWarmStart = performance.now();
  const assetWarm = asset ? await fetch(base + asset, { headers: dashboardHeaders }) : null;
  if (assetWarm) await assetWarm.arrayBuffer();
  const warmStart = performance.now();
  const warm = await fetch(`${base}/dashboard`, { headers: dashboardHeaders, redirect: "manual" });
  const warmBody = await warm.arrayBuffer();
  return {
    mode: "dashboard",
    unauthenticated: {
      status: unauth.status, bytes: unauthBody.byteLength, timeMs: loginStart - unauthStart,
    },
    login: { status: login.status, bytes: loginBody.length, timeMs: coldStart - loginStart },
    cold: { status: cold.status, bytes: coldBody.byteLength, timeMs: assetColdStart - coldStart },
    warm: { status: warm.status, bytes: warmBody.byteLength, timeMs: performance.now() - warmStart },
    asset: {
      path: asset, scriptSources: scriptSources.slice(0, 5),
      coldStatus: assetCold?.status || null, coldMs: assetColdEnd - assetColdStart,
      warmStatus: assetWarm?.status || null, warmMs: performance.now() - assetWarmStart,
    },
  };
}
// The client reads one chunk, pauses five seconds, then resumes. Meanwhile the mock's
// counters are sampled: `bytesWritten` is what the mock handed to its socket, `writableLength`
// what the gateway has not taken yet. A growing writableLength means the gateway stopped
// reading (backpressure reaches the upstream); a writableLength near zero while bytesWritten
// climbs to the payload size means the gateway swallowed the whole stream into its own memory.
async function backpressureMode() {
  const payload = { chunks: 2000, chunkDelayMs: 0, chunkBytes: 32768, delayMs: 0, status: 200 };
  await configure(payload);
  const pidPath = join(here, "../testkit/.scratch/run/app.pid");
  const pid = (await readFile(pidPath, "utf8")).trim();
  const rssMb = async () => {
    const kilobytes = await new Promise(resolve => execFile("ps", ["-o", "rss=", "-p", pid],
      (_, stdout) => resolve(Number(stdout.trim()))));
    return Number((kilobytes / 1024).toFixed(1));
  };
  const activeStream = async () => {
    const list = await (await fetch(`${mock}/__active`)).json();
    return list[0] || null;
  };
  const megabytes = (bytes) => Number((bytes / 1048576).toFixed(2));
  const body = JSON.stringify({ ...jsonBody(), stream: true });
  const open = () => new Promise((resolve, reject) => {
    const req = http.request(`${base}/v1/chat/completions`, {
      method: "POST",
      headers: { ...auth, "content-type": "application/json",
        "content-length": Buffer.byteLength(body) },
    }, resolve);
    req.on("error", reject);
    req.end(body);
  });
  const appRssBeforeMb = await rssMb();
  const samples = [];
  let receivedBytes = 0;
  const response = await open();
  let paused = false;
  let resumedAt = null;
  response.on("data", (chunk) => {
    receivedBytes += chunk.length;
    if (paused) return;
    paused = true;
    response.pause();
    for (const pauseMs of [0, 500, 1000, 2000, 3000, 4900]) {
      setTimeout(async () => {
        const stream = await activeStream();
        samples.push({
          pauseMs, appRssMb: await rssMb(),
          mockBytesWrittenMB: stream ? megabytes(stream.bytesWritten) : null,
          mockWritableLengthMB: stream ? megabytes(stream.writableLength) : null,
        });
      }, pauseMs);
    }
    setTimeout(() => { resumedAt = Date.now(); response.resume(); }, 5000);
  });
  const startedAt = Date.now();
  await new Promise((resolve) => response.on("end", resolve));
  await new Promise((resolve) => setTimeout(resolve, 300));
  samples.sort((a, b) => a.pauseMs - b.pauseMs);
  const pauseRss = samples.map(sample => sample.appRssMb);
  return {
    mode: "backpressure",
    payloadMB: megabytes(payload.chunks * payload.chunkBytes),
    pauseMs: 5000,
    appRssBeforeMb,
    appRssMaxDuringPauseMb: pauseRss.length ? Math.max(...pauseRss) : null,
    appRssAfterMb: await rssMb(),
    clientReceivedMB: megabytes(receivedBytes),
    totalMs: Date.now() - startedAt,
    drainAfterResumeMs: resumedAt ? Date.now() - resumedAt : null,
    samples,
  };
}
async function disconnectMode() {
  const response = await fetch(base + "/v1/chat/completions", options({ ...jsonBody(), stream: true }));
  const reader = response.body.getReader();
  let reads = 0;
  for (; reads < 10; reads += 1) {
    if ((await reader.read()).done) break;
  }
  const closedAt = Date.now();
  await reader.cancel();
  let event;
  for (let i = 0; i < 50; i += 1) {
    const list = await (await fetch(`${mock}/__events`)).json();
    event = list.at(-1);
    if (event?.type === "client-disconnect") break;
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  return {
    mode: "disconnect",
    chunksReadBeforeClose: reads,
    // Wall-clock distance from the client's close to the mock's close event (same machine).
    upstreamClosedAfterMs: event ? Date.parse(event.at) - closedAt : null,
    event,
  };
}
async function errorMode(suffix) {
  const result = await request({ ...jsonBody(), model: `${model}-${suffix}` });
  return {
    mode: "error",
    suffix,
    status: result.response.status,
    latencyMs: result.elapsed,
    body: result.text.slice(0, 300),
  };
}
const [, , mode, ...args] = process.argv;
let result;
if (mode === "json") result = await jsonMode(Number(args[1]), Number(args[3]));
else if (mode === "stream") result = await streamMode(Number(args[1]), Number(args[3]));
else if (mode === "translate-anthropic" || mode === "translate-responses") {
  result = await translationMode(mode, Number(args[1]));
} else if (mode === "dashboard") result = await dashboardMode();
else if (mode === "backpressure") result = await backpressureMode();
else if (mode === "disconnect") result = await disconnectMode();
else if (mode === "error") result = await errorMode(args[1]);
else throw new Error("usage: json|stream|translation|dashboard|backpressure|disconnect|error");
console.log(JSON.stringify(result));
