import { once } from "node:events";
import { createRequire } from "node:module";
import { argv } from "node:process";
import { runInThisContext } from "node:vm";
import { Worker } from "node:worker_threads";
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

function deniedAny(codes, action) {
    try {
        action();
    } catch (err) {
        if (codes.includes(err.code)) return;
        throw new Error(`expected one of ${codes.join(", ")}, got ${err.code}`, { cause: err });
    }
    throw new Error(`expected one of ${codes.join(", ")}: operation succeeded`);
}

if (typeof globalThis.require !== "undefined") throw new Error("global require was installed");
if (argv[2] === "no-root") {
    denied("ERR_UNSUPPORTED", () => createRequire(import.meta.url));
    console.log("ERR_UNSUPPORTED");
} else {
    // Spawn before loading CJS; confined callers are not allowed to start workers.
    // A real file under the opted-in root still has no grant in a worker.
    const worker = new Worker(new URL("./worker.mjs", import.meta.url));
    const messages = [];
    worker.on("message", (message) => messages.push(message));
    const [exitCode] = await once(worker, "exit");
    if (exitCode !== 0 || messages.length !== 1 || messages[0] !== "ERR_UNSUPPORTED") {
        throw new Error("expected local CJS denial from worker");
    }

    const load = createRequire(import.meta.url);
    if (typeof load !== "function") throw new Error("createRequire result");
    const value = load("./helper.cjs");
    if (value.answer !== 42 || load("./helper.cjs") !== value
        || load("./nested/data.json") !== value) {
        throw new Error("nested JSON or CommonJS cache");
    }
    if (typeof load("node:path").join !== "function") throw new Error("node:path");
    if (load.resolve.paths("node:path") !== null) throw new Error("resolve.paths builtin");
    const relPaths = load.resolve.paths("./helper.cjs");
    if (!Array.isArray(relPaths) || relPaths.length !== 1
        || typeof relPaths[0] !== "string" || relPaths[0].length === 0
        || !relPaths[0].endsWith("project")) {
        throw new Error("resolve.paths relative");
    }
    denied("ERR_UNSUPPORTED", () => load.resolve("./helper.cjs", { paths: ["."] }));
    denied("ERR_UNSUPPORTED", () => outside(import.meta.url));
    const outsideUrl = import.meta.url.replace(/project\/main\.mjs$/, "outside.mjs");
    denied("ERR_UNSUPPORTED", () => createRequire(outsideUrl));
    denied("ERR_UNSUPPORTED", () => eval(
        `createRequire(${JSON.stringify(import.meta.url)})\n//# sourceURL=${import.meta.url}`,
    ));
    denied("ERR_UNSUPPORTED", () => load("../outside.cjs"));
    // A `.node` target inside the root reaches the engine's native gate, which
    // reports the build/feature error rather than a generic confinement error.
    deniedAny(
        ["ERR_NATIVE_NOT_BUILT", "ERR_NATIVE_DENIED", "ERR_NATIVE_UNSUPPORTED_ENGINE"],
        () => load("./native.node"),
    );
    denied("ERR_MODULE_NOT_FOUND", () => load("undeclared-package"));
    if (argv[2] === "symlink") denied("ERR_UNSUPPORTED", () => load("./escape.cjs"));
    denied("ERR_REQUIRE_ESM", () => load("./esm.mjs"));

    // Give VM code the factory but not a loader or the parent module's authority.
    globalThis.localCjsFactory = createRequire;
    try {
        denied("ERR_UNSUPPORTED", () => runInThisContext(
            `localCjsFactory(${JSON.stringify(import.meta.url)})`,
            { filename: import.meta.url },
        ));
    } finally {
        delete globalThis.localCjsFactory;
    }

    console.log("local CJS confined");
}
