    // -------------------------------------------------------------------------
    // node:module (Shared: V8 & Lite)
    // -------------------------------------------------------------------------
    const MAX_FIND_PKG_DEPTH = 64;
    const isWin = pathMod.sep === "\\";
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
    // M1: append through `defineDataProp` at the next index (never
    // `Array.prototype.push`, whose species/`length` handling is
    // guest-visible state).
    function pushBuiltin(name) {
        defineDataProp(builtinModuleList, builtinModuleList.length, name);
    }
    function pushBuiltins(names) {
        for (let i = 0; i < names.length; i++) {
            pushBuiltin(names[i]);
        }
    }
    if (hasFsPromises) {
        pushBuiltin("fs/promises");
    }
    if (hasTimers) {
        pushBuiltins(["timers", "timers/promises"]);
    }
    pushBuiltins(["async_hooks", "readline", "readline/promises"]);
    if (typeof host.dgramCreate === "function") pushBuiltin("dgram");
    if (typeof host.netTcpConnect === "function") {
        pushBuiltins([
            "dns",
            "dns/promises",
            "http",
            "https",
            "net",
            "tls",
        ]);
        if (host.hasHttp2Surface === true || typeof host.http2Connect === "function") {
            pushBuiltin("http2");
        }
    }
    if (typeof host.vmCheck === "function") pushBuiltins(["vm", "repl"]);
    const builtinModuleSet = new makeSet();
    for (let index = 0; index < builtinModuleList.length; index++) {
        setAdd(builtinModuleSet, builtinModuleList[index]);
    }
    const prefixOnlyBuiltins = new makeSet();
    setAdd(prefixOnlyBuiltins, "node:sea");
    setAdd(prefixOnlyBuiltins, "node:test");
    setAdd(prefixOnlyBuiltins, "node:test/reporters");
    if (typeof host.sqlite === "function") setAdd(prefixOnlyBuiltins, "node:sqlite");
    if (host.hasQuic === true) setAdd(prefixOnlyBuiltins, "node:quic");
    if (typeof host.ffiOpen === "function") setAdd(prefixOnlyBuiltins, "node:ffi");
    const blockedBuiltin = (name) => isBuiltinBlockedFn !== null
        && isBuiltinBlockedFn(stringStartsWith(name, "node:") ? name : "node:" + name);
    const builtinModulesFrozen = (() => {
        const merged = [];
        for (let index = 0; index < builtinModuleList.length; index++) {
            const name = builtinModuleList[index];
            if (!blockedBuiltin(name)) defineDataProp(merged, merged.length, name);
        }
        setForEach(prefixOnlyBuiltins, (name) => {
            if (!blockedBuiltin(name)) defineDataProp(merged, merged.length, name);
        });
        bootArraySort(merged, (left, right) => (left < right ? -1 : left > right ? 1 : 0));
        return objectFreeze(merged);
    })();

    function isBuiltinFn(id) {
        if (typeof id !== "string" || id.length === 0) return false;
        const prefixed = stringStartsWith(id, "node:");
        const bare = prefixed ? stringSlice(id, 5) : id;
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
        // Re-run every registered builtin facade syncer: each ESM facade
        // re-reads its named exports from the (possibly CJS-patched)
        // module object into its live bindings (NMOD-05). V8 facades
        // register through the internal registry array; Lite registers
        // retained module exports. Without either mechanism (ESM-only
        // embedder builds) this stays a harmless no-op.
        if (typeof _runBuiltinSync === "function") {
            _runBuiltinSync();
        }
    }

    function notImplementedFn(name) {
        return makeNodeError(
            makeError,
            "ERR_NOT_IMPLEMENTED",
            `${name} is not implemented in this runtime`,
        );
    }

    // One `statSync` per probe (no existsSync+statSync pair), memoized per
    // directory (NMOD-17). M2: both caches are bounded at 1024 entries
    // (cleared wholesale on overflow), negative misses are NOT cached
    // across walked directories, and cached positive hits are
    // stat-verified on every use so runtime fs changes (a manifest
    // created, replaced, or deleted after the first probe) are
    // observed immediately.
    const MAX_FIND_PACKAGE_CACHE = 1024;
    const findPackageJSONCache = objectCreate(null);
    const findBarePackageJSONCache = objectCreate(null);

    function findCacheSet(cache, key, value) {
        if (!hasOwn(cache, key) && objectKeys(cache).length >= MAX_FIND_PACKAGE_CACHE) {
            const keys = objectKeys(cache);
            for (let i = 0; i < keys.length; i++) {
                delete cache[keys[i]];
            }
        }
        cache[key] = value;
    }

    function statIsFile(path) {
        try {
            return fsMod.statSync(path).isFile();
        } catch {
            return false;
        }
    }

    function statExists(path) {
        try {
            fsMod.statSync(path);
            return true;
        } catch {
            return false;
        }
    }

    function findPackageJSONInDir(startDir) {
        let cur = startDir;
        for (let depth = 0; depth < MAX_FIND_PKG_DEPTH; depth++) {
            if (hasOwn(findPackageJSONCache, cur)) {
                const cached = findPackageJSONCache[cur];
                if (cached !== null && statIsFile(cached)) {
                    // R3 M2: cache entries only ever name the manifest
                    // in their own directory (see below), so a hit here
                    // is never an ancestor's manifest shadowing a
                    // closer one created since. Do not propagate the
                    // hit to `seenDirs`: intermediate directories are
                    // re-probed on every walk.
                    return cached;
                }
                // Stale positive hit (manifest moved/deleted) or a
                // legacy negative entry: evict and re-probe this dir.
                delete findPackageJSONCache[cur];
            }
            const candidate = pathMod.join(cur, "package.json");
            if (statIsFile(candidate)) {
                // R3 M2: cache ONLY this directory's own hit. Caching
                // the ancestor hit for every walked directory would
                // shadow a closer `package.json` created later in an
                // intermediate directory.
                findCacheSet(findPackageJSONCache, cur, candidate);
                return candidate;
            }
            const parent = pathMod.dirname(cur);
            if (parent === cur) {
                // M2: negative results are not cached across walked
                // directories, so a manifest created later is seen.
                return undefined;
            }
            cur = parent;
        }
        return undefined;
    }

    function findBarePackageJSON(pkgName, startDir) {
        let cur = startDir;
        for (let depth = 0; depth < MAX_FIND_PKG_DEPTH; depth++) {
            const key = cur + "\u0000" + pkgName;
            if (hasOwn(findBarePackageJSONCache, key)) {
                const cached = findBarePackageJSONCache[key];
                if (cached !== null && statIsFile(cached)) {
                    // R3 M2: bare entries only ever name the manifest
                    // under their own directory's `node_modules`
                    // (see below), never an ancestor's propagated
                    // hit. Intermediate directories are re-probed on
                    // every walk, so a closer `node_modules/<pkg>`
                    // created later is observed immediately.
                    return cached;
                }
                delete findBarePackageJSONCache[key];
            }
            const candidate = pathMod.join(cur, "node_modules", pkgName, "package.json");
            if (statIsFile(candidate)) {
                // R3 M2: cache ONLY this directory's own hit.
                findCacheSet(findBarePackageJSONCache, key, candidate);
                return candidate;
            }
            const parent = pathMod.dirname(cur);
            if (parent === cur) {
                return undefined;
            }
            cur = parent;
        }
        return undefined;
    }

    function extractPackageName(specifier) {
        // Boot-captured string intrinsics only: guest-mutable
        // `String.prototype` methods must not steer parsing (NMOD-23).
        if (stringStartsWith(specifier, "@")) {
            const firstSlash = stringIndexOf(specifier, "/");
            if (firstSlash === -1) return null;
            const secondSlash = stringIndexOf(specifier, "/", firstSlash + 1);
            return secondSlash === -1 ? specifier : stringSlice(specifier, 0, secondSlash);
        }
        const slash = stringIndexOf(specifier, "/");
        return slash === -1 ? specifier : stringSlice(specifier, 0, slash);
    }

    function invalidUrlError(message) {
        return makeNodeError(makeTypeError, "ERR_INVALID_URL", message);
    }

    function findPackageJSONFn(specifier, base) {
        // Node v26 semantics (NMOD-06): the base must be a URL (or an
        // absolute path, which is read as a file URL); relative and
        // absolute-path specifiers resolve against it and must exist;
        // the upward walk always starts at the target's dirname (a
        // trailing slash therefore makes the target itself the start
        // directory, matching `path.dirname` on the URL path).
        let basePath;
        const hasBase = base !== undefined;
        if (hasBase) {
            if (base instanceof URL) {
                if (base.protocol !== "file:") {
                    throw invalidUrlError("Invalid URL");
                }
                basePath = fileURLToPath(base.href);
            } else if (typeof base === "string") {
                // Check absolute paths before URL parsing: on Windows
                // `new URL("C:\\...\\entry.js")` succeeds with a
                // single-letter drive scheme (`c:`), which would
                // otherwise be rejected as a non-file URL. Absolute
                // `file:`/`https:` URLs are not absolute paths on any
                // platform, so they still fall through to URL parsing.
                if (pathMod.isAbsolute(base)) {
                    basePath = base;
                } else {
                    let parsed = null;
                    try {
                        parsed = new URL(base);
                    } catch {
                        parsed = null;
                    }
                    if (parsed !== null) {
                        if (parsed.protocol !== "file:") {
                            throw invalidUrlError("Invalid URL");
                        }
                        basePath = fileURLToPath(parsed.href);
                    } else {
                        throw invalidUrlError("Invalid URL");
                    }
                }
            } else {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "base" argument must be of type string.${formatArgTypeReceived(base)}`,
                );
            }
        }

        const fromPath = hasBase ? basePath : null;

        if (specifier instanceof URL) {
            if (specifier.protocol !== "file:") {
                throw invalidUrlError("Invalid URL");
            }
            const targetPath = fileURLToPath(specifier.href);
            if (!statExists(targetPath)) {
                throw makeNodeError(
                    makeError,
                    "ERR_MODULE_NOT_FOUND",
                    `Cannot find module '${targetPath}' imported from '${fromPath ?? specifier.href}'`,
                );
            }
            const startDir = stringEndsWith(specifier.href, "/")
                ? targetPath
                : pathMod.dirname(targetPath);
            return findPackageJSONInDir(startDir);
        }

        const spec = typeof specifier === "string" ? specifier : String(specifier);

        if (!hasBase) {
            let parsed = null;
            try {
                parsed = new URL(spec);
            } catch {
                parsed = null;
            }
            if (parsed === null || parsed.protocol !== "file:") {
                throw makeNodeError(
                    makeError,
                    "ERR_UNSUPPORTED_RESOLVE_REQUEST",
                    `Failed to resolve module specifier "${spec}" from "data:": Invalid relative URL or base scheme is not hierarchical.`,
                );
            }
            const targetPath = fileURLToPath(parsed.href);
            if (!statExists(targetPath)) {
                throw makeNodeError(
                    makeError,
                    "ERR_MODULE_NOT_FOUND",
                    `Cannot find module '${targetPath}' imported from '${parsed.href}'`,
                );
            }
            const startDir = stringEndsWith(parsed.href, "/")
                ? targetPath
                : pathMod.dirname(targetPath);
            return findPackageJSONInDir(startDir);
        }

        const isFileUrl = stringStartsWith(spec, "file:");
        const isRelativeOrAbs =
            stringStartsWith(spec, "./")
            || stringStartsWith(spec, "../")
            || spec === "."
            || spec === ".."
            || pathMod.isAbsolute(spec);

        if (isFileUrl || isRelativeOrAbs) {
            let targetPath;
            if (isFileUrl) {
                targetPath = fileURLToPath(spec);
            } else if (pathMod.isAbsolute(spec)) {
                targetPath = spec;
            } else {
                targetPath = pathMod.resolve(pathMod.dirname(basePath), spec);
            }
            if (!statExists(targetPath)) {
                throw makeNodeError(
                    makeError,
                    "ERR_MODULE_NOT_FOUND",
                    `Cannot find module '${targetPath}' imported from '${basePath}'`,
                );
            }
            const startDir = stringEndsWith(spec, "/") || (isWin && stringEndsWith(spec, "\\"))
                ? targetPath
                : pathMod.dirname(targetPath);
            return findPackageJSONInDir(startDir);
        }

        const pkgName = extractPackageName(spec) ?? spec;
        const found = findBarePackageJSON(pkgName, pathMod.dirname(basePath));
        if (found === undefined) {
            throw makeNodeError(
                makeError,
                    "ERR_MODULE_NOT_FOUND",
                `Cannot find package '${pkgName}' imported from '${basePath}'`,
            );
        }
        return found;
    }

    function findSourceMapFn() {
        // This runtime never registers source maps for builtins or user
        // modules, so there is never a map to report (NMOD-09).
        return undefined;
    }

    function getSourceMapsSupportFn() {
        const state = objectCreate(null);
        state.enabled = processMod.sourceMapsEnabled === true;
        state.nodeModules = false;
        state.generatedCode = false;
        return objectFreeze(state);
    }

    function setSourceMapsSupportFn(enabled) {
        if (typeof enabled !== "boolean") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "enabled" argument must be of type boolean.${formatArgTypeReceived(enabled)}`,
            );
        }
        if (typeof processMod.setSourceMapsEnabled === "function") {
            processMod.setSourceMapsEnabled(enabled);
        } else {
            processMod.sourceMapsEnabled = enabled;
        }
        return undefined;
    }

    // --- SourceMap (internal/source_map) minimal faithful implementation ---
    const sourceMapBase64 = objectCreate(null);
    {
        const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        for (let i = 0; i < alphabet.length; i++) {
            sourceMapBase64[stringSlice(alphabet, i, i + 1)] = i;
        }
    }

    function decodeVlq(text, pos) {
        let factor = 1;
        let value = 0;
        let digit;
        do {
            if (pos.index >= text.length) return null;
            const ch = stringSlice(text, pos.index, pos.index + 1);
            digit = sourceMapBase64[ch];
            if (digit === undefined) return null;
            pos.index += 1;
            value += (digit & 31) * factor;
            factor *= 32;
        } while ((digit & 32) !== 0);
        const negative = value % 2 === 1;
        value = Math.floor(value / 2);
        return negative ? -value : value;
    }

    function decodeSourceMapMappings(mappings, sources, names) {
        const lines = [];
        let sourceIndex = 0;
        let originalLine = 0;
        let originalColumn = 0;
        let nameIndex = 0;
        const text = typeof mappings === "string" ? mappings : "";
        let lineStart = 0;
        for (let lineNo = 0; ; lineNo++) {
            let lineEnd = stringIndexOf(text, ";", lineStart);
            const isLast = lineEnd === -1;
            if (isLast) lineEnd = text.length;
            const lineText = stringSlice(text, lineStart, lineEnd);
            const segments = [];
            let generatedColumn = 0;
            let segStart = 0;
            while (segStart < lineText.length) {
                let segEnd = stringIndexOf(lineText, ",", segStart);
                if (segEnd === -1) segEnd = lineText.length;
                const segText = stringSlice(lineText, segStart, segEnd);
                const pos = { index: 0 };
                const fields = [];
                while (pos.index < segText.length) {
                    const decoded = decodeVlq(segText, pos);
                    if (decoded === null) break;
                    fields[fields.length] = decoded;
                }
                if (fields.length >= 4) {
                    generatedColumn += fields[0];
                    sourceIndex += fields[1];
                    originalLine += fields[2];
                    originalColumn += fields[3];
                    let name;
                    if (fields.length >= 5) {
                        nameIndex += fields[4];
                        name = names[nameIndex];
                    }
                    segments[segments.length] = {
                        generatedColumn,
                        generatedLine: lineNo,
                        originalSource: sources[sourceIndex],
                        originalLine,
                        originalColumn,
                        name,
                    };
                } else if (fields.length >= 1) {
                    generatedColumn += fields[0];
                    segments[segments.length] = {
                        generatedColumn,
                        generatedLine: lineNo,
                        originalSource: undefined,
                        originalLine: undefined,
                        originalColumn: undefined,
                        name: undefined,
                    };
                }
                segStart = segEnd + 1;
            }
            lines[lines.length] = segments;
            if (isLast) break;
            lineStart = lineEnd + 1;
        }
        return lines;
    }

    function SourceMap(payload) {
        if (!new.target) {
            throw new makeTypeError(
                "Class constructor SourceMap cannot be invoked without 'new'",
            );
        }
        if (payload === null || typeof payload !== "object") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "payload" argument must be of type object.${formatArgTypeReceived(payload)}`,
            );
        }
        defineDataProp(this, "_payload", payload, false, false, false);
        // `_decoded` must stay writable: `sourceMapLines` caches the
        // decoded mappings with `map._decoded = decoded`, which throws
        // in strict mode on a non-writable property. (The shared
        // three-argument `defineDataProp` ignores the extra flags, so
        // define the descriptor explicitly to make `writable: true`
        // unambiguous.)
        {
            const decodedDesc = objectCreate(null);
            decodedDesc.value = null;
            decodedDesc.writable = true;
            decodedDesc.enumerable = false;
            decodedDesc.configurable = false;
            objectDefineProperty(this, "_decoded", decodedDesc);
        }
    }

    function sourceMapLines(map) {
        let decoded = map._decoded;
        if (decoded === null) {
            const payload = map._payload;
            const sources = Array.isArray(payload.sources) ? payload.sources : [];
            const names = Array.isArray(payload.names) ? payload.names : [];
            decoded = decodeSourceMapMappings(payload.mappings, sources, names);
            map._decoded = decoded;
        }
        return decoded;
    }

    {
        const payloadDesc = objectCreate(null);
        payloadDesc.enumerable = false;
        payloadDesc.configurable = true;
        payloadDesc.get = function payload() {
            return this._payload;
        };
        objectDefineProperty(SourceMap.prototype, "payload", payloadDesc);
        const lengthsDesc = objectCreate(null);
        lengthsDesc.enumerable = false;
        lengthsDesc.configurable = true;
        // Node v26's `lineLengths` getter computes lazily and returns
        // `undefined` for payloads it has not annotated; mirror that.
        lengthsDesc.get = function lineLengths() {
            return undefined;
        };
        objectDefineProperty(SourceMap.prototype, "lineLengths", lengthsDesc);
    }

    defineDataProp(SourceMap.prototype, "findEntry", function findEntry(line, column) {
        if (typeof line !== "number" || typeof column !== "number" || line < 0 || column < 0) {
            return {};
        }
        const lines = sourceMapLines(this);
        let best = null;
        for (let l = 0; l < lines.length; l++) {
            const segments = lines[l];
            for (let s = 0; s < segments.length; s++) {
                const seg = segments[s];
                if (seg.generatedLine < line
                    || (seg.generatedLine === line && seg.generatedColumn <= column)) {
                    if (best === null
                        || seg.generatedLine > best.generatedLine
                        || (seg.generatedLine === best.generatedLine
                            && seg.generatedColumn > best.generatedColumn)) {
                        best = seg;
                    }
                }
            }
        }
        if (best === null || best.originalSource === undefined) return {};
        const entry = {
            generatedLine: best.generatedLine,
            generatedColumn: best.generatedColumn,
            originalSource: best.originalSource,
            originalLine: best.originalLine,
            originalColumn: best.originalColumn,
        };
        if (best.name !== undefined) entry.name = best.name;
        return entry;
    });

    defineDataProp(SourceMap.prototype, "findOrigin", function findOrigin(line, column) {
        // Inputs are 1-based GENERATED positions (Node v26
        // internal/source_map contract): find the segment with the
        // greatest generated (line, column) at or before the query,
        // then report its original position (also 1-based).
        if (typeof line !== "number" || typeof column !== "number" || line < 1 || column < 1) {
            return {};
        }
        const wantLine = line - 1;
        const wantColumn = column - 1;
        const lines = sourceMapLines(this);
        let best = null;
        for (let l = 0; l < lines.length; l++) {
            const segments = lines[l];
            for (let s = 0; s < segments.length; s++) {
                const seg = segments[s];
                if (seg.originalSource === undefined) continue;
                if (seg.generatedLine < wantLine
                    || (seg.generatedLine === wantLine && seg.generatedColumn <= wantColumn)) {
                    if (best === null
                        || seg.generatedLine > best.generatedLine
                        || (seg.generatedLine === best.generatedLine
                            && seg.generatedColumn > best.generatedColumn)) {
                        best = seg;
                    }
                }
            }
        }
        if (best === null) return {};
        const ordered = {};
        if (best.name !== undefined) ordered.name = best.name;
        ordered.fileName = best.originalSource;
        ordered.lineNumber = best.originalLine + 1;
        ordered.columnNumber = best.originalColumn + 1;
        return ordered;
    });

    // --- compile cache state (NMOD-09) ---
    const compileCacheStatus = objectCreate(null);
    defineDataProp(compileCacheStatus, "FAILED", 0);
    defineDataProp(compileCacheStatus, "ENABLED", 1);
    defineDataProp(compileCacheStatus, "ALREADY_ENABLED", 2);
    defineDataProp(compileCacheStatus, "DISABLED", 3);
    objectFreeze(compileCacheStatus);
    const moduleConstants = objectCreate(null);
    defineDataProp(moduleConstants, "compileCacheStatus", compileCacheStatus);
    objectFreeze(moduleConstants);

    let compileCacheState = null;
    function compileCacheSegment() {
        const nodeVersion = processMod.versions && typeof processMod.versions.node === "string"
            ? processMod.versions.node
            : "0";
        let arch = "unknown";
        try {
            arch = osMod.arch();
        } catch {
            arch = "unknown";
        }
        return `vaeljs-${arch}-${nodeVersion}`;
    }

    function enableCompileCacheFn(cacheDir) {
        if (cacheDir !== undefined && typeof cacheDir !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                "cacheDir should be a string",
            );
        }
        if (compileCacheState !== null) {
            return { status: 2, directory: compileCacheState.dir };
        }
        const base = cacheDir !== undefined && cacheDir !== ""
            ? pathMod.resolve(cacheDir)
            : pathMod.join(osMod.tmpdir(), "node-compile-cache");
        const dir = pathMod.join(base, compileCacheSegment());
        try {
            fsMod.mkdirSync(dir, { recursive: true });
        } catch {
            return { status: 0, directory: base };
        }
        compileCacheState = { dir };
        return { status: 1, directory: base };
    }

    function getCompileCacheDirFn() {
        return compileCacheState !== null ? compileCacheState.dir : undefined;
    }

    function flushCompileCacheFn() {
        if (compileCacheState !== null) {
            try {
                fsMod.rmSync(compileCacheState.dir, { recursive: true, force: true });
            } catch {
                // Best effort: a failed flush leaves the directory in place.
            }
            try {
                fsMod.mkdirSync(compileCacheState.dir, { recursive: true });
            } catch {
                // Best effort.
            }
        }
        return undefined;
    }

    function stripTypeScriptTypesFn(code, options) {
        if (typeof code !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "code" argument must be of type string.${formatArgTypeReceived(code)}`,
            );
        }
        let sourceUrl;
        if (options !== undefined) {
            if (options === null || typeof options !== "object") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "options" argument must be of type object.${formatArgTypeReceived(options)}`,
                );
            }
            const mode = ownOpt(options, "mode");
            if (mode !== undefined && mode !== "strip") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_VALUE",
                    `The property 'options.mode' must be one of: 'strip'. Received '${String(mode)}'`,
                );
            }
            const sourceMapOpt = ownOpt(options, "sourceMap");
            if (sourceMapOpt === true) {
                throw notImplementedFn("stripTypeScriptTypes({ sourceMap: true })");
            }
            const sourceUrlOpt = ownOpt(options, "sourceUrl");
            if (sourceUrlOpt !== undefined) {
                if (typeof sourceUrlOpt !== "string") {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        `The property 'options.sourceUrl' must be of type string.${formatArgTypeReceived(sourceUrlOpt)}`,
                    );
                }
                sourceUrl = sourceUrlOpt;
            }
        }
        if (typeof host.stripTypeScriptTypes !== "function") {
            throw notImplementedFn("stripTypeScriptTypes()");
        }
        const stripped = host.stripTypeScriptTypes(code, sourceUrl ?? "file:///strip.ts");
        return sourceUrl !== undefined
            ? stripped + "\n\n//# sourceURL=" + sourceUrl
            : stripped;
    }

    function registerFn(_specifier, _options) {
        // Loader hooks (`module.register` / `module.registerHooks`) are
        // not wired into this runtime's loaders; fail loudly instead of
        // silently ignoring the registration (NMOD-07).
        throw notImplementedFn("module.register()");
    }

    function registerHooksFn(_hooks) {
        throw notImplementedFn("module.registerHooks()");
    }

    function runMainFn() {
        throw notImplementedFn("module.runMain()");
    }

    function initPathsFn() {
        // VaelJS does not consult NODE_PATH/globalPaths; keep the export
        // as an accurate no-op (NMOD-09).
        return undefined;
    }

    function preloadModulesFn(_modules) {
        throw notImplementedFn("module._preloadModules()");
    }

    // Mutable by design: Node exposes the live resolution cache object.
    const modulePathCache = objectCreate(null);

    function loadFn(request, parent, _isMain) {
        if (typeof request !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "request" argument must be of type string.${formatArgTypeReceived(request)}`,
            );
        }
        if (isBuiltinFn(request)) {
            const canonical = stringStartsWith(request, "node:") ? request : "node:" + request;
            const value = typeof _getBuiltin === "function" ? _getBuiltin(canonical) : undefined;
            if (value !== undefined) return value;
        }
        if (
            parent !== null
            && parent !== undefined
            && typeof parent === "object"
            && typeof parent.require === "function"
        ) {
            return parent.require(request);
        }
        throw makeNodeError(
            makeError,
            "MODULE_NOT_FOUND",
            `Cannot find module '${request}'`,
        );
    }

    function resolveLookupPathsFn(request, parent) {
        const req = typeof request === "string" ? request : String(request);
        if (isBuiltinFn(req)) return null;
        if (
            stringStartsWith(req, "./")
            || stringStartsWith(req, "../")
            || req === "."
            || req === ".."
        ) {
            return ["."];
        }
        const paths = [];
        const pushPath = (value) => {
            paths[paths.length] = value;
        };
        if (parent !== null && parent !== undefined && typeof parent === "object") {
            if (Array.isArray(parent.paths)) {
                for (let i = 0; i < parent.paths.length; i++) {
                    pushPath(parent.paths[i]);
                }
            } else if (typeof parent.filename === "string" && parent.filename !== "") {
                const fromDir = pathMod.dirname(parent.filename);
                const computed = nodeModulePathsFn(fromDir);
                for (let i = 0; i < computed.length; i++) pushPath(computed[i]);
            }
        }
        // Global lookup Roots (Node: ~/.node_modules, ~/.node_libraries,
        // <prefix>/lib/node).
        try {
            const home = osMod.homedir();
            if (typeof home === "string" && home !== "") {
                pushPath(pathMod.join(home, ".node_modules"));
                pushPath(pathMod.join(home, ".node_libraries"));
            }
        } catch {
            // Homedir unavailable: omit global roots.
        }
        if (typeof processMod.execPath === "string" && processMod.execPath !== "") {
            pushPath(pathMod.join(pathMod.dirname(pathMod.dirname(processMod.execPath)), "lib", "node"));
        }
        return paths;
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
    // `Module._cache` starts as an empty null-prototype object; the
    // confined CJS runtime replaces it with the local-scope cache view
    // when it installs (NMOD-13).
    defineDataProp(Module, "_cache", objectCreate(null));
    defineDataProp(Module, "_extensions", moduleExtensions);
    defineDataProp(Module, "_findPath", findPathFn);
    defineDataProp(Module, "_initPaths", initPathsFn);
    defineDataProp(Module, "_load", loadFn);
    defineDataProp(Module, "_nodeModulePaths", nodeModulePathsFn);
    defineDataProp(Module, "_pathCache", modulePathCache);
    defineDataProp(Module, "_preloadModules", preloadModulesFn);
    defineDataProp(Module, "_resolveFilename", resolveFilenameFn);
    defineDataProp(Module, "_resolveLookupPaths", resolveLookupPathsFn);
    defineDataProp(Module, "SourceMap", SourceMap);
    defineDataProp(Module, "builtinModules", builtinModulesFrozen);
    defineDataProp(Module, "constants", moduleConstants);
    defineDataProp(Module, "createRequire", createRequireFn);
    defineDataProp(Module, "enableCompileCache", enableCompileCacheFn);
    defineDataProp(Module, "findPackageJSON", findPackageJSONFn);
    defineDataProp(Module, "findSourceMap", findSourceMapFn);
    defineDataProp(Module, "flushCompileCache", flushCompileCacheFn);
    defineDataProp(Module, "getCompileCacheDir", getCompileCacheDirFn);
    defineDataProp(Module, "getSourceMapsSupport", getSourceMapsSupportFn);
    defineDataProp(Module, "globalPaths", moduleGlobalPaths);
    defineDataProp(Module, "isBuiltin", isBuiltinFn);
    defineDataProp(Module, "register", registerFn);
    defineDataProp(Module, "registerHooks", registerHooksFn);
    defineDataProp(Module, "runMain", runMainFn);
    defineDataProp(Module, "setSourceMapsSupport", setSourceMapsSupportFn);
    defineDataProp(Module, "stripTypeScriptTypes", stripTypeScriptTypesFn);
    defineDataProp(Module, "syncBuiltinESMExports", syncBuiltinESMExportsFn);
    defineDataProp(Module, "wrap", wrapModuleFn);
    defineDataProp(Module, "wrapper", moduleWrapper);

    // Not frozen here: Node exposes `Module`, `Module._extensions`, and
    // `Module._resolveFilename` as mutable properties inside the isolate, and
    // `_applyModuleHook` patches `Module.createRequire` when confined CommonJS
    // is enabled.
    const moduleMod = Module;
