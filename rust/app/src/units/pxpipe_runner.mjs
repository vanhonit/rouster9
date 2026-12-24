// Runs the PXPipe package for the Rust server: one JSON request on standard input, one JSON answer
// on standard output. The package is JavaScript, so this is the one part that needs Node.
import { readFileSync } from "node:fs";

const answer = (value) => process.stdout.write(JSON.stringify(value));
// What the package prints must not end up in the answer.
for (const name of ["log", "info", "debug"]) console[name] = console.error;

const { entry, body, model, options } = JSON.parse(readFileSync(0, "utf8"));
let transform;
try {
  ({ transformAnthropicMessages: transform } = await import(entry));
  if (typeof transform !== "function") throw new Error("installed pxpipe package does not export transformAnthropicMessages");
} catch (error) {
  answer({ stage: "load", error: error?.message || String(error) });
  process.exit();
}
try {
  const result = await transform({ body: new TextEncoder().encode(body), model, options });
  if (typeof result?.applied !== "boolean" || !(result.body instanceof Uint8Array)) throw new Error("transform returned an unexpected shape");
  const { applied, reason, detail, info, cache } = result;
  answer({ applied, reason, detail, info, cache, body: applied ? new TextDecoder().decode(result.body) : undefined });
} catch (error) {
  answer({ stage: "transform", error: error?.message || String(error) });
}
