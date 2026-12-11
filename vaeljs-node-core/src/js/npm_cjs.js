// Confined CommonJS runtime shared by vaeljs-core and vaeljs-lite-core.
//
// Factory: function createNpmCjsRuntime(cjsHost, getBuiltinModule)
//
// Rust resolves and confines. This script evaluates. It does not assign
// Buffer, process, or timers onto globalThis. Those bindings, plus `global`
// (globalThis, because published CJS stashes state there), are formal
// parameters of an outer factory. The compiled module function has only
// Node's five parameters — exports, require, module, __filename, __dirname —
// so `const { Buffer } = require("node:buffer")` is a legal shadow.
//
// cjsHost.resolveCjs(parentId, specifier) ->
//   { kind: "builtin" | "cjs" | "json" | "esm", id: string, dirname?: string }
//   "esm" is a sync confined npm: module. requireEsm(id) returns its namespace.
//   ERR_REQUIRE_ASYNC_MODULE if that graph has top-level await. For "builtin",
//   id is "node:...".
// cjsHost.loadCjsSource(id) -> string   (UTF-8, capped at 16 MiB on the Rust side)
// cjsHost.canCreateRequire(filename, engineStack) ->
//   { allowed: boolean, parentId?: string, dirname?: string }
//   engineStack is the boot-captured Error stack getter's string, or null when
//   that string must not be trusted. QuickJS calls Error.prepareStackTrace
//   while constructing the Error and stores the return value; the getter then
//   echoes it. A null stack fails closed before the host is asked. V8 ignores
//   the string and reads the native stack. A script-supplied URL is not
//   permission.
// cjsHost.requireEsm(id) -> module namespace object
//   Sync require() of an npm:// ESM file. Throws ERR_REQUIRE_ASYNC_MODULE when
//   the module or a transitive ESM dependency has top-level await.
// cjsHost.allowFacade(url) ->
//   { allowed: boolean, dirname?: string }
//   True only for an npm:// URL this isolate's loader minted as a CJS facade.
//
// Phase 2B registers this source as vael-npm-cjs:runtime and wires cjsHost.
// Phase 2b's local entrypoint calls runLocalCjsFile. Do not copy this file.
function createNpmCjsRuntime(cjsHost, getBuiltinModule) {
    const cache = new Map();
    const MAX_REQUIRE_DEPTH = 64;
    let depth = 0;
    // Captured before user code runs. QuickJS installs prepareStackTrace and
    // stackTraceLimit as accessors on Error; build_backtrace calls the hook
    // and stores its return value, which the stack getter then echoes. V8 does
    // not use that string for caller ownership, but a hook or a short limit
    // still fails closed here so neither engine parses a script-shaped stack.
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const getPrototypeOf = Object.getPrototypeOf;
    const NativeError = globalThis.Error;
    const stackGetter = getOwnPropertyDescriptor(NativeError.prototype, "stack")?.get;
    const bootPrepare = getOwnPropertyDescriptor(NativeError, "prepareStackTrace");
    const bootLimit = getOwnPropertyDescriptor(NativeError, "stackTraceLimit");
    const bootPrepareGet = bootPrepare && bootPrepare.get;
    const bootLimitGet = bootLimit && bootLimit.get;
    const bootLimitSet = bootLimit && bootLimit.set;
    const POS_INF = 1 / 0;
    const NEG_INF = -1 / 0;
    const MIN_STACK_LIMIT = 16;
    const MAX_PROTO_WALK = 16;

    function isFiniteNumber(value) {
        return typeof value === "number" && value === value && value !== POS_INF && value !== NEG_INF;
    }

    function isSafeLimit(value) {
        return isFiniteNumber(value) && value >= MIN_STACK_LIMIT;
    }

    // Raise the engine slot before user code can shrink it. QuickJS defaults
    // the slot to 10, which can drop the caller under the internal prefix.
    // QuickJS accessors write hidden slots that build_backtrace reads, so
    // those setters are removed: a later assignment is an own property the
    // walk rejects, and it cannot write the slot. V8 has no stack getter at
    // boot and keeps its data property so the raised limit stays visible.
    if (typeof bootLimitSet === "function") {
        try {
            bootLimitSet.call(NativeError, 128);
        } catch (_err) {}
    } else if (bootLimit && bootLimit.writable === true) {
        try {
            NativeError.stackTraceLimit = 128;
        } catch (_err) {}
    }
    if (typeof stackGetter === "function") {
        try {
            delete NativeError.prepareStackTrace;
        } catch (_err) {}
        try {
            delete NativeError.stackTraceLimit;
        } catch (_err) {}
    }

    function readBoot(getter, target) {
        if (typeof getter !== "function") return undefined;
        return getter.call(target);
    }

    function dormantBootPrepare(target, descriptor) {
        if (typeof bootPrepareGet !== "function" || !descriptor || descriptor.get !== bootPrepareGet) {
            return false;
        }
        try {
            const hooked = readBoot(bootPrepareGet, target);
            return typeof hooked !== "function" && hooked == null;
        } catch (_err) {
            return false;
        }
    }

    function safeLimitDescriptor(target, descriptor) {
        if (!descriptor) return false;
        if (descriptor.get !== undefined || descriptor.set !== undefined) {
            if (typeof bootLimitGet !== "function" || descriptor.get !== bootLimitGet) return false;
            try {
                return isSafeLimit(readBoot(bootLimitGet, target));
            } catch (_err) {
                return false;
            }
        }
        return isSafeLimit(descriptor.value);
    }

    function walkHasHook(start) {
        let cur = start;
        let steps = 0;
        while (cur !== null && cur !== undefined && steps < MAX_PROTO_WALK) {
            steps += 1;
            const prep = getOwnPropertyDescriptor(cur, "prepareStackTrace");
            if (prep !== undefined && !dormantBootPrepare(cur, prep)) return true;
            const limit = getOwnPropertyDescriptor(cur, "stackTraceLimit");
            if (limit !== undefined && !safeLimitDescriptor(cur, limit)) return true;
            let next;
            try {
                next = getPrototypeOf(cur);
            } catch (_err) {
                return true;
            }
            if (next === cur) return true;
            cur = next;
        }
        return steps >= MAX_PROTO_WALK;
    }

    function stackCaptureBlocked() {
        if (walkHasHook(NativeError)) return true;
        let proto;
        try {
            proto = getPrototypeOf(NativeError.prototype);
        } catch (_err) {
            return true;
        }
        if (walkHasHook(proto)) return true;
        if (typeof bootPrepareGet === "function") {
            try {
                const hooked = readBoot(bootPrepareGet, NativeError);
                if (typeof hooked === "function" || hooked != null) return true;
            } catch (_err) {
                return true;
            }
        }
        if (typeof bootLimitGet === "function") {
            try {
                if (!isSafeLimit(readBoot(bootLimitGet, NativeError))) return true;
            } catch (_err) {
                return true;
            }
        }
        return false;
    }

    function engineStack() {
        if (stackCaptureBlocked()) return null;
        // V8 installs the stack accessor lazily and does not expose one at
        // boot. Caller ownership there is the native stack, so a missing
        // getter must not deny before the host runs. QuickJS has the getter.
        if (typeof stackGetter !== "function") return " ";
        try {
            const err = new NativeError();
            const stack = stackGetter.call(err);
            return typeof stack === "string" && stack.length > 0 ? stack : null;
        } catch (_err) {
            return null;
        }
    }

    function makeError(code, message) {
        const err = new Error(message);
        err.code = code;
        return err;
    }

    function filenameToId(filename) {
        if (typeof URL === "function" && filename instanceof URL) {
            return filename.href;
        }
        if (typeof filename !== "string" || filename.length === 0) {
            throw makeError("ERR_INVALID_ARG_TYPE", "filename must be a string or URL");
        }
        return filename;
    }

    function dirnameOf(id) {
        const slash = Math.max(id.lastIndexOf("/"), id.lastIndexOf("\\"));
        return slash <= 0 ? id : id.slice(0, slash);
    }

    function stripBomAndShebang(source) {
        let text = source;
        if (text.charCodeAt(0) === 0xfeff) {
            text = text.slice(1);
        }
        if (text.startsWith("#!")) {
            const nl = text.indexOf("\n");
            text = nl === -1 ? "" : text.slice(nl + 1);
        }
        return text;
    }

    // Node's require("events") / require("stream") is the callable constructor,
    // with the named exports already attached. ESM import keeps the namespace
    // object from getBuiltinModule. require("assert") is already that callable
    // (or its `.default` when the namespace shape is used). require("buffer"),
    // require("util"), require("fs"), and require("path") stay namespace objects.
    function cjsBuiltinValue(id, ns) {
        if (ns == null) return ns;
        if (id === "node:events") {
            const ctor = ns.EventEmitter;
            if (typeof ctor === "function") return ctor;
        } else if (id === "node:stream") {
            const ctor = ns.Stream;
            if (typeof ctor === "function") return ctor;
        } else if (id === "node:assert" || id === "node:assert/strict") {
            if (typeof ns === "function") return ns;
            if (typeof ns.default === "function") return ns.default;
        }
        return ns;
    }

    function builtinModule(id) {
        if (typeof getBuiltinModule !== "function") return undefined;
        try {
            return cjsBuiltinValue(id, getBuiltinModule(id));
        } catch (_err) {
            return undefined;
        }
    }

    function wrapperBindings() {
        const bufferMod = builtinModule("node:buffer");
        const timersMod = builtinModule("node:timers");
        return {
            Buffer: bufferMod && bufferMod.Buffer,
            process: builtinModule("node:process"),
            globalObj: globalThis,
            setTimeout: timersMod && timersMod.setTimeout,
            clearTimeout: timersMod && timersMod.clearTimeout,
            setInterval: timersMod && timersMod.setInterval,
            clearInterval: timersMod && timersMod.clearInterval,
            setImmediate: timersMod && timersMod.setImmediate,
            clearImmediate: timersMod && timersMod.clearImmediate,
        };
    }

    function compile(id, body) {
        const sourceUrl = String(id).replace(/[\r\n\u2028\u2029]/g, "");
        return new Function(
            "Buffer",
            "process",
            "global",
            "setTimeout",
            "clearTimeout",
            "setInterval",
            "clearInterval",
            "setImmediate",
            "clearImmediate",
            "return function (exports, require, module, __filename, __dirname) {\n" +
                '"use strict";\n' +
                body +
                "\n//# sourceURL=" +
                sourceUrl +
                "\n};",
        );
    }

    function instantiate(factory) {
        const bindings = wrapperBindings();
        return factory(
            bindings.Buffer,
            bindings.process,
            bindings.globalObj,
            bindings.setTimeout,
            bindings.clearTimeout,
            bindings.setInterval,
            bindings.clearInterval,
            bindings.setImmediate,
            bindings.clearImmediate,
        );
    }

    const cacheProxy = new Proxy(cache, {
        get(target, prop) {
            if (typeof prop !== "string") return undefined;
            return target.get(prop);
        },
        set(target, prop, value) {
            if (typeof prop !== "string") return true;
            target.set(prop, value);
            return true;
        },
        has(target, prop) {
            return typeof prop === "string" && target.has(prop);
        },
        deleteProperty(target, prop) {
            if (typeof prop === "string") target.delete(prop);
            return true;
        },
        ownKeys(target) {
            return Array.from(target.keys());
        },
        getOwnPropertyDescriptor(target, prop) {
            if (typeof prop !== "string" || !target.has(prop)) return undefined;
            return {
                configurable: true,
                enumerable: true,
                writable: true,
                value: target.get(prop),
            };
        },
    });

    function makeRequire(parentId, parentModule) {
        function require(specifier) {
            if (typeof specifier !== "string") {
                throw makeError("ERR_INVALID_ARG_TYPE", "require() specifier must be a string");
            }
            const resolved = cjsHost.resolveCjs(parentId, specifier);
            if (!resolved || typeof resolved.id !== "string") {
                throw makeError("ERR_INVALID_ARG_VALUE", "cjsHost.resolveCjs returned an invalid result");
            }
            if (resolved.kind === "builtin") {
                const mod = builtinModule(resolved.id);
                if (mod === undefined) {
                    throw makeError(
                        "ERR_UNSUPPORTED",
                        "require() of unsupported built-in " + resolved.id,
                    );
                }
                return mod;
            }
            if (resolved.kind === "json") {
                return loadJson(resolved.id, resolved.dirname);
            }
            if (resolved.kind === "cjs") {
                return loadCjs(resolved.id, resolved.dirname, parentModule);
            }
            if (resolved.kind === "esm") {
                return loadEsm(resolved.id);
            }
            throw makeError("ERR_INVALID_ARG_VALUE", "cjsHost.resolveCjs returned unknown kind");
        }

        require.resolve = function resolve(specifier, options) {
            if (options && options.paths != null && options.paths.length !== 0) {
                throw makeError(
                    "ERR_UNSUPPORTED",
                    "require.resolve paths outside the confined graph are not supported",
                );
            }
            if (typeof specifier !== "string") {
                throw makeError("ERR_INVALID_ARG_TYPE", "require.resolve specifier must be a string");
            }
            const resolved = cjsHost.resolveCjs(parentId, specifier);
            if (!resolved || typeof resolved.id !== "string") {
                throw makeError("ERR_INVALID_ARG_VALUE", "cjsHost.resolveCjs returned an invalid result");
            }
            return resolved.id;
        };
        require.cache = cacheProxy;
        require.main = undefined;
        return require;
    }

    function loadJson(id, dirname) {
        if (cache.has(id)) return cache.get(id).exports;
        const source = cjsHost.loadCjsSource(id);
        if (typeof source !== "string") {
            throw makeError("ERR_INVALID_ARG_TYPE", "cjsHost.loadCjsSource must return a string");
        }
        const parsed = JSON.parse(stripBomAndShebang(source));
        cache.set(id, {
            exports: parsed,
            id: id,
            filename: id,
            path: dirname || dirnameOf(id),
            loaded: true,
            children: [],
            paths: [],
        });
        return parsed;
    }

    function namespaceValue(ns) {
        if (ns != null && typeof ns === "object" && Object.hasOwn(ns, "module.exports")) {
            return ns["module.exports"];
        }
        return ns;
    }

    function loadEsm(id) {
        const cached = cache.get(id);
        if (cached) {
            if (cached.evaluating) {
                throw makeError(
                    "ERR_REQUIRE_CYCLE",
                    "cannot require() ECMAScript module `" + id + "` while it is evaluating",
                );
            }
            return namespaceValue(cached.ns);
        }
        if (typeof cjsHost.requireEsm !== "function") {
            throw makeError(
                "ERR_REQUIRE_ESM",
                "cannot require() an ECMAScript module: ERR_REQUIRE_ESM",
            );
        }
        const entry = {
            exports: undefined,
            ns: null,
            evaluating: true,
            id: id,
            filename: id,
            path: dirnameOf(id),
            loaded: false,
            children: [],
            paths: [],
        };
        cache.set(id, entry);
        try {
            const ns = cjsHost.requireEsm(id);
            entry.ns = ns;
            entry.evaluating = false;
            entry.loaded = true;
            const value = namespaceValue(ns);
            entry.exports = value;
            return value;
        } catch (err) {
            cache.delete(id);
            throw err;
        }
    }

    function loadCjs(id, dirname, parentModule) {
        // Node cycle rule: a re-entrant require returns the partial exports
        // and does not consume another depth slot.
        if (cache.has(id)) return cache.get(id).exports;
        if (depth >= MAX_REQUIRE_DEPTH) {
            throw makeError(
                "ERR_REQUIRE_DEPTH",
                "require() exceeded maximum depth of " + MAX_REQUIRE_DEPTH,
            );
        }
        const dir = dirname || dirnameOf(id);
        const entry = {
            exports: {},
            id: id,
            filename: id,
            path: dir,
            loaded: false,
            children: [],
            paths: [],
            require: null,
        };
        const childRequire = makeRequire(id, entry);
        entry.require = childRequire;
        cache.set(id, entry);
        if (parentModule && parentModule.children) {
            parentModule.children.push(entry);
        }
        depth += 1;
        try {
            const source = cjsHost.loadCjsSource(id);
            if (typeof source !== "string") {
                throw makeError("ERR_INVALID_ARG_TYPE", "cjsHost.loadCjsSource must return a string");
            }
            const factory = compile(id, stripBomAndShebang(source));
            const fn = instantiate(factory);
            if (typeof fn !== "function") {
                throw makeError("ERR_INVALID_ARG_TYPE", "CJS wrapper did not compile");
            }
            fn.call(entry.exports, entry.exports, childRequire, entry, id, dir);
            entry.loaded = true;
            return entry.exports;
        } catch (err) {
            cache.delete(id);
            throw err;
        } finally {
            depth -= 1;
        }
    }

    function gateOrThrow(filename) {
        const id = filenameToId(filename);
        const stack = engineStack();
        if (stack == null) {
            throw makeError(
                "ERR_UNSUPPORTED",
                "createRequire() is not supported for this filename: user scripts cannot require()",
            );
        }
        const gate = cjsHost.canCreateRequire(id, stack);
        if (!gate || gate.allowed !== true) {
            throw makeError(
                "ERR_UNSUPPORTED",
                "createRequire() is not supported for this filename: user scripts cannot require()",
            );
        }
        return {
            parentId: gate.parentId || id,
            dirname: gate.dirname || dirnameOf(gate.parentId || id),
        };
    }

    function requireNpm(url) {
        if (typeof url !== "string" || url.length === 0 || !url.startsWith("npm://")) {
            throw makeError(
                "ERR_UNSUPPORTED",
                "requireNpm only accepts a minted npm:// facade URL",
            );
        }
        const gate = cjsHost.allowFacade(url);
        if (!gate || gate.allowed !== true) {
            throw makeError(
                "ERR_UNSUPPORTED",
                "requireNpm URL was not minted by this loader",
            );
        }
        return loadCjs(url, gate.dirname || dirnameOf(url), null);
    }

    function createRequireForParent(filename) {
        const gate = gateOrThrow(filename);
        return makeRequire(gate.parentId, null);
    }

    function runLocalCjsFile(absPath) {
        const gate = gateOrThrow(absPath);
        return loadCjs(gate.parentId, gate.dirname, null);
    }

    return {
        requireNpm: requireNpm,
        createRequireForParent: createRequireForParent,
        runLocalCjsFile: runLocalCjsFile,
    };
}
