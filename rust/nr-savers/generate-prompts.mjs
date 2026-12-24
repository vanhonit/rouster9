// Writes src/prompts.json from the original prompt modules, so no prompt is typed twice.
// Usage: node rust/nr-savers/generate-prompts.mjs
// rust/testkit/token-saver-diff.mjs fails when an upstream prompt changed and this was not run.
import { writeFileSync } from "node:fs";
import { CAVEMAN_PROMPTS } from "../../open-sse/rtk/cavemanPrompts.js";
import { PONYTAIL_PROMPTS } from "../../open-sse/rtk/ponytailPrompt.js";

const text = `${JSON.stringify({ caveman: CAVEMAN_PROMPTS, ponytail: PONYTAIL_PROMPTS }, null, 2)}\n`;
writeFileSync(new URL("./src/prompts.json", import.meta.url), text);
