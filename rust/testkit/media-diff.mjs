// Embeddings, speech, transcription and images: the original engine against the port (rust/nr-media),
// over scripted provider answers. Compared: every request a provider would receive (method, URL,
// headers in order, body), the client's answer, the reported usage and the callbacks.
// Every key here is fake and nothing reaches the network.
// Usage: node --no-warnings rust/testkit/media-diff.mjs [case-id-prefix] [--selftest] [--node-only]
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { register } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { embeddingCases } from "./media-cases/embeddings.mjs";
import { imageCases } from "./media-cases/images.mjs";
import { routerCases } from "./media-cases/router.mjs";
import { speechCases } from "./media-cases/speech.mjs";
import { formOf, transcriptionCases } from "./media-cases/transcription.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const flags = new Set(process.argv.slice(2).filter((arg) => arg.startsWith("--")));
const only = process.argv.slice(2).find((arg) => !arg.startsWith("--"));
const print = console.log.bind(console);

const cases = [...embeddingCases(), ...imageCases(), ...speechCases(), ...transcriptionCases(), ...routerCases()];
const ids = new Set(cases.map((test) => test.id));
if (ids.size !== cases.length) throw new Error("two media cases share an id");
const wanted = cases.filter((test) => !only || test.id.startsWith(only));
if (!wanted.length) {
  print(`no media case starts with ${only}`);
  process.exit(2);
}

// ---------------------------------------------------------------- the original
register("./f2-loader.mjs", import.meta.url);
const { F2, scriptedFetch, revive } = await import("./f2-shared.mjs");
globalThis.fetch = scriptedFetch;
// A retry waits on a timer; a short one fires at once.
const realTimeout = globalThis.setTimeout;
globalThis.setTimeout = (fn, ms, ...args) => {
  const timer = realTimeout(fn, ms > 10_000 ? ms : 0, ...args);
  if (ms > 10_000) timer.unref?.();
  return timer;
};
for (const level of ["log", "info", "warn", "error", "debug"]) console[level] = () => {};

const { handleEmbeddingsCore } = await import("../../open-sse/handlers/embeddingsCore.js");
const { handleImageGenerationCore } = await import("../../open-sse/handlers/imageGenerationCore.js");
const { handleTtsCore } = await import("../../open-sse/handlers/ttsCore.js");
const speech = ({ body, modelInfo }) => handleTtsCore({ ...modelInfo, input: body.input, responseFormat: body.response_format });
const { handleSttCore } = await import("../../open-sse/handlers/sttCore.js");
const { default: codex } = await import("../../open-sse/providers/registry/codex.js");
const transcription = ({ body, modelInfo, credentials }) => handleSttCore({ ...modelInfo, formData: formOf(body.parts), credentials, sttConfig: codex.sttConfig });
const { handleSystemoneCore } = await import("../../open-sse/handlers/systemoneCore.js");
const { buildChoiceCriteria, extractPromptState, parseSystemOneRouteAnswer } = await import("../../open-sse/services/systemoneRouter.js");
// `resolveSmartChoice` without the account and the timer (src/sse/services/systemoneRouter.js).
async function router({ body, modelInfo, credentials, models }) {
  let route = null;
  const state = extractPromptState(body);
  if (models.length > 1 && state) {
    const instructions = "Which of these configured models is the most appropriate for this request?";
    const questions = { route: { type: "choice", instructions, criteria: buildChoiceCriteria(models) } };
    try {
      const result = await handleSystemoneCore({ body: { model: modelInfo.model, state, questions }, modelInfo, credentials });
      if (result.success) route = parseSystemOneRouteAnswer(await result.response.json());
    } catch { /* no decision */ }
  }
  return { success: true, response: new Response(Buffer.from(JSON.stringify(route))) };
}
const CORES = { embeddings: handleEmbeddingsCore, images: handleImageGenerationCore, speech, transcription, router };
// A sound is sent as bytes; one character per byte keeps every one of them in the comparison.
const readable = (body) => (body instanceof Uint8Array ? Buffer.from(body).toString("latin1") : body?.type === "Buffer" ? Buffer.from(body.data).toString("latin1") : body);
// The speech services keep a token for minutes: every case starts an hour after the one before it.
let hours = 0;

// Every read moves the clock by 150 ms, on both sides: the port must read it where the original does.
const CLOCK_START = 1_700_000_000_000;
let clock = CLOCK_START;
Date.now = () => (clock += 150);
// Request ids are random; the port's probe answers a fixed one.
const withoutIds = (line) => line.replace(/_reqid=\d+/g, "_reqid=N").replace(/(ses_[0-9a-f]{12})[0-9A-Za-z]{14}/g, "$1R")
  // Half of an emoji at a cut: Rust text cannot hold it.
  .replace(/\\\\ud[89ab][0-9a-f]{2}(?!\\\\ud[c-f])/g, "\ufffd").replace(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g, "ID");

const plain = (value) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));

