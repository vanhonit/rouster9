// Loader hook: route every import of "crypto" / "node:crypto" to the shim that draws its random
// bytes from Math.random (which rust-anything pins), so a recording that holds random UUIDs and
// byte strings becomes deterministic and a port can replay it from pinned::random().
import { pathToFileURL } from "node:url";

const shim = pathToFileURL(
  new URL("./crypto-random-shim.mjs", import.meta.url).pathname,
).href;

export async function resolve(specifier, context, nextResolve) {
  // The shim itself imports the real module: never redirect its own imports.
  if ((specifier === "crypto" || specifier === "node:crypto") && context.parentURL !== shim) {
    return { url: shim, shortCircuit: true, format: "module" };
  }
  return nextResolve(specifier, context);
}
