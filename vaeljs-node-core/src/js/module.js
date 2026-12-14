    // -------------------------------------------------------------------------
    // node:module (Shared: V8 & Lite)
    // -------------------------------------------------------------------------
    const MAX_FIND_PKG_DEPTH = 64;
    const hostCreateRequire = Object.hasOwn(host, "createRequire")
        ? host.createRequire
        : undefined;

    const builtinModuleList = [
        "assert",
        "assert/strict",
        "buffer",
        "child_process",
        "console",
        "constants",
        "crypto",
        "diagnostics_channel",
        "events",
        "fs",
        "module",
        "os",
        "path",
        "path/posix",
        "path/win32",
        "perf_hooks",
        "process",
        "punycode",
        "querystring",
        "stream",
        "stream/consumers",
        "stream/promises",
        "stream/web",
        "string_decoder",
        "sys",
        "tty",
        "url",
        "util",
        "util/types",
        "v8",
        "worker_threads",
        "zlib",
    ];
    if (hasFsPromises) {
        builtinModuleList.push("fs/promises");
    }
    if (hasTimers) {
        builtinModuleList.push("timers", "timers/promises");
    }
    builtinModuleList.push("async_hooks", "readline", "readline/promises");
    if (typeof host.dgramCreate === "function") builtinModuleList.push("dgram");
    if (typeof host.netTcpConnect === "function") {
        builtinModuleList.push(
            "dns",
            "dns/promises",
            "http",
            "https",
            "net",
            "tls",
        );
        if (host.hasHttp2Surface === true || typeof host.http2Connect === "function") {
            builtinModuleList.push("http2");
        }
    }
    if (typeof host.vmCheck === "function") builtinModuleList.push("vm", "repl");
    const builtinModuleSet = new makeSet();
    for (let index = 0; index < builtinModuleList.length; index++) {
        setAdd(builtinModuleSet, builtinModuleList[index]);
    }
    const prefixOnlyBuiltins = new makeSet();
    setAdd(prefixOnlyBuiltins, "node:sea");
    setAdd(prefixOnlyBuiltins, "node:test");
    setAdd(prefixOnlyBuiltins, "node:test/reporters");
    if (typeof host.sqlite === "function") setAdd(prefixOnlyBuiltins, "node:sqlite");
    if (typeof host.quicConnect === "function") setAdd(prefixOnlyBuiltins, "node:quic");
    if (typeof host.ffiOpen === "function") setAdd(prefixOnlyBuiltins, "node:ffi");
    const blockedBuiltin = (name) => isBuiltinBlockedFn !== null
        && isBuiltinBlockedFn(reflectApplyIntrinsic(stringStartsWith, name, ["node:"]) ? name : "node:" + name);
    const builtinModulesFrozen = (() => {
        const merged = [];
        for (let index = 0; index < builtinModuleList.length; index++) {
            const name = builtinModuleList[index];
            if (!blockedBuiltin(name)) merged[merged.length] = name;
        }
        setForEach(prefixOnlyBuiltins, (name) => {
            if (!blockedBuiltin(name)) merged[merged.length] = name;
        });
        bootArraySort(merged, (left, right) => (left < right ? -1 : left > right ? 1 : 0));
        return objectFreeze(merged);
    })();

    function isBuiltinFn(id) {
        if (typeof id !== "string" || id.length === 0) return false;
        const prefixed = reflectApplyIntrinsic(stringStartsWith, id, ["node:"]);
        const bare = prefixed ? reflectApplyIntrinsic(stringSlice, id, [5]) : id;
        if (blockedBuiltin(id)) return false;
        return setHas(builtinModuleSet, bare) || setHas(prefixOnlyBuiltins, id);
    }

    function createRequireFn(filename) {
        // Without the boot-captured hook, user scripts and --no-npm-cjs builds keep the
        // historical ERR_UNSUPPORTED throw.
        if (typeof hostCreateRequire === "function") {
            return hostCreateRequire(filename);
        }
        throw makeNodeError(
            makeError,
            "ERR_UNSUPPORTED",
            "createRequire() is not supported: VaelJS is an ESM-only runtime without CommonJS require()",
        );
    }

    function syncBuiltinESMExportsFn() {
        // No-op in ESM-only runtime.
    }

    function resolvePackagePathArg(arg, fallback) {
        if (arg === undefined || arg === null) return fallback;
        if (arg instanceof URL) {
            if (arg.protocol !== "file:") return null;
            return fileURLToPath(arg.href);
        }
        if (typeof arg === "string") {
            if (arg.startsWith("file:")) {
                return fileURLToPath(arg);
            }
            return arg;
        }
        throw makeNodeError(
            makeTypeError,
            "ERR_INVALID_ARG_TYPE",
            "specifier/base must be a string or file URL",
        );
    }

    function extractPackageName(specifier) {
        if (specifier.startsWith("@")) {
            const firstSlash = specifier.indexOf("/");
            if (firstSlash === -1) return null;
            const secondSlash = specifier.indexOf("/", firstSlash + 1);
            return secondSlash === -1 ? specifier : specifier.slice(0, secondSlash);
        }
        const slash = specifier.indexOf("/");
        return slash === -1 ? specifier : specifier.slice(0, slash);
    }

    function findPackageJSONFn(specifier, base) {
        const specPath = resolvePackagePathArg(specifier, null);
        if (specPath === null || specPath === "") return undefined;

        const baseRaw = resolvePackagePathArg(base, processMod.cwd());
        if (baseRaw === null) return undefined;

        let startDir = pathMod.resolve(baseRaw);
        try {
            if (fsMod.existsSync(startDir) && fsMod.statSync(startDir).isFile()) {
                startDir = pathMod.dirname(startDir);
            }
        } catch {
            // Treat non-existent base as directory/file path and walk upward from its dirname.
            startDir = pathMod.dirname(startDir);
        }

        const isRelativeOrAbs =
            specPath.startsWith("./")
            || specPath.startsWith("../")
            || specPath === "."
            || specPath === ".."
            || pathMod.isAbsolute(specPath);

        if (isRelativeOrAbs) {
            let cur = pathMod.resolve(startDir, specPath);
            try {
                if (fsMod.existsSync(cur) && fsMod.statSync(cur).isFile()) {
                    cur = pathMod.dirname(cur);
                }
            } catch {
                // Keep resolved path.
            }
            for (let depth = 0; depth < MAX_FIND_PKG_DEPTH; depth++) {
                const candidate = pathMod.join(cur, "package.json");
                try {
                    if (fsMod.existsSync(candidate) && fsMod.statSync(candidate).isFile()) {
                        return candidate;
                    }
                } catch {
                    // Continue upward.
                }
                const parent = pathMod.dirname(cur);
                if (parent === cur) break;
                cur = parent;
            }
            return undefined;
        }

        const pkgName = extractPackageName(specPath);
        if (!pkgName) return undefined;
        let cur = startDir;
        for (let depth = 0; depth < MAX_FIND_PKG_DEPTH; depth++) {
            const candidate = pathMod.join(cur, "node_modules", pkgName, "package.json");
            try {
                if (fsMod.existsSync(candidate) && fsMod.statSync(candidate).isFile()) {
                    return candidate;
                }
            } catch {
                // Continue upward.
            }
            const parent = pathMod.dirname(cur);
            if (parent === cur) break;
            cur = parent;
        }
        return undefined;
    }

    function Module(id = "", parent) {
        const strId = typeof id === "string" ? id : String(id);
        defineDataProp(this, "id", strId);
        defineDataProp(this, "path", strId ? pathMod.dirname(strId) : "");
        defineDataProp(this, "exports", {});
        defineDataProp(this, "parent", parent === undefined ? null : parent);
        defineDataProp(this, "filename", null);
        defineDataProp(this, "loaded", false);
        defineDataProp(this, "children", []);
        defineDataProp(this, "paths", []);
    }

    // Inert compatibility extension table exposed as `Module._extensions` and
    // `require.extensions`. Confined CJS loading never dispatches through this
    // map, so writes do not affect loading. The native handler delegates
    // to the same host gate as process.dlopen.
    const moduleExtensions = {
        ".js": function jsLoader(_mod, _filename) {
            throw makeNodeError(
                makeError,
                "ERR_UNSUPPORTED",
                "Module._extensions[\".js\"] is confined to CommonJS package loading",
            );
        },
        ".json": function jsonLoader(_mod, _filename) {
            throw makeNodeError(
                makeError,
                "ERR_UNSUPPORTED",
                "Module._extensions[\".json\"] is confined to CommonJS package loading",
            );
        },
        ".node": function nodeLoader(mod, filename) {
            return nativeDlopen(mod, filename);
        },
    };

    const moduleGlobalPaths = Object.freeze([]);
    const moduleWrapper = Object.freeze([
        "(function (exports, require, module, __filename, __dirname) { ",
        "\n});",
    ]);

    function wrapModuleFn(script) {
        return moduleWrapper[0] + script + moduleWrapper[1];
    }

    function nodeModulePathsFn(from) {
        if (typeof from !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "from" argument must be of type string.${formatArgTypeReceived(from)}`,
            );
        }
        const resolved = pathMod.resolve(from);
        if (resolved === "/") {
            return ["/node_modules"];
        }
        const paths = [];
        let cur = resolved;
        for (;;) {
            if (pathMod.basename(cur) !== "node_modules") {
                paths.push(pathMod.join(cur, "node_modules"));
            }
            const parent = pathMod.dirname(cur);
            if (parent === cur) break;
            cur = parent;
        }
        return paths;
    }

    function findPathFn(request, paths, _isMain) {
        if (typeof request !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "request" argument must be of type string.${formatArgTypeReceived(request)}`,
            );
        }
        if (request.length === 0 || isBuiltinFn(request)) {
            return false;
        }
        // Confined runtime: never scans host or confined directories; always
        // returns `false` for valid string requests.
        void paths;
        return false;
    }

    function resolveFilenameFn(request, parent, isMain, options) {
        if (typeof request !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "request" argument must be of type string.${formatArgTypeReceived(request)}`,
            );
        }
        if (isBuiltinFn(request)) {
            return request;
        }
        if (
            parent !== null
            && parent !== undefined
            && typeof parent === "object"
            && typeof parent.require === "function"
            && typeof parent.require.resolve === "function"
        ) {
            return parent.require.resolve(request, options);
        }
        const filename = findPathFn(request, [], isMain);
        if (!filename) {
            throw makeNodeError(
                makeError,
                "MODULE_NOT_FOUND",
                `Cannot find module '${request}'`,
            );
        }
        return filename;
    }

    defineDataProp(Module.prototype, "load", function load(filename) {
        if (typeof filename !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "filename" argument must be of type string.${formatArgTypeReceived(filename)}`,
            );
        }
        throw makeNodeError(
            makeError,
            "ERR_UNSUPPORTED",
            "Module.prototype.load is confined to CommonJS package loading",
        );
    });

    defineDataProp(Module.prototype, "require", function require(id) {
        if (typeof id !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "id" argument must be of type string.${formatArgTypeReceived(id)}`,
            );
        }
        throw makeNodeError(
            makeError,
            "ERR_UNSUPPORTED",
            "Module.prototype.require is not supported outside confined CommonJS loading",
        );
    });

    defineDataProp(Module.prototype, "_compile", function _compile(_content, _filename, _format) {
        throw makeNodeError(
            makeError,
            "ERR_UNSUPPORTED",
            "Module.prototype._compile is not supported outside confined CommonJS loading",
        );
    });

    defineDataProp(Module, "Module", Module);
    defineDataProp(Module, "_cache", objectCreate(null));
    defineDataProp(Module, "_extensions", moduleExtensions);
    defineDataProp(Module, "_findPath", findPathFn);
    defineDataProp(Module, "_nodeModulePaths", nodeModulePathsFn);
    defineDataProp(Module, "_resolveFilename", resolveFilenameFn);
    defineDataProp(Module, "builtinModules", builtinModulesFrozen);
    defineDataProp(Module, "createRequire", createRequireFn);
    defineDataProp(Module, "findPackageJSON", findPackageJSONFn);
    defineDataProp(Module, "globalPaths", moduleGlobalPaths);
    defineDataProp(Module, "isBuiltin", isBuiltinFn);
    defineDataProp(Module, "syncBuiltinESMExports", syncBuiltinESMExportsFn);
    defineDataProp(Module, "wrap", wrapModuleFn);
    defineDataProp(Module, "wrapper", moduleWrapper);

    // Not frozen here: Node exposes `Module`, `Module._extensions`, and
    // `Module._resolveFilename` as mutable properties inside the isolate, and
    // `_applyModuleHook` patches `Module.createRequire` when confined CommonJS
    // is enabled.
    const moduleMod = Module;