async function runOriginal(test) {
  const rows = [];
  clock = CLOCK_START + (test.kind === "speech" ? (hours += 1) * 3_600_000 : 0);
  F2.trace.length = 0;
  F2.upstream.splice(0, Infinity, ...structuredClone(test.upstream));
  const credentials = structuredClone(test.credentials);
  let answer;
  try {
    const result = await CORES[test.kind]({
      body: revive(structuredClone(test.body)),
      modelInfo: { provider: test.provider, model: test.model },
      credentials,
      models: test.models,
      onCredentialsRefreshed: async (value) => { rows.push({ ev: "refreshed", credentials: plain(value) }); },
      onRequestSuccess: async () => { rows.push({ ev: "success" }); },
      ...(test.kind === "images" && {
        streamToClient: test.streamToClient,
        binaryOutput: test.binaryOutput,
        onUsage: async (tokens) => { rows.push({ ev: "usage", tokens: plain(tokens) }); },
      }),
    });
    const bytes = Buffer.from(await result.response.arrayBuffer());
    answer = {
      success: result.success,
      status: result.response.status,
      headers: [...result.response.headers.entries()],
      error: result.error ?? null,
      usage: plain(result.usage),
      body: bytes.toString("base64"),
    };
  } catch (error) {
    answer = { thrown: { name: error?.name ?? "Error", message: error?.message ?? String(error) } };
  }
  const sent = F2.trace
    .filter((row) => row.ev === "fetch")
    .map(({ method, url, headers, body }) => ({ method: method ?? "GET", url, headers, body: readable(body) ?? null }));
  return { id: test.id, sent, rows, answer, unused: F2.upstream.length };
}

async function runAll() {
  const lines = [];
  for (const test of wanted) lines.push(withoutIds(JSON.stringify(await runOriginal(test))));
  return lines;
}

// `looseError`: both must fail with the same status, the words may differ.
function loosen(line, test) {
  const row = JSON.parse(line);
  if (!test.looseError || row.answer.success !== false) return line;
  return JSON.stringify({ ...row, answer: { ...row.answer, error: "ANY", body: "ANY" } });
}

const node = (await runAll()).map((line, index) => loosen(line, wanted[index]));
// A case that leaves an answer unread, or asks for one more than it has, tests something else.
const wrong = node
  .map((line) => JSON.parse(line))
  .filter((row) => row.unused || JSON.stringify(row).includes("no scripted upstream step left"));
if (wrong.length) {
  print(`BAD CASES (scripted answers and requests do not match): ${wrong.map((row) => row.id).join(", ")}`);
  process.exit(2);
}

const dir = mkdtempSync(path.join(process.env.TMPDIR || os.tmpdir(), "media-diff-"));
const [input, output] = [path.join(dir, "cases.json"), path.join(dir, "rust.jsonl")];
writeFileSync(input, JSON.stringify(wanted));
writeFileSync(path.join(dir, "node.jsonl"), `${node.join("\n")}\n`);

if (flags.has("--selftest")) {
  const again = (await runAll()).map((line, index) => loosen(line, wanted[index]));
  const stable = again.every((line, index) => line === node[index]);
  const changed = node.map((line) => line.replace("\"method\":\"POST\"", "\"method\":\"PUT\""));
  const seen = changed.some((line, index) => line !== node[index]);
  print(`SELFTEST ${stable && seen ? "PASS" : "FAIL"}: ${node.length} cases, repeatable ${stable}, a changed request is seen ${seen} (${dir})`);
  process.exit(stable && seen ? 0 : 1);
}
if (flags.has("--node-only")) {
  print(`${node.length} cases recorded (${dir})`);
  process.exit(0);
}

// ---------------------------------------------------------------- the port
const args = ["run", "--quiet", "--manifest-path", "rust/nr-media/Cargo.toml", "--example", "media_probe", "--", input, output];
const run = spawnSync("cargo", args, { cwd: root, encoding: "utf8" });
if (run.status !== 0) {
  print(run.stderr);
  print(`MEDIA FAIL: the Rust probe exited ${run.status}`);
  process.exit(1);
}
const rust = withoutIds(readFileSync(output, "utf8")).trimEnd().split("\n").map((line, index) => loosen(line, wanted[index]));
if (rust.length !== node.length) {
  print(`MEDIA FAIL: ${rust.length} answers for ${node.length} cases`);
  process.exit(1);
}
const red = node.map((_, index) => index).filter((index) => node[index] !== rust[index]);
for (const index of red.slice(0, 20)) {
  const [a, b] = [node[index], rust[index]];
  let at = 0;
  while (at < a.length && a[at] === b[at]) at++;
  const cut = (text) => text.slice(Math.max(0, at - 90), at + 130);
  print(`RED ${wanted[index].id} at ${at}\n  node: ${cut(a)}\n  rust: ${cut(b)}`);
}
print(`MEDIA ${red.length ? "FAIL" : "PASS"} ${node.length - red.length}/${node.length} (${dir})`);
process.exit(red.length ? 1 : 0);
