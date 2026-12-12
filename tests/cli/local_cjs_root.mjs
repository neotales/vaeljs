import { createRequire } from "node:module";
import { argv } from "node:process";
import { outside } from "../outside.mjs";

function denied(code, action) {
    try {
        action();
    } catch (err) {
        if (err.code === code) return;
        throw new Error(`expected ${code}, got ${err.code}`, { cause: err });
    }
    throw new Error(`expected ${code}: operation succeeded`);
}

if (typeof globalThis.require !== "undefined") throw new Error("global require was installed");
if (argv[2] === "no-root") {
    denied("ERR_UNSUPPORTED", () => createRequire(import.meta.url));
    console.log("ERR_UNSUPPORTED");
} else {
    const load = createRequire(import.meta.url);
    if (typeof load !== "function") throw new Error("createRequire result");
    const value = load("./helper.cjs");
    if (value.answer !== 42 || load("./helper.cjs") !== value
        || load("./nested/data.json") !== value) {
        throw new Error("nested JSON or CommonJS cache");
    }
    if (typeof load("node:path").join !== "function") throw new Error("node:path");
    denied("ERR_UNSUPPORTED", () => outside(import.meta.url));
    const outsideUrl = import.meta.url.replace(/project\/main\.mjs$/, "outside.mjs");
    denied("ERR_UNSUPPORTED", () => createRequire(outsideUrl));
    denied("ERR_UNSUPPORTED", () => eval(
        `createRequire(${JSON.stringify(import.meta.url)})\n//# sourceURL=${import.meta.url}`,
    ));
    for (const specifier of ["../outside.cjs", "./native.node"]) {
        denied("ERR_UNSUPPORTED", () => load(specifier));
    }
    denied("ERR_MODULE_NOT_FOUND", () => load("undeclared-package"));
    if (argv[2] === "symlink") denied("ERR_UNSUPPORTED", () => load("./escape.cjs"));
    denied("ERR_REQUIRE_ESM", () => load("./esm.mjs"));
    console.log("local CJS confined");
}
