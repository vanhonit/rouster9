// Contract scenarios for the A3 port (generated from CRUD_OPS in a3-diff.mjs; one scenario per
// repository). Read-only for the porting agent: when one fails, fix the port, not this file.
export default () => [
  {
    name: "repo-settings",
    ops: [
      {"call":"init"},
      {"call":"getSettings","as":"s0"},
      {"call":"updateSettings","args":[{"cloudEnabled":true,"requireApiKey":false,"customPrompt":"x"}],"as":"s1"},
      {"call":"isCloudEnabled"},
      {"call":"getCloudUrl"},
      {"call":"exportSettings"},
      {"call":"mergeWithDefaults","args":[{"outboundProxyUrl":" http://p:1 "}]},
      {"call":"mergeWithDefaults","args":[{"capacityAdapter":{"vision":{"enabled":true,"models":["oc/mimo-v2.5-free","b"]}}}]},
      {"call":"mergeWithDefaults","args":[null]},
      {"call":"dump"},
    ],
  },
  {
    name: "repo-nodes",
    ops: [
      {"call":"init"},
      {"call":"createProviderNode","args":[{"type":"custom","name":"N1","prefix":"n1","apiType":"openai","baseUrl":"http://h"}],"as":"n1"},
      {"call":"createProviderNode","args":[{"id":"node-fixed","type":"custom","name":"N2","prefix":"n2","apiType":"anthropic","baseUrl":"http://h2","extra":{"a":1}}],"as":"n2"},
      {"call":"getProviderNodes"},
      {"call":"getProviderNodes","args":[{"type":"custom"}]},
      {"call":"getProviderNodes","args":[null]},
      {"call":"getProviderNodeById","args":["node-fixed"]},
      {"call":"updateProviderNode","args":["$n1.id",{"name":"N1b","baseUrl":"http://h9"}]},
      {"call":"updateProviderNode","args":["nope",{"name":"x"}]},
      {"call":"deleteProviderNode","args":["$n2.id"]},
      {"call":"deleteProviderNode","args":["nope"]},
      {"call":"dump"},
    ],
  },
];
