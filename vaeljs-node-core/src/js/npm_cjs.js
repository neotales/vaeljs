// Confined CommonJS runtime shared by vaeljs-core and vaeljs-lite-core.
//
// Factory: (cjsHost, getBuiltinModule) => runtime
//
// Rust resolves and confines. This script evaluates. It does not assign
// Buffer, process, or timers onto globalThis. globalThis is passed only as
// the wrapper's `global` parameter, because published CJS stashes state there.
//
// cjsHost.resolveCjs(parentId, specifier) ->
//   { kind: "builtin" | "cjs" | "json", id: string, dirname?: string }
//   Throws ERR_REQUIRE_ESM or ERR_UNSUPPORTED. For "builtin", id is "node:...".
// cjsHost.loadCjsSource(id) -> string   (UTF-8, capped at 16 MiB on the Rust side)
// cjsHost.canCreateRequire(filename) ->
//   { allowed: boolean, parentId?: string, dirname?: string }
//
// Phase 2B registers this source as vael-npm-cjs:runtime and wires cjsHost.
// Phase 2b's local entrypoint calls runLocalCjsFile. Do not copy this file.
(cjsHost, getBuiltinModule) => {
    const cache = new Map();
    const MAX_REQUIRE_DEPTH = 64;
    let depth = 0;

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
        const slash = id.lastIndexOf("/");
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

    function builtinModule(id) {
        if (typeof getBuiltinModule !== "function") return undefined;
        try {
            return getBuiltinModule(id);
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
            "exports",
            "require",
            "module",
            "__filename",
            "__dirname",
            "Buffer",
            "process",
            "global",
            "setTimeout",
            "clearTimeout",
            "setInterval",
            "clearInterval",
            "setImmediate",
            "clearImmediate",
            '"use strict";\n' + body + "\n//# sourceURL=" + sourceUrl,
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
            const fn = compile(id, stripBomAndShebang(source));
            const bindings = wrapperBindings();
            fn.call(
                entry.exports,
                entry.exports,
                childRequire,
                entry,
                id,
                dir,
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
        const gate = cjsHost.canCreateRequire(id);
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
        if (typeof url !== "string" || url.length === 0) {
            throw makeError("ERR_INVALID_ARG_TYPE", "requireNpm url must be a string");
        }
        return loadCjs(url, dirnameOf(url), null);
    }

    function requireNpmJson(url) {
        if (typeof url !== "string" || url.length === 0) {
            throw makeError("ERR_INVALID_ARG_TYPE", "requireNpmJson url must be a string");
        }
        return loadJson(url, dirnameOf(url));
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
        requireNpmJson: requireNpmJson,
        createRequireForParent: createRequireForParent,
        runLocalCjsFile: runLocalCjsFile,
    };
}
