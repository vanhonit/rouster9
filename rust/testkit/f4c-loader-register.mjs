import { register } from "node:module";

// Keep the real Date constructor and replace only the static clock seam.
const realDate = globalThis.Date;
const now = () => Number(globalThis.__f4cNowMs ?? realDate.now());
realDate.now = now;
globalThis.Date = realDate;
register("./alias-loader.mjs", import.meta.url);
register("./d1-dir-index.mjs", import.meta.url);
