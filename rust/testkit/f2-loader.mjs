// Loader hooks of the F2 harness (ADR-042): load the engine's sources under plain Node the way
// the bundler does (`@/x` → <repo>/src/x(.js), extensionless relatives get `.js`) and swap the
// impure seams of `open-sse/executors/base.js` and `default.js` for recorders that write to the
// trace of rust/testkit/f2-shared.mjs: `utils/proxyFetch.js` (the network), `utils/debugLog.js`
// (the debug log) and `services/claudeTlsClient.js` (the TLS impersonation of ADR-009). Installed
// by f2-loader-register.mjs (`node --import ./f2-loader-register.mjs <script>`).
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const require = createRequire(path.join(repo, "package.json"));
const CJS_INTEROP = new Set(["node-machine-id"]);
const INTEROP = "f2-cjs-interop:";
const SHARED = pathToFileURL(path.join(repo, "rust/testkit/f2-shared.mjs")).href;
const srcUrl = (rel) => pathToFileURL(path.join(repo, "src", rel)).href;
const withJs = (s) => (path.extname(s) ? s : `${s}.js`);

const SWAPS = new Map(Object.entries({
  "open-sse/utils/proxyFetch.js": `
import { scriptedFetch } from ${JSON.stringify(SHARED)};
export const proxyAwareFetch = scriptedFetch;
export default scriptedFetch;
export const resetDirectDispatchersForTests = () => {};
export const isStaleSocketError = () => false;
export const resolveConnectionProxyUrl = () => { throw new Error("f2: resolveConnectionProxyUrl is not scripted"); };
export const getDirectDispatcher = () => undefined;
export const getFreshRetryDispatcher = () => undefined;
`,
  "open-sse/utils/debugLog.js": `
import { trace } from ${JSON.stringify(SHARED)};
export function dbg(tag, msg) { trace({ ev: "dbg", tag, msg }); }
export const isDebugEnabled = true;
`,
  "open-sse/services/claudeTlsClient.js": `
import { F2, trace } from ${JSON.stringify(SHARED)};
export function isClaudeTlsReady() { const value = F2.tlsReady; trace({ ev: "tls_ready", value }); return value; }
export async function claudeTlsFetch() { throw new Error("f2: claudeTlsFetch is not scripted"); }
export function isClaudeTlsCertError() { return false; }
export function disableClaudeTls() {}
export function orderClaudeHeaders(headers) { return headers; }
export const __test__ = {};
`,
}).map(([rel, source]) => [path.normalize(path.join(repo, rel)), source]));

export async function resolve(specifier, context, nextResolve) {
  if (CJS_INTEROP.has(specifier)) return { url: INTEROP + specifier, shortCircuit: true };
  if (specifier.startsWith("@/")) return nextResolve(srcUrl(withJs(specifier.slice(2))), context);
  if (/^\.\.?\//.test(specifier) && !path.extname(specifier)) {
    try {
      return await nextResolve(withJs(specifier), context);
    } catch {
      return nextResolve(specifier, context);
    }
  }
  return nextResolve(specifier, context);
}

export async function load(url, context, nextLoad) {
  if (url.startsWith(INTEROP)) {
    const name = url.slice(INTEROP.length);
    const file = require.resolve(name);
    const keys = Object.keys(require(file)).filter((key) => /^[A-Za-z_$][\w$]*$/.test(key));
    const source = [
      "import { createRequire } from \"node:module\";",
      `const m = createRequire(${JSON.stringify(file)})(${JSON.stringify(file)});`,
      "export default m;",
      ...keys.map((key) => `export const ${key} = m.${key};`),
    ].join("\n");
    return { format: "module", source, shortCircuit: true };
  }
  let file;
  try {
    file = path.normalize(fileURLToPath(url));
  } catch {
    return nextLoad(url, context);
  }
  const source = SWAPS.get(file);
  if (source !== undefined) return { format: "module", source, shortCircuit: true };
  return nextLoad(url, context);
}
