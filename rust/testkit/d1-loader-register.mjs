// D1 harness bootstrap: shared alias hooks first, then the D1 directory/`open-sse`
// resolver on top (registered last -> runs first in the resolve chain).
import { register } from "node:module";
register("./alias-register.mjs", import.meta.url);
register("./d1-dir-index.mjs", import.meta.url);
