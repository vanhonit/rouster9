import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const real = (r) => pathToFileURL(path.join(repo, r)).href + "?f4ereal";
const shared = pathToFileURL(path.join(repo, "rust/testkit/f4e-shared.mjs")).href;
const swaps = new Map([
  [path.normalize(path.join(repo, "open-sse/services/oauthCredentialManager.js")), `
    import * as real from ${JSON.stringify(real("open-sse/services/oauthCredentialManager.js"))};
    import { refreshRow, scenario } from ${JSON.stringify(shared)};
    export * from ${JSON.stringify(real("open-sse/services/oauthCredentialManager.js"))};
    export const shouldRefreshCredentials = real.shouldRefreshCredentials;
    export async function refreshProviderCredentials(provider, credentials) {
      refreshRow("refreshProviderCredentials", [provider, credentials]);
      const step = scenario.refreshSteps?.shift();
      if (!step) return null;
      if (step.throw) throw new Error(step.message || "offline refresh failure");
      return step.result ?? null;
    }
  `],
  [path.normalize(path.join(repo, "open-sse/services/tokenRefresh.js")), `
    import * as real from ${JSON.stringify(real("open-sse/services/tokenRefresh.js"))};
    import { refreshRow, scenario } from ${JSON.stringify(shared)};
    export * from ${JSON.stringify(real("open-sse/services/tokenRefresh.js"))};
    export async function refreshCopilotToken(token) {
      refreshRow("refreshCopilotToken", [token]);
      const step = scenario.copilotSteps?.shift();
      return step?.result ?? null;
    }
  `],
]);
export async function resolve(spec, ctx, next) {
  if (spec.startsWith("@/")) return next(pathToFileURL(path.join(repo, "src", spec.slice(2).replace(/\.js$/, "") + ".js")).href, ctx);
  if (spec.startsWith("open-sse/")) return next(pathToFileURL(path.join(repo, spec)).href, ctx);
  if (/^\.\.?\//.test(spec) && !path.extname(spec)) {
    try { return await next(spec + ".js", ctx); } catch { return next(spec, ctx); }
  }
  return next(spec, ctx);
}
export async function load(url, ctx, next) {
  if (url.includes("?f4ereal")) return next(url, ctx);
  let file;
  try { file = path.normalize(fileURLToPath(url)); } catch { return next(url, ctx); }
  const source = swaps.get(file);
  return source === undefined ? next(url, ctx) : { format: "module", source, shortCircuit: true };
}
