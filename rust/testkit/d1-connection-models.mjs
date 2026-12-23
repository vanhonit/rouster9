// D1 differential harness: the CONNECTION-DRIVEN per-provider path of buildModelsList(['llm'])
// (route.js 493-701) vs the Rust port (rust/nr-catalog examples/d1_connection.rs), over a seeded
// matrix. Out-of-scope cases assert the typed `{"unsupported": "<reason>"}` boundary instead.
//
// Usage (from rust/testkit): node --import ./d1-loader-register.mjs d1-connection-models.mjs
// Every seeded credential is a masked fake ("***"); the harness never stores real secrets.
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

if (!process.execArgv.some((arg) => arg.includes("d1-loader-register"))) {
  console.error("Usage (from rust/testkit): node --import ./d1-loader-register.mjs d1-connection-models.mjs");
  process.exit(2);
}

const testkit = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(testkit, "../..");
const scratchRoot = "/Users/honnguyen/.hermes/cache/scratch";
mkdirSync(scratchRoot, { recursive: true });
const realHome = process.env.HOME;
const scratch = mkdtempSync(path.join(scratchRoot, "d1-connection-"));

// Isolated environment BEFORE the app modules load: no real credentials or data dir.
process.env.HOME = scratch;
process.env.DATA_DIR = path.join(scratch, "data");
mkdirSync(process.env.DATA_DIR, { recursive: true });
process.env.A3_TRACE = path.join(scratch, "db-trace.jsonl");

// No network, ever: every live resolver and compatible-provider fetch must fail offline.
globalThis.fetch = () => Promise.reject(new Error("offline"));

const load = (rel) => import(pathToFileURL(path.join(repo, rel)).href);
const artifact = JSON.parse(
  readFileSync(path.join(repo, "rust/nr-catalog/data/provider_registry.normalized.json"), "utf8"),
);
const modelIds = (providerId) => artifact.providers.find((p) => p.id === providerId).models.map((m) => m.id);

const cargo = process.env.CARGO || "cargo";
const manifestPath = path.join(repo, "rust/nr-catalog/Cargo.toml");

const results = [];
let caseNo = 0;

function compareRaw(originalRaw, rustRaw) {
  if (originalRaw === rustRaw) return { verdict: "exact", diffs: [] };
  const original = JSON.parse(originalRaw);
  const rust = JSON.parse(rustRaw);
  const sameObjects = JSON.stringify(original.data) === JSON.stringify(rust.data);
  const sameKeyOrder =
    original.data.length === rust.data.length &&
    original.data.every(
      (m, i) => rust.data[i] && JSON.stringify(Object.keys(m)) === JSON.stringify(Object.keys(rust.data[i])),
    );
  const diffs = [];
  const n = Math.max(original.data.length, rust.data.length);
  for (let i = 0; i < n && diffs.length < 6; i += 1) {
    if (JSON.stringify(original.data[i]) !== JSON.stringify(rust.data[i])) {
      diffs.push({ index: i, original: original.data[i], rust: rust.data[i] });
    }
  }
  const verdict = sameObjects ? (sameKeyOrder ? "equal-with-key-order" : "equal-key-order-differs") : "differ";
  return { verdict, diffs, original_count: original.data.length, rust_count: rust.data.length };
}

