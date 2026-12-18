function createVaelExec(host) {
    "use strict";

    // Bootstrap-captured intrinsics exclusively (`host.boot`): this factory
    // may run after guest code poisoned live globals, so nothing here may
    // read `Error`, `Function.prototype.*`, `Map.prototype.*`, etc. live.
    const boot = host.boot;
    const makeError = boot.Error;
    const makeTypeError = boot.TypeError;
    const makeString = boot.String;
    const makeRegExp = boot.RegExp;
    const makeUint8Array = boot.makeUint8Array;
    const makeMap = boot.Map;
    const makeWeakMap = boot.makeWeakMap;
    const makeWeakSet = boot.WeakSet;
    const freeze = boot.objectFreeze;
    const defineProperty = boot.objectDefineProperty;
    const getOwnPropertyDescriptor = boot.getOwnPropertyDescriptor;
    const getPrototypeOf = boot.objectGetPrototypeOf;
    const objectCreate = boot.objectCreate;
    const arrayIsArray = boot.arrayIsArray;
    const numberIsInteger = boot.isInteger;
    const numberIsFinite = boot.numberIsFinite;
    const mathFloor = host.mathFloor;
    const jsonParse = boot.jsonParse;
    const hasOwn = boot.hasOwn;
    const stringIncludes = boot.stringIncludes;
    const stringReplace = boot.stringReplace;
    const stringToLowerCase = boot.strLower;
    const stringToUpperCase = boot.strUpper;
    const mapGet = boot.mapGet;
    const mapSet = boot.mapSet;
    const mapHas = boot.mapHas;
    const mapDelete = boot.mapDelete;
    const mapClear = boot.mapClear;
    const mapForEach = boot.mapForEach;
    const weakMapGet = boot.weakMapGet;
    const weakMapSet = boot.weakMapSet;
    const weakMapDelete = boot.weakMapDelete;
    const weakSetAdd = boot.weakSetAdd;
    const weakSetHas = boot.weakSetHas;
    const toNativeBoolean = boot.toNativeBoolean;
    const promiseCtor = boot.Promise;
    const promiseThen = boot.promiseThen;
    const signalState = typeof host.signalState === "function" ? host.signalState : null;
    const signalSubscribe = typeof host.signalSubscribe === "function" ? host.signalSubscribe : null;
    const reflectApply = typeof boot.reflectApply === "function" ? boot.reflectApply : null;
    const eventTargetAdd =
        typeof boot.eventTargetAddEventListener === "function" ? boot.eventTargetAddEventListener : null;
    const eventTargetRemove =
        typeof boot.eventTargetRemoveEventListener === "function"
            ? boot.eventTargetRemoveEventListener
            : null;
    const isProxyNative = typeof boot.isProxy === "function" ? boot.isProxy : null;
    const symbolDispose = typeof boot.symbolDispose === "symbol" ? boot.symbolDispose : null;
    const symbolAsyncDispose = typeof boot.symbolAsyncDispose === "symbol" ? boot.symbolAsyncDispose : null;

    const CAMEL_BOUNDARY_RE = makeRegExp("([a-z0-9])([A-Z])", "g");
    const NON_ALNUM_RE = makeRegExp("[^a-zA-Z0-9]+", "g");
    const EDGE_UNDERSCORE_RE = makeRegExp("^_+|_+$", "g");

    const typedArraySet = boot.uint8Set;
    const typedArrayByteLength = boot.taByteLength;
    const typedArrayToStringTag = boot.taTag;
    const typedArrayIndexOf = boot.taIndexOf;

    const commandBrand = new makeWeakSet();
    const runnerBrand = new makeWeakSet();
    function isCommand(value) {
        return (typeof value === "object" && value !== null) || typeof value === "function"
            ? weakSetHas(commandBrand, value) === true
            : false;
    }
    function isRunnerCommand(value) {
        return (typeof value === "object" && value !== null) || typeof value === "function"
            ? weakSetHas(runnerBrand, value) === true
            : false;
    }
    function isUint8Array(value) {
        try {
            return typedArrayToStringTag(value) === "Uint8Array";
        } catch {
            return false;
        }
    }

    /**
     * Brand-checks `signal` as a genuine `AbortSignal` via the private
     * bootstrap `signalState` hook when wired (same slot `vael:fetch`
     * uses); without the hook, falls back to a structural check on the
     * already-validated object shape.
     */
    function assertAbortSignal(signal) {
        if (signalState) {
            const state = signalState(signal);
            if (!state || typeof state !== "object") {
                throw new makeTypeError("signal must be an AbortSignal");
            }
            return;
        }
        if (
            typeof signal !== "object" ||
            signal === null ||
            typeof signal.addEventListener !== "function"
        ) {
            throw new makeTypeError("signal must be an AbortSignal");
        }
    }

    function signalAborted(signal) {
        if (signalState) {
            const state = signalState(signal);
            if (state && typeof state === "object") return state.aborted === true;
        }
        return signal !== null && typeof signal === "object" && signal.aborted === true;
    }

    function isNativeProxy(value) {
        return isProxyNative !== null &&
            value !== null &&
            (typeof value === "object" || typeof value === "function")
            ? isProxyNative(value) === true
            : false;
    }

    /**
     * Subscribes `listener` to `signal` abort and returns the real
     * unsubscribe closure. Prefer the bootstrap `signalSubscribe` hook
     * (its returned closure is the only correct removal path); fall
     * back to the bootstrap-captured `EventTarget` add/remove pair.
     * Live mutable `signal.addEventListener`/`removeEventListener`
     * are never consulted, so guest-shadowed methods cannot suppress
     * unsubscription of a reused signal.
     */
    function addSignalListener(signal, listener) {
        if (signalSubscribe) {
            const unsubscribe = signalSubscribe(signal, listener);
            if (typeof unsubscribe === "function") return unsubscribe;
        }
        if (eventTargetAdd && reflectApply) {
            reflectApply(eventTargetAdd, signal, ["abort", listener, { __proto__: null, once: true }]);
            return function () {
                if (eventTargetRemove) {
                    reflectApply(eventTargetRemove, signal, ["abort", listener]);
                }
            };
        }
        return function () {};
    }

    const MAX_OUTPUT_BYTES = host.maxOutputBytes;
    const hostValidateSignal = host.validateSignal;
    const hostValidateTimeoutMs = host.validateTimeoutMs;
    const hostParseStringArray = host.parseStringArray;
    const hostParseEnvObject = host.parseEnvObject;
    const hostParseCommandOptions = host.parseCommandOptions;
    const hostExecSync = host.execSync;
    const hostExecAsync = host.execAsync;
    const hostRunSync = host.runSync;
    const hostRunAsync = host.runAsync;
    const hostSpawn = host.spawn;
    const hostChildWriteStdin = host.childWriteStdin;
    const hostChildCloseStdin = host.childCloseStdin;
    const hostChildReadStdout = host.childReadStdout;
    const hostChildReadStderr = host.childReadStderr;
    const hostChildKill = host.childKill;
    const hostChildTryWait = host.childTryWait;
    const hostChildWait = host.childWait;
    const hostChildOutput = host.childOutput;
    const hostChildDispose = host.childDispose;
    const hostChildCancel = host.childCancel;
    const hostChildBeginCancel = host.childBeginCancel;
    const hostChildEndCancel = host.childEndCancel;
    const hostChildCancelOp = host.childCancelOp;

    /**
     * Returns the own descriptor for `key`, or `undefined` when absent.
     * Accessor properties are rejected: reading through a getter would
     * let a stateful getter present one value to validation and a
     * different value to use (TOCTOU).
     */
    function ownDataDescriptor(options, key) {
        const desc = getOwnPropertyDescriptor(options, key);
        if (desc === undefined) return undefined;
        if (!hasOwn(desc, "value")) {
            throw new makeTypeError("options must use own data properties");
        }
        return desc;
    }

    function parseIoOptions(options) {
        let signal;
        let timeoutMs = 0;
        if (options === undefined) {
            return { signal, timeoutMs };
        }
        if (
            typeof options !== "object" ||
            options === null ||
            arrayIsArray(options) ||
            isNativeProxy(options)
        ) {
            throw new makeTypeError("options must be a plain object");
        }
        const signalDesc = ownDataDescriptor(options, "signal");
        if (signalDesc !== undefined) {
            const signalValue = signalDesc.value;
            if (signalValue !== undefined && signalValue !== null) {
                assertAbortSignal(signalValue);
                signal = signalValue;
            }
        }
        let rawTimeout;
        const timeoutMsDesc = ownDataDescriptor(options, "timeoutMs");
        if (timeoutMsDesc !== undefined && timeoutMsDesc.value !== undefined) {
            rawTimeout = timeoutMsDesc.value;
        } else {
            const timeoutDesc = ownDataDescriptor(options, "timeout");
            rawTimeout = timeoutDesc !== undefined ? timeoutDesc.value : undefined;
        }
        if (rawTimeout !== undefined) {
            if (typeof rawTimeout !== "number" || !numberIsFinite(rawTimeout) || rawTimeout <= 0) {
                throw new makeTypeError("timeoutMs must be a positive number");
            }
            const clamped = rawTimeout < 1 ? 1 : mathFloor(rawTimeout);
            timeoutMs = clamped > 0x7fffffff ? 0x7fffffff : clamped;
        }
        return { signal, timeoutMs };
    }

    function bindAbort(signal, onAbort) {
        if (signal === undefined) return function () {};
        if (signalAborted(signal)) {
            onAbort();
            return function () {};
        }
        const listener = () => onAbort();
        const unsubscribe = addSignalListener(signal, listener);
        return function () {
            try {
                unsubscribe();
            } catch {
                // A throwing unsubscribe must not skip slot release.
            }
        };
    }

    function raceWithAbort(promise, signal, onAbort, fileName) {
        return new promiseCtor((resolve, reject) => {
            let settled = false;
            const listener = () => {
                if (settled) return;
                settled = true;
                try {
                    onAbort();
                } catch {
                    // The abort rejection below is authoritative.
                }
                reject(abortedError(fileName));
            };
            if (signalAborted(signal)) {
                listener();
                return;
            }
            const unsubscribe = addSignalListener(signal, listener);
            promiseThen(
                promise,
                (value) => {
                    if (settled) return;
                    settled = true;
                    try {
                        unsubscribe();
                    } catch {
                        // Settlement wins over a throwing unsubscribe.
                    }
                    resolve(value);
                },
                (err) => {
                    if (settled) return;
                    settled = true;
                    try {
                        unsubscribe();
                    } catch {
                        // Settlement wins over a throwing unsubscribe.
                    }
                    reject(err);
                },
            );
        });
    }

    const childAbortUnbinds = new makeWeakMap();

    function clearCommandAbort(child) {
        const unbind = weakMapGet(childAbortUnbinds, child);
        if (typeof unbind === "function") {
            weakMapDelete(childAbortUnbinds, child);
            unbind();
        }
    }

    async function withCancelSlot(handle, signal, onAbort, body) {
        let opId = 0;
        let unbind = function () {};
        try {
            const begun = hostChildBeginCancel(handle);
            opId = begun && begun.ok ? begun.id : 0;
            unbind = bindAbort(signal, function () {
                onAbort(opId);
            });
            return await body(opId);
        } finally {
            if (opId) hostChildEndCancel(handle, opId);
            try {
                unbind();
            } catch {
                // A throwing unsubscribe must not skip the slot release above.
            }
        }
    }
    const hostWhichSync = host.whichSync;
    const hostWhichAsync = host.whichAsync;
    const hostWhichAllSync = host.whichAllSync;
    const hostWhichAllAsync = host.whichAllAsync;
    const hostLockFileSync = host.lockFileSync;
    const hostLockFileAsync = host.lockFileAsync;
    const hostLockUnlock = host.lockUnlock;
    const hostLockIsLocked = host.lockIsLocked;
    const hostDecodeUtf8Lossy = host.decodeUtf8Lossy;
    const hostLinesLossy = host.linesLossy;
    const hostParsePathFinderOptions = host.parsePathFinderOptions;
    const hostIsExecutableFile = host.isExecutableFile;
    const hostEnvVar = host.envVar;
    const hostExpandEnvPath = host.expandEnvPath;
    const hostPlatform = host.platform;

    const INTERNAL_TOKEN = objectCreate(null);

    function defineOwn(target, key, value, enumerable = true, writable = true) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = writable;
        desc.enumerable = enumerable;
        desc.configurable = true;
        defineProperty(target, key, desc);
    }

    function copyBytes(bytes) {
        let tag;
        try {
            tag = typedArrayToStringTag(bytes);
        } catch {
            throw new makeTypeError("value must be a Uint8Array");
        }
        if (tag !== "Uint8Array") {
            throw new makeTypeError("value must be a Uint8Array");
        }
        typedArrayIndexOf(bytes, 0, 1 / 0);
        const len = typedArrayByteLength(bytes);
        const copy = new makeUint8Array(len);
        typedArraySet(copy, bytes);
        return copy;
    }

    function copyIndexed(src) {
        const out = [];
        const n = src.length;
        for (let i = 0; i < n; i += 1) {
            defineOwn(out, i, src[i], true, true);
        }
        return out;
    }

    function pushOwn(arr, value) {
        defineOwn(arr, arr.length, value, true, true);
    }

    class CommandError extends makeError {
        constructor(code = "VAEL_EXEC_IO", message = "", options = undefined) {
            super(message === undefined ? "" : makeString(message));
            defineOwn(this, "name", "CommandError", false, true);
            defineOwn(
                this,
                "code",
                code === undefined ? "VAEL_EXEC_IO" : makeString(code),
                true,
                false,
            );
            const hasOpts = options !== undefined && options !== null && typeof options === "object";
            const timedOut = hasOpts && hasOwn(options, "timedOut") && options.timedOut === true;
            defineOwn(this, "timedOut", timedOut, true, false);
            if (hasOpts) {
                if (
                    hasOwn(options, "exitCode") &&
                    options.exitCode !== undefined &&
                    options.exitCode !== null
                ) {
                    defineOwn(this, "exitCode", options.exitCode, true, false);
                }
                if (
                    hasOwn(options, "signal") &&
                    options.signal !== undefined
                ) {
                    defineOwn(this, "signal", options.signal, true, false);
                }
                if (hasOwn(options, "output") && options.output !== undefined) {
                    defineOwn(this, "output", options.output, true, false);
                }
                if (
                    hasOwn(options, "fileName") &&
                    options.fileName !== undefined &&
                    options.fileName !== null
                ) {
                    defineOwn(this, "fileName", options.fileName, true, false);
                }
            }
        }
    }
    freeze(CommandError.prototype);
    freeze(CommandError);

    class NotFoundOnPathError extends makeError {
        constructor(fileName, message = undefined) {
            const file = fileName === undefined ? "" : makeString(fileName);
            const msg = message !== undefined
                ? makeString(message)
                : `executable not found on PATH: ${file}`;
            super(msg);
            defineOwn(this, "name", "NotFoundOnPathError", false, true);
            defineOwn(this, "code", "VAEL_EXEC_NOT_FOUND", true, false);
            defineOwn(this, "fileName", file, true, false);
        }
    }
    freeze(NotFoundOnPathError.prototype);
    freeze(NotFoundOnPathError);

    function throwExecFailure(res, spawnFileName) {
        const message = hasOwn(res, "message") ? res.message : "";
        const code = hasOwn(res, "code") ? res.code : "VAEL_EXEC_IO";
        if (hasOwn(res, "notFound") && res.notFound && spawnFileName !== undefined) {
            throw new NotFoundOnPathError(spawnFileName, message);
        }
        const opts = objectCreate(null);
        if (hasOwn(res, "fileName") && res.fileName !== undefined) {
            defineOwn(opts, "fileName", res.fileName, true, true);
        } else if (spawnFileName !== undefined && code === "VAEL_EXEC_PERMISSION_DENIED") {
            defineOwn(opts, "fileName", spawnFileName, true, true);
        }
        throw new CommandError(code, message, opts);
    }

    function assertValidProgram(program) {
        if (typeof program !== "string") {
            throw new makeTypeError("program must be a string");
        }
        if (program.length === 0) {
            throw new CommandError(
                "VAEL_EXEC_INVALID_ARGUMENT",
                "program name must not be empty",
            );
        }
        if (stringIncludes(program, "\0")) {
            throw new CommandError(
                "VAEL_EXEC_INVALID_ARGUMENT",
                "program name must not contain a NUL byte",
            );
        }
        return program;
    }

    function assertValidArg(arg) {
        if (typeof arg !== "string") {
            throw new makeTypeError("argument must be a string");
        }
        if (stringIncludes(arg, "\0")) {
            throw new CommandError(
                "VAEL_EXEC_INVALID_ARGUMENT",
                "process argument must not contain a NUL byte",
            );
        }
        return arg;
    }

    function assertValidEnvKey(key) {
        if (typeof key !== "string") {
            throw new makeTypeError("environment variable key must be a string");
        }
        if (key.length === 0 || stringIncludes(key, "=") || stringIncludes(key, "\0")) {
            throw new CommandError(
                "VAEL_EXEC_INVALID_ARGUMENT",
                "environment variable key must be non-empty and contain neither '=' nor NUL",
            );
        }
        return key;
    }

    function validateSignalOrThrow(sig) {
        if (typeof sig !== "string") {
            throw new makeTypeError("killSignal must be a string");
        }
        const res = hostValidateSignal(sig);
        if (!res.ok) {
            throwExecFailure(res);
        }
        return res.signal;
    }

    function validateTimeoutOrThrow(ms) {
        if (typeof ms !== "number") {
            throw new makeTypeError("timeout must be a number");
        }
        if (!numberIsFinite(ms) || ms <= 0) {
            throw new CommandError(
                "VAEL_EXEC_INVALID_ARGUMENT",
                "timeout must be greater than zero",
            );
        }
        const res = hostValidateTimeoutMs(ms);
        if (!res.ok) {
            throwExecFailure(res);
        }
        return ms;
    }

    function validateOutputMode(mode, label) {
        if (typeof mode !== "string") {
            throw new makeTypeError(`${label} mode must be a string`);
        }
        if (mode !== "inherit" && mode !== "piped" && mode !== "null") {
            throw new CommandError(
                "VAEL_EXEC_INVALID_ARGUMENT",
                `${label} mode must be "inherit", "piped", or "null"`,
            );
        }
        return mode;
    }

    class Output {
        #stdout;
        #stderr;
        #code;
        #signal;
        #success;
        #timedOut;
        #truncated;
        #budgetHold;

        constructor(token, raw) {
            if (token !== INTERNAL_TOKEN) {
                throw new makeTypeError(
                    "Output cannot be constructed directly; use execSync() or Command.outputSync()",
                );
            }
            if (!raw || typeof raw !== "object" || !hasOwn(raw, "stdoutBytes")) {
                throw new makeTypeError("Output requires valid output data");
            }
            // Keep the native ArrayBuffer. Copying would move the budget hold
            // off `output.stdout.buffer`.
            const stdoutView = raw.stdoutBytes;
            const stderrView = isUint8Array(raw.stderrBytes) ? raw.stderrBytes : new makeUint8Array(0);
            this.#stdout = stdoutView;
            this.#stderr = stderrView;
            this.#code = raw.code;
            this.#signal = raw.signal;
            this.#success = toNativeBoolean(raw.success);
            this.#timedOut = toNativeBoolean(raw.timedOut);
            this.#truncated = toNativeBoolean(raw.truncated);
            if (hasOwn(raw, "budgetHold")) {
                this.#budgetHold = raw.budgetHold;
            }

            const stdoutDesc = objectCreate(null);
            stdoutDesc.get = () => stdoutView;
            stdoutDesc.enumerable = true;
            stdoutDesc.configurable = true;
            defineProperty(this, "stdout", stdoutDesc);

            const stderrDesc = objectCreate(null);
            stderrDesc.get = () => stderrView;
            stderrDesc.enumerable = true;
            stderrDesc.configurable = true;
            defineProperty(this, "stderr", stderrDesc);

            defineOwn(this, "code", this.#code, true, false);
            defineOwn(this, "signal", this.#signal, true, false);
            defineOwn(this, "success", this.#success, true, false);
            defineOwn(this, "timedOut", this.#timedOut, true, false);
            defineOwn(this, "truncated", this.#truncated, true, false);
            freeze(this);
        }

        text() {
            return hostDecodeUtf8Lossy(this.#stdout);
        }

        lines() {
            return hostLinesLossy(this.#stdout);
        }

        json() {
            return jsonParse(hostDecodeUtf8Lossy(this.#stdout));
        }

        errorText() {
            return hostDecodeUtf8Lossy(this.#stderr);
        }

        errorLines() {
            return hostLinesLossy(this.#stderr);
        }

        errorJson() {
            return jsonParse(hostDecodeUtf8Lossy(this.#stderr));
        }

        validate(predicate = undefined, failOnStderr = false) {
            if (arguments.length > 2) {
                throw new makeTypeError("validate takes at most two arguments");
            }
            if (
                predicate !== undefined &&
                predicate !== null &&
                typeof predicate !== "function"
            ) {
                throw new makeTypeError("validate predicate must be a function");
            }
            if (failOnStderr !== undefined && typeof failOnStderr !== "boolean") {
                throw new makeTypeError("validate failOnStderr must be a boolean");
            }

            const passed =
                predicate !== undefined && predicate !== null
                    ? toNativeBoolean(predicate(this.#code))
                    : this.#success;

            if (!passed) {
                const code = this.#timedOut ? "VAEL_EXEC_TIMEOUT" : "VAEL_EXEC_NON_ZERO";
                const msg = this.#timedOut
                    ? `command timed out (exit code ${this.#code})`
                    : `command failed with exit code ${this.#code}`;
                throw new CommandError(code, msg, {
                    __proto__: null,
                    exitCode: this.#code,
                    signal: this.#signal,
                    timedOut: this.#timedOut,
                    output: this,
                });
            }

            if (failOnStderr === true && typedArrayByteLength(this.#stderr) > 0) {
                throw new CommandError(
                    "VAEL_EXEC_STDERR",
                    "command produced non-empty stderr",
                    {
                        __proto__: null,
                        exitCode: this.#code,
                        signal: this.#signal,
                        timedOut: this.#timedOut,
                        output: this,
                    },
                );
            }

            return this;
        }
    }
    freeze(Output.prototype);
    freeze(Output);

    const globalLoggers = new makeMap();

    function createLogSubscription(registry, handler) {
        if (typeof handler !== "function") {
            throw new makeTypeError("log handler must be a function");
        }
        const token = objectCreate(null);
        const entry = objectCreate(null);
        entry.handler = handler;
        entry.active = true;
        mapSet(registry, token, entry);
        const dispose = () => {
            if (entry.active) {
                entry.active = false;
                mapDelete(registry, token);
            }
        };
        const sub = objectCreate(null);
        const activeDesc = objectCreate(null);
        activeDesc.get = () => entry.active;
        activeDesc.enumerable = true;
        activeDesc.configurable = true;
        defineProperty(sub, "active", activeDesc);
        defineOwn(sub, "dispose", dispose, true, false);
        defineOwn(sub, symbolDispose, dispose, false, false);
        return freeze(sub);
    }

    function clearLogRegistry(registry) {
        mapForEach(registry, (entry) => {
            entry.active = false;
        });
        mapClear(registry);
    }

    function appendActiveHandlers(registry, out) {
        mapForEach(registry, (entry) => {
            if (entry.active) {
                pushOwn(out, entry.handler);
            }
        });
    }

    function addLogger(handler) {
        if (arguments.length !== 1) {
            throw new makeTypeError("addLogger takes exactly one argument");
        }
        return createLogSubscription(globalLoggers, handler);
    }

    function clearLoggers() {
        if (arguments.length !== 0) {
            throw new makeTypeError("clearLoggers takes no arguments");
        }
        clearLogRegistry(globalLoggers);
    }

    function toUnderscoreUpper(name) {
        const camelSplit = stringReplace(name, CAMEL_BOUNDARY_RE, "$1_$2");
        const underscored = stringReplace(camelSplit, NON_ALNUM_RE, "_");
        const trimmed = stringReplace(underscored, EDGE_UNDERSCORE_RE, "");
        return stringToUpperCase(trimmed);
    }

    function clonePathFinderOptions(entry) {
        const copy = {};
        defineOwn(copy, "name", entry.name, true, true);
        if (entry.executable !== undefined) {
            defineOwn(copy, "executable", entry.executable, true, true);
        }
        if (entry.envVariable !== undefined) {
            defineOwn(copy, "envVariable", entry.envVariable, true, true);
        }
        if (entry.cached !== undefined) {
            defineOwn(copy, "cached", entry.cached, true, true);
        }
        if (entry.noCache !== undefined) {
            defineOwn(copy, "noCache", entry.noCache, true, true);
        }
        if (entry.windows !== undefined) {
            defineOwn(copy, "windows", copyIndexed(entry.windows), true, true);
        }
        if (entry.linux !== undefined) {
            defineOwn(copy, "linux", copyIndexed(entry.linux), true, true);
        }
        if (entry.darwin !== undefined) {
            defineOwn(copy, "darwin", copyIndexed(entry.darwin), true, true);
        }
        return copy;
    }

    function hasPathSeparator(p) {
        return stringIncludes(p, "/") || stringIncludes(p, "\\");
    }

    function validatePathFinderKey(name) {
        if (typeof name !== "string" || name.length === 0 || stringIncludes(name, "\0")) {
            throw new makeTypeError("executable name must be a non-empty string");
        }
    }

    class PathFinder {
        #map = new makeMap();

        set(name, options) {
            if (arguments.length !== 2) {
                throw new makeTypeError("PathFinder.set takes exactly two arguments");
            }
            validatePathFinderKey(name);
            const parsed = hostParsePathFinderOptions(options);
            if (!parsed.ok) {
                throwExecFailure(parsed);
            }
            const stored = objectCreate(null);
            stored.name = parsed.name;
            if (parsed.executable !== undefined) stored.executable = parsed.executable;
            if (parsed.envVariable !== undefined) stored.envVariable = parsed.envVariable;
            if (parsed.cached !== undefined) stored.cached = parsed.cached;
            if (parsed.noCache !== undefined) stored.noCache = parsed.noCache;
            if (parsed.windows !== undefined) stored.windows = copyIndexed(parsed.windows);
            if (parsed.linux !== undefined) stored.linux = copyIndexed(parsed.linux);
            if (parsed.darwin !== undefined) stored.darwin = copyIndexed(parsed.darwin);
            mapSet(this.#map, name, stored);
            return this;
        }

        get(name) {
            if (arguments.length !== 1) {
                throw new makeTypeError("PathFinder.get takes exactly one argument");
            }
            if (typeof name !== "string") {
                throw new makeTypeError("executable name must be a string");
            }
            const entry = mapGet(this.#map, name);
            return entry === undefined ? undefined : clonePathFinderOptions(entry);
        }

        has(name) {
            if (arguments.length !== 1) {
                throw new makeTypeError("PathFinder.has takes exactly one argument");
            }
            if (typeof name !== "string") {
                throw new makeTypeError("executable name must be a string");
            }
            return mapHas(this.#map, name);
        }

        delete(name) {
            if (arguments.length !== 1) {
                throw new makeTypeError("PathFinder.delete takes exactly one argument");
            }
            if (typeof name !== "string") {
                throw new makeTypeError("executable name must be a string");
            }
            return mapDelete(this.#map, name);
        }

        clear() {
            if (arguments.length !== 0) {
                throw new makeTypeError("PathFinder.clear takes no arguments");
            }
            mapClear(this.#map);
        }

        #findRecord(name) {
            const exact = mapGet(this.#map, name);
            if (exact !== undefined) return exact;
            const lowerName = stringToLowerCase(name);
            let exactPropMatch = undefined;
            let foldMatch = undefined;
            mapForEach(this.#map, (entry, key) => {
                if (exactPropMatch !== undefined) return;
                if (entry.name === name || entry.cached === name) {
                    exactPropMatch = entry;
                    return;
                }
                if (
                    foldMatch === undefined &&
                    (stringToLowerCase(key) === lowerName ||
                        stringToLowerCase(entry.name) === lowerName)
                ) {
                    foldMatch = entry;
                }
            });
            return exactPropMatch !== undefined ? exactPropMatch : foldMatch;
        }

        find(name) {
            if (arguments.length !== 1) {
                throw new makeTypeError("PathFinder.find takes exactly one argument");
            }
            if (typeof name !== "string") {
                throw new makeTypeError("executable name must be a string");
            }
            const record = this.#findRecord(name);
            return record === undefined ? undefined : clonePathFinderOptions(record);
        }

        #ensureRecord(name) {
            validatePathFinderKey(name);
            let record = this.#findRecord(name);
            if (record === undefined) {
                const envBase = toUnderscoreUpper(name);
                record = objectCreate(null);
                record.name = name;
                if (envBase.length > 0) {
                    record.envVariable = envBase + "_EXE";
                }
                mapSet(this.#map, name, record);
            }
            return record;
        }

        #remember(record, value, preview) {
            if (record.noCache !== true && preview !== true) record.cached = value;
            return value;
        }

        #resolveEnvOrCached(record, preview) {
            if (record.envVariable !== undefined && record.envVariable.length > 0) {
                const rawEnv = hostEnvVar(record.envVariable);
                if (rawEnv !== null && rawEnv !== undefined && rawEnv.length > 0) {
                    const expanded = hostExpandEnvPath(rawEnv);
                    if (expanded !== null && expanded !== undefined && expanded.length > 0) {
                        if (
                            record.noCache !== true &&
                            record.cached === expanded &&
                            hostIsExecutableFile(expanded)
                        ) {
                            return expanded;
                        }
                        if (hostIsExecutableFile(expanded)) {
                            return this.#remember(record, expanded, preview);
                        }
                    }
                }
            }

            if (
                record.executable !== undefined &&
                record.executable.length > 0 &&
                hasPathSeparator(record.executable) &&
                hostIsExecutableFile(record.executable)
            ) {
                return this.#remember(record, record.executable, preview);
            }

            if (record.noCache !== true && record.cached !== undefined && record.cached.length > 0) {
                if (hostIsExecutableFile(record.cached) === true) {
                    return record.cached;
                }
                record.cached = undefined;
            }
            return undefined;
        }

        #resolveFallback(record, preview) {
            const os = hostPlatform();
            const lists = [];
            if (os === "windows") {
                if (record.windows !== undefined) pushOwn(lists, record.windows);
            } else if (os === "darwin") {
                if (record.darwin !== undefined) pushOwn(lists, record.darwin);
                if (record.linux !== undefined) pushOwn(lists, record.linux);
            } else {
                if (record.linux !== undefined) pushOwn(lists, record.linux);
            }
            for (let li = 0; li < lists.length; li++) {
                const candidates = lists[li];
                for (let ci = 0; ci < candidates.length; ci++) {
                    const expanded = hostExpandEnvPath(candidates[ci]);
                    if (
                        expanded !== null &&
                        expanded !== undefined &&
                        expanded.length > 0 &&
                        hostIsExecutableFile(expanded)
                    ) {
                        return this.#remember(record, expanded, preview);
                    }
                }
            }
            return undefined;
        }

        findExeSync(name, preview) {
            if (arguments.length < 1 || arguments.length > 2) {
                throw new makeTypeError("PathFinder.findExeSync takes exactly one argument");
            }
            const record = this.#ensureRecord(name);
            const early = this.#resolveEnvOrCached(record, preview);
            if (early !== undefined) return early;

            const target = record.executable !== undefined ? record.executable : name;
            const onPath = whichSync(target);
            if (onPath !== null && onPath !== undefined) {
                return this.#remember(record, onPath, preview);
            }
            return this.#resolveFallback(record, preview);
        }

        async findExe(name, preview) {
            if (arguments.length < 1 || arguments.length > 2) {
                throw new makeTypeError("PathFinder.findExe takes exactly one argument");
            }
            const record = this.#ensureRecord(name);
            const early = this.#resolveEnvOrCached(record, preview);
            if (early !== undefined) return early;

            const target = record.executable !== undefined ? record.executable : name;
            const onPath = await which(target);
            if (onPath !== null && onPath !== undefined) {
                return this.#remember(record, onPath, preview);
            }
            return this.#resolveFallback(record, preview);
        }
    }
    freeze(PathFinder.prototype);
    freeze(PathFinder);

    const pathFinder = freeze(new PathFinder());

    class Command {
        #spec;
        #logHandler = null;
        #loggers = new makeMap();
        #signal;

        constructor(programOrArgv, argsOrOptions = undefined, maybeOptions = undefined) {
            let program;
            let initialArgs = [];
            let rawOptions;

            if (arrayIsArray(programOrArgv)) {
                if (maybeOptions !== undefined) {
                    throw new makeTypeError(
                        "Command(argv, options?) takes at most two arguments",
                    );
                }
                const parsed = hostParseStringArray(
                    programOrArgv,
                    "argv",
                );
                if (!parsed.ok) {
                    throwExecFailure(parsed);
                }
                if (parsed.items.length === 0) {
                    throw new CommandError(
                        "VAEL_EXEC_INVALID_ARGUMENT",
                        "program name must not be empty",
                    );
                }
                program = assertValidProgram(parsed.items[0]);
                for (let i = 1; i < parsed.items.length; i++) {
                    pushOwn(initialArgs, parsed.items[i]);
                }
                rawOptions = argsOrOptions;
            } else if (typeof programOrArgv === "string") {
                program = assertValidProgram(programOrArgv);
                if (argsOrOptions === undefined) {
                    // Single-string form with no explicit args: quote-aware split.
                    if (typeof hostSplitCommandLine === "function") {
                        const tokens = splitCommandLineTokens(programOrArgv);
                        program = assertValidProgram(tokens[0]);
                        for (let i = 1; i < tokens.length; i++) {
                            pushOwn(initialArgs, tokens[i]);
                        }
                    }
                    rawOptions = maybeOptions;
                } else if (arrayIsArray(argsOrOptions)) {
                    const parsed = hostParseStringArray(argsOrOptions, "args");
                    if (!parsed.ok) {
                        throwExecFailure(parsed);
                    }
                    initialArgs = parsed.items;
                    rawOptions = maybeOptions;
                } else if (
                    maybeOptions === undefined &&
                    typeof argsOrOptions === "object" &&
                    argsOrOptions !== null
                ) {
                    if (typeof hostSplitCommandLine === "function") {
                        const tokens = splitCommandLineTokens(programOrArgv);
                        program = assertValidProgram(tokens[0]);
                        for (let i = 1; i < tokens.length; i++) {
                            pushOwn(initialArgs, tokens[i]);
                        }
                    }
                    rawOptions = argsOrOptions;
                } else {
                    throw new makeTypeError("args must be an array of strings");
                }
            } else {
                throw new makeTypeError(
                    "Command requires a non-empty program string or argv array",
                );
            }

            const spec = objectCreate(null);
            defineOwn(spec, "program", program, true, true);
            defineOwn(spec, "args", initialArgs, true, true);
            defineOwn(spec, "cwd", undefined, true, true);
            defineOwn(spec, "clearEnv", false, true, true);
            defineOwn(spec, "envOps", [], true, true);
            defineOwn(spec, "stdin", undefined, true, true);
            defineOwn(spec, "stdout", undefined, true, true);
            defineOwn(spec, "stderr", undefined, true, true);
            defineOwn(spec, "timeoutMs", undefined, true, true);
            defineOwn(spec, "maxOutputBytes", undefined, true, true);
            defineOwn(spec, "killSignal", undefined, true, true);
            defineOwn(spec, "killGraceMs", undefined, true, true);
            this.#spec = spec;

            if (rawOptions !== undefined) {
                // Rust validates the raw options object first; only then is
                // `signal` read (own-property only) and brand-checked.
                const parsedOpts = hostParseCommandOptions(rawOptions);
                if (!parsedOpts.ok) {
                    throwExecFailure(parsedOpts);
                }
                if (parsedOpts.shellArgs !== undefined || parsedOpts.inheritStdio !== undefined) {
                    throw new makeTypeError("unknown command option");
                }
                if (
                    rawOptions &&
                    typeof rawOptions === "object" &&
                    hasOwn(rawOptions, "signal") &&
                    rawOptions.signal != null
                ) {
                    assertAbortSignal(rawOptions.signal);
                    this.#signal = rawOptions.signal;
                }
                if (parsedOpts.args !== undefined) {
                    for (let i = 0; i < parsedOpts.args.length; i++) {
                        pushOwn(spec.args, parsedOpts.args[i]);
                    }
                }
                if (parsedOpts.cwd !== undefined) {
                    spec.cwd = parsedOpts.cwd;
                }
                if (parsedOpts.clearEnv === true) {
                    this.envClear();
                }
                if (parsedOpts.env !== undefined) {
                    for (let i = 0; i < parsedOpts.env.length; i++) {
                        const pair = parsedOpts.env[i];
                        if (pair[1] === null) {
                            pushOwn(spec.envOps, ["remove", pair[0]]);
                        } else {
                            pushOwn(spec.envOps, ["set", pair[0], pair[1]]);
                        }
                    }
                }
                if (parsedOpts.envRemove !== undefined) {
                    for (let i = 0; i < parsedOpts.envRemove.length; i++) {
                        pushOwn(spec.envOps, ["remove", parsedOpts.envRemove[i]]);
                    }
                }
                if (parsedOpts.stdin !== undefined) {
                    spec.stdin = parsedOpts.stdin;
                }
                if (parsedOpts.stdout !== undefined) {
                    spec.stdout = parsedOpts.stdout;
                }
                if (parsedOpts.stderr !== undefined) {
                    spec.stderr = parsedOpts.stderr;
                }
                if (parsedOpts.timeoutMs !== undefined) {
                    spec.timeoutMs = parsedOpts.timeoutMs;
                }
                if (parsedOpts.maxOutputBytes !== undefined) {
                    spec.maxOutputBytes = parsedOpts.maxOutputBytes;
                }
                if (parsedOpts.killSignal !== undefined) {
                    spec.killSignal = parsedOpts.killSignal;
                }
                if (parsedOpts.killGraceMs !== undefined) {
                    spec.killGraceMs = parsedOpts.killGraceMs;
                }
                if (parsedOpts.log !== undefined) {
                    this.#logHandler = parsedOpts.log;
                }
            }
            weakSetAdd(commandBrand, this);
        }

        #runLogHooks(resolvedFile, mode) {
            const handlers = [];
            appendActiveHandlers(globalLoggers, handlers);
            if (this.#logHandler !== null) {
                pushOwn(handlers, this.#logHandler);
            }
            appendActiveHandlers(this.#loggers, handlers);
            if (handlers.length === 0) return;

            const spec = this.#spec;
            const loggedArgs = freeze(copyIndexed(spec.args));
            const event = objectCreate(null);
            defineOwn(event, "file", resolvedFile, true, false);
            defineOwn(event, "args", loggedArgs, true, false);
            if (spec.cwd !== undefined) {
                defineOwn(event, "cwd", spec.cwd, true, false);
            }
            defineOwn(event, "mode", mode, true, false);
            freeze(event);
            for (let i = 0; i < handlers.length; i++) {
                handlers[i](resolvedFile, loggedArgs, event);
            }
        }

        #finishPrepare(resolvedFile, mode) {
            const spec = this.#spec;
            this.#runLogHooks(resolvedFile, mode);
            if (resolvedFile === spec.program) {
                return spec;
            }
            const copy = objectCreate(null);
            defineOwn(copy, "program", resolvedFile, true, true);
            defineOwn(copy, "args", spec.args, true, true);
            defineOwn(copy, "cwd", spec.cwd, true, true);
            defineOwn(copy, "clearEnv", spec.clearEnv, true, true);
            defineOwn(copy, "envOps", spec.envOps, true, true);
            defineOwn(copy, "stdin", spec.stdin, true, true);
            defineOwn(copy, "stdout", spec.stdout, true, true);
            defineOwn(copy, "stderr", spec.stderr, true, true);
            defineOwn(copy, "timeoutMs", spec.timeoutMs, true, true);
            defineOwn(copy, "maxOutputBytes", spec.maxOutputBytes, true, true);
            defineOwn(copy, "killSignal", spec.killSignal, true, true);
            defineOwn(copy, "killGraceMs", spec.killGraceMs, true, true);
            return copy;
        }

        #skipPathFinder() {
            const spec = this.#spec;
            if (spec.clearEnv) return true;
            const ops = spec.envOps;
            for (let i = 0; i < ops.length; i += 1) {
                const op = ops[i];
                if (!op || (op[0] !== "set" && op[0] !== "remove")) continue;
                const key = typeof op[1] === "string" ? op[1] : "";
                if (key === "PATH" || stringToUpperCase(key) === "PATH") return true;
            }
            return false;
        }

        #snapshot(resolvedFile) {
            const spec = this.#spec;
            if (resolvedFile === spec.program) {
                return spec;
            }
            const copy = objectCreate(null);
            defineOwn(copy, "program", resolvedFile, true, true);
            defineOwn(copy, "args", spec.args, true, true);
            defineOwn(copy, "cwd", spec.cwd, true, true);
            defineOwn(copy, "clearEnv", spec.clearEnv, true, true);
            defineOwn(copy, "envOps", spec.envOps, true, true);
            defineOwn(copy, "stdin", spec.stdin, true, true);
            defineOwn(copy, "stdout", spec.stdout, true, true);
            defineOwn(copy, "stderr", spec.stderr, true, true);
            defineOwn(copy, "timeoutMs", spec.timeoutMs, true, true);
            defineOwn(copy, "maxOutputBytes", spec.maxOutputBytes, true, true);
            defineOwn(copy, "killSignal", spec.killSignal, true, true);
            defineOwn(copy, "killGraceMs", spec.killGraceMs, true, true);
            return copy;
        }

        #resolveAliasSync(preview) {
            const spec = this.#spec;
            if (this.#skipPathFinder() || pathFinder.find(spec.program) === undefined) {
                return spec.program;
            }
            const found = pathFinder.findExeSync(spec.program, preview);
            if (this.#skipPathFinder()) return spec.program;
            if (found === undefined) {
                throw new NotFoundOnPathError(spec.program);
            }
            return found;
        }

        async #resolveAliasAsync(preview) {
            const spec = this.#spec;
            if (this.#skipPathFinder() || pathFinder.find(spec.program) === undefined) {
                return spec.program;
            }
            const found = await pathFinder.findExe(spec.program, preview);
            if (this.#skipPathFinder()) return spec.program;
            if (found === undefined) {
                throw new NotFoundOnPathError(spec.program);
            }
            return found;
        }

        #prepareSync(mode) {
            this.#runLogHooks(this.#resolveAliasSync(true), mode);
            return this.#snapshot(this.#resolveAliasSync(false));
        }

        async #prepareAsync(mode) {
            const preview = await this.#resolveAliasAsync(true);
            this.#runLogHooks(preview, mode);
            return this.#snapshot(await this.#resolveAliasAsync(false));
        }

        log(handler) {
            if (arguments.length !== 1) {
                throw new makeTypeError("log takes exactly one argument");
            }
            if (handler !== null && typeof handler !== "function") {
                throw new makeTypeError("log handler must be a function or null");
            }
            this.#logHandler = handler;
            return this;
        }

        addLogger(handler) {
            if (arguments.length !== 1) {
                throw new makeTypeError("addLogger takes exactly one argument");
            }
            return createLogSubscription(this.#loggers, handler);
        }

        clearLoggers() {
            if (arguments.length !== 0) {
                throw new makeTypeError("clearLoggers takes no arguments");
            }
            this.#logHandler = null;
            clearLogRegistry(this.#loggers);
            return this;
        }

        arg(v) {
            const spec = this.#spec;
            const checked = assertValidArg(v);
            pushOwn(spec.args, checked);
            return this;
        }

        args(vs) {
            const spec = this.#spec;
            if (!arrayIsArray(vs)) {
                throw new makeTypeError("args must be an array of strings");
            }
            const parsed = hostParseStringArray(vs, "args");
            if (!parsed.ok) {
                throwExecFailure(parsed);
            }
            for (let i = 0; i < parsed.items.length; i++) {
                pushOwn(spec.args, parsed.items[i]);
            }
            return this;
        }

        cwd(dir) {
            const spec = this.#spec;
            if (typeof dir !== "string") {
                throw new makeTypeError("cwd must be a string");
            }
            if (dir.length === 0 || stringIncludes(dir, "\0")) {
                throw new CommandError(
                    "VAEL_EXEC_INVALID_ARGUMENT",
                    "working directory must not be empty or contain NUL",
                );
            }
            spec.cwd = dir;
            return this;
        }

        env(k, v) {
            const spec = this.#spec;
            assertValidEnvKey(k);
            if (typeof v !== "string") {
                throw new makeTypeError("environment variable value must be a string");
            }
            if (stringIncludes(v, "\0")) {
                throw new CommandError(
                    "VAEL_EXEC_INVALID_ARGUMENT",
                    "environment variable value must not contain a NUL byte",
                );
            }
            pushOwn(spec.envOps, ["set", k, v]);
            return this;
        }

        envs(obj) {
            const spec = this.#spec;
            const parsed = hostParseEnvObject(obj);
            if (!parsed.ok) {
                throwExecFailure(parsed);
            }
            for (let i = 0; i < parsed.pairs.length; i++) {
                const pair = parsed.pairs[i];
                if (pair[1] === null) {
                    pushOwn(spec.envOps, ["remove", pair[0]]);
                } else {
                    pushOwn(spec.envOps, ["set", pair[0], pair[1]]);
                }
            }
            return this;
        }

        envRemove(k) {
            const spec = this.#spec;
            assertValidEnvKey(k);
            pushOwn(spec.envOps, ["remove", k]);
            return this;
        }

        envClear() {
            const spec = this.#spec;
            spec.clearEnv = true;
            spec.envOps = [];
            return this;
        }

        stdin(modeOrData) {
            const spec = this.#spec;
            const entry = objectCreate(null);
            if (
                modeOrData === "inherit" ||
                modeOrData === "piped" ||
                modeOrData === "null"
            ) {
                defineOwn(entry, "kind", modeOrData, true, true);
            } else if (
                modeOrData !== null &&
                typeof modeOrData === "object" &&
                hasOwn(modeOrData, "data")
            ) {
                const dataDesc = getOwnPropertyDescriptor(modeOrData, "data");
                if (!dataDesc || dataDesc.get || dataDesc.set || !hasOwn(dataDesc, "value")) {
                    throw new makeTypeError("stdin data must be an own data property");
                }
                const data = dataDesc.value;
                if (typeof data === "string") {
                    defineOwn(entry, "kind", "text", true, true);
                    defineOwn(entry, "data", data, true, true);
                } else {
                    const copied = copyBytes(data);
                    defineOwn(entry, "kind", "bytes", true, true);
                    defineOwn(entry, "data", copied, true, true);
                }
            } else if (typeof modeOrData === "string") {
                throw new CommandError(
                    "VAEL_EXEC_INVALID_ARGUMENT",
                    "stdin must be 'inherit', 'piped', 'null', a Uint8Array, or { data }",
                );
            } else {
                const copied = copyBytes(modeOrData);
                defineOwn(entry, "kind", "bytes", true, true);
                defineOwn(entry, "data", copied, true, true);
            }
            spec.stdin = entry;
            return this;
        }

        stdout(mode) {
            const spec = this.#spec;
            spec.stdout = validateOutputMode(mode, "stdout");
            return this;
        }

        stderr(mode) {
            const spec = this.#spec;
            spec.stderr = validateOutputMode(mode, "stderr");
            return this;
        }

        timeout(ms) {
            const spec = this.#spec;
            spec.timeoutMs = validateTimeoutOrThrow(ms);
            return this;
        }

        maxOutputBytes(n) {
            const spec = this.#spec;
            if (typeof n !== "number") {
                throw new makeTypeError("maxOutputBytes must be a number");
            }
            if (!numberIsInteger(n) || n < 0 || n > MAX_OUTPUT_BYTES) {
                throw new CommandError(
                    "VAEL_EXEC_INVALID_ARGUMENT",
                    "maxOutputBytes exceeds hard limit of 64 MiB",
                );
            }
            spec.maxOutputBytes = n;
            return this;
        }

        killSignal(sig) {
            const spec = this.#spec;
            spec.killSignal = validateSignalOrThrow(sig);
            return this;
        }

        killGrace(ms) {
            const spec = this.#spec;
            if (typeof ms !== "number") {
                throw new makeTypeError("killGrace must be a number");
            }
            if (!numberIsFinite(ms) || ms < 0) {
                throw new CommandError(
                    "VAEL_EXEC_INVALID_ARGUMENT",
                    "killGrace must be a non-negative finite number",
                );
            }
            spec.killGraceMs = ms;
            return this;
        }

        toArgs() {
            const spec = this.#spec;
            const out = [spec.program];
            for (let i = 0; i < spec.args.length; i++) {
                pushOwn(out, spec.args[i]);
            }
            return out;
        }

        outputSync() {
            const spec = this.#prepareSync("execSync");
            const res = hostExecSync(spec);
            if (!res.ok) {
                throwExecFailure(res, spec.program);
            }
            return new Output(INTERNAL_TOKEN, res);
        }

        execSync() {
            return this.outputSync();
        }

        async output() {
            if (arguments.length !== 0) {
                throw new makeTypeError("output takes no arguments");
            }
            if (this.#signal !== undefined) {
                if (signalAborted(this.#signal)) throw abortedError(this.#spec.program);
                const child = this.spawn();
                try {
                    return await child.waitWithOutput({ signal: this.#signal });
                } finally {
                    const dispose = weakMapGet(childDisposers, child);
                    if (typeof dispose === "function") await dispose();
                }
            }
            const spec = await this.#prepareAsync("exec");
            const res = await hostExecAsync(spec);
            if (!res.ok) {
                throwExecFailure(res, spec.program);
            }
            return new Output(INTERNAL_TOKEN, res);
        }

        async exec() {
            if (arguments.length !== 0) {
                throw new makeTypeError("exec takes no arguments");
            }
            return await this.output();
        }

        statusSync() {
            const spec = this.#prepareSync("runSync");
            const res = hostRunSync(spec);
            if (!res.ok) {
                throwExecFailure(res, spec.program);
            }
            return freezeStatus(res);
        }

        runSync() {
            return this.statusSync();
        }

        async status() {
            if (arguments.length !== 0) {
                throw new makeTypeError("status takes no arguments");
            }
            if (this.#signal !== undefined) {
                if (signalAborted(this.#signal)) throw abortedError(this.#spec.program);
                const child = this.#spawnPrepared(true);
                try {
                    return await child.wait({ signal: this.#signal });
                } finally {
                    const dispose = weakMapGet(childDisposers, child);
                    if (typeof dispose === "function") await dispose();
                }
            }
            const spec = await this.#prepareAsync("run");
            const res = await hostRunAsync(spec);
            if (!res.ok) {
                throwExecFailure(res, spec.program);
            }
            return freezeStatus(res);
        }

        async run() {
            if (arguments.length !== 0) {
                throw new makeTypeError("run takes no arguments");
            }
            return await this.status();
        }

        #spawnPrepared(inheritStdio) {
            if (this.#signal !== undefined && signalAborted(this.#signal)) {
                throw abortedError(this.#spec.program);
            }
            let spec = this.#prepareSync("spawn");
            if (inheritStdio === true) {
                const copy = objectCreate(null);
                defineOwn(copy, "program", spec.program, true, true);
                defineOwn(copy, "args", spec.args, true, true);
                defineOwn(copy, "cwd", spec.cwd, true, true);
                defineOwn(copy, "clearEnv", spec.clearEnv, true, true);
                defineOwn(copy, "envOps", spec.envOps, true, true);
                let stdin = spec.stdin;
                if (stdin === undefined) {
                    stdin = objectCreate(null);
                    defineOwn(stdin, "kind", "inherit", true, true);
                }
                defineOwn(copy, "stdin", stdin, true, true);
                defineOwn(copy, "stdout", spec.stdout === undefined ? "inherit" : spec.stdout, true, true);
                defineOwn(copy, "stderr", spec.stderr === undefined ? "inherit" : spec.stderr, true, true);
                defineOwn(copy, "timeoutMs", spec.timeoutMs, true, true);
                defineOwn(copy, "maxOutputBytes", spec.maxOutputBytes, true, true);
                defineOwn(copy, "killSignal", spec.killSignal, true, true);
                defineOwn(copy, "killGraceMs", spec.killGraceMs, true, true);
                spec = copy;
            }
            return this.#finishSpawn(spec);
        }

        #finishSpawn(spec) {
            const res = hostSpawn(spec);
            if (!res.ok) {
                throwExecFailure(res, spec.program);
            }
            const child = new ChildProcess(INTERNAL_TOKEN, res.handle, res.pid, spec.program);
            if (this.#signal !== undefined) {
                const handle = res.handle;
                const unbind = bindAbort(this.#signal, () => {
                    hostChildCancel(handle);
                    hostChildKill(handle, "SIGKILL");
                });
                weakMapSet(childAbortUnbinds, child, unbind);
            }
            return child;
        }

        spawn() {
            if (arguments.length !== 0) {
                throw new makeTypeError("spawn takes no arguments");
            }
            return this.#spawnPrepared(false);
        }

        async text() {
            if (arguments.length !== 0) {
                throw new makeTypeError("text takes no arguments");
            }
            return (await this.output()).validate().text();
        }

        async lines() {
            if (arguments.length !== 0) {
                throw new makeTypeError("lines takes no arguments");
            }
            return (await this.output()).validate().lines();
        }

        async json() {
            if (arguments.length !== 0) {
                throw new makeTypeError("json takes no arguments");
            }
            return (await this.output()).validate().json();
        }
    }
    freeze(Command.prototype);
    freeze(Command);

    function freezeStatus(res) {
        const status = objectCreate(null);
        defineOwn(status, "code", res.code, true, false);
        defineOwn(status, "signal", res.signal, true, false);
        defineOwn(status, "success", res.success, true, false);
        defineOwn(status, "timedOut", res.timedOut, true, false);
        return freeze(status);
    }

    const childDisposers = new makeWeakMap();

    function abortedError(fileName) {
        return new CommandError("VAEL_EXEC_ABORTED", "operation aborted", {
            __proto__: null,
            fileName,
        });
    }

    function disposedChildError(fileName) {
        return new CommandError("VAEL_EXEC_INVALID_ARGUMENT", "child process handle is disposed", {
            __proto__: null,
            fileName,
        });
    }

    class ChildProcess {
        #handle;
        #pid;
        #fileName;
        #disposed = false;

        constructor(token, handle, pid, fileName) {
            if (token !== INTERNAL_TOKEN) {
                throw new makeTypeError(
                    "ChildProcess cannot be constructed directly; use spawn()",
                );
            }
            this.#handle = handle;
            this.#pid = pid;
            this.#fileName = fileName;
            weakMapSet(childDisposers, this, async () => {
                if (this.#disposed) return;
                this.#disposed = true;
                const res = await hostChildDispose(this.#handle);
                try {
                    clearCommandAbort(this);
                } catch {
                    // Native disposal already ran. A throwing unbind must not skip it.
                }
                if (!res.ok) {
                    throwExecFailure(res, this.#fileName);
                }
            });
            freeze(this);
        }

        get pid() {
            return this.#pid;
        }

        async writeStdin(data, options) {
            if (arguments.length < 1 || arguments.length > 2) {
                throw new makeTypeError("writeStdin takes one or two arguments");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const io = parseIoOptions(options);
            if (io.signal && signalAborted(io.signal)) throw abortedError(this.#fileName);
            const handle = this.#handle;
            const fileName = this.#fileName;
            await withCancelSlot(handle, io.signal, (opId) => {
                hostChildCancelOp(handle, opId);
            }, async (opId) => {
                const res = await hostChildWriteStdin(handle, data, io.timeoutMs, opId);
                if (!res.ok) throwExecFailure(res, fileName);
            });
        }

        closeStdin() {
            if (arguments.length !== 0) {
                throw new makeTypeError("closeStdin takes no arguments");
            }
            if (this.#disposed) return;
            const res = hostChildCloseStdin(this.#handle);
            if (!res.ok) throwExecFailure(res, this.#fileName);
        }

        async readStdout(maxBytes, options) {
            if (arguments.length > 2) {
                throw new makeTypeError("readStdout takes zero, one, or two arguments");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const io = parseIoOptions(typeof maxBytes === "object" && maxBytes !== null ? maxBytes : options);
            const limit = typeof maxBytes === "number" || maxBytes === undefined ? maxBytes : undefined;
            if (io.signal && signalAborted(io.signal)) throw abortedError(this.#fileName);
            const handle = this.#handle;
            const fileName = this.#fileName;
            return await withCancelSlot(handle, io.signal, (opId) => {
                hostChildCancelOp(handle, opId);
            }, async (opId) => {
                const res = await hostChildReadStdout(handle, limit, io.timeoutMs, opId);
                if (!res.ok) throwExecFailure(res, fileName);
                return res.bytes;
            });
        }

        async readStderr(maxBytes, options) {
            if (arguments.length > 2) {
                throw new makeTypeError("readStderr takes zero, one, or two arguments");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const io = parseIoOptions(typeof maxBytes === "object" && maxBytes !== null ? maxBytes : options);
            const limit = typeof maxBytes === "number" || maxBytes === undefined ? maxBytes : undefined;
            if (io.signal && signalAborted(io.signal)) throw abortedError(this.#fileName);
            const handle = this.#handle;
            const fileName = this.#fileName;
            return await withCancelSlot(handle, io.signal, (opId) => {
                hostChildCancelOp(handle, opId);
            }, async (opId) => {
                const res = await hostChildReadStderr(handle, limit, io.timeoutMs, opId);
                if (!res.ok) throwExecFailure(res, fileName);
                return res.bytes;
            });
        }

        kill(signal) {
            if (arguments.length > 1) {
                throw new makeTypeError("kill takes zero or one argument");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const res = hostChildKill(this.#handle, signal);
            if (!res.ok) throwExecFailure(res, this.#fileName);
        }

        tryWait() {
            if (arguments.length !== 0) {
                throw new makeTypeError("tryWait takes no arguments");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const res = hostChildTryWait(this.#handle);
            if (!res.ok) throwExecFailure(res, this.#fileName);
            if (res.status !== null) clearCommandAbort(this);
            return res.status === null ? null : freezeStatus(res.status);
        }

        async wait(options) {
            if (arguments.length > 1) {
                throw new makeTypeError("wait takes zero or one argument");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const io = parseIoOptions(options);
            if (io.signal && signalAborted(io.signal)) throw abortedError(this.#fileName);
            const handle = this.#handle;
            const fileName = this.#fileName;
            const status = await withCancelSlot(handle, io.signal, (opId) => {
                hostChildCancelOp(handle, opId);
            }, async (opId) => {
                const res = await hostChildWait(handle, io.timeoutMs, opId);
                if (!res.ok) throwExecFailure(res, fileName);
                return freezeStatus(res);
            });
            clearCommandAbort(this);
            return status;
        }

        async waitWithOutput(options) {
            if (arguments.length > 1) {
                throw new makeTypeError("waitWithOutput takes zero or one argument");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const io = parseIoOptions(options);
            if (io.signal && signalAborted(io.signal)) throw abortedError(this.#fileName);
            const handle = this.#handle;
            const fileName = this.#fileName;
            const output = await withCancelSlot(handle, io.signal, (opId) => {
                hostChildCancelOp(handle, opId);
            }, async (opId) => {
                const nativeOpts = objectCreate(null);
                if (options) {
                    const maxDesc = ownDataDescriptor(options, "maxOutputBytes");
                    if (maxDesc !== undefined) nativeOpts.maxOutputBytes = maxDesc.value;
                }
                if (io.timeoutMs > 0) nativeOpts.timeoutMs = io.timeoutMs;
                try {
                    const res = await hostChildOutput(handle, nativeOpts, opId);
                    if (!res.ok) throwExecFailure(res, fileName);
                    return new Output(INTERNAL_TOKEN, res);
                } catch (err) {
                    if (
                        err &&
                        (err.code === "VAEL_EXEC_OUTPUT_TOO_LARGE" ||
                            err.code === "VAEL_EXEC_OUTPUT_BUDGET_EXCEEDED")
                    ) {
                        try {
                            clearCommandAbort(this);
                        } catch {
                            // A throwing unsubscribe must not mask the original error.
                        }
                    }
                    throw err;
                }
            });
            clearCommandAbort(this);
            return output;
        }

        async output() {
            if (arguments.length !== 0) {
                throw new makeTypeError("output takes no arguments");
            }
            return await this.waitWithOutput();
        }
    }
    if (symbolAsyncDispose !== null) {
        defineProperty(ChildProcess.prototype, symbolAsyncDispose, {
            __proto__: null,
            value: async function () {
                const fn = weakMapGet(childDisposers, this);
                if (fn !== undefined) {
                    await fn();
                }
            },
            enumerable: false,
            writable: false,
            configurable: false,
        });
    }
    freeze(ChildProcess.prototype);
    freeze(ChildProcess);

    class FileLock {
        #handle;
        #path;
        #mode;

        constructor(token, handle, path, mode) {
            if (token !== INTERNAL_TOKEN) {
                throw new makeTypeError(
                    "FileLock cannot be constructed directly; use lockFile() or lockFileSync()",
                );
            }
            this.#handle = handle;
            this.#path = path;
            this.#mode = mode;
        }

        get path() {
            return this.#path;
        }

        get mode() {
            return this.#mode;
        }

        get locked() {
            return hostLockIsLocked(this.#handle);
        }

        unlock() {
            const res = hostLockUnlock(this.#handle);
            if (!res.ok) {
                throwExecFailure(res);
            }
        }
    }

    defineOwn(FileLock.prototype, symbolDispose, FileLock.prototype.unlock, false, true);
    if (symbolAsyncDispose !== null) {
        defineProperty(FileLock.prototype, symbolAsyncDispose, {
            __proto__: null,
            value: async function () {
                this.unlock();
            },
            enumerable: false,
            writable: false,
            configurable: false,
        });
    }
    freeze(FileLock.prototype);
    freeze(FileLock);

    function cmd(programOrArgv, argsOrOptions, maybeOptions) {
        return new Command(programOrArgv, argsOrOptions, maybeOptions);
    }

    async function exec(programOrArgv, argsOrOptions, maybeOptions) {
        if (arguments.length === 1 && isCommand(programOrArgv)) {
            return await programOrArgv.output();
        }
        return await new Command(programOrArgv, argsOrOptions, maybeOptions).output();
    }

    function execSync(programOrArgv, argsOrOptions, maybeOptions) {
        if (arguments.length === 1 && isCommand(programOrArgv)) {
            return programOrArgv.outputSync();
        }
        return new Command(programOrArgv, argsOrOptions, maybeOptions).outputSync();
    }

    async function run(programOrArgv, argsOrOptions, maybeOptions) {
        if (arguments.length === 1 && isCommand(programOrArgv)) {
            return await programOrArgv.status();
        }
        return await new Command(programOrArgv, argsOrOptions, maybeOptions).status();
    }

    function runSync(programOrArgv, argsOrOptions, maybeOptions) {
        if (arguments.length === 1 && isCommand(programOrArgv)) {
            return programOrArgv.statusSync();
        }
        return new Command(programOrArgv, argsOrOptions, maybeOptions).statusSync();
    }

    function spawnFn(programOrArgv, argsOrOptions, maybeOptions) {
        if (arguments.length === 1 && isCommand(programOrArgv)) {
            return programOrArgv.spawn();
        }
        return new Command(programOrArgv, argsOrOptions, maybeOptions).spawn();
    }

    async function which(name, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("which takes one or two arguments");
        }
        if (typeof name !== "string") {
            throw new makeTypeError("executable name must be a string");
        }
        const res = await hostWhichAsync(name, options);
        if (!res.ok) {
            throwExecFailure(res);
        }
        return res.path;
    }

    function whichSync(name, options) {
        if (typeof name !== "string") {
            throw new makeTypeError("executable name must be a string");
        }
        const res = hostWhichSync(name, options);
        if (!res.ok) {
            throwExecFailure(res);
        }
        return res.path;
    }

    async function whichAll(name, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("whichAll takes one or two arguments");
        }
        if (typeof name !== "string") {
            throw new makeTypeError("executable name must be a string");
        }
        const res = await hostWhichAllAsync(name, options);
        if (!res.ok) {
            throwExecFailure(res);
        }
        return res.paths;
    }

    function whichAllSync(name, options) {
        if (typeof name !== "string") {
            throw new makeTypeError("executable name must be a string");
        }
        const res = hostWhichAllSync(name, options);
        if (!res.ok) {
            throwExecFailure(res);
        }
        return res.paths;
    }

    async function lockFile(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("lockFile takes one or two arguments");
        }
        if (typeof path !== "string") {
            throw new makeTypeError("lock path must be a string");
        }
        const res = await hostLockFileAsync(path, options);
        if (!res.ok) {
            throwExecFailure(res);
        }
        return new FileLock(INTERNAL_TOKEN, res.handle, path, res.mode);
    }

    function lockFileSync(path, options) {
        if (typeof path !== "string") {
            throw new makeTypeError("lock path must be a string");
        }
        const res = hostLockFileSync(path, options);
        if (!res.ok) {
            throwExecFailure(res);
        }
        return new FileLock(INTERNAL_TOKEN, res.handle, path, res.mode);
    }


    const hostSplitCommandLine = host.splitCommandLine;
    const hostScriptValidate = host.scriptValidate;
    const hostScriptOutputSync = host.scriptOutputSync;
    const hostScriptOutputAsync = host.scriptOutputAsync;
    const hostScriptBeginCancel = host.scriptBeginCancel;
    const hostScriptCancel = host.scriptCancel;
    const hostScriptEndCancel = host.scriptEndCancel;
    const hostRunnerPreview = host.runnerPreview;
    const hostRunnerOutputSync = host.runnerOutputSync;
    const hostRunnerOutputAsync = host.runnerOutputAsync;
    const hostRunnerStatusSync = host.runnerStatusSync;
    const hostRunnerStatusAsync = host.runnerStatusAsync;
    const hostRunnerSpawn = host.runnerSpawn;

    /** Split a single command-line string into argv tokens (zero shell evaluation). */
    function splitArgs(commandLine) {
        if (arguments.length !== 1) {
            throw new makeTypeError("splitArgs takes exactly one argument");
        }
        if (typeof hostSplitCommandLine !== "function") {
            throw new makeTypeError("splitArgs is unavailable on this target");
        }
        const res = hostSplitCommandLine(commandLine);
        if (!res.ok) {
            throwExecFailure(res);
        }
        return copyIndexed(res.value);
    }

    function splitCommandLineTokens(text) {
        const res = hostSplitCommandLine(text);
        if (!res.ok) {
            throwExecFailure(res);
        }
        return res.value;
    }

    const SCRIPT_TOKEN = objectCreate(null);
    const RUNNER_TOKEN = objectCreate(null);

    /**
     * Captured output of a `vael:exec/script` execution.
     */
    class ScriptOutput {
        #stdout;
        #stderr;
        #code;
        #stdoutTruncated;
        #stderrTruncated;
        #timedOut;
        #env;

        constructor(token, raw) {
            if (token !== SCRIPT_TOKEN) {
                throw new makeTypeError("ScriptOutput cannot be constructed directly");
            }
            this.#stdout = isUint8Array(raw.stdoutBytes) ? raw.stdoutBytes : new makeUint8Array(0);
            this.#stderr = isUint8Array(raw.stderrBytes) ? raw.stderrBytes : new makeUint8Array(0);
            this.#code = raw.code;
            this.#stdoutTruncated = raw.stdoutTruncated === true;
            this.#stderrTruncated = raw.stderrTruncated === true;
            this.#timedOut = raw.timedOut === true;
            const env = objectCreate(null);
            const pairs = raw.envPairs === undefined ? [] : raw.envPairs;
            for (let i = 0; i < pairs.length; i += 1) {
                defineOwn(env, pairs[i][0], pairs[i][1], true, false);
            }
            this.#env = freeze(env);
            freeze(this);
        }

        get code() {
            return this.#code;
        }

        get stdout() {
            return this.#stdout;
        }

        get stderr() {
            return this.#stderr;
        }

        get stdoutTruncated() {
            return this.#stdoutTruncated;
        }

        get stderrTruncated() {
            return this.#stderrTruncated;
        }

        get env() {
            return this.#env;
        }

        get signal() {
            return null;
        }

        get timedOut() {
            return this.#timedOut;
        }

        get success() {
            return this.#code === 0 && this.#timedOut === false;
        }

        /** Whether the script finished with code `0`. */
        isOk() {
            if (arguments.length !== 0) throw new makeTypeError("isOk takes no arguments");
            return this.#code === 0 && this.#timedOut === false;
        }

        text() {
            if (arguments.length !== 0) throw new makeTypeError("text takes no arguments");
            return hostDecodeUtf8Lossy(this.#stdout);
        }

        lines() {
            if (arguments.length !== 0) throw new makeTypeError("lines takes no arguments");
            return hostLinesLossy(this.#stdout);
        }

        json() {
            if (arguments.length !== 0) throw new makeTypeError("json takes no arguments");
            return jsonParse(this.text());
        }

        errorText() {
            if (arguments.length !== 0) throw new makeTypeError("errorText takes no arguments");
            return hostDecodeUtf8Lossy(this.#stderr);
        }

        errorLines() {
            if (arguments.length !== 0) throw new makeTypeError("errorLines takes no arguments");
            return hostLinesLossy(this.#stderr);
        }

        errorJson() {
            if (arguments.length !== 0) throw new makeTypeError("errorJson takes no arguments");
            return jsonParse(this.errorText());
        }

        /**
         * Validate the outcome, throwing `CommandError` on failure.
         */
        validate(predicate, failOnStderr) {
            if (arguments.length > 2) throw new makeTypeError("validate takes at most two arguments");
            if (predicate !== undefined && predicate !== null && typeof predicate !== "function") {
                throw new makeTypeError("validate predicate must be a function");
            }
            if (failOnStderr !== undefined && typeof failOnStderr !== "boolean") {
                throw new makeTypeError("validate failOnStderr must be a boolean");
            }
            const ok =
                predicate !== undefined && predicate !== null
                    ? toNativeBoolean(predicate(this.#code))
                    : this.#code === 0 && this.#timedOut === false;
            if (!ok) {
                const code = this.#timedOut ? "VAEL_EXEC_TIMEOUT" : "VAEL_EXEC_NON_ZERO";
                const msg = this.#timedOut
                    ? `script timed out (exit code ${this.#code})`
                    : `script failed with exit code ${this.#code}`;
                throw new CommandError(code, msg, {
                    __proto__: null,
                    exitCode: this.#code,
                    signal: null,
                    timedOut: this.#timedOut,
                    output: this,
                });
            }
            if (failOnStderr === true && typedArrayByteLength(this.#stderr) > 0) {
                throw new CommandError("VAEL_EXEC_STDERR", "script produced non-empty stderr", {
                    __proto__: null,
                    exitCode: this.#code,
                    signal: null,
                    timedOut: this.#timedOut,
                    output: this,
                });
            }
            return this;
        }
    }
    freeze(ScriptOutput.prototype);
    freeze(ScriptOutput);

    function parseCommonOptions(options) {
        let parsed = objectCreate(null);
        let log;
        if (options !== undefined) {
            parsed = hostParseCommandOptions(options);
            if (!parsed.ok) {
                throwExecFailure(parsed);
            }
            if (parsed.log !== undefined) {
                log = parsed.log;
            }
        }
        let signal;
        if (
            options !== undefined &&
            options !== null &&
            typeof options === "object" &&
            hasOwn(options, "signal") &&
            options.signal !== undefined &&
            options.signal !== null
        ) {
            assertAbortSignal(options.signal);
            signal = options.signal;
        }
        return { parsed, signal, log };
    }

    function envOpsFromParsed(parsed) {
        const ops = [];
        if (parsed.env !== undefined) {
            for (let i = 0; i < parsed.env.length; i += 1) {
                const pair = parsed.env[i];
                if (pair[1] === null) pushOwn(ops, ["remove", pair[0]]);
                else pushOwn(ops, ["set", pair[0], pair[1]]);
            }
        }
        if (parsed.envRemove !== undefined) {
            for (let i = 0; i < parsed.envRemove.length; i += 1) {
                pushOwn(ops, ["remove", parsed.envRemove[i]]);
            }
        }
        return ops;
    }

    function normalizeParts(argsOrOptions, maybeOptions, argc) {
        if (argc <= 1 || argsOrOptions === undefined) {
            return { args: [], options: maybeOptions };
        }
        if (arrayIsArray(argsOrOptions)) {
            const parsed = hostParseStringArray(argsOrOptions, "args");
            if (!parsed.ok) throwExecFailure(parsed);
            return { args: parsed.items, options: maybeOptions };
        }
        if (argc === 2) {
            return { args: [], options: argsOrOptions };
        }
        throw new makeTypeError("args must be an array of strings");
    }

    function scriptDescriptor(kind, value, argsOrOptions, maybeOptions, argc, defaultInherit) {
        if (typeof value !== "string") {
            throw new makeTypeError(
                kind === "file" ? "script file path must be a string" : "script source must be a string",
            );
        }
        const parts = normalizeParts(argsOrOptions, maybeOptions, argc);
        const { parsed, signal, log } = parseCommonOptions(parts.options);
        // Script options are a strict subset: stdio/kill/shellArgs are rejected
        // outright instead of being silently dropped.
        if (
            parsed.stdin !== undefined ||
            parsed.stdout !== undefined ||
            parsed.stderr !== undefined ||
            parsed.killSignal !== undefined ||
            parsed.killGraceMs !== undefined ||
            parsed.shellArgs !== undefined
        ) {
            throw new makeTypeError(
                "vael:exec/script does not support stdin, stdout, stderr, killSignal, killGrace, or shellArgs options",
            );
        }
        const args = copyIndexed(parts.args);
        if (parsed.args !== undefined) {
            for (let i = 0; i < parsed.args.length; i += 1) pushOwn(args, parsed.args[i]);
        }
        const descriptor = objectCreate(null);
        defineOwn(descriptor, kind, value, true, true);
        defineOwn(descriptor, "cwd", parsed.cwd, true, true);
        defineOwn(descriptor, "clearEnv", parsed.clearEnv === true, true, true);
        defineOwn(descriptor, "envOps", envOpsFromParsed(parsed), true, true);
        defineOwn(descriptor, "args", args, true, true);
        defineOwn(descriptor, "timeoutMs", parsed.timeoutMs, true, true);
        defineOwn(descriptor, "maxOutputBytes", parsed.maxOutputBytes, true, true);
        defineOwn(
            descriptor,
            "inheritStdio",
            parsed.inheritStdio !== undefined ? parsed.inheritStdio : defaultInherit === true,
            true,
            true,
        );
        return { descriptor, signal, log };
    }

    function runScriptLogHooks(descriptor, log, mode) {
        const handlers = [];
        appendActiveHandlers(globalLoggers, handlers);
        if (typeof log === "function") {
            pushOwn(handlers, log);
        }
        if (handlers.length === 0) return;
        const file = hasOwn(descriptor, "file") ? descriptor.file : "vael:exec/script";
        const loggedArgs = freeze(copyIndexed(descriptor.args));
        const event = objectCreate(null);
        defineOwn(event, "file", file, true, false);
        defineOwn(event, "args", loggedArgs, true, false);
        defineOwn(event, "mode", mode, true, false);
        freeze(event);
        for (let i = 0; i < handlers.length; i++) {
            handlers[i](file, loggedArgs, event);
        }
    }

    async function scriptCall(kind, value, argsOrOptions, maybeOptions, argc, inherit) {
        const { descriptor, signal, log } = scriptDescriptor(kind, value, argsOrOptions, maybeOptions, argc, inherit);
        if (signal !== undefined && signalAborted(signal)) throw abortedError("vael:exec/script");
        runScriptLogHooks(descriptor, log, inherit === true ? "run" : "exec");
        let cancelId = 0;
        if (typeof hostScriptBeginCancel === "function") {
            const begun = hostScriptBeginCancel();
            cancelId = begun && begun.ok && typeof begun.id === "number" ? begun.id : 0;
        }
        try {
            const running = hostScriptOutputAsync(descriptor, cancelId);
            const res =
                signal === undefined
                    ? await running
                    : await raceWithAbort(
                          running,
                          signal,
                          () => {
                              if (cancelId !== 0 && typeof hostScriptCancel === "function") {
                                  hostScriptCancel(cancelId);
                              }
                          },
                          "vael:exec/script",
                      );
            if (!res.ok) throwExecFailure(res);
            return new ScriptOutput(SCRIPT_TOKEN, res);
        } finally {
            if (cancelId !== 0 && typeof hostScriptEndCancel === "function") {
                try {
                    hostScriptEndCancel(cancelId);
                } catch {
                    // Slot release must never mask the execution outcome.
                }
            }
        }
    }

    function scriptCallSync(kind, value, argsOrOptions, maybeOptions, argc, inherit) {
        const { descriptor, signal, log } = scriptDescriptor(kind, value, argsOrOptions, maybeOptions, argc, inherit);
        if (signal !== undefined && signalAborted(signal)) throw abortedError("vael:exec/script");
        runScriptLogHooks(descriptor, log, inherit === true ? "runSync" : "execSync");
        const res = hostScriptOutputSync(descriptor);
        if (!res.ok) throwExecFailure(res);
        return new ScriptOutput(SCRIPT_TOKEN, res);
    }

    async function scriptExec(source, options, maybeOptions) {
        return await scriptCall("source", source, options, maybeOptions, arguments.length, false);
    }

    function scriptExecSync(source, options, maybeOptions) {
        return scriptCallSync("source", source, options, maybeOptions, arguments.length, false);
    }

    async function scriptRun(source, options, maybeOptions) {
        return await scriptCall("source", source, options, maybeOptions, arguments.length, true);
    }

    function scriptRunSync(source, options, maybeOptions) {
        return scriptCallSync("source", source, options, maybeOptions, arguments.length, true);
    }

    async function scriptExecFile(path, options, maybeOptions) {
        return await scriptCall("file", path, options, maybeOptions, arguments.length, false);
    }

    function scriptExecFileSync(path, options, maybeOptions) {
        return scriptCallSync("file", path, options, maybeOptions, arguments.length, false);
    }

    async function scriptRunFile(path, options, maybeOptions) {
        return await scriptCall("file", path, options, maybeOptions, arguments.length, true);
    }

    function scriptRunFileSync(path, options, maybeOptions) {
        return scriptCallSync("file", path, options, maybeOptions, arguments.length, true);
    }

    function scriptValidate(source) {
        if (arguments.length !== 1) throw new makeTypeError("validate takes exactly one argument");
        if (typeof source !== "string") throw new makeTypeError("script source must be a string");
        const res = hostScriptValidate(source);
        if (!res.ok) throwExecFailure(res);
        return true;
    }

    const scriptMod = objectCreate(null);
    defineOwn(scriptMod, "CommandError", CommandError, true, false);
    defineOwn(scriptMod, "ScriptOutput", ScriptOutput, true, false);
    defineOwn(scriptMod, "exec", scriptExec, true, false);
    defineOwn(scriptMod, "execFile", scriptExecFile, true, false);
    defineOwn(scriptMod, "execFileSync", scriptExecFileSync, true, false);
    defineOwn(scriptMod, "execSync", scriptExecSync, true, false);
    defineOwn(scriptMod, "parse", scriptValidate, true, false);
    defineOwn(scriptMod, "run", scriptRun, true, false);
    defineOwn(scriptMod, "runFile", scriptRunFile, true, false);
    defineOwn(scriptMod, "runFileSync", scriptRunFileSync, true, false);
    defineOwn(scriptMod, "runSync", scriptRunSync, true, false);
    defineOwn(scriptMod, "validate", scriptValidate, true, false);
    freeze(scriptMod);

    const RUNNER_ALLOW_SHELL = {
        __proto__: null,
        sh: true,
        bash: true,
        pwsh: true,
        powershell: true,
        cmd: true,
        deno: true,
    };

    /**
     * Lazy runner command: materializes temp scripts only at execution time.
     */
    class RunnerCommand {
        #spec;
        #runner;
        #kind;
        #input;
        #shellArgs;
        #logHandler = null;
        #loggers = new makeMap();
        #signal;

        constructor(token, runner, kind, input, rawArgs, shellArgs, parsed, signal) {
            if (token !== RUNNER_TOKEN) {
                throw new makeTypeError("RunnerCommand cannot be constructed directly");
            }
            this.#runner = runner;
            this.#kind = kind;
            this.#input = input;
            this.#shellArgs = shellArgs;
            this.#signal = signal;
            const spec = objectCreate(null);
            defineOwn(spec, "program", runner, true, true);
            const initialArgs = copyIndexed(rawArgs);
            if (parsed.args !== undefined) {
                for (let i = 0; i < parsed.args.length; i++) pushOwn(initialArgs, parsed.args[i]);
            }
            defineOwn(spec, "args", initialArgs, true, true);
            defineOwn(spec, "cwd", undefined, true, true);
            defineOwn(spec, "clearEnv", false, true, true);
            defineOwn(spec, "envOps", [], true, true);
            defineOwn(spec, "stdin", undefined, true, true);
            defineOwn(spec, "stdout", undefined, true, true);
            defineOwn(spec, "stderr", undefined, true, true);
            defineOwn(spec, "timeoutMs", undefined, true, true);
            defineOwn(spec, "maxOutputBytes", undefined, true, true);
            defineOwn(spec, "killSignal", undefined, true, true);
            defineOwn(spec, "killGraceMs", undefined, true, true);
            this.#spec = spec;
            if (parsed.cwd !== undefined) spec.cwd = parsed.cwd;
            if (parsed.clearEnv === true) {
                this.envClear();
            }
            const ops = envOpsFromParsed(parsed);
            for (let i = 0; i < ops.length; i++) pushOwn(spec.envOps, ops[i]);
            if (parsed.stdin !== undefined) spec.stdin = parsed.stdin;
            if (parsed.stdout !== undefined) spec.stdout = parsed.stdout;
            if (parsed.stderr !== undefined) spec.stderr = parsed.stderr;
            if (parsed.timeoutMs !== undefined) spec.timeoutMs = parsed.timeoutMs;
            if (parsed.maxOutputBytes !== undefined) spec.maxOutputBytes = parsed.maxOutputBytes;
            if (parsed.killSignal !== undefined) spec.killSignal = parsed.killSignal;
            if (parsed.killGraceMs !== undefined) spec.killGraceMs = parsed.killGraceMs;
            if (parsed.log !== undefined) this.#logHandler = parsed.log;
            weakSetAdd(runnerBrand, this);
        }

        #runLogHooks(mode) {
            const handlers = [];
            appendActiveHandlers(globalLoggers, handlers);
            if (this.#logHandler !== null) {
                pushOwn(handlers, this.#logHandler);
            }
            appendActiveHandlers(this.#loggers, handlers);
            if (handlers.length === 0) return;
            let loggedArgs;
            let resolvedFile = this.#runner;
            try {
                const previewRes = hostRunnerPreview(this.#descriptor());
                if (previewRes.ok) {
                    loggedArgs = freeze(copyIndexed(previewRes.value));
                    if (previewRes.value.length > 0) resolvedFile = previewRes.value[0];
                } else {
                    loggedArgs = freeze(copyIndexed(this.#spec.args));
                }
            } catch {
                loggedArgs = freeze(copyIndexed(this.#spec.args));
            }
            const event = objectCreate(null);
            defineOwn(event, "file", resolvedFile, true, false);
            defineOwn(event, "args", loggedArgs, true, false);
            defineOwn(event, "mode", mode, true, false);
            if (this.#spec.cwd !== undefined) {
                defineOwn(event, "cwd", this.#spec.cwd, true, false);
            }
            freeze(event);
            for (let i = 0; i < handlers.length; i++) {
                handlers[i](resolvedFile, loggedArgs, event);
            }
        }

        #descriptor() {
            const desc = objectCreate(null);
            defineOwn(desc, "runner", this.#runner, true, true);
            defineOwn(desc, "kind", this.#kind, true, true);
            defineOwn(desc, "input", this.#input, true, true);
            defineOwn(desc, "args", copyIndexed(this.#spec.args), true, true);
            defineOwn(desc, "shellArgs", this.#shellArgs === undefined ? null : copyIndexed(this.#shellArgs), true, true);
            return desc;
        }

        log(handler) {
            if (arguments.length !== 1) throw new makeTypeError("log takes exactly one argument");
            if (handler !== null && typeof handler !== "function") {
                throw new makeTypeError("log handler must be a function or null");
            }
            this.#logHandler = handler;
            return this;
        }

        addLogger(handler) {
            if (arguments.length !== 1) throw new makeTypeError("addLogger takes exactly one argument");
            return createLogSubscription(this.#loggers, handler);
        }

        clearLoggers() {
            if (arguments.length !== 0) throw new makeTypeError("clearLoggers takes no arguments");
            this.#logHandler = null;
            clearLogRegistry(this.#loggers);
            return this;
        }

        arg(v) {
            pushOwn(this.#spec.args, assertValidArg(v));
            return this;
        }

        args(vs) {
            if (!arrayIsArray(vs)) throw new makeTypeError("args must be an array of strings");
            const parsed = hostParseStringArray(vs, "args");
            if (!parsed.ok) throwExecFailure(parsed);
            for (let i = 0; i < parsed.items.length; i++) pushOwn(this.#spec.args, parsed.items[i]);
            return this;
        }

        cwd(dir) {
            if (typeof dir !== "string") throw new makeTypeError("cwd must be a string");
            if (dir.length === 0 || stringIncludes(dir, "\0")) {
                throw new CommandError("VAEL_EXEC_INVALID_ARGUMENT", "working directory must not be empty or contain NUL");
            }
            this.#spec.cwd = dir;
            return this;
        }

        env(k, v) {
            assertValidEnvKey(k);
            if (typeof v !== "string") throw new makeTypeError("environment variable value must be a string");
            if (stringIncludes(v, "\0")) {
                throw new CommandError("VAEL_EXEC_INVALID_ARGUMENT", "environment variable value must not contain a NUL byte");
            }
            pushOwn(this.#spec.envOps, ["set", k, v]);
            return this;
        }

        envs(obj) {
            const parsed = hostParseEnvObject(obj);
            if (!parsed.ok) throwExecFailure(parsed);
            for (let i = 0; i < parsed.pairs.length; i++) {
                const pair = parsed.pairs[i];
                if (pair[1] === null) pushOwn(this.#spec.envOps, ["remove", pair[0]]);
                else pushOwn(this.#spec.envOps, ["set", pair[0], pair[1]]);
            }
            return this;
        }

        envRemove(k) {
            assertValidEnvKey(k);
            pushOwn(this.#spec.envOps, ["remove", k]);
            return this;
        }

        envClear() {
            this.#spec.clearEnv = true;
            this.#spec.envOps = [];
            return this;
        }

        stdin(modeOrData) {
            const spec = this.#spec;
            const entry = objectCreate(null);
            if (modeOrData === "inherit" || modeOrData === "piped" || modeOrData === "null") {
                defineOwn(entry, "kind", modeOrData, true, true);
            } else if (modeOrData !== null && typeof modeOrData === "object" && hasOwn(modeOrData, "data")) {
                const dataDesc = getOwnPropertyDescriptor(modeOrData, "data");
                if (!dataDesc || dataDesc.get || dataDesc.set || !hasOwn(dataDesc, "value")) {
                    throw new makeTypeError("stdin data must be an own data property");
                }
                const data = dataDesc.value;
                if (typeof data === "string") {
                    defineOwn(entry, "kind", "text", true, true);
                    defineOwn(entry, "data", data, true, true);
                } else {
                    defineOwn(entry, "kind", "bytes", true, true);
                    defineOwn(entry, "data", copyBytes(data), true, true);
                }
            } else if (typeof modeOrData === "string") {
                throw new CommandError("VAEL_EXEC_INVALID_ARGUMENT", "stdin must be 'inherit', 'piped', 'null', a Uint8Array, or { data }");
            } else {
                defineOwn(entry, "kind", "bytes", true, true);
                defineOwn(entry, "data", copyBytes(modeOrData), true, true);
            }
            spec.stdin = entry;
            return this;
        }

        stdout(mode) {
            this.#spec.stdout = validateOutputMode(mode, "stdout");
            return this;
        }

        stderr(mode) {
            this.#spec.stderr = validateOutputMode(mode, "stderr");
            return this;
        }

        timeout(ms) {
            this.#spec.timeoutMs = validateTimeoutOrThrow(ms);
            return this;
        }

        maxOutputBytes(n) {
            if (typeof n !== "number") throw new makeTypeError("maxOutputBytes must be a number");
            if (!numberIsInteger(n) || n < 0 || n > MAX_OUTPUT_BYTES) {
                throw new CommandError("VAEL_EXEC_INVALID_ARGUMENT", "maxOutputBytes exceeds hard limit of 64 MiB");
            }
            this.#spec.maxOutputBytes = n;
            return this;
        }

        killSignal(sig) {
            this.#spec.killSignal = validateSignalOrThrow(sig);
            return this;
        }

        killGrace(ms) {
            if (typeof ms !== "number") throw new makeTypeError("killGrace must be a number");
            if (!numberIsFinite(ms) || ms < 0) {
                throw new CommandError("VAEL_EXEC_INVALID_ARGUMENT", "killGrace must be a non-negative finite number");
            }
            this.#spec.killGraceMs = ms;
            return this;
        }

        toArgs() {
            const res = hostRunnerPreview(this.#descriptor());
            if (!res.ok) throwExecFailure(res, this.#runner);
            return copyIndexed(res.value);
        }

        outputSync() {
            if (this.#signal !== undefined && signalAborted(this.#signal)) throw abortedError(this.#runner);
            this.#runLogHooks("execSync");
            const res = hostRunnerOutputSync(this.#descriptor(), this.#spec);
            if (!res.ok) throwExecFailure(res, this.#spec.program);
            return new Output(INTERNAL_TOKEN, res);
        }

        execSync() {
            return this.outputSync();
        }

        statusSync() {
            if (this.#signal !== undefined && signalAborted(this.#signal)) throw abortedError(this.#runner);
            this.#runLogHooks("runSync");
            const res = hostRunnerStatusSync(this.#descriptor(), this.#spec);
            if (!res.ok) throwExecFailure(res, this.#spec.program);
            return freezeStatus(res);
        }

        runSync() {
            return this.statusSync();
        }

        async output() {
            if (arguments.length !== 0) throw new makeTypeError("output takes no arguments");
            if (this.#signal !== undefined) {
                if (signalAborted(this.#signal)) throw abortedError(this.#runner);
                const child = this.spawn();
                try {
                    return await child.waitWithOutput({ signal: this.#signal });
                } finally {
                    const dispose = weakMapGet(childDisposers, child);
                    if (typeof dispose === "function") await dispose();
                }
            }
            this.#runLogHooks("exec");
            const res = await hostRunnerOutputAsync(this.#descriptor(), this.#spec);
            if (!res.ok) throwExecFailure(res, this.#spec.program);
            return new Output(INTERNAL_TOKEN, res);
        }

        async exec() {
            if (arguments.length !== 0) throw new makeTypeError("exec takes no arguments");
            return await this.output();
        }

        async status() {
            if (arguments.length !== 0) throw new makeTypeError("status takes no arguments");
            if (this.#signal !== undefined) {
                if (signalAborted(this.#signal)) throw abortedError(this.#runner);
                const child = this.#spawnPrepared(true);
                try {
                    return await child.wait({ signal: this.#signal });
                } finally {
                    const dispose = weakMapGet(childDisposers, child);
                    if (typeof dispose === "function") await dispose();
                }
            }
            this.#runLogHooks("run");
            const res = await hostRunnerStatusAsync(this.#descriptor(), this.#spec);
            if (!res.ok) throwExecFailure(res, this.#spec.program);
            return freezeStatus(res);
        }

        async run() {
            if (arguments.length !== 0) throw new makeTypeError("run takes no arguments");
            return await this.status();
        }

        #spawnPrepared(inheritStdio) {
            if (this.#signal !== undefined && signalAborted(this.#signal)) throw abortedError(this.#runner);
            this.#runLogHooks("spawn");
            let spec = this.#spec;
            if (inheritStdio === true) {
                const copy = objectCreate(null);
                defineOwn(copy, "program", spec.program, true, true);
                defineOwn(copy, "args", spec.args, true, true);
                defineOwn(copy, "cwd", spec.cwd, true, true);
                defineOwn(copy, "clearEnv", spec.clearEnv, true, true);
                defineOwn(copy, "envOps", spec.envOps, true, true);
                let stdin = spec.stdin;
                if (stdin === undefined) {
                    stdin = objectCreate(null);
                    defineOwn(stdin, "kind", "inherit", true, true);
                }
                defineOwn(copy, "stdin", stdin, true, true);
                defineOwn(copy, "stdout", spec.stdout === undefined ? "inherit" : spec.stdout, true, true);
                defineOwn(copy, "stderr", spec.stderr === undefined ? "inherit" : spec.stderr, true, true);
                defineOwn(copy, "timeoutMs", spec.timeoutMs, true, true);
                defineOwn(copy, "maxOutputBytes", spec.maxOutputBytes, true, true);
                defineOwn(copy, "killSignal", spec.killSignal, true, true);
                defineOwn(copy, "killGraceMs", spec.killGraceMs, true, true);
                spec = copy;
            }
            const res = hostRunnerSpawn(this.#descriptor(), spec);
            if (!res.ok) throwExecFailure(res, spec.program);
            const child = new ChildProcess(INTERNAL_TOKEN, res.handle, res.pid, this.#runner);
            if (this.#signal !== undefined) {
                const handle = res.handle;
                const unbind = bindAbort(this.#signal, () => {
                    hostChildCancel(handle);
                    hostChildKill(handle, "SIGKILL");
                });
                weakMapSet(childAbortUnbinds, child, unbind);
            }
            return child;
        }

        spawn() {
            if (arguments.length !== 0) throw new makeTypeError("spawn takes no arguments");
            return this.#spawnPrepared(false);
        }

        async text() {
            if (arguments.length !== 0) throw new makeTypeError("text takes no arguments");
            return (await this.output()).validate().text();
        }

        async lines() {
            if (arguments.length !== 0) throw new makeTypeError("lines takes no arguments");
            return (await this.output()).validate().lines();
        }

        async json() {
            if (arguments.length !== 0) throw new makeTypeError("json takes no arguments");
            return (await this.output()).validate().json();
        }
    }
    freeze(RunnerCommand.prototype);
    freeze(RunnerCommand);

    function buildRunnerCommand(runnerName, kind, input, rawArgs, options) {
        const { parsed, signal } = parseCommonOptions(options);
        let shellArgs;
        if (parsed.shellArgs !== undefined) {
            if (RUNNER_ALLOW_SHELL[runnerName] !== true) {
                throw new CommandError("VAEL_EXEC_INVALID_ARGUMENT", "shellArgs are not supported for this runner", {
                    __proto__: null,
                    fileName: runnerName,
                });
            }
            shellArgs = parsed.shellArgs;
        }
        return new RunnerCommand(RUNNER_TOKEN, runnerName, kind, input, rawArgs, shellArgs, parsed, signal);
    }

    function makeRunnerModule(runnerName) {
        function build(kind, input, argsOrOptions, maybeOptions, argc) {
            if (typeof input !== "string") throw new makeTypeError("runner input must be a string");
            const parts = normalizeParts(argsOrOptions, maybeOptions, argc);
            return buildRunnerCommand(runnerName, kind, input, parts.args, parts.options);
        }

        function runnerCmd(argsOrOptions, maybeOptions) {
            let rawArgs = [];
            let options;
            if (arguments.length === 0 || argsOrOptions === undefined) {
                options = maybeOptions;
            } else if (typeof argsOrOptions === "string") {
                const parsed = hostParseStringArray([argsOrOptions], "args");
                if (!parsed.ok) throwExecFailure(parsed);
                rawArgs = parsed.items;
                options = maybeOptions;
            } else if (arrayIsArray(argsOrOptions)) {
                const parsed = hostParseStringArray(argsOrOptions, "args");
                if (!parsed.ok) throwExecFailure(parsed);
                rawArgs = parsed.items;
                options = maybeOptions;
            } else if (arguments.length === 1 && typeof argsOrOptions === "object" && argsOrOptions !== null) {
                options = argsOrOptions;
            } else {
                throw new makeTypeError("args must be an array of strings");
            }
            return buildRunnerCommand(runnerName, "bare", "", rawArgs, options);
        }

        function runnerFile(path, argsOrOptions, maybeOptions) {
            return build("file", path, argsOrOptions, maybeOptions, arguments.length);
        }

        function runnerInline(source, argsOrOptions, maybeOptions) {
            return build("inline", source, argsOrOptions, maybeOptions, arguments.length);
        }

        function runnerScript(input, argsOrOptions, maybeOptions) {
            return build("auto", input, argsOrOptions, maybeOptions, arguments.length);
        }

        function target(input, argsOrOptions, maybeOptions, argc) {
            if (isRunnerCommand(input)) {
                if (argc > 1) throw new makeTypeError("command takes no extra arguments");
                return input;
            }
            return build("auto", input, argsOrOptions, maybeOptions, argc);
        }

        async function runnerExec(input, argsOrOptions, maybeOptions) {
            return await target(input, argsOrOptions, maybeOptions, arguments.length).output();
        }

        function runnerExecSync(input, argsOrOptions, maybeOptions) {
            return target(input, argsOrOptions, maybeOptions, arguments.length).outputSync();
        }

        async function runnerRun(input, argsOrOptions, maybeOptions) {
            return await target(input, argsOrOptions, maybeOptions, arguments.length).status();
        }

        function runnerRunSync(input, argsOrOptions, maybeOptions) {
            return target(input, argsOrOptions, maybeOptions, arguments.length).statusSync();
        }

        function runnerSpawn(input, argsOrOptions, maybeOptions) {
            return target(input, argsOrOptions, maybeOptions, arguments.length).spawn();
        }

        const mod = objectCreate(null);
        defineOwn(mod, "cmd", runnerCmd, true, false);
        defineOwn(mod, "exec", runnerExec, true, false);
        defineOwn(mod, "execSync", runnerExecSync, true, false);
        defineOwn(mod, "file", runnerFile, true, false);
        defineOwn(mod, "inline", runnerInline, true, false);
        defineOwn(mod, "run", runnerRun, true, false);
        defineOwn(mod, "runSync", runnerRunSync, true, false);
        defineOwn(mod, "script", runnerScript, true, false);
        defineOwn(mod, "spawn", runnerSpawn, true, false);
        return freeze(mod);
    }


    const execMod = objectCreate(null);
    defineOwn(execMod, "ChildProcess", ChildProcess, true, false);
    defineOwn(execMod, "Command", Command, true, false);
    defineOwn(execMod, "CommandError", CommandError, true, false);
    defineOwn(execMod, "FileLock", FileLock, true, false);
    defineOwn(execMod, "NotFoundOnPathError", NotFoundOnPathError, true, false);
    defineOwn(execMod, "Output", Output, true, false);
    defineOwn(execMod, "PathFinder", PathFinder, true, false);
    defineOwn(execMod, "addLogger", addLogger, true, false);
    defineOwn(execMod, "clearLoggers", clearLoggers, true, false);
    defineOwn(execMod, "cmd", cmd, true, false);
    defineOwn(execMod, "exec", exec, true, false);
    defineOwn(execMod, "execSync", execSync, true, false);
    defineOwn(execMod, "lockFile", lockFile, true, false);
    defineOwn(execMod, "lockFileSync", lockFileSync, true, false);
    defineOwn(execMod, "pathFinder", pathFinder, true, false);
    defineOwn(execMod, "run", run, true, false);
    defineOwn(execMod, "runSync", runSync, true, false);
    defineOwn(execMod, "spawn", spawnFn, true, false);
    defineOwn(execMod, "which", which, true, false);
    defineOwn(execMod, "whichAll", whichAll, true, false);
    defineOwn(execMod, "whichAllSync", whichAllSync, true, false);
    defineOwn(execMod, "whichSync", whichSync, true, false);
    defineOwn(execMod, "splitArgs", splitArgs, true, false);
    freeze(execMod);

    const runnerMods = objectCreate(null);
    defineOwn(runnerMods, "sh", makeRunnerModule("sh"), true, false);
    defineOwn(runnerMods, "bash", makeRunnerModule("bash"), true, false);
    defineOwn(runnerMods, "pwsh", makeRunnerModule("pwsh"), true, false);
    defineOwn(runnerMods, "powershell", makeRunnerModule("powershell"), true, false);
    defineOwn(runnerMods, "cmd", makeRunnerModule("cmd"), true, false);
    defineOwn(runnerMods, "python", makeRunnerModule("python"), true, false);
    defineOwn(runnerMods, "uv", makeRunnerModule("uv"), true, false);
    defineOwn(runnerMods, "node", makeRunnerModule("node"), true, false);
    defineOwn(runnerMods, "deno", makeRunnerModule("deno"), true, false);
    defineOwn(runnerMods, "bun", makeRunnerModule("bun"), true, false);
    defineOwn(runnerMods, "go", makeRunnerModule("go"), true, false);
    defineOwn(runnerMods, "dotnet", makeRunnerModule("dotnet"), true, false);
    defineOwn(runnerMods, "ruby", makeRunnerModule("ruby"), true, false);
    freeze(runnerMods);

    const group = objectCreate(null);
    defineOwn(group, "exec", execMod, true, false);
    defineOwn(group, "script", scriptMod, true, false);
    defineOwn(group, "runners", runnerMods, true, false);
    return freeze(group);
}
