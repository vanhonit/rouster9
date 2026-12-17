// Generates `PROVIDER_OAUTH` of `open-sse/providers/index.js` as one raw-string table for the
// shared crate (ADR-041's registry carries `PROVIDERS` only; `PROVIDER_OAUTH` is built from the
// registry entries' `oauth` field and is not reachable from `PROVIDERS`):
//   cd rust/testkit && node --import ./alias-loader.mjs ../tools/generate-provider-oauth.mjs [out.rs]
// (bare `node` fails once the registry reaches `src/`). The output is deterministic: run it twice
// into scratch paths and compare before replacing the file. Regenerate when `providers/` changes.
import { writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const { PROVIDER_OAUTH } = await import("../../open-sse/providers/index.js");
const json = JSON.stringify(PROVIDER_OAUTH);
const hashes = "#".repeat(1 + Math.max(0, ...(json.match(/"+/g) || [""]).map((run) => run.length)));
const out = `//! \`PROVIDER_OAUTH\` of \`open-sse/providers/index.js\`, verbatim (\`oauth.rs\`): the OAuth client
//! data of every provider that has one (\`clientId\`, \`tokenUrl\`, \`refresh\`, \`maxRefreshAgeMs\`,
//! \`refreshLeadMs\`, ...). Public client ids of installed CLI tools, as the original holds them; no
//! user credential ever enters this table. Dumped by \`rust/tools/generate-provider-oauth.mjs\`.
//! Read it through \`provider_oauth()\` / \`provider_oauth_entry(id)\`; never hand-copy a value.

pub const OAUTH: &str = r${hashes}"${json}"${hashes};
`;
const target = process.argv[2] ?? path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../nr-xlate-shared/src/providers_registry/oauth.rs");
writeFileSync(target, out);
console.log(`generate-provider-oauth: ${Object.keys(PROVIDER_OAUTH).length} entries → ${path.relative(process.cwd(), target)}`);
