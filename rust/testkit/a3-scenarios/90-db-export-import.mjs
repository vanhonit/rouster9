// Contract scenarios for the A3 port (generated from CRUD_OPS in a3-diff.mjs; one scenario per
// repository). Read-only for the porting agent: when one fails, fix the port, not this file.
export default () => [
  {
    name: "repo-db-export-import",
    ops: [
      {"call":"init"},
      {"call":"exportDb","as":"exp"},
      {"call":"importDb","args":[null]},
      {"call":"importDb","args":[[]]},
      {"call":"importDb","args":[{"apiKeys":[{"id":"x","key":"k","access":{"restricted":"yes"}}]}]},
      {"call":"importDb","args":[{"settings":{"a":1},"providerConnections":[{"id":"ic1","provider":"ip","authType":"apikey","name":"N","extra":1},{"id":"ic2","provider":"ip","isActive":false}],"providerNodes":[{"id":"in1","type":"t"}],"proxyPools":[{"id":"ipp","name":"pp"}],"apiKeys":[{"id":"iak","key":"ikey","name":"K","access":{"restricted":true,"allow":["M"]}},{"id":"iak2","key":"ikey2"}],"combos":[{"id":"icb","name":"CB","models":["m"]}],"modelAliases":{"x":"y"},"customModels":[{"providerAlias":"p","id":"m"}],"mitmAlias":{"t":{"a":1}},"pricing":{"pp":{"m":{"prompt_tokens":1}}}}],"as":"imp"},
      {"call":"importDb","args":[{"apiKeys":[{"id":"x","key":"k","access":{"restricted":true,"extra":1}}]}]},
      {"call":"exportDb"},
      {"call":"dump"},
    ],
  },
];
