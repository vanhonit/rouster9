// One request test for every provider the original serves with its shared executor in the OpenAI
// or Claude format: each endpoint, streaming and not, through the original and through Rust.
// Compares every trace row (URL, headers, body, answer). Scenarios live in the scratch directory.
// Usage: node --import ./rust/testkit/alias-loader.mjs rust/testkit/f2-provider-sweep.mjs [id...]
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { PROVIDERS } from "../../open-sse/config/providers.js";
import { hasSpecializedExecutor } from "../../open-sse/executors/index.js";
import REGISTRY from "../../open-sse/providers/registry/index.js";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const dir = join(homedir(), ".hermes/cache/scratch", `f2-sweep-${process.pid}`);
mkdirSync(dir, { recursive: true });
const only = process.argv.slice(2);
const entries = (Array.isArray(REGISTRY) ? REGISTRY : Object.values(REGISTRY)).filter(({ id }) => {
  const config = PROVIDERS[id];
  return config && !hasSpecializedExecutor(id) && ["openai", "claude"].includes(config.format || "openai")
    && (!only.length || only.includes(id));
});

function scenario({ id, models = [] }) {
  const model = models[0]?.id || "test-model";
  const calls = [];
  const upstream = [];
  for (const runtimeTransport of [undefined, ...(PROVIDERS[id].transports || [])]) {
    for (const stream of [false, true]) {
      calls.push({
        model, stream, proxyOptions: null,
        body: { model, max_tokens: 16, stream, messages: [{ role: "user", content: "hi" }] },
        credentials: {
          apiKey: "sk-test-key", connectionId: "conn-test", providerSpecificData: { accountId: "acc-test" },
          ...(runtimeTransport ? { runtimeTransport } : {}),
        },
      });
      upstream.push(stream
        ? { status: 200, headers: { "content-type": "text/event-stream" }, body: "data: [DONE]\n\n" }
        : { status: 200, headers: { "content-type": "application/json" }, body: "{\"choices\":[]}" });
    }
  }
  return { name: `sweep-${id}`, exec: "registry", provider: id, calls, log: true, clockStart: 1700000000000, seed: 20261222, upstream };
}

function capped(args) {
  for (let attempt = 0; ; attempt++) {
    const result = spawnSync("bash", ["rust/testkit/heavy.sh", "--", ...args], { cwd: repo, encoding: "utf8" });
    if (result.status === 0) return null;
    if (result.status !== 95 || attempt === 8) return (result.stderr || result.stdout || "").trim().slice(-300);
    spawnSync("sleep", ["15"]);
  }
}

const passed = [];
for (const entry of entries) {
  const [input, nodeOut, rustOut] = ["json", "node.jsonl", "rust.jsonl"].map((ext) => join(dir, `${entry.id}.${ext}`));
  writeFileSync(input, JSON.stringify(scenario(entry)));
  const error = capped(["node", "--import", "./rust/testkit/f2-loader-register.mjs", "--import", "./rust/testkit/crypto-global-register.mjs", "rust/testkit/f2-node-probe.mjs", "scenario", input, nodeOut])
    || capped(["cargo", "run", "--quiet", "--manifest-path", "rust/nr-executors/Cargo.toml", "--example", "f2_exec_probe", "--", input, rustOut]);
  if (error) { console.log(`ERROR ${entry.id}: ${error}`); continue; }
  const [node, rust] = [nodeOut, rustOut].map((path) => readFileSync(path, "utf8").trimEnd().split("\n"));
  const at = Array.from({ length: Math.max(node.length, rust.length) }).findIndex((_, index) => node[index] !== rust[index]);
  const responses = (entry.models || []).some((model) => model.targetFormat === "openai-responses");
  if (at >= 0) console.log(`RED ${entry.id} row ${at + 1}\n  Node: ${node[at]?.slice(0, 500)}\n  Rust: ${rust[at]?.slice(0, 500)}`);
  else passed.push(entry.id + (PROVIDERS[entry.id].forceStream ? " [forceStream]" : "") + (responses ? " [responses models]" : ""));
}
console.log(`same: ${passed.join(", ")}`);
console.log(`F2 PROVIDER SWEEP ${passed.length}/${entries.length}`);
process.exitCode = passed.length === entries.length ? 0 : 1;
