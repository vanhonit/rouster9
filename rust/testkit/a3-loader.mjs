// Loader hooks for the A3 harness: load the app's sources under plain Node the way its bundler
// does, and instrument the DB driver. Installed by a3-loader-register.mjs
// (node --import ./a3-loader-register.mjs <script>).
//   - `@/x` → <repo>/src/x(.js); extensionless relative specifiers get `.js`;
//   - bare `open-sse/...` → <repo>/open-sse/...;
//   - named imports from CommonJS packages (node-machine-id);
//   - src/lib/db/driver.js is rewritten at load time so that every adapter call is appended to
//     the trace file ($A3_TRACE) before it runs;
//   - apiKey.js, pricing.js and catalogOverride.js are replaced by the fakes of a3-shared.mjs.
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const require = createRequire(path.join(repo, "package.json"));
const SHARED = pathToFileURL(path.join(repo, "rust/testkit/a3-shared.mjs")).href;
const srcUrl = (rel) => pathToFileURL(path.join(repo, "src", rel)).href;
const CJS_INTEROP = new Set(["node-machine-id"]);
const INTEROP = "cjs-interop:";
const FAKE = new Map([
  [path.join(repo, "src/shared/utils/apiKey.js"), "apiKey"],
  [path.join(repo, "open-sse/providers/pricing.js"), "pricing"],
  [path.join(repo, "open-sse/providers/catalogOverride.js"), "catalog"],
]);
const DRIVER = path.join(repo, "src/lib/db/driver.js");

const withJs = (s) => (path.extname(s) ? s : `${s}.js`);

export async function resolve(specifier, context, nextResolve) {
  if (CJS_INTEROP.has(specifier)) return { url: INTEROP + specifier, shortCircuit: true };
  if (specifier.startsWith("@/")) return nextResolve(srcUrl(withJs(specifier.slice(2))), context);
  if (specifier.startsWith("open-sse/")) return nextResolve(pathToFileURL(path.join(repo, withJs(specifier))).href, context);
  if (/^\.\.?\//.test(specifier) && !path.extname(specifier)) {
    try {
      return await nextResolve(withJs(specifier), context);
    } catch {
      return nextResolve(specifier, context);
    }
  }
  return nextResolve(specifier, context);
}

const FAKE_SOURCE = {
  apiKey: `import { generateApiKeyWithMachine } from ${JSON.stringify(SHARED)}; export { generateApiKeyWithMachine };`,
  pricing: `import { PROVIDER_PRICING, getPricingForModel, isFreeModel, calculateCostFromTokens } from ${JSON.stringify(SHARED)};
export { PROVIDER_PRICING, getPricingForModel, isFreeModel, calculateCostFromTokens };`,
  catalog: `import { getCatalogPricing } from ${JSON.stringify(SHARED)}; export { getCatalogPricing };`,
};

// The driver with a tracing wrapper around the adapter (driver.js:76-87, after
// withNullByteSafeParams). Statement, parameters and result are appended to $A3_TRACE.
const TRACE_WRAPPER = `
import { appendFileSync } from "node:fs";
import * as __a3 from ${JSON.stringify(SHARED)};
const __traceFile = process.env.A3_TRACE;
function __traceWithAdapter(adapter) {
  const write = (m, sql, p, r, e) => appendFileSync(__traceFile, __a3.encode({ m, sql, p, ...(e ? { e: __a3.errorObject(e) } : { r }) }) + "\\n");
  return {
    ...adapter,
    run: (sql, params = []) => { try { const r = adapter.run(sql, params); write("run", sql, params, r); return r; } catch (e) { write("run", sql, params, undefined, e); throw e; } },
    get: (sql, params = []) => { try { const r = adapter.get(sql, params); write("get", sql, params, r === undefined ? [] : [r]); return r; } catch (e) { write("get", sql, params, undefined, e); throw e; } },
    all: (sql, params = []) => { try { const r = adapter.all(sql, params); write("all", sql, params, r); return r; } catch (e) { write("all", sql, params, undefined, e); throw e; } },
    exec: (sql) => { try { const r = adapter.exec(sql); write("exec", sql, [], r ?? null); return r; } catch (e) { write("exec", sql, [], undefined, e); throw e; } },
  };
}
`;

export async function load(url, context, nextLoad) {
  if (url.startsWith(INTEROP)) {
    const name = url.slice(INTEROP.length);
    const file = require.resolve(name);
    const keys = Object.keys(require(file)).filter((k) => /^[A-Za-z_$][\w$]*$/.test(k));
    const source = [
      `import { createRequire } from "node:module";`,
      `const m = createRequire(${JSON.stringify(file)})(${JSON.stringify(file)});`,
      "export default m;",
      ...keys.map((k) => `export const ${k} = m.${k};`),
    ].join("\n");
    return { format: "module", source, shortCircuit: true };
  }
  let file;
  try { file = fileURLToPath(url); } catch { return nextLoad(url, context); }
  const fake = FAKE.get(path.normalize(file));
  if (fake) return { format: "module", source: FAKE_SOURCE[fake], shortCircuit: true };
  if (path.normalize(file) === path.normalize(DRIVER)) {
    const original = (await nextLoad(url, context)).source.toString();
    const marker = "adapter = withNullByteSafeParams(adapter);";
    if (!original.includes(marker)) throw new Error("a3-loader: driver.js marker not found");
    const source = TRACE_WRAPPER + original.replace(marker, "adapter = __traceWithAdapter(withNullByteSafeParams(adapter));");
    return { format: "module", source, shortCircuit: true };
  }
  return nextLoad(url, context);
}
