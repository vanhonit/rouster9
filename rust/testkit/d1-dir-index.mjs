// D1-only resolve hooks layered on top of the shared alias hooks:
//   1. `@/x` -> src/x(.js | index.js) — directory imports like `@/models` resolve here;
//      alias-register would map them straight to src/x.js and fail.
//   2. `open-sse` bare specifier (jsconfig path, webpack-only) -> ./open-sse
// Registered last so it runs before alias-register.mjs in the resolve chain.
import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const withJs = (s) => (path.extname(s) ? s : `${s}.js`);

function mapAppSpecifier(specifier, context) {
  let base;
  if (specifier.startsWith("@/")) {
    base = path.join(repo, "src", specifier.slice(2));
  } else if (specifier === "open-sse" || specifier.startsWith("open-sse/")) {
    base = path.join(repo, specifier === "open-sse" ? "open-sse" : `open-sse/${specifier.slice("open-sse/".length)}`);
  } else {
    return null;
  }
  for (const candidate of [withJs(base), path.join(base, "index.js")]) {
    if (existsSync(candidate)) return { url: pathToFileURL(candidate).href, shortCircuit: true };
  }
  return null;
}

export async function resolve(specifier, context, nextResolve) {
  const mapped = mapAppSpecifier(specifier, context);
  if (mapped) return mapped;
  try {
    return await nextResolve(specifier, context);
  } catch (error) {
    if (error?.code !== "ERR_MODULE_NOT_FOUND") throw error;
    // Directory import via a relative specifier: try <specifier>/index.
    try {
      return await nextResolve(specifier.endsWith("/") ? `${specifier}index` : `${specifier}/index`, context);
    } catch {
      throw error;
    }
  }
}
