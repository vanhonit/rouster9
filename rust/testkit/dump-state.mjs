// Dump deterministic state; log.txt is included because it stores per-request usage logs.
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const root = "/Users/honnguyen/Workspace/9router";
const statePath = `${root}/rust/testkit/.scratch/record/current.json`;
const state = JSON.parse(readFileSync(statePath, "utf8"));
const upstream = await fetch("http://127.0.0.1:20240/__requests").then(r => r.json());
const requests = upstream.map(item => {
  const headers = Object.fromEntries(Object.entries(item.headers || {}).sort());
  if (headers.authorization) headers.authorization = "REDACTED";
  return { body: item.body, headers, method: item.method, path: item.path };
});
await fetch("http://127.0.0.1:20240/__requests", { method: "DELETE" });
const files = {};
const usageDir = join(state.home, ".9router");
for (const name of ["usage.json", "log.txt"]) {
  const path = join(usageDir, name);
  if (existsSync(path)) files[name] = readFileSync(path, "utf8");
}
const dbPath = join(state.data, "db", "data.sqlite");
let tables = [];
if (existsSync(dbPath)) {
  const { DatabaseSync } = await import("node:sqlite");
  const db = new DatabaseSync(dbPath, { readOnly: true });
  for (const table of ["usageHistory", "usageDaily", "requestDetails"]) {
    try {
      const rows = db.prepare(`SELECT * FROM ${table}`).all();
      tables.push({ rows, table });
    } catch {}
  }
  db.close();
}
const secretKey = /authorization|api[-_]?key|token|secret|password|cookie|key$/i;
const redact = (value, key = "") => {
  if (key !== "id" && secretKey.test(key)) return "REDACTED";
  if (Array.isArray(value)) return value.map(item => redact(item));
  if (!value || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value)
    .filter(([name]) => !/(timestamp|createdAt|updatedAt|date|time)/i.test(name))
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([name, item]) => [name, redact(item, name)]));
};
console.log(JSON.stringify(redact({ requests, files, tables }), null, 2));
