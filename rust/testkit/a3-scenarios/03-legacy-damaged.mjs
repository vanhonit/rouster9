// A legacy db.json no released version wrote: a row that is null / a string / a number, a row
// without id, a table that is not an array. What the original's legacy import does with them
// (drop the row and abort, fail on a TypeError, or take a string as a list of characters) is
// behaviour the port must reproduce. One damaged shape per scenario: the first failure ends
// the migration. `solo`: these seed a legacy db.json of their own and stay out of `crud-all`.
// Read-only for porting agents: when one fails, fix the port, not this file.
const OPS = [{ call: "init" }, { call: "advance", args: [6000] }, { call: "dump" }];

const cases = [
  ["null-row-main", { providerConnections: [{ id: "ok1", provider: "p" }, null] }],
  ["number-row-main", { providerConnections: [5] }],
  ["string-row-main", { providerConnections: ["ab"] }],
  ["row-without-id", { providerConnections: [{ id: "ok1", provider: "p" }, { provider: "p" }] }],
  ["string-table", { providerConnections: "ab" }],
  ["object-table", { providerConnections: { a: 1 } }],
  ["number-table", { providerConnections: 5 }],
  ["null-row-keys", { apiKeys: [null] }],
  ["null-row-node", { providerNodes: [{ id: "n1", type: "custom", name: "N" }, null] }],
  ["null-row-combos", { combos: [null] }],
  ["null-custom-model", { customModels: [null] }],
  ["null-disabled", { disabled: null }],
  ["null-history-entry", { history: [null] }],
  ["null-record", { records: [null] }],
];

export default ({ w }) =>
  cases.map(([suffix, data]) => ({
    name: `legacy-damaged-${suffix}`,
    solo: true,
    ops: OPS,
    setup: (dir) => {
      w(dir, "db.json", data);
    },
  }));
