// Resolve hooks that let plain Node load the app's sources the way its bundler (webpack via
// Next) does: `@/` → `src/`, extensionless relative specifiers → `.js`, and named imports
// from CommonJS packages whose exports Node's lexer cannot see (bundler interop).
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const require = createRequire(path.join(repo, "package.json"));
// CommonJS packages imported with named imports in the code under test.
const CJS_INTEROP = new Set(["node-machine-id"]);
const INTEROP = "cjs-interop:";

const withJs = (s) => (path.extname(s) ? s : `${s}.js`);

export async function resolve(specifier, context, nextResolve) {
  if (CJS_INTEROP.has(specifier)) return { url: INTEROP + specifier, shortCircuit: true };
  if (specifier.startsWith("@/")) {
    return nextResolve(pathToFileURL(path.join(repo, "src", withJs(specifier.slice(2)))).href, context);
  }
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
  if (!url.startsWith(INTEROP)) return nextLoad(url, context);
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
