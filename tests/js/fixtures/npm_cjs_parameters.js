var exports; var module; var require; var __filename; var __dirname;
var __vael_e;
exports.ok = 1;
if (exports !== module.exports || typeof require("node:buffer").Buffer !== "function"
    || typeof __filename !== "string" || typeof __dirname !== "string"
    || !(__filename.startsWith(__dirname + "/") || __filename.startsWith(__dirname + "\\"))) {
    throw new Error("bare var wrapper bindings lost");
}
exports.strict = (function () { return this === undefined; })();
if (Vael.engine === "vael") {
    const result = require("./probe.js")();
    if (exports.strict ? result !== null
        : !result || result.args !== 0 || !result.boundary) {
        throw new Error("CJS caller privacy lost");
    }
}
