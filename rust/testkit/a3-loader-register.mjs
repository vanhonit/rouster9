// `node --import ./a3-loader-register.mjs <script>`: installs the hooks of a3-loader.mjs.
import { register } from "node:module";
register("./a3-loader.mjs", import.meta.url);
