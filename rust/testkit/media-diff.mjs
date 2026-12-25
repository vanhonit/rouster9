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

const root = fileURLToPath(new URL("../..", import.meta.url));
const flags = new Set(process.argv.slice(2).filter((arg) => arg.startsWith("--")));
const only = process.argv.slice(2).find((arg) => !arg.startsWith("--"));
const print = console.log.bind(console);

const cases = [...embeddingCases()];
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
const CORES = { embeddings: handleEmbeddingsCore };

const plain = (value) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));

async function runOriginal(test) {
  const rows = [];
  F2.trace.length = 0;
  F2.upstream.splice(0, Infinity, ...structuredClone(test.upstream));
  const credentials = structuredClone(test.credentials);
  let answer;
  try {
    const result = await CORES[test.kind]({
      body: revive(structuredClone(test.body)),
      modelInfo: { provider: test.provider, model: test.model },
      credentials,
      onCredentialsRefreshed: async (value) => { rows.push({ ev: "refreshed", credentials: plain(value) }); },
      onRequestSuccess: async () => { rows.push({ ev: "success" }); },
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
    .map(({ method, url, headers, body }) => ({ method: method ?? "GET", url, headers, body: body ?? null }));
  return { id: test.id, sent, rows, answer, unused: F2.upstream.length };
}

async function runAll() {
  const lines = [];
  for (const test of wanted) lines.push(JSON.stringify(await runOriginal(test)));
  return lines;
}

const node = await runAll();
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
  const again = await runAll();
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
const rust = readFileSync(output, "utf8").trimEnd().split("\n");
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
