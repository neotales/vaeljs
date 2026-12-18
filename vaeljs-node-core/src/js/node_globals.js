function installNodeGlobals(nodeModules) {
    "use strict";

    // Opt-in Node.js globals (--node-globals). Evaluated only when node_globals
    // is explicitly enabled. Web/WinterCG globals live in `installWebGlobals`.
    // The call site invokes it as a parenthesized function expression so the
    // declaration is not a discarded arrow (CodeQL js/useless-expression, #514).

    const hasOwn = Object.prototype.hasOwnProperty;

    function defineGlobal(name, value, enumerable) {
        if (value === undefined) {
            return;
        }
        const existing = Object.getOwnPropertyDescriptor(globalThis, name);
        if (existing && existing.configurable === false) {
            return;
        }
        Object.defineProperty(globalThis, name, {
            value: value,
            writable: true,
            configurable: true,
            enumerable: enumerable,
        });
    }

    function defineReplaceable(name, value, enumerable) {
        if (value === undefined) {
            return;
        }
        const existing = Object.getOwnPropertyDescriptor(globalThis, name);
        if (existing && existing.configurable === false) {
            return;
        }
        let current = value;
        Object.defineProperty(globalThis, name, {
            configurable: true,
            enumerable: enumerable,
            get: function getValue() {
                return current;
            },
            set: function setValue(next) {
                current = next;
            },
        });
    }

    function readModule(key) {
        if (nodeModules === null || nodeModules === undefined) {
            return undefined;
        }
        if (typeof nodeModules !== "object" && typeof nodeModules !== "function") {
            return undefined;
        }
        if (!hasOwn.call(nodeModules, key)) {
            return undefined;
        }
        const mod = nodeModules[key];
        if (mod === null || mod === undefined) {
            return undefined;
        }
        return mod;
    }

    function readExport(mod, name) {
        if (mod === null || mod === undefined) {
            return undefined;
        }
        if (typeof mod !== "object" && typeof mod !== "function") {
            return undefined;
        }
        if (hasOwn.call(mod, name)) {
            return mod[name];
        }
        const fallback = mod.default;
        if (
            fallback !== null &&
            fallback !== undefined &&
            fallback !== mod &&
            (typeof fallback === "object" || typeof fallback === "function") &&
            hasOwn.call(fallback, name)
        ) {
            return fallback[name];
        }
        return undefined;
    }

    function processBinding(mod) {
        if (mod === null || mod === undefined) {
            return undefined;
        }
        if (typeof mod.cwd === "function" || hasOwn.call(mod, "argv")) {
            return mod;
        }
        const fallback = mod.default;
        if (
            fallback !== null &&
            fallback !== undefined &&
            (typeof fallback.cwd === "function" || hasOwn.call(fallback, "argv"))
        ) {
            return fallback;
        }
        return undefined;
    }

    defineGlobal("global", globalThis, true);

    const processMod = readModule("node:process");
    defineReplaceable("process", processBinding(processMod), false);

    const bufferMod = readModule("node:buffer");
    defineReplaceable("Buffer", readExport(bufferMod, "Buffer"), false);

    // NTIM-01: resolve `node:timers` through the blocklist-aware
    // `__vaelGetBuiltin` when present so blocking `node:timers` also
    // removes the `setImmediate`/`clearImmediate` globals.
    let timersMod = readModule("node:timers");
    const getBuiltinForGlobals = readModule("__vaelGetBuiltin");
    if (typeof getBuiltinForGlobals === "function") {
        timersMod = getBuiltinForGlobals("node:timers") ?? undefined;
    }
    defineGlobal("setImmediate", readExport(timersMod, "setImmediate"), true);
    defineGlobal("clearImmediate", readExport(timersMod, "clearImmediate"), true);
}
