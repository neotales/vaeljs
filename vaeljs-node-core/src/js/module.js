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
        "querystring",
        "stream",
        "stream/consumers",
        "stream/promises",
        "stream/web",
        "string_decoder",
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
    if (isV8) {
        builtinModuleList.push(
            "dns",
            "dns/promises",
            "http",
            "https",
            "net",
            "tls",
        );
        if (typeof host.http2Connect === "function") {
            builtinModuleList.push("http2");
        }
    }
    builtinModuleList.sort();

    const builtinModulesFrozen = Object.freeze(builtinModuleList);
    const builtinModuleSet = new Set(builtinModuleList);

    function isBuiltinFn(id) {
        if (typeof id !== "string" || id.length === 0) return false;
        const bare = id.startsWith("node:") ? id.slice(5) : id;
        return builtinModuleSet.has(bare);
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

    // Not frozen here. The engine patches `createRequire` when confined
    // CommonJS is installed, then freezes the object before user code runs.
    const moduleMod = {
        builtinModules: builtinModulesFrozen,
        createRequire: createRequireFn,
        findPackageJSON: findPackageJSONFn,
        isBuiltin: isBuiltinFn,
        syncBuiltinESMExports: syncBuiltinESMExportsFn,
    };
