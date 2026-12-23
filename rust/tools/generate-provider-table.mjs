// Writes the verbatim `PROVIDERS` table of open-sse/providers/index.js into the shared crate
// (rust/nr-xlate-shared/src/providers_registry/data.rs, ADR-041). Run it after every upstream pull.
// Usage (from rust/testkit): node --import ./f2-loader-register.mjs ../tools/generate-provider-table.mjs [--check]
// `--check` writes nothing, names the providers that differ and exits 1 when there are any.
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { PROVIDERS } from "../../open-sse/providers/index.js";

const file = fileURLToPath(new URL("../nr-xlate-shared/src/providers_registry/data.rs", import.meta.url));
const source = readFileSync(file, "utf8");
const table = /(pub const PROVIDERS: &str = r(#+)")([\s\S]*?)("\2;)/;
const found = source.match(table);
if (!found) throw new Error("the PROVIDERS literal was not found in data.rs");

const text = JSON.stringify(PROVIDERS);
if (text.includes(`"${found[2]}`)) throw new Error("the raw string fence is too short");
const old = JSON.parse(found[3]);
const ids = [...new Set([...Object.keys(old), ...Object.keys(PROVIDERS)])];
const changed = ids.filter((id) => JSON.stringify(old[id]) !== JSON.stringify(PROVIDERS[id]));
console.log(`${Object.keys(PROVIDERS).length} providers, ${changed.length} differ: ${changed.join(" ")}`);
const inStep = found[3] === text;
if (process.argv.includes("--check")) process.exit(inStep ? 0 : 1);
writeFileSync(file, source.replace(table, (_, open, _fence, _old, close) => open + text + close));
