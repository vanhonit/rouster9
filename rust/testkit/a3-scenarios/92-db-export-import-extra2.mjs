// Additional export/import edge cases.
export default () => [
  {
    name: "repo-db-export-import-extra2",
    ops: [
      { call: "init" },
      { call: "exportDb", args: [] },
      { call: "exportDb", args: [null] },
      { call: "exportDb", args: ["x"] },
      { call: "importDb", args: [] },
      { call: "importDb", args: [null] },
      { call: "importDb", args: ["x"] },
      { call: "importDb", args: [{ settings: 7, providerConnections: null, providerNodes: null, proxyPools: null, apiKeys: [], combos: [], modelAliases: [], customModels: [], mitmAlias: [], pricing: [] }] },
      { call: "importDb", args: [{ apiKeys: [{ id: "invalid", key: "k", access: { restricted: "x" } }] }] },
      { call: "dump" },
    ],
  },
];