async function runCase(name, { seed, expectUnsupported }) {
  caseNo += 1;
  for (const table of ["providerConnections", "combos", "kv"]) {
    adapter.run(`DELETE FROM ${table}`);
  }
  await seed(repos);

  const originalFile = path.join(scratch, `case-${caseNo}-original.json`);
  const rustFile = path.join(scratch, `case-${caseNo}-rust.json`);
  const route = await routeModule;
  const list = await route.buildModelsList(["llm"], { skipDynamicFetch: true });
  writeFileSync(originalFile, JSON.stringify({ object: "list", data: list }));

  const args = [
    "run",
    "--quiet",
    "--manifest-path",
    manifestPath,
    "--example",
    "d1_connection",
    "--",
    process.env.DATA_DIR,
    rustFile,
  ];
  if (expectUnsupported?.strictLiveResolvers) args.push("strict");
  const run = spawnSync(cargo, args, {
    encoding: "utf8",
    // The Rust toolchain needs the real HOME (rustup); the probe reads only DATA_DIR.
    env: { ...process.env, HOME: realHome },
  });
  if (run.status !== 0) {
    results.push({ name, verdict: "probe-failed", stderr: run.stderr.slice(0, 800) });
    return;
  }
  const originalRaw = readFileSync(originalFile, "utf8");
  const rustRaw = readFileSync(rustFile, "utf8");
  const rust = JSON.parse(rustRaw);

  if (rust.unsupported !== undefined) {
    const reasonOk = expectUnsupported?.reason ? rust.unsupported === expectUnsupported.reason : true;
    results.push({
      name,
      verdict: expectUnsupported && reasonOk ? "unsupported" : "unexpected-unsupported",
      reason: rust.unsupported,
      expected_reason: expectUnsupported?.reason ?? null,
      original_count: JSON.parse(originalRaw).data.length,
    });
    return;
  }
  if (expectUnsupported) {
    results.push({ name, verdict: "expected-unsupported-but-got-list", rust_count: JSON.parse(rustRaw).data.length });
    return;
  }
  const cmp = compareRaw(originalRaw, rustRaw);
  results.push({ name, ...cmp });
}

// ---- app module handles ----
const driver = await load("src/lib/db/driver.js");
const adapter = await driver.getAdapter(); // opens the fresh DB and runs the real migrations
const [connectionsRepo, aliasRepo, disabledRepo, combosRepo] = await Promise.all([
  load("src/lib/db/repos/connectionsRepo.js"),
  load("src/lib/db/repos/aliasRepo.js"),
  load("src/lib/db/repos/disabledModelsRepo.js"),
  load("src/lib/db/repos/combosRepo.js"),
]);
const routeModule = load("src/app/api/v1/models/route.js");
const repos = { connectionsRepo, aliasRepo, disabledRepo, combosRepo };
await routeModule; // finish ALL app imports first...
// ...because importing route.js REPLACES globalThis.fetch (one of its transitive imports
// re-patches it). The resolvers read `fetch` at call time, so re-arm the offline override now.
globalThis.fetch = () => Promise.reject(new Error("offline"));

const deepseekIds = modelIds("deepseek");
const oczIds = modelIds("opencode-zen");

const apikey = (provider, name, psd) => ({
  provider,
  authType: "apikey",
  name,
  apiKey: "***", // masked fake: /v1/models never reads the key
  ...(psd ? { providerSpecificData: psd } : {}),
});

// (1) one active registry-provider connection with enabledModels = a subset of its static ids
await runCase("01-deepseek-enabled-subset", {
  seed: async (r) => {
    await r.connectionsRepo.createProviderConnection(
      apikey("deepseek", "seed-a", { enabledModels: deepseekIds.slice(0, 2) }),
    );
  },
});

// (2) same with a prefix override
await runCase("02-deepseek-prefix-override", {
  seed: async (r) => {
    await r.connectionsRepo.createProviderConnection(
      apikey("deepseek", "seed-a", { prefix: "pfx", enabledModels: deepseekIds.slice(0, 2) }),
    );
  },
});

// (3) two connections for one provider, first (priority 1) wins
await runCase("03-first-connection-wins", {
  seed: async (r) => {
    await r.connectionsRepo.createProviderConnection(
      apikey("deepseek", "seed-a", { enabledModels: deepseekIds.slice(0, 1) }),
    );
    await r.connectionsRepo.createProviderConnection(
      apikey("deepseek", "seed-b", { prefix: "second", enabledModels: deepseekIds.slice(1, 2) }),
    );
  },
});

// (4) only an inactive connection -> the zero-connection static fallback (plus customs)
await runCase("04-inactive-connection-only", {
  seed: async (r) => {
    const conn = apikey("deepseek", "seed-a", { prefix: "ghost" });
    const created = await r.connectionsRepo.createProviderConnection({ ...conn, isActive: false });
    if (created?.isActive !== false) throw new Error("seed failed: connection not inactive");
  },
});

