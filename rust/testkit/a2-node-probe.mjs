// Node side of the A2 differential harness (rust/testkit/a2-diff.mjs): runs the ORIGINAL
// modules, read-only. Run with: node --import ./alias-loader.mjs a2-node-probe.mjs '<ops-json>'
// Output contract: see rust/nr-paths/examples/probe.rs.
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const load = (rel) => import(pathToFileURL(path.join(repo, rel)).href);
const ops = JSON.parse(process.argv[2] || "[]");
const results = [];
const fail = (e) => ({ err: { code: e?.code ?? null, name: e?.name ?? "Error" } });
const call = (fn, op) => ("salt" in op ? fn(op.salt) : fn());

let dataDir;
for (const op of ops) {
  try {
    switch (op.op) {
      case "init":
        dataDir = await load("src/lib/dataDir.js");
        results.push({ ok: null });
        break;
      case "paths": {
        const p = await load("src/lib/db/paths.js");
        results.push({ ok: {
          DATA_DIR: dataDir.DATA_DIR, DB_DIR: p.DB_DIR, DATA_FILE: p.DATA_FILE,
          BACKUPS_DIR: p.BACKUPS_DIR,
          LEGACY_FILES: { main: p.LEGACY_FILES.main, usage: p.LEGACY_FILES.usage,
            disabled: p.LEGACY_FILES.disabled, details: p.LEGACY_FILES.details },
        } });
        break;
      }
      case "ensureDirs":
        (await load("src/lib/db/paths.js")).ensureDirs();
        results.push({ ok: null });
        break;
      case "consistent":
        results.push({ ok: await call((await load("src/shared/utils/machineId.js")).getConsistentMachineId, op) });
        break;
      case "raw":
        results.push({ ok: await (await load("src/shared/utils/machineId.js")).getRawMachineId() });
        break;
      case "machine":
        results.push({ ok: await (await load("src/shared/utils/machine.js")).getMachineId() });
        break;
      case "osse":
        results.push({ ok: await call((await load("open-sse/shared/machineId.js")).getConsistentMachineId, op) });
        break;
      case "isBrowser":
        results.push({ ok: (await load("src/shared/utils/machineId.js")).isBrowser() });
        break;
      default:
        results.push({ err: { code: "UNKNOWN_OP", name: "Error" } });
    }
  } catch (e) {
    results.push(fail(e));
    if (op.op === "init") break;
  }
}
process.stdout.write(JSON.stringify({ results }) + "\n");
