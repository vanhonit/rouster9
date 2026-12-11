// Scenario files of this directory: one file per ported repository, written by the agent that
// ports it (so parallel work never edits a3-diff.mjs). Each `*.mjs` that does not start with `_`
// default-exports a scenario, an array of scenarios, or a function `(helpers) => ...` with
// `helpers = { w, seedOldSchema }` (the fixture helpers of a3-diff.mjs).
//
//   export default ({ w }) => ({
//     name: "repo-<name>",
//     ops: [{ call: "init" }, { call: "fn", args: [...], as: "var" }, ..., { call: "dump" }],
//     setup: (dataDir) => { w(dataDir, "db.json", { ...fake data }); },   // optional
//   });
//
// Besides the file's own scenarios, `crud-all` runs every file's ops (in file-name order) over
// ONE database: the integration check across repositories. Its `setup` runs every file's setup
// on that one database, so a setup that writes rows directly must tolerate a row another setup
// wrote before (`INSERT OR IGNORE`, `CREATE TABLE IF NOT EXISTS`): the first value stays.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export async function loadScenarioFiles(helpers) {
  const dir = path.dirname(fileURLToPath(import.meta.url));
  const out = [];
  const files = fs.existsSync(dir)
    ? fs.readdirSync(dir).filter((n) => n.endsWith(".mjs") && !n.startsWith("_")).sort()
    : [];
  for (const f of files) {
    // A file that is being written or is malformed must not stop the other scenarios; it is
    // skipped loudly, and its own author sees the message.
    try {
      const mod = await import(pathToFileURL(path.join(dir, f)).href);
      const def = mod.default;
      if (def === undefined) throw new Error(`no default export`);
      const got = typeof def === "function" ? await def(helpers) : def;
      const list = Array.isArray(got) ? got : [got];
      for (const s of list) {
        if (!s?.name || !Array.isArray(s.ops)) throw new Error(`scenario without name/ops (${s?.name})`);
        if (s.ops[0]?.call !== "init") throw new Error(`${s.name}: first op must be init`);
      }
      out.push(...list);
    } catch (e) {
      console.error(`a3-scenarios: SKIPPED ${f}: ${e.message}`);
    }
  }
  if (out.length) {
    // A scenario with `solo: true` keeps its ops and its setup out of `crud-all`: it is for a
    // database of its own (the migration scenarios seed a legacy db.json).
    const shared = out.filter((s) => !s.solo);
    const setups = shared.map((s) => s.setup).filter(Boolean);
    const ops = [{ call: "init" }];
    for (const s of shared) ops.push(...s.ops.filter((op) => !["init", "dump"].includes(op.call)));
    ops.push({ call: "advance", args: [6000] }, { call: "dump" });
    out.push({
      name: "crud-all",
      ops,
      setup: setups.length ? (dataDir) => { for (const s of setups) s(dataDir); } : undefined,
    });
  }
  return out;
}
