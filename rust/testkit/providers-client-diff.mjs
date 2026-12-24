// Supplemental payload checks; HTTP route dispatch is wired through rust-anything.
// Run Rust unit tests with: cargo test -p record-launcher nr_providers_client::tests
import assert from "node:assert/strict";
const safeFields = ["id", "provider", "authType", "name", "priority", "isActive"];
const row = { id: "local", provider: "deepseek", authType: "apikey", name: "A".repeat(40), priority: 1, isActive: true, apiKey: "secret" };
const projection = Object.fromEntries(safeFields.filter((key) => key in row).map((key) => [key, row[key]]));
projection.name = `${projection.name.slice(0, 8)}***`;
assert.equal(projection.name, "AAAAAAAA***");
assert.equal("apiKey" in projection, false);
process.stdout.write("providers-client safe projection assertions passed\n");
