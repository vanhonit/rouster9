// The logical content of a SQLite file as text, for the A3 harness: `sqlite_master` rows and
// every table's rows, canonical JSON, rows sorted by text. Page layout and WAL are ignored.
// Usage: node a3-dump.mjs <db-file>   (prints the dump to stdout)
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath, pathToFileURL } from "node:url";
import path from "node:path";

const { encode } = await import(pathToFileURL(path.join(path.dirname(fileURLToPath(import.meta.url)), "a3-shared.mjs")).href);
const file = process.argv[2];
const db = new DatabaseSync(file, { readOnly: false });
db.exec("PRAGMA wal_checkpoint(TRUNCATE)");
const rows = (sql) => db.prepare(sql).all().map((r) => ({ ...r }));
let out = "";
for (const m of rows("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY name")) {
  out += `M ${encode(m)}\n`;
}
const tables = rows("SELECT name FROM sqlite_master WHERE type='table' AND name <> 'sqlite_sequence' ORDER BY name").map((r) => r.name);
for (const t of tables) {
  const lines = rows(`SELECT * FROM ${t}`).map((r) => `R ${t} ${encode(r)}`).sort();
  out += lines.length ? lines.join("\n") + "\n" : "";
}
db.close();
process.stdout.write(out);
