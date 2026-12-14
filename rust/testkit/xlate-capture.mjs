// Record every call the test suite makes to the exports of open-sse/translator: the arguments
// (and the result for the hub) for the record inputs and the composition harness, WITHOUT the
// rust-anything recorder (ADR-036: an hour per such file, 29.4 GB on the hub).
//   node rust/testkit/xlate-capture.mjs <out-dir> [vitest filters...]      Node v24.19.0, 2 workers
// Exit 1 when no worker wrote a row: a silent plugin is no capture.
import { createRequire } from "node:module";
import { readdirSync } from "node:fs";
import { join } from "node:path";

const repo = new URL("../../", import.meta.url).pathname;
const out = process.argv[2];
if (!out) {
  console.error("usage: node rust/testkit/xlate-capture.mjs <out-dir> [vitest filters...]");
  process.exit(2);
}
process.env.XCAP_OUT = out;
const require = createRequire(join(repo, "tests", "package.json"));
const { startVitest } = await import(require.resolve("vitest/node"));
const { default: xlateCapture } = await import("./xlate-capture-plugin.mjs");

const vitest = await startVitest(
  "test",
  process.argv.slice(3),
  {
    root: join(repo, "tests"),
    config: join(repo, "tests", "vitest.config.js"),
    run: true,
    watch: false,
    maxWorkers: 2,
    passWithNoTests: false,
    exclude: ["**/node_modules/**", "**/.claude/**", "**/dist/**", "**/real/**", "**/embeddings.cloud.test.js", "**/xai-oauth-service.test.js"],
  },
  {
    plugins: [xlateCapture()],
    test: { setupFiles: [join(repo, "rust", "testkit", "xlate-capture-setup.mjs")] },
  },
);
await vitest?.close();

const rows = readdirSync(out).filter((name) => name.startsWith("calls-") && name.endsWith(".jsonl"));
console.log(`workers that wrote rows: ${rows.length}`);
process.exit(rows.length ? 0 : 1);
