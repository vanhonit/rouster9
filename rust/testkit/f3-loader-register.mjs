import { register } from "node:module";
register("./f3-loader.mjs", import.meta.url);
register("./alias-loader.mjs", import.meta.url);
register("./env-pin-register.mjs", import.meta.url);
