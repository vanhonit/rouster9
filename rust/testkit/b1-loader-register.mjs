// B1 harness bootstrap: shared alias hooks first, then the B1 `next/server` resolver on top
// (registered last -> runs first in the resolve chain).
import { register } from "node:module";
register("./d1-loader-register.mjs", import.meta.url);
register("./b1-next-server.mjs", import.meta.url);
