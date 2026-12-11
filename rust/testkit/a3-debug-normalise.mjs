// Debug helper for a3-diff.mjs: normalise two kept sandboxes and print where they differ.
// Usage: node rust/testkit/a3-debug-normalise.mjs <runRoot> <scenario> [--full]
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { makeNormaliser } from "./a3-norm.mjs";
import { fileURLToPath } from "node:url";

const testkit = path.dirname(fileURLToPath(import.meta.url));
const [runRoot, name] = process.argv.slice(2);
const full = process.argv.includes("--full");
const UUID_RE = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;
const read = (f) => (fs.existsSync(f) ? fs.readFileSync(f, "utf8") : "");
const dataDirOf = (root) => path.join(root, "home", ".9router");
const dumpOf = (root) => {
  const file = path.join(dataDirOf(root), "db", "data.sqlite");
  if (!fs.existsSync(file)) return "<no db file>";
  const r = spawnSync(process.execPath, ["--no-warnings", path.join(testkit, "a3-dump.mjs"), file], { encoding: "utf8" });
  return r.status === 0 ? r.stdout : `<dump failed ${r.status}: ${r.stderr.slice(0, 300)}>`;
};
const backupsOf = (root) => {
  const dir = path.join(dataDirOf(root), "db", "backups");
  if (!fs.existsSync(dir)) return "<no backups dir>";
  let out = "";
  for (const n of fs.readdirSync(dir, { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name).sort()) {
    const f = path.join(dir, n);
    const files = fs.readdirSync(f).sort().join(",");
    let dump = "";
    if (fs.existsSync(path.join(f, "data.sqlite"))) {
      const r = spawnSync(process.execPath, ["--no-warnings", path.join(testkit, "a3-dump.mjs"), path.join(f, "data.sqlite")], { encoding: "utf8" });
      dump = r.status === 0 ? r.stdout : `<dump failed ${r.status}: ${r.stderr.slice(0, 300)}>`;
    }
    out += `== ${n} [${files}]\n${dump}`;
  }
  return out;
};
const render = (root) => {
  const norm = makeNormaliser();
  return [["# trace", read(path.join(root, "trace.jsonl"))], ["# results", read(path.join(root, "results.jsonl"))], ["# dump", dumpOf(root)], ["# backups", backupsOf(root)]]
    .map(([h, t]) => `${h}\n${norm(t).trimEnd()}\n`).join("");
};
const a = render(path.join(runRoot, name, "node"));
const b = render(path.join(runRoot, name, "rust"));
const [al, bl] = [a.split("\n"), b.split("\n")];
console.log(`lines node=${al.length} rust=${bl.length}`);
let shown = 0;
for (let i = 0; i < Math.max(al.length, bl.length) && shown < (full ? 1e9 : 3); i++) {
  if (al[i] !== bl[i]) {
    let k = 0; while (al[i]?.[k] === bl[i]?.[k]) k++;
    console.log(`--- line ${i + 1} (first diff at char ${k})`);
    console.log("node:", JSON.stringify(al[i]?.slice(Math.max(0, k - 160), k + 200)));
    console.log("rust:", JSON.stringify(bl[i]?.slice(Math.max(0, k - 160), k + 200)));
    shown++;
  }
}
if (!shown) console.log("IDENTICAL"); else console.log(`lines node=${al.length} rust=${bl.length}`);
