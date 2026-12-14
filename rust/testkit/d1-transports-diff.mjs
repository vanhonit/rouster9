#!/usr/bin/env node
// D1 transport/thinking-format proof. Run from rust/testkit:
// node --import ./d1-loader-register.mjs d1-transports-diff.mjs
import { spawnSync } from "node:child_process";
import { pathToFileURL, fileURLToPath } from "node:url";
import path from "node:path";

if (!process.execArgv.some((arg) => arg.includes("d1-loader-register"))) {
  console.error("Usage: node --import ./d1-loader-register.mjs d1-transports-diff.mjs");
  process.exit(2);
}
const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const { PROVIDERS } = await import(pathToFileURL(path.join(repo, "open-sse/providers/index.js")));
const artifact = JSON.parse(
  await (await import("node:fs/promises")).readFile(
    path.join(repo, "rust/nr-catalog/data/provider_registry.normalized.json"),
    "utf8",
  ),
);
const expected = artifact.providers.map(({ id }) => {
  const provider = PROVIDERS[id] || {};
  return {
    id,
    thinkingFormat: provider.thinkingFormat ?? null,
    transports: (provider.transports || []).map((transport) => ({
      format: transport.format ?? null,
      thinkingFormat: transport.thinkingFormat ?? null,
    })),
  };
});
const run = spawnSync(
  "cargo",
  ["run", "--quiet", "--example", "d1_transports"],
  { cwd: path.join(repo, "rust/nr-catalog"), encoding: "utf8" },
);
if (run.status !== 0) {
  console.error(run.stderr);
  process.exit(1);
}
const actual = JSON.parse(run.stdout);
const actualById = new Map(actual.map((provider) => [provider.id, provider]));
let equal = actual.length === expected.length;
for (const provider of expected) {
  const rust = actualById.get(provider.id);
  if (!rust || rust.thinkingFormat !== provider.thinkingFormat) equal = false;
  const rustTransports = rust?.transports || [];
  if (rustTransports.length !== provider.transports.length) equal = false;
  for (const [index, transport] of provider.transports.entries()) {
    const rustTransport = rustTransports[index];
    if (rustTransport?.format !== transport.format) equal = false;
    if (rustTransport?.thinkingFormat !== transport.thinkingFormat) equal = false;
  }
}
console.log(`providers: ${equal ? expected.length : 0} of ${expected.length} equal`);
process.exit(equal ? 0 : 1);
