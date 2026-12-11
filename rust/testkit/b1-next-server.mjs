// B1-only resolve hook: bare "next/server" (as dashboardGuard.js imports it) has no exports
// map in next@16 and no file at node_modules/next/server, but node_modules/next/server.js is
// the documented CJS entry. Map the bare specifier onto a generated ESM wrapper so named
// imports (`import { NextResponse } from "next/server"`) work under plain Node. Registered
// last -> runs before d1-dir-index/alias-register.
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const require = createRequire(path.join(repo, "package.json"));
const VIRTUAL = "b1-next-server:";
const NAMES = [
  "NextRequest",
  "NextResponse",
  "ImageResponse",
  "userAgentFromString",
  "userAgent",
  "URLPattern",
  "after",
  "connection",
];

export async function resolve(specifier, context, nextResolve) {
  if (specifier === "next/server") return { url: VIRTUAL, shortCircuit: true };
  return nextResolve(specifier, context);
}

export async function load(url, context, nextLoad) {
  if (url !== VIRTUAL) return nextLoad(url, context);
  const entry = require.resolve("next/server.js");
  const source = [
    `import { createRequire } from "node:module";`,
    `const req = createRequire(${JSON.stringify(entry)});`,
    `const ns = req(${JSON.stringify(entry)});`,
    `export default ns;`,
    ...NAMES.map((k) => `export const ${k} = ns[${JSON.stringify(k)}];`),
  ].join("\n");
  return { format: "module", source, shortCircuit: true };
}
