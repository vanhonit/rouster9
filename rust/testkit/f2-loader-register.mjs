// `node --import ./f2-loader-register.mjs <script>`: installs the hooks of f2-loader.mjs.
import { register } from "node:module";
register("./f2-loader.mjs", import.meta.url);
