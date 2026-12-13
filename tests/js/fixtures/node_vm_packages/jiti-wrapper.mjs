import assert from "node:assert/strict";
import { createJiti } from "jiti";

const jiti = createJiti(import.meta.url, { fsCache: false, moduleCache: false });
const exports = jiti.evalModule("export const answer: number = 42", {
    filename: new URL("./jiti-input.ts", import.meta.url).pathname,
});
assert.equal(exports.answer, 42);
console.log("jiti wrapper returned 42");
