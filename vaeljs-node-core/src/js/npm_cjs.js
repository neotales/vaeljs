// Confined CommonJS runtime shared by vaeljs-core and vaeljs-lite-core.
//
// Factory: function createNpmCjsRuntime(cjsHost, getBuiltinModule)
//
// Rust resolves and confines. This script evaluates. It does not assign
// Buffer, process, or timers onto globalThis. Those bindings, plus `global`
// (globalThis, because published CJS stashes state there), are formal
// parameters of an outer factory. The body uses initialized, function-local
// CJS bindings (strict parameters or sloppy defaults behind a zero-argument caller
// boundary), so `const { Buffer } = require("node:buffer")` is a legal shadow.
//
// cjsHost.resolveCjs(parentId, specifier) ->
//   { kind: "builtin" | "cjs" | "json" | "esm", id: string, dirname?: string }
//   "esm" is a sync confined npm: module. requireEsm(id) returns its namespace.
//   ERR_REQUIRE_ASYNC_MODULE if that graph has top-level await. For "builtin",
//   id is "node:...".
// cjsHost.loadCjsSource(id) -> string   (UTF-8, capped at 16 MiB on the Rust side)
// cjsHost.npmFilePath?(id) -> canonical virtual filename for npm CJS bindings.
// Hosts without a virtual filesystem continue exposing the canonical URL.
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
// cjsHost.isTrustedLocalCaller(engineStack) -> boolean
//   True only when the native caller is a trusted local script (a
//   `file:` frame inside the local root, or a confined local CJS body).
//   `npm://`, `node:vm`, eval, wasm, and unknown frames are confined and
//   return false. Gates `Module._cache` (C4).
// cjsHost.allowFacade(url) ->
//   { allowed: boolean, dirname?: string }
//   True only for an npm:// URL this isolate's loader minted as a CJS facade.
//
// require.cache is caller-scoped: a module sees only records from its own
// resolved package instance (the `/` sentinel sees an empty cache), and
// `module.children` never carries a foreign instance's module record. Node
// exposes one process-wide cache; this runtime narrows it so a resident module
// cannot lend another instance its bound `require`.
//
// Phase 2B registers this source as vael-npm-cjs:runtime and wires cjsHost.
// Phase 2b's local entrypoint calls runLocalCjsFile. Do not copy this file.
function createNpmCjsRuntime(cjsHost, getBuiltinModule) {
    "use strict";
    // Captured before user code runs. Everything below that touches a string,
    // an object, or a cache key uses these boot-captured operations instead of
    // a guest-mutable prototype lookup. `Reflect.apply` is captured so every
    // boot-captured getter and method is invoked with it; `stackGetter.call(err)`
    // would look up `call` on the guest realm after guest code runs.
    const applyIntrinsic = Reflect.apply;
    const fnCall = Function.prototype.call;
    const objectCreate = Object.create;
    const objectDefineProperty = Object.defineProperty;
    const objectGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const objectGetPrototypeOf = Object.getPrototypeOf;
    const reflectDefineProperty = Reflect.defineProperty;
    const reflectOwnKeys = Reflect.ownKeys;
    const objectHasOwn = Object.hasOwn;
    const stringStartsWith = String.prototype.startsWith;
    const stringIndexOf = String.prototype.indexOf;
    const stringSlice = String.prototype.slice;
    const stringCharCodeAt = String.prototype.charCodeAt;
    const stringLastIndexOf = String.prototype.lastIndexOf;
    const mathMax = Math.max;
    const NativeString = String;
    const NativeFunction = Function;
    const NativeSyntaxErrorProto = SyntaxError.prototype;
    const jsonParse = JSON.parse;
    const npmFilePath = objectHasOwn(cjsHost, "npmFilePath") ? cjsHost.npmFilePath : null;
    const evalFunctionWithFilename = objectHasOwn(cjsHost, "evalFunctionWithFilename")
        && typeof cjsHost.evalFunctionWithFilename === "function"
        ? cjsHost.evalFunctionWithFilename
        : null;
    const NativeError = Error;
    const NativeProxy = Proxy;
    const NativeURL = typeof URL === "function" ? URL : undefined;

    function isNativeSyntaxError(err) {
        if (err === null || (typeof err !== "object" && typeof err !== "function")) return false;
        let proto = objectGetPrototypeOf(err);
        while (proto !== null) {
            if (proto === NativeSyntaxErrorProto) return true;
            proto = objectGetPrototypeOf(proto);
        }
        return false;
    }
    function hasOwn(object, key) {
        return applyIntrinsic(objectHasOwn, undefined, [object, key]);
    }
    function startsWith(text, prefix) {
        return applyIntrinsic(stringStartsWith, text, [prefix]);
    }
    function indexOf(text, needle) {
        return applyIntrinsic(stringIndexOf, text, [needle]);
    }
    function indexOfFrom(text, needle, from) {
        return applyIntrinsic(stringIndexOf, text, [needle, from]);
    }
    function slice(text, start, end) {
        return applyIntrinsic(stringSlice, text, [start, end]);
    }
    function charCodeAt(text, index) {
        return applyIntrinsic(stringCharCodeAt, text, [index]);
    }
    function lastIndexOf(text, needle) {
        return applyIntrinsic(stringLastIndexOf, text, [needle]);
    }
    // Data descriptor with no prototype of its own. `Object.defineProperty`
    // reads the descriptor's fields through the prototype chain, so an object
    // literal would let a guest `Object.prototype.value` (or `get`/`set`/...)
    // accessor observe or reshape every definition this runtime performs.
    // Every field is an own property of a null-prototype object instead.
    function dataDescriptor(value, writable, enumerable, configurable) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = writable;
        desc.enumerable = enumerable;
        desc.configurable = configurable;
        return desc;
    }

    function defineDataProp(target, key, value, writable = true, enumerable = true, configurable = true) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = writable;
        desc.enumerable = enumerable;
        desc.configurable = configurable;
        objectDefineProperty(target, key, desc);
    }

    // Offset of the `nth` "/" in `text` at or after `from`, or -1. Counting
    // delimiters keeps scope parsing free of `String.prototype.split` (which
    // consults the separator's `Symbol.split`) and of `Array.prototype` species
    // construction; both are guest-mutable.
    function slashOffset(text, from, nth) {
        let offset = from;
        let found = -1;
        for (let count = 0; count < nth; count += 1) {
            found = indexOfFrom(text, "/", offset);
            if (found === -1) return -1;
            offset = found + 1;
        }
        return found;
    }

    // Same walk accepting either separator, for virtual filenames the
    // host renders with the platform separator (`\` on Windows).
    function separatorOffset(text, from, nth) {
        let offset = from;
        let found = -1;
        for (let count = 0; count < nth; count += 1) {
            const slash = indexOfFrom(text, "/", offset);
            const backslash = indexOfFrom(text, "\\", offset);
            if (slash === -1) found = backslash;
            else if (backslash === -1) found = slash;
            else found = slash < backslash ? slash : backslash;
            if (found === -1) return -1;
            offset = found + 1;
        }
        return found;
    }

    function isSeparatorAt(text, index) {
        const ch = slice(text, index, index + 1);
        return ch === "/" || ch === "\\";
    }

    // Isolated cache storage. Each package instance scope owns a null-prototype
    // object; there is no shared Map, so no Map.prototype method is dispatched
    // after guest code runs. `cacheStores` maps scope -> store, `cacheViews`
    // maps scope -> the guest-facing scoped view.
    const cacheStores = objectCreate(null);
    const cacheViews = objectCreate(null);
    // L3 (R3): trusted private map from public cache filename to the
    // canonical id recorded at load time. Eviction reads/deletes from
    // here only — never from the guest-mutable cache record — so a
    // replaced record (including a Proxy whose
    // `getOwnPropertyDescriptor` trap would run) cannot steer
    // `evictAuthorized` into a cross-scope eviction.
    const canonicalIds = objectCreate(null);
    function takeCanonicalId(filename) {
        if (!hasOwn(canonicalIds, filename)) return undefined;
        const canonicalId = canonicalIds[filename];
        delete canonicalIds[filename];
        return typeof canonicalId === "string" ? canonicalId : undefined;
    }
    // Memoized resolve results keyed by (parentId, specifier) so a cached
    // `require()` does not re-run host resolution (canonicalize + stat +
    // ancestor package.json walk) on every hit (NMOD-02). Entries are
    // revalidated against the JS cache stores on every use, and the whole
    // memo is dropped whenever a cache entry is evicted, so deletion
    // semantics (`delete require.cache[x]` reloads) are preserved.
    let resolveMemo = objectCreate(null);
    let resolveMemoSize = 0;
    // Hard cap (C3): nonexistent-path probes must not grow the memo
    // without bound. Cleared wholesale when full; entries re-resolve.
    const MAX_RESOLVE_MEMO = 2048;
    function invalidateResolveMemo() {
        resolveMemo = objectCreate(null);
        resolveMemoSize = 0;
    }
    function evictCacheEntry(filename, canonicalId) {
        invalidateResolveMemo();
        if (typeof cjsHost.evictAuthorized === "function") {
            // L3 (R3): prune by the canonical id from the private
            // `canonicalIds` map (`npm://...` for npm modules, whose
            // public cache key is a virtual filename), falling back
            // to the public filename for local records.
            try {
                applyIntrinsic(cjsHost.evictAuthorized, cjsHost, [canonicalId || filename]);
            } catch (_err) {}
            if (canonicalId && canonicalId !== filename) {
                try {
                    applyIntrinsic(cjsHost.evictAuthorized, cjsHost, [filename]);
                } catch (_err) {}
            }
        }
    }
    const MAX_REQUIRE_DEPTH = 64;
    let depth = 0;
    // QuickJS installs prepareStackTrace and stackTraceLimit as accessors on
    // Error; build_backtrace calls the hook and stores its return value, which
    // the stack getter then echoes. V8 does not use that string for caller
    // ownership, but a hook or a short limit still fails closed here so neither
    // engine parses a script-shaped stack.
    const getOwnPropertyDescriptor = objectGetOwnPropertyDescriptor;
    const getPrototypeOf = Object.getPrototypeOf;
    const stackGetter = getOwnPropertyDescriptor(NativeError.prototype, "stack")?.get;
    const bootPrepare = getOwnPropertyDescriptor(NativeError, "prepareStackTrace");
    const bootLimit = getOwnPropertyDescriptor(NativeError, "stackTraceLimit");
    const bootPrepareGet = bootPrepare && bootPrepare.get;
    const bootLimitGet = bootLimit && bootLimit.get;
    const bootLimitSet = bootLimit && bootLimit.set;
    // The builtin lookup is captured once. Re-reading
    // `process.getBuiltinModule` later would let changed guest state authorize
    // a non-builtin or substitute a value for another caller's root require().
    const nativeGetBuiltin = typeof getBuiltinModule === "function" ? getBuiltinModule : undefined;
    const builtinTable = objectCreate(null);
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
    // QuickJS accessors write hidden slots that build_backtrace reads. Keep
    // the raised limit visible as a data property: depd reads it before
    // capturing its stack, but assignments must not change the engine slot
    // used by the caller walk. V8 already exposes a data property.
    if (typeof bootLimitSet === "function") {
        try {
            applyIntrinsic(bootLimitSet, NativeError, [128]);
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
        if (typeof bootLimitGet === "function" && bootLimit.configurable) {
            objectDefineProperty(NativeError, "stackTraceLimit", {
                __proto__: null,
                value: applyIntrinsic(bootLimitGet, NativeError, []),
                writable: true,
                configurable: true,
            });
        }
    }

    function readBoot(getter, target) {
        if (typeof getter !== "function") return undefined;
        return applyIntrinsic(getter, target, []);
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
            const stack = applyIntrinsic(stackGetter, err, []);
            return typeof stack === "string" && stack.length > 0 ? stack : null;
        } catch (_err) {
            return null;
        }
    }

    function makeError(code, message) {
        const err = new NativeError(message);
        defineDataProp(err, "code", code);
        return err;
    }

    function filenameToId(filename) {
        if (NativeURL !== undefined && filename instanceof NativeURL) {
            return filename.href;
        }
        if (typeof filename !== "string" || filename.length === 0) {
            throw makeError("ERR_INVALID_ARG_TYPE", "filename must be a string or URL");
        }
        return filename;
    }

    function dirnameOf(id) {
        const slash = mathMax(lastIndexOf(id, "/"), lastIndexOf(id, "\\"));
        return slash <= 0 ? id : slice(id, 0, slash);
    }

    function publicFilename(id) {
        return npmFilePath !== null && startsWith(id, "npm://")
            ? applyIntrinsic(npmFilePath, cjsHost, [id])
            : id;
    }

    // Cache scope for a module id. Every canonical npm id is
    // `npm://<host>/<name>/<version>/<ctx>/<rel>`; the scope is everything up
    // to and including `<ctx>`. Non-npm ids (the local CommonJS root) share a
    // single `"local"` scope so that feature keeps one cache. Returns null for
    // an npm-looking id that cannot be decomposed; callers fail closed.
    //
    // Parsing walks `/` offsets with the boot-captured `startsWith`, `indexOf`,
    // and `slice`. `String.prototype.split` would consult the separator's
    // `Symbol.split` and `Array.prototype.slice` would run species
    // construction; a guest that replaces either one must not be able to change
    // which scope a record is filed under, nor make one hook observe the ids.
    function scopeFromRest(rest, offsetFn) {
        // The host is the first segment and must be non-empty.
        const hostEnd = offsetFn(rest, 0, 1);
        if (hostEnd <= 0) return null;
        // A scoped name is two segments (`@scope/name`), so it needs one more
        // delimiter between the host and the version than an unscoped name.
        const scoped = startsWith(slice(rest, hostEnd + 1), "@");
        const nameEnd = offsetFn(rest, hostEnd + 1, scoped ? 2 : 1);
        if (nameEnd === -1) return null;
        const versionEnd = offsetFn(rest, nameEnd + 1, 1);
        if (versionEnd === -1) return null;
        const ctxEnd = offsetFn(rest, versionEnd + 1, 1);
        const ctx = ctxEnd === -1 ? slice(rest, versionEnd + 1) : slice(rest, versionEnd + 1, ctxEnd);
        // Rebuild a scoped name with `/` between its two segments so a
        // Windows virtual path (`@scope\pkg`) scopes identically to the
        // canonical `npm://` id (`@scope/pkg`).
        let name = slice(rest, hostEnd + 1, nameEnd);
        if (scoped) {
            const scopeEnd = offsetFn(rest, hostEnd + 1, 1);
            name = slice(rest, hostEnd + 1, scopeEnd) + "/" + slice(rest, scopeEnd + 1, nameEnd);
        }
        return (
            slice(rest, 0, hostEnd) +
            "/" +
            name +
            "/" +
            slice(rest, nameEnd + 1, versionEnd) +
            "/" +
            ctx
        );
    }

    function instanceScope(id, prefix = "npm://") {
        if (typeof id !== "string" || !startsWith(id, prefix)) return "local";
        return scopeFromRest(slice(id, prefix.length), slashOffset);
    }

    // Scope of a public cache key. Keys are the filenames `npmFilePath`
    // minted: on Windows a drive-qualified backslash path below the
    // virtual root (`D:\__vael_npm__\host\pkg\1.0.0\0\index.js`), on
    // POSIX a rooted forward-slash path. Mirror the Rust
    // `strip_virtual_root`: strip an optional ASCII drive prefix, accept
    // either separator, and require a rooted `__vael_npm__` component
    // (so `/__vael_npm__evil/…`, unrooted `__vael_npm__/…`, and
    // drive-relative `C:__vael_npm__/…` are ordinary local keys, never
    // an npm instance scope).
    function virtualInstanceScope(key) {
        if (typeof key !== "string") return "local";
        let start = 0;
        if (key.length >= 2 && charCodeAt(key, 1) === 58) {
            const first = charCodeAt(key, 0);
            const isDriveLetter = (first >= 65 && first <= 90) || (first >= 97 && first <= 122);
            if (isDriveLetter) {
                if (!isSeparatorAt(key, 2)) return "local";
                start = 2;
            }
        }
        if (!isSeparatorAt(key, start)) return "local";
        while (isSeparatorAt(key, start)) start += 1;
        const root = "__vael_npm__";
        if (!startsWith(slice(key, start), root)) return "local";
        const afterRoot = start + root.length;
        if (afterRoot < key.length && !isSeparatorAt(key, afterRoot)) return "local";
        if (afterRoot >= key.length) return null;
        return scopeFromRest(slice(key, afterRoot + 1), separatorOffset);
    }

    function cacheKeyScope(key) {
        if (npmFilePath === null) return instanceScope(key);
        if (typeof key === "string" && startsWith(key, "npm://")) return null;
        return virtualInstanceScope(key);
    }

    function stripBom(source) {
        return charCodeAt(source, 0) === 0xfeff ? slice(source, 1) : source;
    }

    function stripBomAndShebang(source) {
        const text = stripBom(source);
        if (startsWith(text, "#!")) {
            const nl = indexOf(text, "\n");
            return nl === -1 ? "" : slice(text, nl + 1);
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
        } else if (id === "node:module") {
            const ctor = ns.Module;
            if (typeof ctor === "function") return ctor;
        } else if (id === "node:assert" || id === "node:assert/strict") {
            if (typeof ns === "function") return ns;
            if (typeof ns.default === "function") return ns.default;
        }
        return ns;
    }

    function builtinModule(id) {
        if (nativeGetBuiltin === undefined) return undefined;
        if (hasOwn(builtinTable, id)) return builtinTable[id];
        let raw;
        try {
            raw = applyIntrinsic(nativeGetBuiltin, undefined, [id]);
        } catch (_err) {
            return undefined;
        }
        const value = cjsBuiltinValue(id, raw);
        builtinTable[id] = value;
        return value;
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
        const rawId = NativeString(id);
        let sourceUrl = "";
        for (let i = 0; i < rawId.length; i += 1) {
            const code = charCodeAt(rawId, i);
            if (code !== 0x0a && code !== 0x0d && code !== 0x2028 && code !== 0x2029) {
                sourceUrl += slice(rawId, i, i + 1);
            }
        }
        function factoryFor(wrapper, closing) {
            const bodyText = wrapper + body + "\n//# sourceURL=" + sourceUrl + closing;
            // Validate the user's body itself, directly as the
            // FunctionBody of the inner CJS parameters, BEFORE it is
            // spliced into the capability wrappers below. A body such
            // as `} + (globalThis.__pwned = 1) && function(){` (or the
            // triple-brace form closing every wrapper) changes the
            // single outer function's bytecode / is not a single
            // function literal, so this throws SyntaxError with zero
            // side effects; a declaration-parse check would accept the
            // first form as a declaration plus an expression statement.
            // Only a body that cannot close its own function is then
            // spliced into the nested wrappers, where it likewise
            // cannot close the inner braces and stay inside an outer
            // function. The validated result is discarded: on Lite the
            // host proves the outer bytecode of the wrapped script
            // against a clean empty template before executing the
            // already-compiled value, and on V8 the Function
            // constructor does not execute a body at construction.
            // (QuickJS's own Function constructor splices and would
            // execute a breakout payload, so it is never used to
            // validate on Lite.)
            const validationBody = body + "\n//# sourceURL=" + sourceUrl + "\n";
            // Where the host can eval under an explicit filename (Lite),
            // compile the wrapper under the module's own filename so
            // dynamic import() inside the CJS body uses the module as
            // its referrer instead of `<input>` (NVM-06).
            if (evalFunctionWithFilename !== null && sourceUrl.length > 0) {
                evalFunctionWithFilename(
                    ["exports", "require", "module", "__filename", "__dirname"],
                    validationBody,
                    sourceUrl,
                );
                return evalFunctionWithFilename(
                    [
                        "Buffer",
                        "process",
                        "global",
                        "setTimeout",
                        "clearTimeout",
                        "setInterval",
                        "clearInterval",
                        "setImmediate",
                        "clearImmediate",
                    ],
                    bodyText,
                    sourceUrl,
                );
            }
            if (evalFunctionWithFilename === null) {
                // V8 host (no verified compile binding): the Function
                // constructor validates a single function literal
                // without executing it, which rejects the same
                // breakout bodies above.
                new NativeFunction(
                    "exports",
                    "require",
                    "module",
                    "__filename",
                    "__dirname",
                    validationBody,
                );
            }
            return new NativeFunction(
                "Buffer",
                "process",
                "global",
                "setTimeout",
                "clearTimeout",
                "setInterval",
                "clearInterval",
                "setImmediate",
                "clearImmediate",
                bodyText,
            );
        }
        try {
            // Non-simple parameters let the engine reject any real strict
            // directive. Defaults initialize before body vars exist, retaining
            // bare var bindings and guest function-declaration precedence.
            return {
                factory: factoryFor(
                    "return function (__vael_e, __vael_r, __vael_m, __vael_f, __vael_d) {\n" +
                    "return function (exports = __vael_e, require = __vael_r, module = __vael_m, __filename = __vael_f, __dirname = __vael_d) {\n",
                    "\n};\n};",
                ),
                strict: false,
            };
        } catch (err) {
            if (!isNativeSyntaxError(err)) throw err;
            // Statically strict: capability-bearing arguments cannot be
            // reflected. Real syntax errors are rethrown by the native parser.
            return {
                factory: factoryFor(
                    'return function (exports, require, module, __filename, __dirname) { "use strict";\n',
                    "\n};",
                ),
                strict: true,
            };
        }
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

    // Scope-isolated cache storage, keyed by public filenames. Each record
    // lives in the store for its own package instance, so even a caller that
    // knows a foreign filename cannot access another instance's record. An id that
    // cannot be decomposed gets an uncached throwaway store and fails closed
    // for cycles.
    function cacheStoreFor(scope) {
        if (typeof scope !== "string") return objectCreate(null);
        if (hasOwn(cacheStores, scope)) return cacheStores[scope];
        const store = objectCreate(null);
        objectDefineProperty(cacheStores, scope, dataDescriptor(store, false, false, false));
        return store;
    }

    // Caller-scoped cache view. Node exposes one global `require.cache`, but a
    // resident record carries a `require` already bound to its own package
    // instance. Sharing that store across unrelated instances would lend out
    // another instance's resolver and private exports. The traps use captured
    // intrinsics and never dispatch a Map method over shared state: a foreign
    // read, write, delete, or enumeration is ignored rather than forwarded.
    function cacheViewFor(scope) {
        if (hasOwn(cacheViews, scope)) return cacheViews[scope];
        const store = cacheStoreFor(scope);
        // The handler is a null-prototype object holding every trap as an own
        // data property. A trap left missing would be resolved through the
        // handler's prototype chain — guest-writable `Object.prototype` — and a
        // guest accessor there would be invoked as that trap, receiving the raw
        // backing store as its target. Nothing but our own traps can be
        // reached, and the target's prototype cannot be replaced.
        const handler = objectCreate(null);
        handler.get = function get(target, prop) {
            if (typeof prop !== "string" || cacheKeyScope(prop) !== scope) return undefined;
            const stored = objectGetOwnPropertyDescriptor(target, prop);
            return stored === undefined ? undefined : stored.value;
        };
        handler.set = function set(target, prop, value) {
            if (typeof prop !== "string" || cacheKeyScope(prop) !== scope) return false;
            const stored = objectGetOwnPropertyDescriptor(target, prop);
            if (stored === undefined) return reflectDefineProperty(target, prop, dataDescriptor(value, true, true, true));
            if (!stored.writable) return false;
            return reflectDefineProperty(target, prop, dataDescriptor(value, stored.writable, stored.enumerable, stored.configurable));
        };
        handler.has = function has(target, prop) {
            return typeof prop === "string" && cacheKeyScope(prop) === scope && hasOwn(target, prop);
        };
        handler.deleteProperty = function deleteProperty(target, prop) {
            if (typeof prop !== "string" || cacheKeyScope(prop) !== scope) return true;
            if (hasOwn(target, prop)) {
                // L3 (R3): the canonical id comes only from the
                // private `canonicalIds` map recorded at load time.
                // Never read it from `target[prop]`: a guest-replaced
                // record (e.g. a Proxy) must not steer eviction or
                // run its traps here.
                const canonical = takeCanonicalId(prop);
                delete target[prop];
                evictCacheEntry(prop, canonical);
            }
            return true;
        };
        handler.defineProperty = function defineProperty(target, prop, descriptor) {
            if (typeof prop !== "string" || cacheKeyScope(prop) !== scope) return false;
            if (descriptor === null || typeof descriptor !== "object"
                || hasOwn(descriptor, "get") || hasOwn(descriptor, "set")) return false;
            const clean = objectCreate(null);
            if (hasOwn(descriptor, "value")) clean.value = descriptor.value;
            if (hasOwn(descriptor, "writable")) clean.writable = descriptor.writable;
            if (hasOwn(descriptor, "enumerable")) clean.enumerable = descriptor.enumerable;
            if (hasOwn(descriptor, "configurable")) clean.configurable = descriptor.configurable;
            return reflectDefineProperty(target, prop, clean);
        };
        handler.ownKeys = function ownKeys(target) {
            const keys = applyIntrinsic(reflectOwnKeys, undefined, [target]);
            const scoped = [];
            for (let i = 0; i < keys.length; i += 1) {
                if (cacheKeyScope(keys[i]) === scope) {
                    // Define the element instead of assigning at the index: an
                    // inherited numeric setter on `Array.prototype` would
                    // otherwise intercept the key and leave this list empty.
                    objectDefineProperty(scoped, scoped.length, dataDescriptor(keys[i], true, true, true));
                }
            }
            return scoped;
        };
        handler.getOwnPropertyDescriptor = function getOwnPropertyDescriptor(target, prop) {
            if (typeof prop !== "string" || cacheKeyScope(prop) !== scope || !hasOwn(target, prop)) {
                return undefined;
            }
            const stored = objectGetOwnPropertyDescriptor(target, prop);
            if (stored === undefined) return undefined;
            const desc = objectCreate(null);
            desc.value = stored.value;
            desc.writable = stored.writable;
            desc.enumerable = stored.enumerable;
            desc.configurable = stored.configurable;
            return desc;
        };
        // The view is a flat, extensible bag of ids: it has no prototype to
        // report, refuses prototype changes, and cannot be made non-extensible
        // (which would freeze the target's invariants under the guest).
        handler.getPrototypeOf = function getPrototypeOf() {
            return null;
        };
        handler.setPrototypeOf = function setPrototypeOf() {
            return false;
        };
        handler.isExtensible = function isExtensible() {
            return true;
        };
        handler.preventExtensions = function preventExtensions() {
            return false;
        };
        const view = new NativeProxy(store, handler);
        objectDefineProperty(cacheViews, scope, dataDescriptor(view, false, false, false));
        return view;
    }

    function makeRequire(parentId, parentModule) {
        const isRoot = parentId === "/";
        // The parent scope is captured once from `parentId` and never re-read
        // from the guest-writable `parentModule.id`. A package that mutates its
        // own `module.id` to a foreign id still cannot have a foreign record
        // pushed into `module.children`.
        const parentScope = isRoot ? null : instanceScope(parentId);
        function resolveTarget(specifier) {
            if (isRoot) {
                const prefixed = startsWith(specifier, "node:");
                if (!prefixed && (specifier === "sqlite" || specifier === "test" || specifier === "test/reporters")) {
                    throw makeError("ERR_MODULE_NOT_FOUND", "built-in module requires the node: prefix");
                }
                const id = prefixed ? specifier : "node:" + specifier;
                // Resolve the authorized builtin exactly once. The value travels
                // with the result so require() does not look it up a second time.
                const value = builtinModule(id);
                if (value === undefined) {
                    throw makeError("ERR_MODULE_NOT_FOUND", "built-in module not found");
                }
                return { kind: "builtin", id: id, value: value };
            }
            const memoKey = parentId + "\u0000" + specifier;
            if (hasOwn(resolveMemo, memoKey)) {
                return resolveMemo[memoKey];
            }
            const resolved = cjsHost.resolveCjs(parentId, specifier);
            if (
                resolved
                && typeof resolved.id === "string"
                && (resolved.kind === "builtin"
                    || resolved.kind === "cjs"
                    || resolved.kind === "json"
                    || resolved.kind === "esm"
                    || resolved.kind === "native")
            ) {
                // Store a plain copy: the host DTO is a fresh object per
                // call, but guest code must never mutate the memo entry
                // through a returned reference shared across requires.
                const entry = objectCreate(null);
                entry.kind = resolved.kind;
                entry.id = resolved.id;
                if (typeof resolved.dirname === "string") entry.dirname = resolved.dirname;
                if (resolveMemoSize >= MAX_RESOLVE_MEMO) {
                    resolveMemo = objectCreate(null);
                    resolveMemoSize = 0;
                }
                resolveMemo[memoKey] = entry;
                resolveMemoSize += 1;
                return entry;
            }
            return resolved;
        }
        function require(specifier) {
            if (typeof specifier !== "string") {
                throw makeError("ERR_INVALID_ARG_TYPE", "require() specifier must be a string");
            }
            const resolved = resolveTarget(specifier);
            if (!resolved || typeof resolved.id !== "string") {
                throw makeError("ERR_INVALID_ARG_VALUE", "cjsHost.resolveCjs returned an invalid result");
            }
            if (resolved.kind === "builtin") {
                // The root sentinel already resolved and authorized this value.
                if (resolved.value !== undefined) return resolved.value;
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
                return loadCjs(resolved.id, resolved.dirname, parentModule, parentScope);
            }
            if (resolved.kind === "native") {
                return loadCjs(resolved.id, resolved.dirname, parentModule, parentScope, true);
            }
            if (resolved.kind === "esm") {
                return loadEsm(resolved.id);
            }
            throw makeError("ERR_INVALID_ARG_VALUE", "cjsHost.resolveCjs returned unknown kind");
        }

        const resolve = function resolve(specifier, options) {
            if (options && options.paths != null && options.paths.length !== 0) {
                throw makeError(
                    "ERR_UNSUPPORTED",
                    "require.resolve paths outside the confined graph are not supported",
                );
            }
            if (typeof specifier !== "string") {
                throw makeError("ERR_INVALID_ARG_TYPE", "require.resolve specifier must be a string");
            }
            const resolved = resolveTarget(specifier);
            if (!resolved || typeof resolved.id !== "string") {
                throw makeError("ERR_INVALID_ARG_VALUE", "cjsHost.resolveCjs returned an invalid result");
            }
            // Node preserves the requested builtin spelling ("fs" stays
            // "fs", "node:fs" stays "node:fs") (NMOD-12).
            if (resolved.kind === "builtin") return specifier;
            return publicFilename(resolved.id);
        };
        defineDataProp(require, "resolve", resolve);
        defineDataProp(resolve, "paths", function paths(request) {
            if (typeof request !== "string") {
                const received = request === null
                    ? "null"
                    : typeof request === "object"
                        ? "an instance of Object"
                        : `type ${typeof request} (${String(request)})`;
                throw makeError(
                    "ERR_INVALID_ARG_TYPE",
                    `The "request" argument must be of type string. Received ${received}`,
                );
            }
            const canonical = startsWith(request, "node:") ? request : "node:" + request;
            if (builtinModule(canonical) !== undefined) return null;
            const parentDir = isRoot ? "/" : dirnameOf(parentId);
            if (
                startsWith(request, "./")
                || startsWith(request, "../")
                || request === "."
                || request === ".."
            ) {
                return [publicFilename(parentDir)];
            }
            const lookup = [];
            let cur = parentDir;
            for (;;) {
                const slash = mathMax(lastIndexOf(cur, "/"), lastIndexOf(cur, "\\"));
                const base = slash === -1 ? cur : slice(cur, slash + 1);
                if (base !== "node_modules") {
                    const joined = slice(cur, -1) === "/" || slice(cur, -1) === "\\"
                        ? cur + "node_modules"
                        : cur + "/node_modules";
                    lookup[lookup.length] = publicFilename(joined);
                }
                const parent = dirnameOf(cur);
                if (parent === cur) break;
                cur = parent;
            }
            return lookup;
        });
        // A root sentinel has no package authority: it gets an empty cache and
        // never a view over modules loaded by a package instance.
        if (isRoot) {
            defineDataProp(require, "cache", objectCreate(null));
        } else {
            defineDataProp(require, "cache", parentScope === null ? objectCreate(null) : cacheViewFor(parentScope));
        }
        defineDataProp(require, "extensions", (() => {
            const mod = builtinModule("node:module");
            return mod && typeof mod._extensions === "object" && mod._extensions !== null
                ? mod._extensions
                : objectCreate(null);
        })());
        defineDataProp(require, "main", undefined);
        return require;
    }

    function loadJson(id, dirname) {
        const filename = publicFilename(id);
        const store = cacheStoreFor(instanceScope(id));
        if (hasOwn(store, filename)) return store[filename].exports;
        const source = cjsHost.loadCjsSource(id);
        if (typeof source !== "string") {
            throw makeError("ERR_INVALID_ARG_TYPE", "cjsHost.loadCjsSource must return a string");
        }
        const parsed = jsonParse(stripBom(source));
        const entry = objectCreate(null);
        defineDataProp(entry, "exports", parsed);
        canonicalIds[filename] = id;
        defineDataProp(entry, "id", filename);
        defineDataProp(entry, "filename", filename);
        defineDataProp(entry, "path", (filename === id && dirname) || dirnameOf(filename));
        defineDataProp(entry, "loaded", true);
        defineDataProp(entry, "children", []);
        defineDataProp(entry, "paths", []);
        defineDataProp(store, filename, entry);
        return parsed;
    }

    function namespaceValue(ns) {
        if (ns != null && typeof ns === "object" && hasOwn(ns, "module.exports")) {
            return ns["module.exports"];
        }
        return ns;
    }

    function loadEsm(id) {
        const filename = publicFilename(id);
        const store = cacheStoreFor(instanceScope(id));
        const cached = hasOwn(store, filename) ? store[filename] : undefined;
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
        const entry = objectCreate(null);
        defineDataProp(entry, "exports", undefined);
        canonicalIds[filename] = id;
        defineDataProp(entry, "ns", null);
        defineDataProp(entry, "evaluating", true);
        defineDataProp(entry, "id", filename);
        defineDataProp(entry, "filename", filename);
        defineDataProp(entry, "path", dirnameOf(filename));
        defineDataProp(entry, "loaded", false);
        defineDataProp(entry, "children", []);
        defineDataProp(entry, "paths", []);
        defineDataProp(store, filename, entry);
        try {
            const ns = cjsHost.requireEsm(id);
            entry.ns = ns;
            entry.evaluating = false;
            entry.loaded = true;
            const value = namespaceValue(ns);
            entry.exports = value;
            return value;
        } catch (err) {
            delete store[filename];
            evictCacheEntry(filename, takeCanonicalId(filename));
            throw err;
        }
    }

    const nativeDlopen = builtinModule("node:process")?.dlopen;

    function loadCjs(id, dirname, parentModule, parentScope, native = false) {
        const filename = publicFilename(id);
        const targetScope = instanceScope(id);
        const store = cacheStoreFor(targetScope);
        // Node cycle rule: a re-entrant require returns the partial exports
        // and does not consume another depth slot.
        if (hasOwn(store, filename)) return store[filename].exports;
        if (depth >= MAX_REQUIRE_DEPTH) {
            throw makeError(
                "ERR_REQUIRE_DEPTH",
                "require() exceeded maximum depth of " + MAX_REQUIRE_DEPTH,
            );
        }
        const dir = (filename === id && dirname) || dirnameOf(filename);
        const sameParent = parentModule && parentScope !== null && parentScope === targetScope ? parentModule : null;
        const nodeModule = builtinModule("node:module");
        const entryProto = typeof nodeModule === "function" && nodeModule.prototype ? nodeModule.prototype : null;
        const entry = objectCreate(entryProto);
        defineDataProp(entry, "exports", objectCreate(null));
        canonicalIds[filename] = id;
        defineDataProp(entry, "id", filename);
        defineDataProp(entry, "filename", filename);
        defineDataProp(entry, "path", dir);
        defineDataProp(entry, "loaded", false);
        defineDataProp(entry, "children", []);
        defineDataProp(entry, "paths", []);
        defineDataProp(entry, "parent", sameParent);
        defineDataProp(entry, "require", null);
        const childRequire = makeRequire(id, entry);
        defineDataProp(entry, "require", childRequire);
        defineDataProp(store, filename, entry);
        const parentChildren = sameParent && hasOwn(sameParent, "children") ? sameParent.children : undefined;
        if (parentChildren) {
            // Do not hand a package a foreign instance's module record: it
            // carries that instance's bound `require`. `parentScope` is the
            // immutable scope captured by makeRequire, so a package that
            // rewrites `module.id` cannot make a foreign child look local.
            // Same-scope entries (including every local-root module) are kept.
            // Define an own element instead of assigning at the index: an
            // inherited numeric setter on a guest-modified `Array.prototype`
            // would receive the child record, and with it the child's bound
            // `require`. The null-prototype descriptor keeps inherited
            // `value`/`writable`/... accessors out of the definition too.
            objectDefineProperty(
                parentChildren,
                parentChildren.length,
                dataDescriptor(entry, true, true, true),
            );
        }
        depth += 1;
        try {
            if (native) {
                if (typeof nativeDlopen !== "function") {
                    throw makeError("ERR_NATIVE_DENIED", "native addons are unavailable in this runtime");
                }
                // `process.dlopen` is a local-root grant. An `npm://` package
                // must never receive a native loader for `require('*.node')`,
                // even when the host enabled `--allow-native`.
                if (startsWith(id, "npm:")) {
                    throw makeError(
                        "ERR_NATIVE_DENIED",
                        "native addons are not available to npm packages",
                    );
                }
                nativeDlopen(entry, id);
                entry.loaded = true;
                return entry.exports;
            }
            const source = cjsHost.loadCjsSource(id);
            if (typeof source !== "string") {
                throw makeError("ERR_INVALID_ARG_TYPE", "cjsHost.loadCjsSource must return a string");
            }
            const body = stripBomAndShebang(source);
            const compiled = compile(id, body);
            const binder = instantiate(compiled.factory);
            if (typeof binder !== "function") {
                throw makeError("ERR_INVALID_ARG_TYPE", "CJS wrapper did not compile");
            }
            const args = [
                entry.exports,
                childRequire,
                entry,
                filename,
                dir,
            ];
            if (compiled.strict) {
                // Strict activations forbid caller/arguments reflection, so
                // initialized parameters are safe and preserve var semantics.
                applyIntrinsic(binder, entry.exports, args);
            } else {
                const bodyFn = applyIntrinsic(binder, undefined, args);
                if (typeof bodyFn !== "function") {
                    throw makeError("ERR_INVALID_ARG_TYPE", "CJS wrapper did not bind capabilities");
                }
                applyIntrinsic(fnCall, bodyFn, [entry.exports]);
            }
            entry.loaded = true;
            return entry.exports;
        } catch (err) {
            delete store[filename];
            evictCacheEntry(filename, takeCanonicalId(filename));
            throw err;
        } finally {
            depth -= 1;
        }
    }

    // No gate-result cache (C3): on V8 `engineStack()` returns `" "`
    // for every caller, so any cached entry would let an untrusted
    // `npm://` / `node:vm` / `eval` caller reuse a trusted caller's
    // allowance and bypass `cjsHost.canCreateRequire` completely.
    // Always call the host gate cleanly on `createRequire()`.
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
        if (typeof url !== "string" || url.length === 0 || !startsWith(url, "npm://")) {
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
        const dirname = gate.dirname || dirnameOf(url);
        if (slice(url, -5) === ".json") return loadJson(url, dirname);
        return loadCjs(url, dirname, null, null);
    }

    function createRequireForParent(filename) {
        const gate = gateOrThrow(filename);
        return makeRequire(gate.parentId, null);
    }

    // Called only through the private runtime handle, with a canonical
    // entry already authorized by the host's confined-root check.
    function runLocalCjsFile(id, dirname) {
        return loadCjs(id, dirname, null, null);
    }

    // `Module._cache` reflects the local confined cache (NMOD-13): all
    // local-root modules share the "local" scope, so for them
    // `Module._cache === require.cache`. npm package instances keep
    // isolated per-instance scopes and are intentionally not exposed
    // here (a foreign record would lend out another instance's bound
    // `require`).
    //
    // C4: the shared isolate-wide `Module` object must not leak that
    // local-root cache (records carry each module's bound `require`
    // and exports) to untrusted callers. `_cache` is therefore an
    // accessor: trusted local callers (native stack provenance inside
    // the local root) receive the local view, while confined
    // `npm://` / `node:vm` / eval / remote callers receive a private
    // empty object and can neither see local entries nor steal
    // `.require` from them.
    try {
        const moduleCtor = builtinModule("node:module");
        if (typeof moduleCtor === "function") {
            const cacheDesc = objectCreate(null);
            cacheDesc.enumerable = true;
            cacheDesc.configurable = true;
            cacheDesc.get = function _cache() {
                let trusted = false;
                if (typeof cjsHost.isTrustedLocalCaller === "function") {
                    try {
                        trusted = applyIntrinsic(
                            cjsHost.isTrustedLocalCaller,
                            cjsHost,
                            [engineStack()],
                        ) === true;
                    } catch (_err) {
                        trusted = false;
                    }
                }
                return trusted ? cacheViewFor("local") : objectCreate(null);
            };
            objectDefineProperty(moduleCtor, "_cache", cacheDesc);
        }
    } catch (_err) {}

    return {
        requireNpm: requireNpm,
        createRequireForParent: createRequireForParent,
        runLocalCjsFile: runLocalCjsFile,
    };
}
