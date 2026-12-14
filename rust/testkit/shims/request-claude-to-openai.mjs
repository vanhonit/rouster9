// A module the recorder can import INSTEAD of the source file (rust-anything record --module).
// The source imports ../index.js, whose closure is the whole translator tree (306 files): the
// recorder's fingerprint pass re-parses that closure for every case and keeps about 100 MB per
// case (2026-12-13: 51 cases reached 6 GB in 6 minutes). This shim has no local imports: it loads
// the real module through require(esm), which is synchronous on Node 24.
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const original = require("../../../open-sse/translator/request/claude-to-openai.js");

export const claudeToOpenAIRequest = original.claudeToOpenAIRequest;