// (5) a provider whose uiProviders serviceKinds exclude llm (coqui is tts-only)
await runCase("05-non-llm-provider-skipped", {
  seed: async (r) => {
    await r.connectionsRepo.createProviderConnection(apikey("coqui", "seed-tts"));
  },
});

// (6) a noAuth free provider with NO live resolver and NO connection:
//     mimo-free (ui alias mmf, static model mimo-auto) joins via the `{id:"noauth"}` pseudo-
//     connection; opencode (has a live resolver) must fall back to its static ids offline.
await runCase("06-noauth-free-provider-mimo-free", {
  seed: async (r) => {
    await r.connectionsRepo.createProviderConnection(
      apikey("opencode-zen", "seed-ocz", { enabledModels: oczIds.slice(0, 1) }),
    );
  },
});

// (7) disabled under outputAlias, staticAlias and providerId (prefix makes all three distinct)
for (const disabledAlias of ["pfx2", "ocz", "opencode-zen"]) {
  await runCase(`07-disabled-under-${disabledAlias}`, {
    seed: async (r) => {
      await r.connectionsRepo.createProviderConnection(
        apikey("opencode-zen", "seed-ocz", { prefix: "pfx2", enabledModels: oczIds.slice(0, 1) }),
      );
      await r.disabledRepo.disableModels(disabledAlias, [oczIds[0]]);
    },
  });
}

// (8) enabledModels with non-string and blank entries (an id that only the static resolver
// knows is compared byte for byte in case 12d)
await runCase("08-enabled-models-noise-filtered", {
  seed: async (r) => {
    await r.connectionsRepo.createProviderConnection(
      apikey("opencode-zen", "seed-ocz", {
        enabledModels: [42, null, "   ", oczIds[0], oczIds[0], oczIds[1]],
      }),
    );
  },
});

// (9) a model alias targeting a static id via the providerId/ prefix
await runCase("09-model-alias-providerid-prefix", {
  seed: async (r) => {
    await r.connectionsRepo.createProviderConnection(
      apikey("opencode-zen", "seed-ocz", { enabledModels: oczIds.slice(0, 1) }),
    );
    await r.aliasRepo.setModelAlias("d1-alias", `opencode-zen/${oczIds[1]}`);
    await r.aliasRepo.setModelAlias("d1-alias-other", "unrelated-provider/whatever");
    await r.aliasRepo.setModelAlias("d1-alias-plain", "no-slash-id");
  },
});

// (10) a custom model whose id is a static id of that provider (imageToText: vision caps + static limits)
await runCase("10-custom-model-static-id-imagetotext", {
  seed: async (r) => {
    await r.connectionsRepo.createProviderConnection(
      apikey("opencode-zen", "seed-ocz", { enabledModels: oczIds.slice(0, 1) }),
    );
    await r.aliasRepo.addCustomModel({
      providerAlias: "ocz",
      id: oczIds[1],
      type: "imageToText",
      name: "d1-custom-vision",
    });
    await r.aliasRepo.addCustomModel({
      providerAlias: "unrelated",
      id: "not-for-this-provider",
      type: "llm",
      name: "d1-custom-other",
    });
  },
});

// (11) zero connections — regression: equals the static fallback (d1-static-models.mjs scope)
await runCase("11-zero-connections-static-fallback", {
  seed: async () => {},
});

// (12) out-of-scope cases: the Rust side must return the typed Unsupported reason
await runCase("12a-unsupported-compatible-provider", {
  seed: async (r) => {
    await r.connectionsRepo.createProviderConnection(apikey("openai-compatible-demo", "seed-compat"));
  },
  expectUnsupported: { reason: "compatible provider: openai-compatible-demo" },
});

await runCase("12b-unsupported-live-resolver-without-enabled", {
  seed: async (r) => {
    await r.connectionsRepo.createProviderConnection(apikey("opencode", "seed-oc"));
  },
  expectUnsupported: {
    reason: "live model resolver without explicit enabledModels: opencode",
    strictLiveResolvers: true,
  },
});

