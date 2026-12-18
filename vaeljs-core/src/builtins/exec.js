// The `vael:exec` built-in module factory, evaluated inside `vael.js` only when
// the `vael-exec` Cargo feature is enabled.
function createVaelExec(deps) {
    "use strict";

    const ops = deps.ops;
    const opValidateProgram = ops.op_vael_exec_validate_program;
    const opValidateArg = ops.op_vael_exec_validate_arg;
    const opValidateArgs = ops.op_vael_exec_validate_args;
    const opValidateCwd = ops.op_vael_exec_validate_cwd;
    const opValidateEnvEntry = ops.op_vael_exec_validate_env_entry;
    const opValidateEnvs = ops.op_vael_exec_validate_envs;
    const opValidateEnvRemove = ops.op_vael_exec_validate_env_remove;
    const opValidateStdin = ops.op_vael_exec_validate_stdin;
    const opValidateStdio = ops.op_vael_exec_validate_stdio;
    const opValidateTimeout = ops.op_vael_exec_validate_timeout;
    const opValidateMaxOutput = ops.op_vael_exec_validate_max_output;
    const opValidateSignal = ops.op_vael_exec_validate_signal;
    const opValidateKillGrace = ops.op_vael_exec_validate_kill_grace;
    const opParseCommandOptions = ops.op_vael_exec_parse_command_options;
    const opParsePathFinderOptions = ops.op_vael_exec_parse_path_finder_options;
    const opIsExecutableFile = ops.op_vael_exec_is_executable_file;
    const opEnvVar = ops.op_vael_exec_env_var;
    const opExpandEnvPath = ops.op_vael_exec_expand_env_path;
    const opPlatform = ops.op_vael_exec_platform;
    const opOutputSync = ops.op_vael_exec_output_sync;
    const opOutputAsync = ops.op_vael_exec_output_async;
    const opStatusSync = ops.op_vael_exec_status_sync;
    const opStatusAsync = ops.op_vael_exec_status_async;
    const opDecodeUtf8Lossy = ops.op_vael_exec_decode_utf8_lossy;
    const opSpawn = ops.op_vael_exec_spawn;
    const opChildWriteStdin = ops.op_vael_exec_child_write_stdin;
    const opChildCancel = ops.op_vael_exec_child_cancel;
    const opChildBeginCancel = ops.op_vael_exec_child_begin_cancel;
    const opChildEndCancel = ops.op_vael_exec_child_end_cancel;
    const opChildCancelOp = ops.op_vael_exec_child_cancel_op;
    const opCloneBudgeted = ops.op_vael_exec_clone_budgeted_bytes;
    const opChildCloseStdin = ops.op_vael_exec_child_close_stdin;
    const opChildReadStdout = ops.op_vael_exec_child_read_stdout;
    const opChildReadStderr = ops.op_vael_exec_child_read_stderr;
    const opChildKill = ops.op_vael_exec_child_kill;
    const opChildTryWait = ops.op_vael_exec_child_try_wait;
    const opChildWait = ops.op_vael_exec_child_wait;
    const opChildOutput = ops.op_vael_exec_child_output;
    const opChildDispose = ops.op_vael_exec_child_dispose;
    const opWhichSync = ops.op_vael_exec_which_sync;
    const opWhichAsync = ops.op_vael_exec_which_async;
    const opWhichAllSync = ops.op_vael_exec_which_all_sync;
    const opWhichAllAsync = ops.op_vael_exec_which_all_async;
    const opLockSync = ops.op_vael_exec_lock_sync;
    const opLockAsync = ops.op_vael_exec_lock_async;
    const opLockUnlock = ops.op_vael_exec_lock_unlock;
    const opSplitCommandLine = ops.op_vael_exec_split_command_line;
    const opScriptValidate = ops.op_vael_exec_script_validate;
    const opScriptOutputSync = ops.op_vael_exec_script_output_sync;
    const opScriptOutputAsync = ops.op_vael_exec_script_output_async;
    const opScriptBeginCancel = ops.op_vael_exec_script_begin_cancel;
    const opScriptCancel = ops.op_vael_exec_script_cancel;
    const opScriptEndCancel = ops.op_vael_exec_script_end_cancel;
    const opRunnerPreview = ops.op_vael_exec_runner_preview;
    const opRunnerOutputSync = ops.op_vael_exec_runner_output_sync;
    const opRunnerOutputAsync = ops.op_vael_exec_runner_output_async;
    const opRunnerStatusSync = ops.op_vael_exec_runner_status_sync;
    const opRunnerStatusAsync = ops.op_vael_exec_runner_status_async;
    const opRunnerSpawn = ops.op_vael_exec_runner_spawn;
    const opIsProxy = typeof ops.op_vael_exec_is_proxy === "function" ? ops.op_vael_exec_is_proxy : null;

    // Bootstrap-captured primordials only: this factory runs lazily at first
    // `vael:exec` import, after guest code may have poisoned any live global
    // (`Function.prototype.call`, `Map.prototype.get`, …), so nothing here may
    // read a live intrinsic. `deps` is the frozen bootstrap bag.
    const primordials = deps.primordials;
    const intrinsics = deps.intrinsics;
    const makeError = deps.makeError;
    const makeTypeError = deps.makeTypeError;
    const makeRegExp = deps.makeRegExp;
    const makeUint8Array = deps.makeUint8Array;
    const freeze = deps.freeze;
    const defineProperty = deps.defineProperty;
    const getOwnPropertyDescriptor = deps.objectGetOwnPropertyDescriptor;
    const getPrototypeOf = deps.objectGetPrototypeOf;
    const makeMap = primordials.Map;
    const mapGet = primordials.mapGet;
    const mapSet = primordials.mapSet;
    const mapHas = primordials.mapHas;
    const mapDelete = primordials.mapDelete;
    const mapClear = primordials.mapClear;
    const mapForEach = primordials.mapForEach;
    const hasOwn = deps.hasOwn;
    const arrayIsArray = deps.arrayIsArray;
    const mathFloor = primordials.mathFloor;
    const numberIsFinite = primordials.numberIsFinite;
    const reflectApply = primordials.reflectApply;
    const toNativeBoolean = intrinsics.toNativeBoolean;
    const promiseCtor = primordials.Promise;
    const promiseThen = primordials.promiseThen;
    const signalState = typeof deps.signalState === "function" ? deps.signalState : null;
    const signalSubscribe = typeof deps.signalSubscribe === "function" ? deps.signalSubscribe : null;
    const abortSignalCtor = deps.abortSignalCtor;
    const abortSignalAbortedGet = deps.abortSignalAbortedGet;
    const eventTargetAdd = deps.eventTargetAddEventListener;
    const eventTargetRemove = deps.eventTargetRemoveEventListener;
    const registryRegister = deps.registryRegister;
    const registryUnregister = deps.registryUnregister;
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
    const arrayPop = intrinsics.arrayPop;
    const stringSplit = primordials.stringSplit;
    const stringIncludes = primordials.stringIncludes;
    const stringReplace = primordials.stringReplace;
    const stringToLowerCase = primordials.stringToLowerCase;
    const stringToUpperCase = primordials.stringToUpperCase;
    const jsonParse = primordials.jsonParse;

    const CAMEL_BOUNDARY_RE = makeRegExp("([a-z0-9])([A-Z])", "g");
    const NON_ALNUM_RE = makeRegExp("[^a-zA-Z0-9]+", "g");
    const EDGE_UNDERSCORE_RE = makeRegExp("^_+|_+$", "g");

    const typedArrayByteLength = deps.typedArrayByteLength;

    const disposeSymbol = typeof primordials.symbolDispose === "symbol" ? primordials.symbolDispose : null;
    const asyncDisposeSymbol =
        typeof primordials.symbolAsyncDispose === "symbol" ? primordials.symbolAsyncDispose : null;

    const LINE_SPLIT_RE = makeRegExp("\\r?\\n");
    const outputToken = Symbol("vaeljs.exec.Output");
    const childToken = Symbol("vaeljs.exec.ChildProcess");
    const lockToken = Symbol("vaeljs.exec.FileLock");

    function defineOwn(target, key, value, enumerable, writable) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            writable,
            enumerable,
            configurable: true,
        });
    }

    function splitLines(text) {
        if (text.length === 0) return [];
        const lines = stringSplit(text, LINE_SPLIT_RE);
        if (lines.length > 0 && lines[lines.length - 1] === "") {
            arrayPop(lines);
        }
        return lines;
    }

    /**
     * Error thrown by `vael:exec` for process execution, validation, signal,
     * timeout, output limit, or file-locking failures.
     */
    class CommandError extends makeError {
        constructor(code, message, options) {
            super(message === undefined ? "" : message);
            defineOwn(this, "name", "CommandError", false, true);
            defineOwn(this, "code", code === undefined ? "VAEL_EXEC_IO" : code, true, false);
            const hasOpts = options !== undefined && options !== null;
            const timedOut =
                hasOpts && hasOwn(options, "timedOut") && options.timedOut === true;
            defineOwn(this, "timedOut", timedOut, true, false);
            if (hasOpts) {
                if (
                    hasOwn(options, "exitCode") &&
                    options.exitCode !== undefined &&
                    options.exitCode !== null
                ) {
                    defineOwn(this, "exitCode", options.exitCode, true, false);
                }
                if (hasOwn(options, "signal") && options.signal !== undefined) {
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

    /**
     * Error thrown when a target executable cannot be found on `PATH` or at an
     * explicit executable path.
     */
    class NotFoundOnPathError extends makeError {
        constructor(fileName, message) {
            super(message !== undefined ? message : `executable not found: ${fileName}`);
            defineOwn(this, "name", "NotFoundOnPathError", false, true);
            defineOwn(this, "code", "VAEL_EXEC_NOT_FOUND", true, false);
            defineOwn(this, "fileName", fileName, true, false);
        }
    }
    freeze(NotFoundOnPathError.prototype);
    freeze(NotFoundOnPathError);

    function throwExec(outcome) {
        if (outcome.name === "TypeError") {
            throw new makeTypeError(outcome.message);
        }
        if (outcome.name === "NotFoundOnPathError") {
            throw new NotFoundOnPathError(outcome.fileName, outcome.message);
        }
        let output;
        if (outcome.stdout !== undefined || outcome.stderr !== undefined) {
            output = new Output(outputToken, {
                __proto__: null,
                code: outcome.exitCode === undefined ? -1 : outcome.exitCode,
                signal: outcome.signal === undefined ? null : outcome.signal,
                success: false,
                stdout: outcome.stdout === undefined ? new makeUint8Array(0) : outcome.stdout,
                stderr: outcome.stderr === undefined ? new makeUint8Array(0) : outcome.stderr,
                timedOut: false,
                truncated: false,
            }, outcome.fileName);
        }
        throw new CommandError(outcome.code, outcome.message, {
            __proto__: null,
            exitCode: outcome.exitCode,
            signal: outcome.signal,
            fileName: outcome.fileName,
            output,
        });
    }

    function unwrapExec(outcome) {
        if (!outcome.ok) throwExec(outcome);
        return outcome.value;
    }

    function freezeStatus(raw) {
        return freeze({
            __proto__: null,
            code: raw.code,
            signal: raw.signal,
            success: raw.success,
            timedOut: raw.timedOut,
        });
    }

    /**
     * Captured standard output, standard error, and exit metadata from a
     * completed command.
     */
    class Output {
        #code;
        #signal;
        #success;
        #stdout;
        #stderr;
        #stdoutCopy;
        #stderrCopy;
        #timedOut;
        #truncated;
        #fileName;

        constructor(token, raw, fileName) {
            if (token !== outputToken) {
                throw new makeTypeError("Output cannot be constructed directly");
            }
            this.#code = raw.code;
            this.#signal = raw.signal;
            this.#success = raw.success;
            this.#stdout = raw.stdout;
            this.#stderr = raw.stderr;
            this.#timedOut = raw.timedOut;
            this.#truncated = raw.truncated;
            this.#fileName = fileName;
            freeze(this);
        }

        get code() {
            return this.#code;
        }

        get signal() {
            return this.#signal;
        }

        get success() {
            return this.#success;
        }

        get stdout() {
            if (this.#stdoutCopy === undefined) {
                const stdout = this.#stdout === undefined ? new makeUint8Array(0) : this.#stdout;
                this.#stdoutCopy = opCloneBudgeted(stdout);
            }
            return this.#stdoutCopy;
        }

        get stderr() {
            if (this.#stderrCopy === undefined) {
                const stderr = this.#stderr === undefined ? new makeUint8Array(0) : this.#stderr;
                this.#stderrCopy = opCloneBudgeted(stderr);
            }
            return this.#stderrCopy;
        }

        get timedOut() {
            return this.#timedOut;
        }

        get truncated() {
            return this.#truncated;
        }

        /** Decode captured `stdout` as UTF-8 (lossy on invalid sequences). */
        text() {
            if (arguments.length !== 0) {
                throw new makeTypeError("text takes no arguments");
            }
            const stdout = this.#stdout === undefined ? new makeUint8Array(0) : this.#stdout;
            return unwrapExec(opDecodeUtf8Lossy(stdout));
        }

        /** Split decoded `stdout` into lines. */
        lines() {
            if (arguments.length !== 0) {
                throw new makeTypeError("lines takes no arguments");
            }
            return splitLines(this.text());
        }

        /** Parse decoded `stdout` as JSON. */
        json() {
            if (arguments.length !== 0) {
                throw new makeTypeError("json takes no arguments");
            }
            return jsonParse(this.text());
        }

        /** Decode captured `stderr` as UTF-8 (lossy on invalid sequences). */
        errorText() {
            if (arguments.length !== 0) {
                throw new makeTypeError("errorText takes no arguments");
            }
            const stderr = this.#stderr === undefined ? new makeUint8Array(0) : this.#stderr;
            return unwrapExec(opDecodeUtf8Lossy(stderr));
        }

        /** Split decoded `stderr` into lines. */
        errorLines() {
            if (arguments.length !== 0) {
                throw new makeTypeError("errorLines takes no arguments");
            }
            return splitLines(this.errorText());
        }

        /** Parse decoded `stderr` as JSON. */
        errorJson() {
            if (arguments.length !== 0) {
                throw new makeTypeError("errorJson takes no arguments");
            }
            return jsonParse(this.errorText());
        }

        /**
         * Validate the command outcome, throwing `CommandError` on failure.
         *
         * @param {(code: number) => boolean} [predicate]
         * @param {boolean} [failOnStderr=false]
         * @returns {Output} `this`
         */
        validate(predicate, failOnStderr) {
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
            const ok =
                predicate !== undefined && predicate !== null
                    ? toNativeBoolean(predicate(this.#code))
                    : this.#success;
            if (!ok) {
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
                    fileName: this.#fileName,
                });
            }
            if (failOnStderr === true && typedArrayByteLength(this.#stderr) > 0) {
                throw new CommandError("VAEL_EXEC_STDERR", "command produced non-empty stderr", {
                    __proto__: null,
                    exitCode: this.#code,
                    signal: this.#signal,
                    timedOut: this.#timedOut,
                    output: this,
                    fileName: this.#fileName,
                });
            }
            return this;
        }
    }
    freeze(Output.prototype);
    freeze(Output);

    const FinalizationRegistryCtor = deps.FinalizationRegistry;
    const makeWeakMap = primordials.WeakMap;
    const makeWeakSet = primordials.WeakSet;
    const weakSetAdd = primordials.weakSetAdd;
    const weakSetHas = primordials.weakSetHas;
    const childDisposers = new makeWeakMap();
    const childAbortUnbinds = new makeWeakMap();
    const commandBrand = new makeWeakSet();
    const runnerBrand = new makeWeakSet();
    function isCommand(value) {
        return (
            (typeof value === "object" && value !== null) || typeof value === "function"
                ? weakSetHas(commandBrand, value) === true
                : false
        );
    }
    function isRunnerCommand(value) {
        return (
            (typeof value === "object" && value !== null) || typeof value === "function"
                ? weakSetHas(runnerBrand, value) === true
                : false
        );
    }
    const weakMapDelete = primordials.weakMapDelete;
    const childFinalizers = new FinalizationRegistryCtor((id) => {
        opChildDispose(id);
    });
    const weakMapSet = primordials.weakMapSet;
    const weakMapGet = primordials.weakMapGet;

    function disposedChildError(fileName) {
        return new CommandError("VAEL_EXEC_INVALID_ARGUMENT", "child process handle is disposed", {
            __proto__: null,
            fileName,
        });
    }

    function abortedError(fileName) {
        return new CommandError("VAEL_EXEC_ABORTED", "exec operation aborted", {
            __proto__: null,
            fileName,
        });
    }

    /**
     * Brand-checks `signal` as a genuine `AbortSignal` using only
     * bootstrap-captured state — the private `abortSignalSlot` hook when
     * installed, else the captured `AbortSignal` ctor's `aborted` getter
     * applied via the captured `Reflect.apply`. A guest-shadowed
     * `addEventListener`/`aborted` own property can never satisfy (or
     * defeat) this check.
     */
    function assertAbortSignal(signal) {
        if (signalState) {
            const state = signalState(signal);
            if (!state || typeof state !== "object") {
                throw new makeTypeError("signal must be an AbortSignal");
            }
            return;
        }
        if (abortSignalCtor && abortSignalAbortedGet) {
            try {
                reflectApply(abortSignalAbortedGet, signal, []);
                return;
            } catch {
                throw new makeTypeError("signal must be an AbortSignal");
            }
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
        if (abortSignalAbortedGet) {
            try {
                return reflectApply(abortSignalAbortedGet, signal, []) === true;
            } catch {
                return false;
            }
        }
        return signal !== null && typeof signal === "object" && signal.aborted === true;
    }

    function isNativeProxy(value) {
        return opIsProxy !== null &&
            value !== null &&
            (typeof value === "object" || typeof value === "function")
            ? opIsProxy(value) === true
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
        if (eventTargetAdd) {
            reflectApply(eventTargetAdd, signal, ["abort", listener, { __proto__: null, once: true }]);
            return function () {
                if (eventTargetRemove) {
                    reflectApply(eventTargetRemove, signal, ["abort", listener]);
                }
            };
        }
        return function () {};
    }

    /**
     * Races `promise` against `signal`: on abort it invokes `onAbort`
     * (flipping the Rust-side cooperative cancel flag) and rejects promptly
     * with `VAEL_EXEC_ABORTED` instead of waiting for the bounded worker.
     */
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

    /**
     * Returns the own descriptor for `key`, or `undefined` when absent.
     * Accessor properties are rejected: reading through a getter would
     * let a stateful getter present one value to validation and a
     * different value to use (TOCTOU).
     */
    function ownDataDescriptor(options, key, label) {
        const desc = getOwnPropertyDescriptor(options, key);
        if (desc === undefined) return undefined;
        if (!hasOwn(desc, "value")) {
            throw new makeTypeError(`${label} options must use own data properties`);
        }
        return desc;
    }

    function parseIoOptions(options, label) {
        if (options === undefined) {
            return { __proto__: null, signal: undefined, timeoutMs: 0 };
        }
        if (
            typeof options !== "object" ||
            options === null ||
            arrayIsArray(options) ||
            isNativeProxy(options)
        ) {
            throw new makeTypeError(`${label} options must be a plain object`);
        }
        let signal;
        let timeoutMs = 0;
        const signalDesc = ownDataDescriptor(options, "signal", label);
        if (signalDesc !== undefined) {
            const signalValue = signalDesc.value;
            if (signalValue !== undefined && signalValue !== null) {
                assertAbortSignal(signalValue);
                signal = signalValue;
            }
        }
        let rawTimeout;
        const timeoutMsDesc = ownDataDescriptor(options, "timeoutMs", label);
        if (timeoutMsDesc !== undefined && timeoutMsDesc.value !== undefined) {
            rawTimeout = timeoutMsDesc.value;
        } else {
            const timeoutDesc = ownDataDescriptor(options, "timeout", label);
            rawTimeout = timeoutDesc !== undefined ? timeoutDesc.value : undefined;
        }
        if (rawTimeout !== undefined) {
            if (typeof rawTimeout !== "number" || !numberIsFinite(rawTimeout) || rawTimeout <= 0) {
                throw new makeTypeError("timeoutMs must be a positive number");
            }
            const clamped = rawTimeout < 1 ? 1 : mathFloor(rawTimeout);
            timeoutMs = clamped > 0x7fffffff ? 0x7fffffff : clamped;
        }
        return { __proto__: null, signal, timeoutMs };
    }

    function bindAbort(signal, onAbort) {
        if (signal === undefined) return function () {};
        if (signalAborted(signal)) {
            onAbort();
            return function () {};
        }
        const listener = function () {
            onAbort();
        };
        const unsubscribe = addSignalListener(signal, listener);
        return function () {
            try {
                unsubscribe();
            } catch {
                // A throwing unsubscribe must not skip slot release.
            }
        };
    }

    function clearCommandAbort(child) {
        const unbind = weakMapGet(childAbortUnbinds, child);
        if (typeof unbind === "function") {
            weakMapDelete(childAbortUnbinds, child);
            unbind();
        }
    }

    async function withCancelSlot(id, signal, onAbort, body) {
        let opId = 0;
        let unbind = function () {};
        try {
            const begun = opChildBeginCancel(id);
            opId = begun && begun.ok ? begun.id : 0;
            unbind = bindAbort(signal, function () {
                onAbort(opId);
            });
            return await body(opId);
        } finally {
            if (opId) opChildEndCancel(id, opId);
            try {
                unbind();
            } catch {
                // A throwing unsubscribe must not skip the slot release above.
            }
        }
    }

    /**
     * Managed spawned child process with streaming stdin/stdout/stderr, signal
     * delivery, waiting, and deterministic `[Symbol.asyncDispose]()` cleanup.
     */
    class ChildProcess {
        #id;
        #pid;
        #fileName;
        #disposed = false;

        constructor(token, id, pid, fileName) {
            if (token !== childToken) {
                throw new makeTypeError(
                    "ChildProcess cannot be constructed directly; use spawn()",
                );
            }
            this.#id = id;
            this.#pid = pid;
            this.#fileName = fileName;
            registryRegister(childFinalizers, this, id, this);
            weakMapSet(childDisposers, this, async () => {
                if (this.#disposed) return;
                this.#disposed = true;
                registryUnregister(childFinalizers, this);
                const res = await opChildDispose(this.#id);
                try {
                    clearCommandAbort(this);
                } catch {
                    // Native disposal already ran. A throwing unbind must not skip it.
                }
                if (!res.ok) throwExec(res);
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
            const io = parseIoOptions(options, "writeStdin");
            if (io.signal && signalAborted(io.signal)) throw abortedError(this.#fileName);
            const childId = this.#id;
            await withCancelSlot(childId, io.signal, (opId) => {
                opChildCancelOp(childId, opId);
            }, async (opId) => {
                const res = await opChildWriteStdin(childId, data, io.timeoutMs, opId);
                if (!res.ok) throwExec(res);
            });
        }

        closeStdin() {
            if (arguments.length !== 0) {
                throw new makeTypeError("closeStdin takes no arguments");
            }
            if (this.#disposed) return;
            const res = opChildCloseStdin(this.#id);
            if (!res.ok) throwExec(res);
        }

        async readStdout(maxBytes, options) {
            if (arguments.length > 2) {
                throw new makeTypeError("readStdout takes zero, one, or two arguments");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const io = parseIoOptions(
                typeof maxBytes === "object" && maxBytes !== null ? maxBytes : options,
                "readStdout",
            );
            const limit = typeof maxBytes === "number" || maxBytes === undefined ? maxBytes : undefined;
            if (io.signal && signalAborted(io.signal)) throw abortedError(this.#fileName);
            const childId = this.#id;
            return await withCancelSlot(childId, io.signal, (opId) => {
                opChildCancelOp(childId, opId);
            }, async (opId) => {
                return unwrapExec(await opChildReadStdout(childId, limit, io.timeoutMs, opId));
            });
        }

        async readStderr(maxBytes, options) {
            if (arguments.length > 2) {
                throw new makeTypeError("readStderr takes zero, one, or two arguments");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const io = parseIoOptions(
                typeof maxBytes === "object" && maxBytes !== null ? maxBytes : options,
                "readStderr",
            );
            const limit = typeof maxBytes === "number" || maxBytes === undefined ? maxBytes : undefined;
            if (io.signal && signalAborted(io.signal)) throw abortedError(this.#fileName);
            const childId = this.#id;
            return await withCancelSlot(childId, io.signal, (opId) => {
                opChildCancelOp(childId, opId);
            }, async (opId) => {
                return unwrapExec(await opChildReadStderr(childId, limit, io.timeoutMs, opId));
            });
        }

        kill(signal) {
            if (arguments.length > 1) {
                throw new makeTypeError("kill takes zero or one argument");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const res = opChildKill(this.#id, signal);
            if (!res.ok) throwExec(res);
        }

        tryWait() {
            if (arguments.length !== 0) {
                throw new makeTypeError("tryWait takes no arguments");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const status = unwrapExec(opChildTryWait(this.#id));
            if (status !== null) clearCommandAbort(this);
            return status === null ? null : freezeStatus(status);
        }

        async wait(options) {
            if (arguments.length > 1) {
                throw new makeTypeError("wait takes zero or one argument");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const io = parseIoOptions(options, "wait");
            if (io.signal && signalAborted(io.signal)) throw abortedError(this.#fileName);
            const childId = this.#id;
            const status = await withCancelSlot(childId, io.signal, (opId) => {
                opChildCancelOp(childId, opId);
                opChildKill(childId, "SIGKILL");
            }, async (opId) => {
                return freezeStatus(unwrapExec(await opChildWait(childId, io.timeoutMs, opId)));
            });
            clearCommandAbort(this);
            return status;
        }

        async waitWithOutput(options) {
            if (arguments.length > 1) {
                throw new makeTypeError("waitWithOutput takes zero or one argument");
            }
            if (this.#disposed) throw disposedChildError(this.#fileName);
            const io = parseIoOptions(options, "waitWithOutput");
            if (io.signal && signalAborted(io.signal)) throw abortedError(this.#fileName);
            const childId = this.#id;
            const fileName = this.#fileName;
            const output = await withCancelSlot(childId, io.signal, (opId) => {
                opChildCancelOp(childId, opId);
            }, async (opId) => {
                const nativeOpts = { __proto__: null };
                if (options) {
                    const maxDesc = ownDataDescriptor(options, "maxOutputBytes", "waitWithOutput");
                    if (maxDesc !== undefined) nativeOpts.maxOutputBytes = maxDesc.value;
                }
                if (io.timeoutMs > 0) nativeOpts.timeoutMs = io.timeoutMs;
                try {
                    const raw = unwrapExec(await opChildOutput(childId, nativeOpts, opId));
                    return new Output(outputToken, raw, fileName);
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

    if (asyncDisposeSymbol !== null) {
        defineProperty(ChildProcess.prototype, asyncDisposeSymbol, {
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

    /**
     * Active OS advisory file lock guard with deterministic `unlock()`,
     * `[Symbol.dispose]()`, and `[Symbol.asyncDispose]()` cleanup.
     */
    class FileLock {
        #id;
        #path;
        #mode;
        #locked = true;

        constructor(token, id, path, mode) {
            if (token !== lockToken) {
                throw new makeTypeError(
                    "FileLock cannot be constructed directly; use lockFile() or lockFileSync()",
                );
            }
            this.#id = id;
            this.#path = path;
            this.#mode = mode;
            freeze(this);
        }

        get path() {
            return this.#path;
        }

        get mode() {
            return this.#mode;
        }

        get locked() {
            return this.#locked;
        }

        unlock() {
            if (arguments.length !== 0) {
                throw new makeTypeError("unlock takes no arguments");
            }
            if (!this.#locked) return;
            this.#locked = false;
            const res = opLockUnlock(this.#id);
            if (!res.ok) throwExec(res);
        }
    }

    if (disposeSymbol !== null) {
        defineProperty(FileLock.prototype, disposeSymbol, {
            __proto__: null,
            value: function () {
                this.unlock();
            },
            enumerable: false,
            writable: false,
            configurable: false,
        });
    }
    if (asyncDisposeSymbol !== null) {
        defineProperty(FileLock.prototype, asyncDisposeSymbol, {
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

    const globalLoggers = new makeMap();

    function createLogSubscription(registry, handler) {
        if (typeof handler !== "function") {
            throw new makeTypeError("log handler must be a function");
        }
        const token = { __proto__: null };
        const entry = { __proto__: null, handler, active: true };
        mapSet(registry, token, entry);
        const dispose = () => {
            if (entry.active) {
                entry.active = false;
                mapDelete(registry, token);
            }
        };
        const sub = { __proto__: null };
        defineProperty(sub, "active", {
            __proto__: null,
            get: () => entry.active,
            enumerable: true,
            configurable: true,
        });
        defineOwn(sub, "dispose", dispose, true, false);
        if (disposeSymbol !== null) {
            defineOwn(sub, disposeSymbol, dispose, false, false);
        }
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

    /**
     * Register a global command execution log/audit handler.
     *
     * @param {(file: string, args: readonly string[], event: CommandLogEvent) => void} handler
     * @returns {CommandLogSubscription}
     */
    function addLogger(handler) {
        if (arguments.length !== 1) {
            throw new makeTypeError("addLogger takes exactly one argument");
        }
        return createLogSubscription(globalLoggers, handler);
    }

    /**
     * Remove all global command execution log handlers and mark their
     * subscriptions inactive.
     */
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

    /**
     * Registry for resolving and caching platform executable paths.
     */
    class PathFinder {
        #map = new makeMap();

        set(name, options) {
            if (arguments.length !== 2) {
                throw new makeTypeError("PathFinder.set takes exactly two arguments");
            }
            validatePathFinderKey(name);
            const parsed = unwrapExec(opParsePathFinderOptions(options));
            const stored = { __proto__: null, name: parsed.name };
            if (parsed.executable !== undefined) stored.executable = parsed.executable;
            if (parsed.envVariable !== undefined) stored.envVariable = parsed.envVariable;
            if (parsed.cached !== undefined) {
                if (opIsExecutableFile(parsed.cached) !== true) {
                    throw new makeTypeError("PathFinder cached path must be an executable file");
                }
                stored.cached = parsed.cached;
            }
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
                record = { __proto__: null, name };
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
                const rawEnv = opEnvVar(record.envVariable);
                if (rawEnv !== null && rawEnv !== undefined && rawEnv.length > 0) {
                    const expanded = opExpandEnvPath(rawEnv);
                    if (expanded !== null && expanded !== undefined && expanded.length > 0) {
                        if (
                            record.noCache !== true &&
                            record.cached === expanded &&
                            opIsExecutableFile(expanded)
                        ) {
                            return expanded;
                        }
                        if (opIsExecutableFile(expanded)) {
                            return this.#remember(record, expanded, preview);
                        }
                    }
                }
            }
            if (
                record.executable !== undefined &&
                record.executable.length > 0 &&
                hasPathSeparator(record.executable) &&
                opIsExecutableFile(record.executable)
            ) {
                return this.#remember(record, record.executable, preview);
            }
            if (record.noCache !== true && record.cached !== undefined && record.cached.length > 0) {
                if (opIsExecutableFile(record.cached) === true) {
                    return record.cached;
                }
                record.cached = undefined;
            }
            return undefined;
        }

        #resolveFallback(record, preview) {
            const os = opPlatform();
            const lists = [];
            if (os === "windows") {
                if (record.windows !== undefined) pushOwn(lists, record.windows);
            } else if (os === "darwin") {
                if (record.darwin !== undefined) pushOwn(lists, record.darwin);
                if (record.linux !== undefined) pushOwn(lists, record.linux);
            } else {
                if (record.linux !== undefined) pushOwn(lists, record.linux);
            }
            for (let li = 0; li < lists.length; li += 1) {
                const candidates = lists[li];
                for (let ci = 0; ci < candidates.length; ci += 1) {
                    const expanded = opExpandEnvPath(candidates[ci]);
                    if (
                        expanded !== null &&
                        expanded !== undefined &&
                        expanded.length > 0 &&
                        opIsExecutableFile(expanded)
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
            const onPath = await whichFn(target);
            if (onPath !== null && onPath !== undefined) {
                return this.#remember(record, onPath, preview);
            }
            return this.#resolveFallback(record, preview);
        }
    }
    freeze(PathFinder.prototype);
    freeze(PathFinder);

    const pathFinder = freeze(new PathFinder());

    /**
     * Argv-only command builder that never invokes a shell.
     */
    class Command {
        #program;
        #args = [];
        #cwd;
        #clearEnv = false;
        #envOps = [];
        #stdin;
        #stdout;
        #stderr;
        #timeoutMs;
        #killSignal;
        #killGraceMs;
        #maxOutputBytes;
        #signal;
        #logHandler = null;
        #loggers = new makeMap();

        constructor(programOrArgv, argsOrOptions, maybeOptions) {
            if (arguments.length < 1 || arguments.length > 3) {
                throw new makeTypeError("Command takes one to three arguments");
            }
            let program;
            let initialArgs;
            let options;

            if (arrayIsArray(programOrArgv)) {
                if (arguments.length > 2) {
                    throw new makeTypeError(
                        "Command(argv, options?) takes at most two arguments",
                    );
                }
                const validatedArgv = unwrapExec(opValidateArgs(programOrArgv));
                if (validatedArgv.length === 0) {
                    throw new CommandError(
                        "VAEL_EXEC_INVALID_ARGUMENT",
                        "program name must not be empty",
                    );
                }
                program = unwrapExec(opValidateProgram(validatedArgv[0]));
                initialArgs = [];
                for (let i = 1; i < validatedArgv.length; i += 1) {
                    defineOwn(initialArgs, i - 1, validatedArgv[i], true, true);
                }
                options = argsOrOptions;
            } else {
                program = unwrapExec(opValidateProgram(programOrArgv));
                if (argsOrOptions === undefined) {
                    // Single-string form with no explicit args: split quote-aware
                    // (zero shell evaluation) into [program, ...initialArgs].
                    const tokens = unwrapExec(opSplitCommandLine(programOrArgv));
                    program = tokens[0];
                    initialArgs = [];
                    for (let i = 1; i < tokens.length; i += 1) {
                        defineOwn(initialArgs, i - 1, tokens[i], true, true);
                    }
                    options = maybeOptions;
                } else if (arrayIsArray(argsOrOptions)) {
                    // Explicit args array: literal argv, no splitting.
                    initialArgs = unwrapExec(opValidateArgs(argsOrOptions));
                    options = maybeOptions;
                } else if (arguments.length === 2) {
                    if (typeof argsOrOptions === "object" && argsOrOptions !== null) {
                        const tokens = unwrapExec(opSplitCommandLine(programOrArgv));
                        program = tokens[0];
                        initialArgs = [];
                        for (let i = 1; i < tokens.length; i += 1) {
                            defineOwn(initialArgs, i - 1, tokens[i], true, true);
                        }
                    } else {
                        initialArgs = [];
                    }
                    options = argsOrOptions;
                } else {
                    throw new makeTypeError("args must be an array of strings");
                }
            }

            const parsedOpts = unwrapExec(opParseCommandOptions(options));
            if (parsedOpts.shellArgs !== undefined || parsedOpts.inheritStdio !== undefined) {
                throw new makeTypeError("unknown command option");
            }
            if (
                options !== undefined &&
                options !== null &&
                typeof options === "object" &&
                hasOwn(options, "signal") &&
                options.signal !== undefined &&
                options.signal !== null
            ) {
                assertAbortSignal(options.signal);
                this.#signal = options.signal;
            }
            this.#program = program;
            for (let i = 0; i < initialArgs.length; i += 1) {
                defineOwn(this.#args, this.#args.length, initialArgs[i], true, true);
            }
            if (parsedOpts.args !== undefined) {
                for (let i = 0; i < parsedOpts.args.length; i += 1) {
                    defineOwn(this.#args, this.#args.length, parsedOpts.args[i], true, true);
                }
            }
            if (parsedOpts.cwd !== undefined) this.#cwd = parsedOpts.cwd;
            if (parsedOpts.clearEnv === true) this.#clearEnv = true;
            if (parsedOpts.env !== undefined) {
                for (let i = 0; i < parsedOpts.env.length; i += 1) {
                    const pair = parsedOpts.env[i];
                    if (pair[1] === null) {
                        pushOwn(this.#envOps, ["remove", pair[0]]);
                    } else {
                        pushOwn(this.#envOps, ["set", pair[0], pair[1]]);
                    }
                }
            }
            if (parsedOpts.envRemove !== undefined) {
                for (let i = 0; i < parsedOpts.envRemove.length; i += 1) {
                    pushOwn(this.#envOps, ["remove", parsedOpts.envRemove[i]]);
                }
            }
            if (parsedOpts.stdin !== undefined) this.#stdin = parsedOpts.stdin;
            if (parsedOpts.stdout !== undefined) this.#stdout = parsedOpts.stdout;
            if (parsedOpts.stderr !== undefined) this.#stderr = parsedOpts.stderr;
            if (parsedOpts.timeoutMs !== undefined) this.#timeoutMs = parsedOpts.timeoutMs;
            if (parsedOpts.killSignal !== undefined) this.#killSignal = parsedOpts.killSignal;
            if (parsedOpts.killGraceMs !== undefined) this.#killGraceMs = parsedOpts.killGraceMs;
            if (parsedOpts.maxOutputBytes !== undefined) {
                this.#maxOutputBytes = parsedOpts.maxOutputBytes;
            }
            if (parsedOpts.hasLog === true) {
                this.#logHandler = options.log;
            }
            weakSetAdd(commandBrand, this);
        }

        #specObject(programOverride) {
            const spec = {
                __proto__: null,
                program: programOverride !== undefined ? programOverride : this.#program,
                args: copyIndexed(this.#args),
                clearEnv: this.#clearEnv,
                envOps: copyIndexed(this.#envOps),
            };
            if (this.#cwd !== undefined) spec.cwd = this.#cwd;
            if (this.#stdin !== undefined) spec.stdin = this.#stdin;
            if (this.#stdout !== undefined) spec.stdout = this.#stdout;
            if (this.#stderr !== undefined) spec.stderr = this.#stderr;
            if (this.#timeoutMs !== undefined) spec.timeoutMs = this.#timeoutMs;
            if (this.#killSignal !== undefined) spec.killSignal = this.#killSignal;
            if (this.#killGraceMs !== undefined) spec.killGraceMs = this.#killGraceMs;
            if (this.#maxOutputBytes !== undefined) spec.maxOutputBytes = this.#maxOutputBytes;
            return spec;
        }

        #runLogHooks(resolvedFile, mode) {
            const handlers = [];
            appendActiveHandlers(globalLoggers, handlers);
            if (this.#logHandler !== null) {
                pushOwn(handlers, this.#logHandler);
            }
            appendActiveHandlers(this.#loggers, handlers);
            if (handlers.length === 0) return;

            const loggedArgs = freeze(copyIndexed(this.#args));
            const event = {
                __proto__: null,
                file: resolvedFile,
                args: loggedArgs,
                mode,
            };
            if (this.#cwd !== undefined) {
                event.cwd = this.#cwd;
            }
            freeze(event);
            for (let i = 0; i < handlers.length; i += 1) {
                handlers[i](resolvedFile, loggedArgs, event);
            }
        }

        #skipPathFinder() {
            if (this.#clearEnv) return true;
            for (let i = 0; i < this.#envOps.length; i += 1) {
                const op = this.#envOps[i];
                if (op && (op[0] === "set" || op[0] === "remove")) {
                    const key = typeof op[1] === "string" ? op[1] : "";
                    if (key === "PATH" || stringToUpperCase(key) === "PATH") return true;
                }
            }
            return false;
        }

        #resolveAliasSync(preview) {
            if (this.#skipPathFinder() || pathFinder.find(this.#program) === undefined) {
                return this.#program;
            }
            const found = pathFinder.findExeSync(this.#program, preview);
            if (this.#skipPathFinder()) return this.#program;
            if (found === undefined) {
                throw new NotFoundOnPathError(this.#program);
            }
            return found;
        }

        async #resolveAliasAsync(preview) {
            if (this.#skipPathFinder() || pathFinder.find(this.#program) === undefined) {
                return this.#program;
            }
            const found = await pathFinder.findExe(this.#program, preview);
            if (this.#skipPathFinder()) return this.#program;
            if (found === undefined) {
                throw new NotFoundOnPathError(this.#program);
            }
            return found;
        }

        #prepareSync(mode) {
            this.#runLogHooks(this.#resolveAliasSync(true), mode);
            return this.#specObject(this.#resolveAliasSync(false));
        }

        async #prepareAsync(mode) {
            const preview = await this.#resolveAliasAsync(true);
            this.#runLogHooks(preview, mode);
            return this.#specObject(await this.#resolveAliasAsync(false));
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
            if (arguments.length !== 1) {
                throw new makeTypeError("arg takes exactly one argument");
            }
            const res = opValidateArg(v);
            if (!res.ok) throwExec(res);
            pushOwn(this.#args, v);
            return this;
        }

        args(vs) {
            if (arguments.length !== 1) {
                throw new makeTypeError("args takes exactly one argument");
            }
            const validated = unwrapExec(opValidateArgs(vs));
            for (let i = 0; i < validated.length; i += 1) {
                pushOwn(this.#args, validated[i]);
            }
            return this;
        }

        cwd(dir) {
            if (arguments.length !== 1) {
                throw new makeTypeError("cwd takes exactly one argument");
            }
            const res = opValidateCwd(dir);
            if (!res.ok) throwExec(res);
            this.#cwd = dir;
            return this;
        }

        env(k, v) {
            if (arguments.length !== 2) {
                throw new makeTypeError("env takes exactly two arguments");
            }
            const res = opValidateEnvEntry(k, v);
            if (!res.ok) throwExec(res);
            pushOwn(this.#envOps, ["set", k, v]);
            return this;
        }

        envs(obj) {
            if (arguments.length !== 1) {
                throw new makeTypeError("envs takes exactly one argument");
            }
            const pairs = unwrapExec(opValidateEnvs(obj));
            for (let i = 0; i < pairs.length; i += 1) {
                if (pairs[i][1] === null) {
                    pushOwn(this.#envOps, ["remove", pairs[i][0]]);
                } else {
                    pushOwn(this.#envOps, ["set", pairs[i][0], pairs[i][1]]);
                }
            }
            return this;
        }

        envRemove(k) {
            if (arguments.length !== 1) {
                throw new makeTypeError("envRemove takes exactly one argument");
            }
            const res = opValidateEnvRemove(k);
            if (!res.ok) throwExec(res);
            pushOwn(this.#envOps, ["remove", k]);
            return this;
        }

        envClear() {
            if (arguments.length !== 0) {
                throw new makeTypeError("envClear takes no arguments");
            }
            this.#clearEnv = true;
            this.#envOps = [];
            return this;
        }

        stdin(modeOrData) {
            if (arguments.length !== 1) {
                throw new makeTypeError("stdin takes exactly one argument");
            }
            this.#stdin = unwrapExec(opValidateStdin(modeOrData));
            return this;
        }

        stdout(mode) {
            if (arguments.length !== 1) {
                throw new makeTypeError("stdout takes exactly one argument");
            }
            this.#stdout = unwrapExec(opValidateStdio(mode));
            return this;
        }

        stderr(mode) {
            if (arguments.length !== 1) {
                throw new makeTypeError("stderr takes exactly one argument");
            }
            this.#stderr = unwrapExec(opValidateStdio(mode));
            return this;
        }

        timeout(ms) {
            if (arguments.length !== 1) {
                throw new makeTypeError("timeout takes exactly one argument");
            }
            this.#timeoutMs = unwrapExec(opValidateTimeout(ms));
            return this;
        }

        maxOutputBytes(n) {
            if (arguments.length !== 1) {
                throw new makeTypeError("maxOutputBytes takes exactly one argument");
            }
            this.#maxOutputBytes = unwrapExec(opValidateMaxOutput(n));
            return this;
        }

        killSignal(sig) {
            if (arguments.length !== 1) {
                throw new makeTypeError("killSignal takes exactly one argument");
            }
            this.#killSignal = unwrapExec(opValidateSignal(sig));
            return this;
        }

        killGrace(ms) {
            if (arguments.length !== 1) {
                throw new makeTypeError("killGrace takes exactly one argument");
            }
            this.#killGraceMs = unwrapExec(opValidateKillGrace(ms));
            return this;
        }

        toArgs() {
            if (arguments.length !== 0) {
                throw new makeTypeError("toArgs takes no arguments");
            }
            const out = [];
            defineOwn(out, 0, this.#program, true, true);
            for (let i = 0; i < this.#args.length; i += 1) {
                defineOwn(out, i + 1, this.#args[i], true, true);
            }
            return out;
        }

        outputSync() {
            if (arguments.length !== 0) {
                throw new makeTypeError("outputSync takes no arguments");
            }
            const spec = this.#prepareSync("execSync");
            const raw = unwrapExec(opOutputSync(spec));
            return new Output(outputToken, raw, spec.program);
        }

        execSync() {
            if (arguments.length !== 0) {
                throw new makeTypeError("execSync takes no arguments");
            }
            return this.outputSync();
        }

        statusSync() {
            if (arguments.length !== 0) {
                throw new makeTypeError("statusSync takes no arguments");
            }
            const spec = this.#prepareSync("runSync");
            return freezeStatus(unwrapExec(opStatusSync(spec)));
        }

        runSync() {
            if (arguments.length !== 0) {
                throw new makeTypeError("runSync takes no arguments");
            }
            return this.statusSync();
        }

        async output() {
            if (arguments.length !== 0) {
                throw new makeTypeError("output takes no arguments");
            }
            if (this.#signal !== undefined) {
                if (signalAborted(this.#signal)) throw abortedError(this.#program);
                const child = this.spawn();
                try {
                    return await child.waitWithOutput({ signal: this.#signal });
                } finally {
                    const dispose = weakMapGet(childDisposers, child);
                    if (typeof dispose === "function") await dispose();
                }
            }
            const spec = await this.#prepareAsync("exec");
            const raw = unwrapExec(await opOutputAsync(spec));
            return new Output(outputToken, raw, spec.program);
        }

        async exec() {
            if (arguments.length !== 0) {
                throw new makeTypeError("exec takes no arguments");
            }
            return await this.output();
        }

        async status() {
            if (arguments.length !== 0) {
                throw new makeTypeError("status takes no arguments");
            }
            if (this.#signal !== undefined) {
                if (signalAborted(this.#signal)) throw abortedError(this.#program);
                const child = this.#spawnPrepared(true);
                try {
                    return await child.wait({ signal: this.#signal });
                } finally {
                    const dispose = weakMapGet(childDisposers, child);
                    if (typeof dispose === "function") await dispose();
                }
            }
            const spec = await this.#prepareAsync("run");
            return freezeStatus(unwrapExec(await opStatusAsync(spec)));
        }

        async run() {
            if (arguments.length !== 0) {
                throw new makeTypeError("run takes no arguments");
            }
            return await this.status();
        }

        #spawnPrepared(inheritStdio) {
            if (this.#signal !== undefined && signalAborted(this.#signal)) {
                throw abortedError(this.#program);
            }
            const spec = this.#prepareSync("spawn");
            if (inheritStdio === true) {
                if (spec.stdin === undefined) spec.stdin = "inherit";
                if (spec.stdout === undefined) spec.stdout = "inherit";
                if (spec.stderr === undefined) spec.stderr = "inherit";
            }
            const res = opSpawn(spec);
            if (!res.ok) throwExec(res);
            const child = new ChildProcess(childToken, res.id, res.pid, spec.program);
            if (this.#signal !== undefined) {
                const childId = res.id;
                const unbind = bindAbort(this.#signal, () => {
                    opChildCancel(childId);
                    opChildKill(childId, "SIGKILL");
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

    function cmd(programOrArgv, argsOrOptions, maybeOptions) {
        if (arguments.length === 1) return new Command(programOrArgv);
        if (arguments.length === 2) return new Command(programOrArgv, argsOrOptions);
        return new Command(programOrArgv, argsOrOptions, maybeOptions);
    }

    async function exec(programOrArgv, argsOrOptions, maybeOptions) {
        if (arguments.length === 1 && isCommand(programOrArgv)) {
            return await programOrArgv.output();
        }
        if (arguments.length === 1) return await new Command(programOrArgv).output();
        if (arguments.length === 2) {
            return await new Command(programOrArgv, argsOrOptions).output();
        }
        return await new Command(programOrArgv, argsOrOptions, maybeOptions).output();
    }

    function execSync(programOrArgv, argsOrOptions, maybeOptions) {
        if (arguments.length === 1 && isCommand(programOrArgv)) {
            return programOrArgv.outputSync();
        }
        if (arguments.length === 1) return new Command(programOrArgv).outputSync();
        if (arguments.length === 2) {
            return new Command(programOrArgv, argsOrOptions).outputSync();
        }
        return new Command(programOrArgv, argsOrOptions, maybeOptions).outputSync();
    }

    async function run(programOrArgv, argsOrOptions, maybeOptions) {
        if (arguments.length === 1 && isCommand(programOrArgv)) {
            return await programOrArgv.status();
        }
        if (arguments.length === 1) return await new Command(programOrArgv).status();
        if (arguments.length === 2) {
            return await new Command(programOrArgv, argsOrOptions).status();
        }
        return await new Command(programOrArgv, argsOrOptions, maybeOptions).status();
    }

    function runSync(programOrArgv, argsOrOptions, maybeOptions) {
        if (arguments.length === 1 && isCommand(programOrArgv)) {
            return programOrArgv.statusSync();
        }
        if (arguments.length === 1) return new Command(programOrArgv).statusSync();
        if (arguments.length === 2) {
            return new Command(programOrArgv, argsOrOptions).statusSync();
        }
        return new Command(programOrArgv, argsOrOptions, maybeOptions).statusSync();
    }

    function spawnFn(programOrArgv, argsOrOptions, maybeOptions) {
        if (arguments.length === 1 && isCommand(programOrArgv)) {
            return programOrArgv.spawn();
        }
        if (arguments.length === 1) return new Command(programOrArgv).spawn();
        if (arguments.length === 2) {
            return new Command(programOrArgv, argsOrOptions).spawn();
        }
        return new Command(programOrArgv, argsOrOptions, maybeOptions).spawn();
    }

    async function whichFn(name, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("which takes one or two arguments");
        }
        return unwrapExec(await opWhichAsync(name, options));
    }

    function whichSync(name, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("whichSync takes one or two arguments");
        }
        return unwrapExec(opWhichSync(name, options));
    }

    async function whichAllFn(name, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("whichAll takes one or two arguments");
        }
        return unwrapExec(await opWhichAllAsync(name, options));
    }

    function whichAllSync(name, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("whichAllSync takes one or two arguments");
        }
        return unwrapExec(opWhichAllSync(name, options));
    }

    async function lockFile(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("lockFile takes one or two arguments");
        }
        const res = await opLockAsync(path, options);
        if (!res.ok) throwExec(res);
        return new FileLock(lockToken, res.id, path, res.mode);
    }

    function lockFileSync(path, options) {
        if (arguments.length < 1 || arguments.length > 2) {
            throw new makeTypeError("lockFileSync takes one or two arguments");
        }
        const res = opLockSync(path, options);
        if (!res.ok) throwExec(res);
        return new FileLock(lockToken, res.id, path, res.mode);
    }


    /** Split a single command-line string into argv tokens (zero shell evaluation). */
    function splitArgs(commandLine) {
        if (arguments.length !== 1) {
            throw new makeTypeError("splitArgs takes exactly one argument");
        }
        const tokens = unwrapExec(opSplitCommandLine(commandLine));
        return copyIndexed(tokens);
    }

    const scriptToken = Symbol("vaeljs.exec.ScriptOutput");
    const runnerToken = Symbol("vaeljs.exec.RunnerCommand");

    /**
     * Captured output of a `vael:exec/script` execution.
     */
    class ScriptOutput {
        #code;
        #stdout;
        #stderr;
        #stdoutCopy;
        #stderrCopy;
        #stdoutTruncated;
        #stderrTruncated;
        #timedOut;
        #env;

        constructor(token, raw) {
            if (token !== scriptToken) {
                throw new makeTypeError("ScriptOutput cannot be constructed directly");
            }
            this.#code = raw.code;
            this.#stdout = raw.stdout === undefined ? new makeUint8Array(0) : raw.stdout;
            this.#stderr = raw.stderr === undefined ? new makeUint8Array(0) : raw.stderr;
            this.#stdoutTruncated = raw.stdoutTruncated === true;
            this.#stderrTruncated = raw.stderrTruncated === true;
            this.#timedOut = raw.timedOut === true;
            const env = { __proto__: null };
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
            if (this.#stdoutCopy === undefined) {
                this.#stdoutCopy = opCloneBudgeted ? opCloneBudgeted(this.#stdout) : this.#stdout;
            }
            return this.#stdoutCopy;
        }

        get stderr() {
            if (this.#stderrCopy === undefined) {
                this.#stderrCopy = opCloneBudgeted ? opCloneBudgeted(this.#stderr) : this.#stderr;
            }
            return this.#stderrCopy;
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
            if (arguments.length !== 0) {
                throw new makeTypeError("isOk takes no arguments");
            }
            return this.#code === 0 && this.#timedOut === false;
        }

        /** Decode captured `stdout` as UTF-8 (lossy). */
        text() {
            if (arguments.length !== 0) {
                throw new makeTypeError("text takes no arguments");
            }
            return unwrapExec(opDecodeUtf8Lossy(this.#stdout));
        }

        /** Split decoded `stdout` into lines. */
        lines() {
            if (arguments.length !== 0) {
                throw new makeTypeError("lines takes no arguments");
            }
            return splitLines(this.text());
        }

        /** Parse decoded `stdout` as JSON. */
        json() {
            if (arguments.length !== 0) {
                throw new makeTypeError("json takes no arguments");
            }
            return jsonParse(this.text());
        }

        /** Decode captured `stderr` as UTF-8 (lossy). */
        errorText() {
            if (arguments.length !== 0) {
                throw new makeTypeError("errorText takes no arguments");
            }
            return unwrapExec(opDecodeUtf8Lossy(this.#stderr));
        }

        /** Split decoded `stderr` into lines. */
        errorLines() {
            if (arguments.length !== 0) {
                throw new makeTypeError("errorLines takes no arguments");
            }
            return splitLines(this.errorText());
        }

        /** Parse decoded `stderr` as JSON. */
        errorJson() {
            if (arguments.length !== 0) {
                throw new makeTypeError("errorJson takes no arguments");
            }
            return jsonParse(this.errorText());
        }

        /**
         * Validate the outcome, throwing `CommandError` on failure.
         *
         * @param {(code: number) => boolean} [predicate]
         * @param {boolean} [failOnStderr=false]
         * @returns {ScriptOutput} `this`
         */
        validate(predicate, failOnStderr) {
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
        const parsed = unwrapExec(opParseCommandOptions(options));
        let signal;
        let log;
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
        if (parsed.hasLog === true && hasOwn(options, "log")) {
            log = options.log;
        }
        return { __proto__: null, parsed, signal, log };
    }

    function envOpsFromParsed(parsed) {
        const ops = [];
        if (parsed.env !== undefined) {
            for (let i = 0; i < parsed.env.length; i += 1) {
                const pair = parsed.env[i];
                if (pair[1] === null) {
                    pushOwn(ops, ["remove", pair[0]]);
                } else {
                    pushOwn(ops, ["set", pair[0], pair[1]]);
                }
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
            return { __proto__: null, args: [], options: maybeOptions };
        }
        if (arrayIsArray(argsOrOptions)) {
            return {
                __proto__: null,
                args: unwrapExec(opValidateArgs(argsOrOptions)),
                options: maybeOptions,
            };
        }
        if (argc === 2) {
            return { __proto__: null, args: [], options: argsOrOptions };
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
        // `vael:exec/script` options are a strict subset of Command options:
        // stdio wiring, kill controls, and shellArgs are rejected outright
        // instead of being silently dropped.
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
            for (let i = 0; i < parsed.args.length; i += 1) {
                pushOwn(args, parsed.args[i]);
            }
        }
        const descriptor = {
            __proto__: null,
            cwd: parsed.cwd,
            clearEnv: parsed.clearEnv === true,
            envOps: envOpsFromParsed(parsed),
            args,
            timeoutMs: parsed.timeoutMs,
            maxOutputBytes: parsed.maxOutputBytes,
            inheritStdio:
                parsed.inheritStdio !== undefined ? parsed.inheritStdio : defaultInherit === true,
        };
        defineOwn(descriptor, kind, value, true, true);
        return { __proto__: null, descriptor, signal, log };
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
        const event = {
            __proto__: null,
            file,
            args: loggedArgs,
            mode,
        };
        freeze(event);
        for (let i = 0; i < handlers.length; i += 1) {
            handlers[i](file, loggedArgs, event);
        }
    }

    async function scriptCall(kind, value, argsOrOptions, maybeOptions, argc, inherit) {
        const { descriptor, signal, log } = scriptDescriptor(
            kind,
            value,
            argsOrOptions,
            maybeOptions,
            argc,
            inherit,
        );
        if (signal !== undefined && signalAborted(signal)) {
            throw abortedError("vael:exec/script");
        }
        runScriptLogHooks(descriptor, log, inherit === true ? "run" : "exec");
        let cancelId = 0;
        if (typeof opScriptBeginCancel === "function") {
            const begun = opScriptBeginCancel();
            if (!begun.ok) throwExec(begun);
            cancelId = typeof begun.id === "number" ? begun.id : 0;
        }
        try {
            const running = opScriptOutputAsync(descriptor, cancelId);
            const outcome =
                signal === undefined
                    ? await running
                    : await raceWithAbort(
                          running,
                          signal,
                          () => {
                              if (cancelId !== 0 && typeof opScriptCancel === "function") {
                                  opScriptCancel(cancelId);
                              }
                          },
                          "vael:exec/script",
                      );
            return new ScriptOutput(scriptToken, unwrapExec(outcome));
        } finally {
            if (cancelId !== 0 && typeof opScriptEndCancel === "function") {
                try {
                    opScriptEndCancel(cancelId);
                } catch {
                    // Slot release must never mask the execution outcome.
                }
            }
        }
    }

    function scriptCallSync(kind, value, argsOrOptions, maybeOptions, argc, inherit) {
        const { descriptor, signal, log } = scriptDescriptor(
            kind,
            value,
            argsOrOptions,
            maybeOptions,
            argc,
            inherit,
        );
        if (signal !== undefined && signalAborted(signal)) {
            throw abortedError("vael:exec/script");
        }
        runScriptLogHooks(descriptor, log, inherit === true ? "runSync" : "execSync");
        return new ScriptOutput(scriptToken, unwrapExec(opScriptOutputSync(descriptor)));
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
        if (arguments.length !== 1) {
            throw new makeTypeError("validate takes exactly one argument");
        }
        if (typeof source !== "string") {
            throw new makeTypeError("script source must be a string");
        }
        unwrapExec(opScriptValidate(source));
        return true;
    }

    const scriptMod = freeze({
        CommandError,
        ScriptOutput,
        exec: scriptExec,
        execFile: scriptExecFile,
        execFileSync: scriptExecFileSync,
        execSync: scriptExecSync,
        parse: scriptValidate,
        run: scriptRun,
        runFile: scriptRunFile,
        runFileSync: scriptRunFileSync,
        runSync: scriptRunSync,
        validate: scriptValidate,
    });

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
     * Lazy runner command: stores runner/kind/input and materializes any
     * private temp script only at execution time (zero temp files leak).
     */
    class RunnerCommand {
        #runner;
        #kind;
        #input;
        #args = [];
        #shellArgs;
        #cwd;
        #clearEnv = false;
        #envOps = [];
        #stdin;
        #stdout;
        #stderr;
        #timeoutMs;
        #killSignal;
        #killGraceMs;
        #maxOutputBytes;
        #signal;
        #logHandler = null;
        #loggers = new makeMap();

        constructor(token, runner, kind, input, args, shellArgs, parsed, signal, log) {
            if (token !== runnerToken) {
                throw new makeTypeError("RunnerCommand cannot be constructed directly");
            }
            this.#runner = runner;
            this.#kind = kind;
            this.#input = input;
            for (let i = 0; i < args.length; i += 1) {
                defineOwn(this.#args, this.#args.length, args[i], true, true);
            }
            if (shellArgs !== undefined) {
                this.#shellArgs = copyIndexed(shellArgs);
            }
            this.#signal = signal;
            if (parsed !== undefined && parsed !== null) {
                if (parsed.cwd !== undefined) this.#cwd = parsed.cwd;
                if (parsed.clearEnv === true) this.#clearEnv = true;
                const ops = envOpsFromParsed(parsed);
                for (let i = 0; i < ops.length; i += 1) {
                    pushOwn(this.#envOps, ops[i]);
                }
                if (parsed.stdin !== undefined) this.#stdin = parsed.stdin;
                if (parsed.stdout !== undefined) this.#stdout = parsed.stdout;
                if (parsed.stderr !== undefined) this.#stderr = parsed.stderr;
                if (parsed.timeoutMs !== undefined) this.#timeoutMs = parsed.timeoutMs;
                if (parsed.killSignal !== undefined) this.#killSignal = parsed.killSignal;
                if (parsed.killGraceMs !== undefined) this.#killGraceMs = parsed.killGraceMs;
                if (parsed.maxOutputBytes !== undefined) {
                    this.#maxOutputBytes = parsed.maxOutputBytes;
                }
                if (log !== undefined) this.#logHandler = log;
            }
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
                const preview = unwrapExec(opRunnerPreview(this.#descriptor()));
                loggedArgs = freeze(copyIndexed(preview));
                if (preview.length > 0) resolvedFile = preview[0];
            } catch {
                loggedArgs = freeze(copyIndexed(this.#args));
            }
            const event = {
                __proto__: null,
                file: resolvedFile,
                args: loggedArgs,
                mode,
            };
            if (this.#cwd !== undefined) {
                event.cwd = this.#cwd;
            }
            freeze(event);
            for (let i = 0; i < handlers.length; i += 1) {
                handlers[i](resolvedFile, loggedArgs, event);
            }
        }

        #descriptor() {
            return {
                __proto__: null,
                runner: this.#runner,
                kind: this.#kind,
                input: this.#input,
                args: copyIndexed(this.#args),
                shellArgs: this.#shellArgs === undefined ? null : copyIndexed(this.#shellArgs),
            };
        }

        #specObject() {
            const spec = {
                __proto__: null,
                program: this.#runner,
                args: copyIndexed(this.#args),
                clearEnv: this.#clearEnv,
                envOps: copyIndexed(this.#envOps),
            };
            if (this.#cwd !== undefined) spec.cwd = this.#cwd;
            if (this.#stdin !== undefined) spec.stdin = this.#stdin;
            if (this.#stdout !== undefined) spec.stdout = this.#stdout;
            if (this.#stderr !== undefined) spec.stderr = this.#stderr;
            if (this.#timeoutMs !== undefined) spec.timeoutMs = this.#timeoutMs;
            if (this.#killSignal !== undefined) spec.killSignal = this.#killSignal;
            if (this.#killGraceMs !== undefined) spec.killGraceMs = this.#killGraceMs;
            if (this.#maxOutputBytes !== undefined) spec.maxOutputBytes = this.#maxOutputBytes;
            return spec;
        }

        arg(v) {
            if (arguments.length !== 1) throw new makeTypeError("arg takes exactly one argument");
            const res = opValidateArg(v);
            if (!res.ok) throwExec(res);
            pushOwn(this.#args, v);
            return this;
        }

        args(vs) {
            if (arguments.length !== 1) throw new makeTypeError("args takes exactly one argument");
            const validated = unwrapExec(opValidateArgs(vs));
            for (let i = 0; i < validated.length; i += 1) pushOwn(this.#args, validated[i]);
            return this;
        }

        cwd(dir) {
            if (arguments.length !== 1) throw new makeTypeError("cwd takes exactly one argument");
            const res = opValidateCwd(dir);
            if (!res.ok) throwExec(res);
            this.#cwd = dir;
            return this;
        }

        env(k, v) {
            if (arguments.length !== 2) throw new makeTypeError("env takes exactly two arguments");
            const res = opValidateEnvEntry(k, v);
            if (!res.ok) throwExec(res);
            pushOwn(this.#envOps, ["set", k, v]);
            return this;
        }

        envs(obj) {
            if (arguments.length !== 1) throw new makeTypeError("envs takes exactly one argument");
            const pairs = unwrapExec(opValidateEnvs(obj));
            for (let i = 0; i < pairs.length; i += 1) {
                if (pairs[i][1] === null) pushOwn(this.#envOps, ["remove", pairs[i][0]]);
                else pushOwn(this.#envOps, ["set", pairs[i][0], pairs[i][1]]);
            }
            return this;
        }

        envRemove(k) {
            if (arguments.length !== 1) throw new makeTypeError("envRemove takes exactly one argument");
            const res = opValidateEnvRemove(k);
            if (!res.ok) throwExec(res);
            pushOwn(this.#envOps, ["remove", k]);
            return this;
        }

        envClear() {
            if (arguments.length !== 0) throw new makeTypeError("envClear takes no arguments");
            this.#clearEnv = true;
            this.#envOps = [];
            return this;
        }

        stdin(modeOrData) {
            if (arguments.length !== 1) throw new makeTypeError("stdin takes exactly one argument");
            this.#stdin = unwrapExec(opValidateStdin(modeOrData));
            return this;
        }

        stdout(mode) {
            if (arguments.length !== 1) throw new makeTypeError("stdout takes exactly one argument");
            this.#stdout = unwrapExec(opValidateStdio(mode));
            return this;
        }

        stderr(mode) {
            if (arguments.length !== 1) throw new makeTypeError("stderr takes exactly one argument");
            this.#stderr = unwrapExec(opValidateStdio(mode));
            return this;
        }

        timeout(ms) {
            if (arguments.length !== 1) throw new makeTypeError("timeout takes exactly one argument");
            this.#timeoutMs = unwrapExec(opValidateTimeout(ms));
            return this;
        }

        killSignal(sig) {
            if (arguments.length !== 1) throw new makeTypeError("killSignal takes exactly one argument");
            this.#killSignal = unwrapExec(opValidateSignal(sig));
            return this;
        }

        killGrace(ms) {
            if (arguments.length !== 1) throw new makeTypeError("killGrace takes exactly one argument");
            this.#killGraceMs = unwrapExec(opValidateKillGrace(ms));
            return this;
        }

        maxOutputBytes(n) {
            if (arguments.length !== 1) throw new makeTypeError("maxOutputBytes takes exactly one argument");
            this.#maxOutputBytes = unwrapExec(opValidateMaxOutput(n));
            return this;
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

        toArgs() {
            if (arguments.length !== 0) throw new makeTypeError("toArgs takes no arguments");
            return copyIndexed(unwrapExec(opRunnerPreview(this.#descriptor())));
        }

        outputSync() {
            if (arguments.length !== 0) throw new makeTypeError("outputSync takes no arguments");
            if (this.#signal !== undefined && signalAborted(this.#signal)) throw abortedError(this.#runner);
            this.#runLogHooks("execSync");
            const raw = unwrapExec(opRunnerOutputSync(this.#descriptor(), this.#specObject()));
            return new Output(outputToken, raw, this.#runner);
        }

        execSync() {
            if (arguments.length !== 0) throw new makeTypeError("execSync takes no arguments");
            return this.outputSync();
        }

        statusSync() {
            if (arguments.length !== 0) throw new makeTypeError("statusSync takes no arguments");
            if (this.#signal !== undefined && signalAborted(this.#signal)) throw abortedError(this.#runner);
            this.#runLogHooks("runSync");
            return freezeStatus(unwrapExec(opRunnerStatusSync(this.#descriptor(), this.#specObject())));
        }

        runSync() {
            if (arguments.length !== 0) throw new makeTypeError("runSync takes no arguments");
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
            const raw = unwrapExec(await opRunnerOutputAsync(this.#descriptor(), this.#specObject()));
            return new Output(outputToken, raw, this.#runner);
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
            return freezeStatus(
                unwrapExec(await opRunnerStatusAsync(this.#descriptor(), this.#specObject())),
            );
        }

        async run() {
            if (arguments.length !== 0) throw new makeTypeError("run takes no arguments");
            return await this.status();
        }

        #spawnPrepared(inheritStdio) {
            if (this.#signal !== undefined && signalAborted(this.#signal)) {
                throw abortedError(this.#runner);
            }
            this.#runLogHooks("spawn");
            const spec = this.#specObject();
            if (inheritStdio === true) {
                if (spec.stdin === undefined) spec.stdin = "inherit";
                if (spec.stdout === undefined) spec.stdout = "inherit";
                if (spec.stderr === undefined) spec.stderr = "inherit";
            }
            const res = opRunnerSpawn(this.#descriptor(), spec);
            if (!res.ok) throwExec(res);
            const child = new ChildProcess(childToken, res.id, res.pid, this.#runner);
            if (this.#signal !== undefined) {
                const childId = res.id;
                const unbind = bindAbort(this.#signal, () => {
                    opChildCancel(childId);
                    opChildKill(childId, "SIGKILL");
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
        const { parsed, signal, log } = parseCommonOptions(options);
        const args = copyIndexed(rawArgs);
        if (parsed.args !== undefined) {
            for (let i = 0; i < parsed.args.length; i += 1) pushOwn(args, parsed.args[i]);
        }
        let shellArgs;
        if (parsed.shellArgs !== undefined) {
            if (RUNNER_ALLOW_SHELL[runnerName] !== true) {
                throw new CommandError(
                    "VAEL_EXEC_INVALID_ARGUMENT",
                    "shellArgs are not supported for this runner",
                    { __proto__: null, fileName: runnerName },
                );
            }
            shellArgs = copyIndexed(parsed.shellArgs);
        }
        return new RunnerCommand(runnerToken, runnerName, kind, input, args, shellArgs, parsed, signal, log);
    }

    function makeRunnerModule(runnerName) {
        function build(kind, input, argsOrOptions, maybeOptions, argc) {
            if (typeof input !== "string") {
                throw new makeTypeError("runner input must be a string");
            }
            const parts = normalizeParts(argsOrOptions, maybeOptions, argc);
            return buildRunnerCommand(runnerName, kind, input, parts.args, parts.options);
        }

        function runnerCmd(argsOrOptions, maybeOptions) {
            let rawArgs = [];
            let options;
            if (arguments.length === 0 || argsOrOptions === undefined) {
                options = maybeOptions;
            } else if (typeof argsOrOptions === "string") {
                rawArgs = unwrapExec(opValidateArgs([argsOrOptions]));
                options = maybeOptions;
            } else if (arrayIsArray(argsOrOptions)) {
                rawArgs = unwrapExec(opValidateArgs(argsOrOptions));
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

        return freeze({
            cmd: runnerCmd,
            exec: runnerExec,
            execSync: runnerExecSync,
            file: runnerFile,
            inline: runnerInline,
            run: runnerRun,
            runSync: runnerRunSync,
            script: runnerScript,
            spawn: runnerSpawn,
        });
    }


    const execMod = freeze({
        ChildProcess,
        Command,
        CommandError,
        FileLock,
        NotFoundOnPathError,
        Output,
        PathFinder,
        addLogger,
        clearLoggers,
        cmd,
        exec,
        execSync,
        lockFile,
        lockFileSync,
        pathFinder,
        run,
        runSync,
        spawn: spawnFn,
        splitArgs,
        which: whichFn,
        whichAll: whichAllFn,
        whichAllSync,
        whichSync,
    });

    const runnerMods = {
        sh: makeRunnerModule("sh"),
        bash: makeRunnerModule("bash"),
        pwsh: makeRunnerModule("pwsh"),
        powershell: makeRunnerModule("powershell"),
        cmd: makeRunnerModule("cmd"),
        python: makeRunnerModule("python"),
        uv: makeRunnerModule("uv"),
        node: makeRunnerModule("node"),
        deno: makeRunnerModule("deno"),
        bun: makeRunnerModule("bun"),
        go: makeRunnerModule("go"),
        dotnet: makeRunnerModule("dotnet"),
        ruby: makeRunnerModule("ruby"),
    };

    return freeze({
        exec: execMod,
        script: scriptMod,
        runners: freeze(runnerMods),
    });
}
