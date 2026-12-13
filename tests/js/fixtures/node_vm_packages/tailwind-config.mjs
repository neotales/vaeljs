import assert from "node:assert/strict";
import loadConfig from "npm:tailwindcss@3.4.17/loadConfig.js";

const config = loadConfig(new URL("./tailwind.config.ts", import.meta.url).pathname);
assert.deepEqual(config.content, ["./src/**/*.html"]);
assert.equal(config.theme.extend.colors.rebeccapurple, "#663399");
console.log("Tailwind loaded its TypeScript config");