// (12c) combos come first: seats by UI alias, registry alias and id, a thinking level, nested,
// cyclic, unknown and slashless seats, no seats, and the web kinds that the llm list leaves out.
const seatAliases = [
  ...new Set(artifact.uiProviders.map((p) => p.alias).filter(Boolean)),
  ...artifact.providers.map((p) => p.aliases[0] ?? p.id),
];
const comboSeeds = [
  ["one-seat", [`deepseek/${deepseekIds[0]}`]],
  ["thinking", ["cc/claude-opus-4-5 (high)", "cx/gpt-5.1(max) ", "cc/odd()", "cc/two(a)(b)"]],
  ["mixed", ["openai/gpt-4o", "gemini/gemini-2.5-pro", "unknown/some-model", "gpt-4o", "/lead"]],
  ["nested", ["one-seat", "mixed", "cc/claude-sonnet-4-5"]],
  ["loop-a", ["loop-b", "openai/gpt-4o"]],
  ["loop-b", ["loop-a", "deepseek/deepseek-chat"]],
  ["self", ["self"]],
  ["empty", []],
  ["search", ["exa"], "webSearch"],
  ...seatAliases.map((alias, i) => [`alias-${i}`, [`${alias}/claude-sonnet-4-5`, `${alias}/x`]]),
];
for (const connected of [true, false]) {
  await runCase(`12c-combos-${connected ? "connected" : "static"}`, {
    seed: async (r) => {
      if (connected) {
        await r.connectionsRepo.createProviderConnection(
          apikey("deepseek", "seed-a", { enabledModels: deepseekIds.slice(0, 1) }),
        );
      }
      for (const [name, models, kind] of comboSeeds) await r.combosRepo.createCombo({ name, models, kind });
    },
  });
}

await runCase("12e-compatible-with-enabled-models", {
  seed: async (r) => {
    const enabledModels = ["claude-opus-4-5", "demo/gpt-4o", "stable-diffusion-3", "x"];
    await r.connectionsRepo.createProviderConnection(
      apikey("openai-compatible-demo", "seed-compat", { prefix: "demo", enabledModels }),
    );
  },
});

// (12d) unknown ids that only the static resolver can resolve: the floor, a family pattern,
// an exact entry through the glm normalisation and the vision heuristic, compared byte for byte.
// (It was the `model id requires pattern capabilities` refusal until D1 stage 3c-1 ported the
// resolver: the boundary no longer exists, so the case became an exact one.)
await runCase("12d-pattern-capabilities-resolved", {
  seed: async (r) => {
    await r.connectionsRepo.createProviderConnection(
      apikey("deepseek", "seed-a", {
        enabledModels: [
          "d1-unknown-model-x",
          "deepseek-v4-flash-x",
          "acme/claude-opus-5-x",
          "my-vl-model",
          "glm-5-2",
          "vendor/glm-5-2",
        ],
      }),
    );
  },
});

// ---- totals ----
const BYTE_VERDICTS = ["exact", "equal-with-key-order", "differ", "equal-key-order-differs"];
const byteCases = results.filter((r) => BYTE_VERDICTS.includes(r.verdict));
const unsupportedCases = results.filter((r) => r.verdict === "unsupported");
const exact = byteCases.filter((r) => r.verdict === "exact").length;
const keyOrder = byteCases.filter((r) => r.verdict === "equal-with-key-order").length;
const broken = results.filter(
  (r) =>
    r.verdict === "probe-failed" ||
    r.verdict === "unexpected-unsupported" ||
    r.verdict === "expected-unsupported-but-got-list",
);
const summary = {
  scratch,
  totals: {
    cases: results.length,
    byte_cases: byteCases.length,
    exact,
    equal_with_key_order: keyOrder,
    unsupported: unsupportedCases.length,
    mismatch: byteCases.length - exact - keyOrder,
  },
  results,
};
console.log(JSON.stringify(summary, null, 2));
// 12a (compatible provider) and 12b (live resolver), both without enabledModels.
const EXPECTED_UNSUPPORTED = 2;
const ok =
  broken.length === 0 &&
  byteCases.length - exact - keyOrder === 0 &&
  unsupportedCases.length === EXPECTED_UNSUPPORTED;
process.exit(ok ? 0 : 1);
