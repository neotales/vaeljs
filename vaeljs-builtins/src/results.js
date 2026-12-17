function installVaelResults(host) {
    "use strict";

    const NativeError = Error;
    const NativeTypeError = TypeError;
    const NativeRangeError = RangeError;
    const NativeObject = Object;
    const NativeArray = Array;
    const NativePromise = Promise;
    const NativeSymbol = Symbol;
    const NativeAggregateError =
        typeof AggregateError === "function" ? AggregateError : null;
    const defineProperty = Object.defineProperty;
    const getPrototypeOf = Object.getPrototypeOf;
    const setPrototypeOf = Object.setPrototypeOf;
    const create = Object.create;
    const objectKeys = Object.keys;
    const freeze = Object.freeze;
    const objectToString = Function.prototype.call.bind(Object.prototype.toString);
    const uncurry = Function.prototype.call.bind(Function.prototype.call);
    const isArray = Array.isArray;
    const hasOwn =
        typeof Object.hasOwn === "function"
            ? Object.hasOwn
            : Function.prototype.call.bind(Object.prototype.hasOwnProperty);
    const arrayPush = Function.prototype.call.bind(Array.prototype.push);
    const makeWeakSet = WeakSet;
    const weakSetHas = Function.prototype.call.bind(WeakSet.prototype.has);
    const weakSetAdd = Function.prototype.call.bind(WeakSet.prototype.add);
    const NativeSet = Set;
    const setAdd = Function.prototype.call.bind(NativeSet.prototype.add);
    const setDelete = Function.prototype.call.bind(NativeSet.prototype.delete);
    const setClear = Function.prototype.call.bind(NativeSet.prototype.clear);
    const setForEach = Function.prototype.call.bind(NativeSet.prototype.forEach);
    const NativeMap = Map;
    const mapSet = Function.prototype.call.bind(NativeMap.prototype.set);
    const mapDelete = Function.prototype.call.bind(NativeMap.prototype.delete);
    const mapHas = Function.prototype.call.bind(NativeMap.prototype.has);
    const mapClear = Function.prototype.call.bind(NativeMap.prototype.clear);
    const mapForEach = Function.prototype.call.bind(NativeMap.prototype.forEach);
    const toNativeString = String;
    const numberIsInteger = Number.isInteger;
    const mathMin = Math.min;
    const promiseResolve = NativePromise.resolve.bind(NativePromise);
    const promiseReject = NativePromise.reject.bind(NativePromise);
    const promiseThen = Function.prototype.call.bind(NativePromise.prototype.then);
    const captureStackTrace = NativeError.captureStackTrace;
    const symbolIterator = NativeSymbol.iterator;
    const symbolAsyncIterator = NativeSymbol.asyncIterator;
    const symbolHasInstance = NativeSymbol.hasInstance;
    const symbolDispose =
        typeof NativeSymbol.dispose === "symbol" ? NativeSymbol.dispose : null;

    if (!host || typeof host !== "object") {
        throw new NativeTypeError("vael:results host must be an object");
    }

    const errMod =
        typeof host.error === "object" && host.error !== null
            ? host.error
            : typeof host.getModule === "function"
              ? host.getModule("vael:error")
              : host;

    if (
        !errMod ||
        typeof errMod !== "object" ||
        typeof errMod.Panic !== "function" ||
        typeof errMod.UnhandledError !== "function" ||
        typeof errMod.CancelledError !== "function" ||
        typeof errMod.isPanic !== "function" ||
        typeof errMod.isTaggedError !== "function" ||
        typeof errMod.formatError !== "function"
    ) {
        throw new NativeTypeError(
            "vael:results host requires vael:error exports (Panic, UnhandledError, CancelledError, isPanic, isTaggedError, formatError)",
        );
    }

    const Panic = errMod.Panic;
    const UnhandledError = errMod.UnhandledError;
    const CancelledError = errMod.CancelledError;
    const isPanic = errMod.isPanic;
    const isTaggedError = errMod.isTaggedError;
    const formatError = errMod.formatError;
    const TaggedError = typeof errMod.TaggedError === "function" ? errMod.TaggedError : null;

    const hostIsNativePromise =
        typeof host.isNativePromise === "function" ? host.isNativePromise : () => false;

    const GEN_FAIL = NativeSymbol("vael.results.genFail");

    // Private unforgeable instance registries.
    const okInstances = new makeWeakSet();
    const failInstances = new makeWeakSet();
    const genYieldTokens = new makeWeakSet();

    function noop() {}

    function defineOwnData(
        target,
        key,
        value,
        enumerable,
        writable,
        configurable = true,
    ) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            enumerable,
            writable,
            configurable,
        });
    }

    function readOwn(obj, key) {
        return hasOwn(obj, key) ? obj[key] : undefined;
    }

    function probeThenable(value) {
        if (
            value === null ||
            (typeof value !== "object" && typeof value !== "function") ||
            isResult(value)
        ) {
            return { state: 0 };
        }
        let thenFn;
        try {
            thenFn = value.then;
        } catch (error) {
            return { state: 2, error };
        }
        if (typeof thenFn === "function") {
            return { state: 1, thenFn };
        }
        return { state: 0 };
    }

    function isPromiseLike(value) {
        return probeThenable(value).state === 1;
    }

    function assimilateThenable(value, thenFn) {
        return new NativePromise((resolve, reject) => {
            try {
                uncurry(thenFn, value, resolve, reject);
            } catch (err) {
                reject(err);
            }
        });
    }

    function observePromiseItem(item) {
        try {
            if (hostIsNativePromise(item)) {
                promiseThen(item, noop, noop);
                return;
            }
            const probe = probeThenable(item);
            if (probe.state === 1) {
                promiseThen(assimilateThenable(item, probe.thenFn), noop, noop);
            }
        } catch {
            // Ignore pathological thenable observation errors.
        }
    }

    function toDefect(err) {
        if (isPanic(err)) return err;
        let msg;
        try {
            if (
                err instanceof NativeError &&
                typeof err.message === "string" &&
                err.message
            ) {
                msg = err.message;
            } else {
                msg = formatError(err);
            }
        } catch {
            msg = "Unexpected defect";
        }
        return new Panic(msg || "Unexpected defect", { __proto__: null, cause: err });
    }

    function toThrownError(payload) {
        if (payload instanceof NativeError) {
            return payload;
        }
        return new ResultError(formatError(payload), {
            __proto__: null,
            cause: payload,
        });
    }

    function toCancelError(reason) {
        try {
            if (reason instanceof NativeError) {
                return reason;
            }
            if (reason === undefined) {
                return new CancelledError();
            }
            return new CancelledError({ __proto__: null, reason });
        } catch {
            return new CancelledError();
        }
    }

    /**
     * Error thrown when unwrapping a failed `Result` carrying a non-`Error`
     * payload or when `.valueOrThrow("message")` fails.
     */
    const ResultErrorBase =
        TaggedError !== null
            ? TaggedError("ResultError", { code: "VAEL_RESULTS_FAILED" })
            : NativeError;
    class ResultError extends ResultErrorBase {
        constructor(message, options) {
            if (options !== undefined && options !== null && typeof options !== "object") {
                throw new NativeTypeError("ResultError options must be an object");
            }
            const msg = message === undefined ? "Result failed" : toNativeString(message);
            const hasCause = options != null && hasOwn(options, "cause");
            if (TaggedError !== null) {
                const props = { __proto__: null, message: msg };
                if (hasCause) props.cause = options.cause;
                super(props);
            } else {
                super(msg, hasCause ? { __proto__: null, cause: options.cause } : undefined);
                defineOwnData(this, "name", "ResultError", false, false);
                defineOwnData(this, "code", "VAEL_RESULTS_FAILED", true, false, false);
                if (typeof captureStackTrace === "function" && new.target !== undefined) {
                    captureStackTrace(this, new.target);
                }
                setPrototypeOf(this, new.target.prototype);
            }
        }
    }
    freeze(ResultError.prototype);
    freeze(ResultError);

    function makeTupleIterator(first, second) {
        let stepIndex = 0;
        const iterator = {
            next() {
                if (stepIndex === 0) {
                    stepIndex = 1;
                    return { done: false, value: first };
                }
                if (stepIndex === 1) {
                    stepIndex = 2;
                    return { done: false, value: second };
                }
                return { done: true, value: undefined };
            },
            [symbolIterator]() {
                return iterator;
            },
        };
        return iterator;
    }

    /** Check whether `value` is an unforgeable `Ok` or `Fail` `Result` instance. */
    function isResult(value) {
        return weakSetHas(okInstances, value) || weakSetHas(failInstances, value);
    }

    /** Check whether `result` is an unforgeable `Ok` instance. */
    function isOk(result) {
        return weakSetHas(okInstances, result);
    }

    /** Check whether `result` is an unforgeable `Fail` instance. */
    function isFail(result) {
        return weakSetHas(failInstances, result);
    }

    function validateHandlers(handlers, callerName) {
        if (
            handlers === null ||
            handlers === undefined ||
            typeof handlers !== "object"
        ) {
            throw new NativeTypeError(
                callerName + " expected { ok, fail } handler functions",
            );
        }
        const okFn = handlers.ok;
        const failFn = handlers.fail;
        if (typeof okFn !== "function" || typeof failFn !== "function") {
            throw new NativeTypeError(
                callerName + " expected { ok, fail } handler functions",
            );
        }
        return { ok: okFn, fail: failFn };
    }

    /**
     * Base runtime identity for `Result` (`Ok | Fail`). Supports `x instanceof Result`
     * via `[Symbol.hasInstance]` and exposes `Result.isResult`.
     * Deliberately defines no inherited `.then` property (`typeof result.then === "undefined"`
     * and `"then" in result === false` even if `Object.prototype.then` is poisoned).
     */
    class ResultBase {
        constructor() {
            if (new.target === ResultBase) {
                throw new NativeTypeError(
                    "Result cannot be instantiated directly; use ok() or fail()",
                );
            }
        }

        static isResult(value) {
            return isResult(value);
        }

        static [symbolHasInstance](value) {
            return isResult(value);
        }
    }

    /** Successful `Result` variant holding a value of type `T`. */
    class Ok extends ResultBase {
        #value;
        #tuple;

        static [symbolHasInstance](value) {
            return isOk(value);
        }

        constructor(value) {
            super();
            this.#value = value;
            this.#tuple = freeze([null, value]);
            weakSetAdd(okInstances, this);
            freeze(this);
        }

        get ok() {
            return true;
        }

        get failed() {
            return false;
        }

        get status() {
            return "ok";
        }

        get value() {
            return this.#value;
        }

        get error() {
            return undefined;
        }

        get tuple() {
            return this.#tuple;
        }

        [symbolIterator]() {
            return makeTupleIterator(null, this.#value);
        }

        /**
         * Return the contained value on `Ok`, or `fallback` (invoking `fallback(error)`
         * lazily if it is a function) on `Fail`.
         *
         * Functions passed to `valueOr` are always invoked as `(error) => fallback`.
         * When `T` itself is a function value, wrap it in a thunk:
         * `res.valueOr(() => defaultFn)`.
         */
        valueOr(_fallback) {
            return this.#value;
        }

        valueOrThrow(_messageOrMapError) {
            return this.#value;
        }

        map(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Ok.map expected a function");
            }
            let mapped;
            try {
                mapped = fn(this.#value);
            } catch (err) {
                throw toDefect(err);
            }
            return new Ok(mapped);
        }

        flatMap(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Ok.flatMap expected a function");
            }
            let next;
            try {
                next = fn(this.#value);
            } catch (err) {
                throw toDefect(err);
            }
            if (!isResult(next)) {
                throw new Panic("Result.flatMap callback must return a Result");
            }
            return next;
        }

        async flatMapAsync(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Ok.flatMapAsync expected a function");
            }
            let next;
            try {
                next = await fn(this.#value);
            } catch (err) {
                throw toDefect(err);
            }
            if (!isResult(next)) {
                throw new Panic("Result.flatMapAsync callback must return a Result");
            }
            return next;
        }

        mapError(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Ok.mapError expected a function");
            }
            return this;
        }

        recover(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Ok.recover expected a function");
            }
            return this;
        }

        async recoverAsync(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Ok.recoverAsync expected a function");
            }
            return this;
        }

        match(handlers) {
            const captured = validateHandlers(handlers, "Ok.match");
            try {
                return captured.ok(this.#value);
            } catch (err) {
                throw toDefect(err);
            }
        }

        onOk(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Ok.onOk expected a function");
            }
            try {
                fn(this.#value);
            } catch (err) {
                throw toDefect(err);
            }
            return this;
        }

        onError(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Ok.onError expected a function");
            }
            return this;
        }

        toPromise() {
            return promiseResolve(this.#value);
        }

        toJSON() {
            return { ok: true, value: this.#value };
        }
    }

    /** Failed `Result` variant holding a non-nullish error of type `E`. */
    class Fail extends ResultBase {
        #error;
        #tuple;

        static [symbolHasInstance](value) {
            return isFail(value);
        }

        constructor(error) {
            if (error === null || error === undefined) {
                throw new NativeTypeError(
                    "Result error cannot be null or undefined; use failFrom() for unknown thrown values",
                );
            }
            super();
            this.#error = error;
            this.#tuple = freeze([error, undefined]);
            weakSetAdd(failInstances, this);
            freeze(this);
        }

        get ok() {
            return false;
        }

        get failed() {
            return true;
        }

        get status() {
            return "error";
        }

        get value() {
            throw toThrownError(this.#error);
        }

        get error() {
            return this.#error;
        }

        get tuple() {
            return this.#tuple;
        }

        [symbolIterator]() {
            return makeTupleIterator(this.#error, undefined);
        }

        /**
         * Return the contained value on `Ok`, or `fallback` (invoking `fallback(error)`
         * lazily if it is a function) on `Fail`.
         *
         * Functions passed to `valueOr` are always invoked as `(error) => fallback`.
         * When `T` itself is a function value, wrap it in a thunk:
         * `res.valueOr(() => defaultFn)`.
         */
        valueOr(fallback) {
            if (typeof fallback === "function") {
                try {
                    return fallback(this.#error);
                } catch (err) {
                    throw toDefect(err);
                }
            }
            return fallback;
        }

        valueOrThrow(messageOrMapError) {
            if (messageOrMapError === undefined) {
                throw toThrownError(this.#error);
            }
            if (typeof messageOrMapError === "string") {
                throw new ResultError(messageOrMapError, {
                    __proto__: null,
                    cause: this.#error,
                });
            }
            if (typeof messageOrMapError === "function") {
                let mapped;
                try {
                    mapped = messageOrMapError(this.#error);
                } catch (err) {
                    throw toDefect(err);
                }
                throw toThrownError(mapped);
            }
            throw new NativeTypeError(
                "valueOrThrow argument must be a string, function, or undefined",
            );
        }

        map(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Fail.map expected a function");
            }
            return this;
        }

        flatMap(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Fail.flatMap expected a function");
            }
            return this;
        }

        async flatMapAsync(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Fail.flatMapAsync expected a function");
            }
            return this;
        }

        mapError(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Fail.mapError expected a function");
            }
            let nextErr;
            try {
                nextErr = fn(this.#error);
            } catch (err) {
                throw toDefect(err);
            }
            return new Fail(nextErr);
        }

        recover(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Fail.recover expected a function");
            }
            let next;
            try {
                next = fn(this.#error);
            } catch (err) {
                throw toDefect(err);
            }
            if (!isResult(next)) {
                throw new Panic("Result.recover callback must return a Result");
            }
            return next;
        }

        async recoverAsync(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Fail.recoverAsync expected a function");
            }
            let next;
            try {
                next = await fn(this.#error);
            } catch (err) {
                throw toDefect(err);
            }
            if (!isResult(next)) {
                throw new Panic("Result.recoverAsync callback must return a Result");
            }
            return next;
        }

        match(handlers) {
            const captured = validateHandlers(handlers, "Fail.match");
            try {
                return captured.fail(this.#error);
            } catch (err) {
                throw toDefect(err);
            }
        }

        onOk(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Fail.onOk expected a function");
            }
            return this;
        }

        onError(fn) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Fail.onError expected a function");
            }
            try {
                fn(this.#error);
            } catch (err) {
                throw toDefect(err);
            }
            return this;
        }

        toPromise() {
            return promiseReject(toThrownError(this.#error));
        }

        toJSON() {
            if (this.#error instanceof NativeError) {
                let serialized;
                try {
                    const ownToJSON = this.#error.toJSON;
                    serialized =
                        typeof ownToJSON === "function"
                            ? uncurry(ownToJSON, this.#error)
                            : formatError(this.#error);
                } catch {
                    serialized = formatError(this.#error);
                }
                return { ok: false, error: serialized };
            }
            return { ok: false, error: this.#error };
        }
    }

    defineOwnData(ResultBase, "name", "Result", false, false);
    // Ok/Fail prototypes inherit from a null-prototype object rather than
    // Object.prototype: `"then" in result === false` stays true, and a
    // poisoned Object.prototype.then cannot make Results thenable.
    const resultNullProto = create(null);
    defineOwnData(
        resultNullProto,
        "toString",
        function toString() {
            return objectToString(this);
        },
        false,
        true,
        true,
    );
    freeze(resultNullProto);
    setPrototypeOf(ResultBase.prototype, resultNullProto);
    setPrototypeOf(Ok.prototype, resultNullProto);
    setPrototypeOf(Fail.prototype, resultNullProto);
    freeze(ResultBase.prototype);
    freeze(ResultBase);
    freeze(Ok.prototype);
    freeze(Ok);
    freeze(Fail.prototype);
    freeze(Fail);

    const Result = ResultBase;

    /** Construct a successful `Result` wrapping `value` (or `undefined` with no arguments). */
    function ok(value) {
        return new Ok(value);
    }

    /** Construct a failed `Result` carrying a non-nullish `error`. */
    function fail(error) {
        return new Fail(error);
    }

    /**
     * Normalize an unknown thrown value into a `Fail<never, Error>`, keeping `Error`
     * instances intact and wrapping non-`Error` values in `UnhandledError`.
     */
    function failFrom(thrown) {
        if (thrown instanceof NativeError) {
            return new Fail(thrown);
        }
        return new Fail(new UnhandledError(thrown));
    }

    /** Convert a nullable value into `Ok<T>` or `Fail<E>` via `onNull()`. */
    function fromNullable(value, onNull) {
        if (typeof onNull !== "function") {
            throw new NativeTypeError("fromNullable expected an onNull function");
        }
        if (value === null || value === undefined) {
            let produced;
            try {
                produced = onNull();
            } catch (err) {
                throw toDefect(err);
            }
            return new Fail(produced);
        }
        return new Ok(value);
    }

    /** Convert `value` into `Ok` if `predicate(value)` holds, else `Fail(onFalse(value))`. */
    function fromPredicate(value, predicate, onFalse) {
        if (typeof predicate !== "function") {
            throw new NativeTypeError("fromPredicate expected a predicate function");
        }
        if (typeof onFalse !== "function") {
            throw new NativeTypeError("fromPredicate expected an onFalse function");
        }
        let matched;
        try {
            matched = predicate(value);
        } catch (err) {
            throw toDefect(err);
        }
        if (matched) {
            return new Ok(value);
        }
        let produced;
        try {
            produced = onFalse(value);
        } catch (err) {
            throw toDefect(err);
        }
        return new Fail(produced);
    }

    /** Exhaustively pattern-match a `Result` with `{ ok, fail }` handlers. */
    function match(result, handlers) {
        if (!isResult(result)) {
            throw new NativeTypeError("match expected a Result");
        }
        return result.match(handlers);
    }

    /**
     * Async-first error boundary: executes `fn(signal)` (optional `{ signal }`
     * options overload), awaits any returned `PromiseLike`, and converts
     * throws/rejections into `Fail` (via `mapError` or `UnhandledError`).
     * `Panic` defects and `mapError` throws propagate as rejected `Panic`.
     * A `Result` returned by `fn` is wrapped as a value (`Ok<Result<...>>`),
     * not flattened; use `flatMap`/`flatMapAsync` to chain.
     */
    async function tryCatch(fn, mapErrorOrOptions, maybeOptions) {
        if (typeof fn !== "function") {
            throw new NativeTypeError("tryCatch expected a function");
        }
        let mapError;
        let optionsObject;
        if (typeof mapErrorOrOptions === "function") {
            mapError = mapErrorOrOptions;
            optionsObject = maybeOptions;
        } else if (mapErrorOrOptions === undefined) {
            mapError = undefined;
            optionsObject = maybeOptions;
        } else if (
            mapErrorOrOptions === null ||
            typeof mapErrorOrOptions !== "object"
        ) {
            throw new NativeTypeError("tryCatch mapError must be a function or options object");
        } else {
            const rawMapError = readOwn(mapErrorOrOptions, "mapError");
            if (rawMapError !== undefined && typeof rawMapError !== "function") {
                throw new NativeTypeError("tryCatch mapError must be a function");
            }
            mapError = rawMapError;
            optionsObject = mapErrorOrOptions;
        }
        let signal;
        if (optionsObject !== undefined && optionsObject !== null) {
            if (typeof optionsObject !== "object") {
                throw new NativeTypeError("tryCatch options must be an object");
            }
            signal = readOwn(optionsObject, "signal");
            if (signal !== undefined) {
                validateAbortSignal(signal);
            }
        }
        try {
            const value = await fn(signal);
            return new Ok(value);
        } catch (thrown) {
            if (isPanic(thrown)) {
                throw thrown;
            }
            if (mapError === undefined) {
                return new Fail(new UnhandledError(thrown));
            }
            let mapped;
            try {
                mapped = mapError(thrown);
            } catch (mapErr) {
                throw toDefect(mapErr);
            }
            return new Fail(mapped);
        }
    }

    /**
     * Synchronous counterpart to `tryCatch`: executes `fn()` synchronously and
     * rejects `PromiseLike` return values with `Panic`. A `Result` returned by
     * `fn` is wrapped as a value (`Ok<Result<...>>`), not flattened.
     */
    function tryCatchSync(fn, mapError) {
        if (typeof fn !== "function") {
            throw new NativeTypeError("tryCatchSync expected a function");
        }
        if (mapError !== undefined && typeof mapError !== "function") {
            throw new NativeTypeError("tryCatchSync mapError must be a function");
        }
        let value;
        try {
            value = fn();
        } catch (thrown) {
            if (isPanic(thrown)) {
                throw thrown;
            }
            if (mapError === undefined) {
                return new Fail(new UnhandledError(thrown));
            }
            let mapped;
            try {
                mapped = mapError(thrown);
            } catch (mapErr) {
                throw toDefect(mapErr);
            }
            return new Fail(mapped);
        }
        if (hostIsNativePromise(value)) {
            observePromiseItem(value);
            throw new Panic(
                "tryCatchSync callback returned a Promise; use tryCatch() instead",
            );
        }
        const probe = probeThenable(value);
        if (probe.state === 1) {
            promiseThen(assimilateThenable(value, probe.thenFn), noop, noop);
            throw new Panic(
                "tryCatchSync callback returned a PromiseLike; use tryCatch() instead",
            );
        }
        if (probe.state === 2) {
            throw new Panic("then accessor threw; use tryCatch()", {
                __proto__: null,
                cause: probe.error,
            });
        }
        return new Ok(value);
    }

    // -------------------------------------------------------------------------
    // gen / step ($)
    // -------------------------------------------------------------------------

    function makeYieldToken(failResult) {
        const token = freeze({ __proto__: null, [GEN_FAIL]: failResult });
        weakSetAdd(genYieldTokens, token);
        return token;
    }

    function makeSyncResultIterable(res) {
        const okResult = isOk(res);
        const value = okResult ? res.value : undefined;
        let yielded = false;
        const iterator = {
            next() {
                if (okResult) {
                    return { done: true, value };
                }
                if (!yielded) {
                    yielded = true;
                    return { done: false, value: makeYieldToken(res) };
                }
                throw new Panic("Generator resumed after Result short-circuit");
            },
            [symbolIterator]() {
                return this;
            },
        };
        return iterator;
    }

    function makeAsyncResultIterable(promise) {
        let yielded = false;
        const iterator = {
            async next() {
                if (yielded) {
                    throw new Panic(
                        "AsyncGenerator resumed after Result short-circuit",
                    );
                }
                let resolved;
                try {
                    resolved = await promise;
                } catch (err) {
                    if (isPanic(err)) throw err;
                    throw new Panic(
                        "step($) awaited a rejected Promise; wrap throwing async operations with tryCatch()",
                        { __proto__: null, cause: err },
                    );
                }
                if (!isResult(resolved)) {
                    throw new Panic(
                        "step($) expected Promise to resolve to a Result",
                        { __proto__: null, cause: resolved },
                    );
                }
                if (isOk(resolved)) {
                    return { done: true, value: resolved.value };
                }
                yielded = true;
                return { done: false, value: makeYieldToken(resolved) };
            },
            [symbolAsyncIterator]() {
                return this;
            },
            [symbolIterator]() {
                throw new Panic(
                    "gen(function* ...) cannot step a Promise<Result>; use gen(async function* ...)",
                );
            },
        };
        return iterator;
    }

    /**
     * Adapter passed as `$` to `gen` bodies (and exported for helper generators)
     * supporting `Result`, branded `TaggedError`, and `PromiseLike<Result>`.
     */
    function step(input) {
        if (isResult(input)) {
            return makeSyncResultIterable(input);
        }
        if (isTaggedError(input)) {
            return makeSyncResultIterable(new Fail(input));
        }
        if (hostIsNativePromise(input)) {
            return makeAsyncResultIterable(input);
        }
        const probe = probeThenable(input);
        if (probe.state === 1) {
            return makeAsyncResultIterable(assimilateThenable(input, probe.thenFn));
        }
        if (probe.state === 2) {
            throw new Panic("step($) then accessor threw", {
                __proto__: null,
                cause: probe.error,
            });
        }
        throw new Panic(
            "step($) expected a Result, Promise<Result>, or TaggedError",
        );
    }

    function runGenSync(iter) {
        let stepResult;
        try {
            stepResult = iter.next();
        } catch (thrown) {
            throw toDefect(thrown);
        }
        if (!stepResult || typeof stepResult !== "object") {
            throw new Panic("Generator returned an invalid iterator result");
        }
        if (stepResult.done) {
            if (!isResult(stepResult.value)) {
                throw new Panic("gen body must return a Result");
            }
            return stepResult.value;
        }

        const yielded = stepResult.value;
        if (!weakSetHas(genYieldTokens, yielded)) {
            if (typeof iter.return === "function") {
                try {
                    iter.return();
                } catch (cleanupErr) {
                    throw new Panic(
                        "gen received unexpected yield outside step($) and cleanup threw",
                        {
                            __proto__: null,
                            cause: cleanupErr,
                            suppressed: yielded,
                        },
                    );
                }
            }
            throw new Panic("gen received unexpected yield; use yield* $(result)");
        }

        const failResult = yielded[GEN_FAIL];
        if (typeof iter.return === "function") {
            let returnResult;
            let attempts = 0;
            while (attempts < 8) {
                try {
                    returnResult = iter.return();
                } catch (cleanupErr) {
                    throw new Panic(
                        "Cleanup threw while unwinding Result failure in gen",
                        {
                            __proto__: null,
                            cause: cleanupErr,
                            suppressed: failResult.error,
                        },
                    );
                }
                attempts += 1;
                if (!returnResult || returnResult.done !== false) {
                    return failResult;
                }
            }
            try {
                if (typeof iter.throw === "function") {
                    iter.throw(
                        new Panic("Unexpected yield inside finally block during gen unwind"),
                    );
                }
            } catch {
                // Force-unwind is best-effort before reporting the panic.
            }
            throw new Panic(
                "Unexpected yield inside finally block during gen unwind",
            );
        }
        return failResult;
    }

    async function runGenAsync(iter) {
        let stepResult;
        try {
            stepResult = await iter.next();
        } catch (thrown) {
            throw toDefect(thrown);
        }
        if (!stepResult || typeof stepResult !== "object") {
            throw new Panic("AsyncGenerator returned an invalid iterator result");
        }
        if (stepResult.done) {
            if (!isResult(stepResult.value)) {
                throw new Panic("gen body must return a Result");
            }
            return stepResult.value;
        }

        const yielded = stepResult.value;
        if (!weakSetHas(genYieldTokens, yielded)) {
            if (typeof iter.return === "function") {
                try {
                    await iter.return();
                } catch (cleanupErr) {
                    throw new Panic(
                        "gen received unexpected yield outside step($) and cleanup threw",
                        {
                            __proto__: null,
                            cause: cleanupErr,
                            suppressed: yielded,
                        },
                    );
                }
            }
            throw new Panic("gen received unexpected yield; use yield* $(result)");
        }

        const failResult = yielded[GEN_FAIL];
        if (typeof iter.return === "function") {
            let returnResult;
            let attempts = 0;
            while (attempts < 8) {
                try {
                    returnResult = await iter.return();
                } catch (cleanupErr) {
                    throw new Panic(
                        "Cleanup threw while unwinding Result failure in gen",
                        {
                            __proto__: null,
                            cause: cleanupErr,
                            suppressed: failResult.error,
                        },
                    );
                }
                attempts += 1;
                if (!returnResult || returnResult.done !== false) {
                    return failResult;
                }
            }
            try {
                if (typeof iter.throw === "function") {
                    await iter.throw(
                        new Panic("Unexpected yield inside finally block during gen unwind"),
                    );
                }
            } catch {
                // Force-unwind is best-effort before reporting the panic.
            }
            throw new Panic(
                "Unexpected yield inside finally block during gen unwind",
            );
        }
        return failResult;
    }

    /**
     * Run a generator (`function* ($)`) or async generator (`async function* ($)`)
     * with deterministic short-circuiting and resource cleanup (`finally`, `using`,
     * `await using`). Each `yield* $(...)` step allocates a small forward-only
     * iterable (plus a promise hop for async steps); hot loops should prefer
     * direct `Result` plumbing where possible.
     */
    function gen(body) {
        if (typeof body !== "function") {
            throw new NativeTypeError("gen expected a generator function");
        }
        let iter;
        try {
            iter = body(step);
        } catch (thrown) {
            throw toDefect(thrown);
        }
        if (
            iter !== null &&
            typeof iter === "object" &&
            typeof iter[symbolAsyncIterator] === "function"
        ) {
            return runGenAsync(iter);
        }
        if (
            iter !== null &&
            typeof iter === "object" &&
            typeof iter[symbolIterator] === "function"
        ) {
            return runGenSync(iter);
        }
        throw new Panic("gen expected body to return a Generator or AsyncGenerator");
    }

    // -------------------------------------------------------------------------
    // Internal CancellationSource for async combinators (shared contract with
    // vael:concurrency; no circular module dependency)
    // -------------------------------------------------------------------------

    function validateAbortSignal(signal) {
        if (
            signal === null ||
            typeof signal !== "object" ||
            typeof signal.aborted !== "boolean" ||
            typeof signal.addEventListener !== "function"
        ) {
            throw new NativeTypeError(
                "signal must implement AbortSignalLike (aborted, addEventListener)",
            );
        }
    }

    function createInternalCancellationSource(parentSignal) {
        if (parentSignal !== undefined) {
            validateAbortSignal(parentSignal);
        }
        let aborted = false;
        let cancelReason;
        const abortListeners = new NativeMap();
        const cancelListeners = new NativeSet();
        let unlinkParent = null;

        const signal = {
            get aborted() {
                return aborted;
            },
            get reason() {
                return cancelReason;
            },
            addEventListener(type, listener, options) {
                if (type !== "abort" || typeof listener !== "function") return;
                if (aborted) return;
                if (mapHas(abortListeners, listener)) return;
                mapSet(abortListeners, listener, { listener });
            },
            removeEventListener(type, listener) {
                if (type !== "abort") return;
                mapDelete(abortListeners, listener);
            },
            onCancel(listener) {
                if (typeof listener !== "function") {
                    throw new NativeTypeError("onCancel listener must be a function");
                }
                if (aborted) {
                    listener(cancelReason);
                    return noop;
                }
                const entry = { fn: listener };
                setAdd(cancelListeners, entry);
                let active = true;
                return () => {
                    if (!active) return;
                    active = false;
                    setDelete(cancelListeners, entry);
                };
            },
            throwIfAborted() {
                if (!aborted) return;
                throw toCancelError(cancelReason);
            },
        };

        function cleanupParent() {
            if (unlinkParent !== null) {
                const fn = unlinkParent;
                unlinkParent = null;
                fn();
            }
        }

        function cancel(reason) {
            if (aborted) return;
            aborted = true;
            cancelReason = reason === undefined ? new CancelledError() : reason;
            try {
                cleanupParent();
            } finally {
                const thrown = [];
                const abortSnapshot = [];
                mapForEach(abortListeners, (entry) => {
                    arrayPush(abortSnapshot, entry);
                });
                mapClear(abortListeners);
                for (let i = 0; i < abortSnapshot.length; i++) {
                    try {
                        abortSnapshot[i].listener();
                    } catch (err) {
                        arrayPush(thrown, err);
                    }
                }
                const cancelSnapshot = [];
                setForEach(cancelListeners, (entry) => {
                    arrayPush(cancelSnapshot, entry);
                });
                setClear(cancelListeners);
                for (let i = 0; i < cancelSnapshot.length; i++) {
                    try {
                        cancelSnapshot[i].fn(cancelReason);
                    } catch (err) {
                        arrayPush(thrown, err);
                    }
                }
                if (thrown.length === 1) {
                    throw thrown[0];
                }
                if (thrown.length > 1) {
                    if (NativeAggregateError !== null) {
                        throw new NativeAggregateError(
                            thrown,
                            "Cancellation listeners threw",
                        );
                    }
                    throw thrown[0];
                }
            }
        }

        if (parentSignal !== undefined) {
            if (parentSignal.aborted) {
                aborted = true;
                cancelReason =
                    parentSignal.reason !== undefined
                        ? parentSignal.reason
                        : new CancelledError();
            } else {
                let parentRegistered = false;
                let parentClosed = false;
                const onParentAbort = () => {
                    const reason =
                        parentSignal.reason !== undefined
                            ? parentSignal.reason
                            : new CancelledError();
                    cancel(reason);
                };
                const detachParent = () => {
                    try {
                        const rm = parentSignal.removeEventListener;
                        if (typeof rm === "function") {
                            uncurry(rm, parentSignal, "abort", onParentAbort);
                        }
                    } catch {
                        // Listener removal is best-effort during teardown.
                    }
                };
                unlinkParent = () => {
                    if (parentClosed) return;
                    parentClosed = true;
                    if (parentRegistered) {
                        parentRegistered = false;
                        detachParent();
                    }
                };
                try {
                    parentSignal.addEventListener("abort", onParentAbort, {
                        __proto__: null,
                        once: true,
                    });
                    parentRegistered = true;
                } catch (err) {
                    parentClosed = true;
                    detachParent();
                    unlinkParent = null;
                    throw err;
                }
                if (aborted || parentClosed) {
                    if (parentRegistered) {
                        parentRegistered = false;
                        detachParent();
                    }
                    parentClosed = true;
                    unlinkParent = null;
                }
            }
        }

        const source = {
            signal,
            cancel,
            unlinkParent: cleanupParent,
        };
        if (symbolDispose !== null) {
            source[symbolDispose] = () => {
                cancel(
                    new CancelledError({
                        __proto__: null,
                        message: "CancellationSource disposed",
                    }),
                );
            };
        }
        return source;
    }

    // -------------------------------------------------------------------------
    // Sync combinators: allSync, allSettledSync, partitionSync
    // -------------------------------------------------------------------------

    function isPlainRecord(value) {
        if (value === null || typeof value !== "object" || isArray(value)) return false;
        const proto = getPrototypeOf(value);
        return proto === NativeObject.prototype || proto === null;
    }

    function requireIterable(results, message) {
        if (
            results === null ||
            results === undefined ||
            (typeof results !== "object" && typeof results !== "function")
        ) {
            throw new NativeTypeError(message);
        }
        let iter;
        try {
            iter = results[symbolIterator];
        } catch {
            throw new NativeTypeError(message);
        }
        if (typeof iter !== "function") {
            throw new NativeTypeError(message);
        }
    }

    /**
     * Synchronously combine an array, iterable, or record of `Result` values,
     * short-circuiting on the first `Fail`.
     */
    function allSync(results) {
        if (results === null || typeof results !== "object") {
            throw new NativeTypeError(
                "allSync expected an array, iterable, or record of Result values",
            );
        }
        let iterable = false;
        try {
            iterable = typeof results[symbolIterator] === "function";
        } catch {
            throw new NativeTypeError(
                "allSync expected an iterable or plain record of Result values",
            );
        }
        if (iterable) {
            const out = [];
            for (const item of results) {
                if (!isResult(item)) {
                    throw new NativeTypeError(
                        "allSync expected every element to be a Result",
                    );
                }
                if (isFail(item)) {
                    return item;
                }
                arrayPush(out, item.value);
            }
            return new Ok(out);
        }
        let plain = false;
        try {
            plain = isPlainRecord(results);
        } catch {
            plain = false;
        }
        if (!plain) {
            throw new NativeTypeError(
                "allSync expected an iterable or plain record of Result values",
            );
        }
        let keys;
        try {
            keys = objectKeys(results);
        } catch {
            throw new NativeTypeError(
                "allSync expected an iterable or plain record of Result values",
            );
        }
        const out = {};
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            let item;
            try {
                item = results[key];
            } catch {
                throw new NativeTypeError(
                    "allSync expected every record value to be a Result",
                );
            }
            if (!isResult(item)) {
                throw new NativeTypeError(
                    "allSync expected every record value to be a Result",
                );
            }
            if (isFail(item)) {
                return item;
            }
            defineOwnData(out, key, item.value, true, true);
        }
        return new Ok(out);
    }

    /** Synchronously collect all `Result` entries from an iterable without short-circuiting. */
    function allSettledSync(results) {
        requireIterable(
            results,
            "allSettledSync expected an iterable of Result values",
        );
        const out = [];
        for (const item of results) {
            if (!isResult(item)) {
                throw new NativeTypeError(
                    "allSettledSync expected every element to be a Result",
                );
            }
            arrayPush(out, item);
        }
        return out;
    }

    /** Synchronously partition an iterable of `Result` values into `{ ok, errors }`. */
    function partitionSync(results) {
        requireIterable(
            results,
            "partitionSync expected an iterable of Result values",
        );
        const okValues = [];
        const errors = [];
        for (const item of results) {
            if (!isResult(item)) {
                throw new NativeTypeError(
                    "partitionSync expected every element to be a Result",
                );
            }
            if (isOk(item)) {
                arrayPush(okValues, item.value);
            } else {
                arrayPush(errors, item.error);
            }
        }
        return { ok: okValues, errors };
    }

    // -------------------------------------------------------------------------
    // Async combinators: all, allSettled, partition
    // -------------------------------------------------------------------------

    function observeBatchPromises(items) {
        if (items === null || items === undefined) return;
        for (let i = 0; i < items.length; i++) {
            const item = items[i];
            if (typeof item !== "function") {
                observePromiseItem(item);
            }
        }
    }

    function classifyEntries(entries, callerName) {
        const n = entries.length;
        const resolved = new NativeArray(n);
        let sawFn = false;
        let sawPromise = false;
        try {
            for (let i = 0; i < n; i++) {
                const entry = entries[i];
                if (typeof entry === "function") {
                    sawFn = true;
                    resolved[i] = entry;
                } else if (hostIsNativePromise(entry)) {
                    sawPromise = true;
                    resolved[i] = entry;
                } else {
                    const probe = probeThenable(entry);
                    if (probe.state === 1) {
                        sawPromise = true;
                        resolved[i] = assimilateThenable(entry, probe.thenFn);
                    } else {
                        throw new NativeTypeError(
                            callerName +
                                " expected task functions or PromiseLike<Result> values",
                        );
                    }
                }
                if (sawFn && sawPromise) {
                    throw new NativeTypeError(
                        callerName +
                            " cannot mix lazy task functions and pre-started promises",
                    );
                }
            }
        } catch (err) {
            for (let j = 0; j < n; j++) {
                const raw = entries[j];
                if (typeof raw === "function") continue;
                const value = resolved[j] !== undefined ? resolved[j] : raw;
                observePromiseItem(value);
            }
            throw err;
        }
        if (sawFn) {
            return { mode: "tasks", entries };
        }
        if (sawPromise) {
            return { mode: "promises", entries: resolved };
        }
        return { mode: "tasks", entries };
    }

    function parseAsyncOptions(options, mode, callerName) {
        if (options !== undefined && options !== null && typeof options !== "object") {
            throw new NativeTypeError(callerName + " options must be an object");
        }
        const rawConcurrency =
            options != null ? readOwn(options, "concurrency") : undefined;
        const signal = options != null ? readOwn(options, "signal") : undefined;

        if (mode === "promises" && rawConcurrency !== undefined) {
            throw new NativeTypeError(
                callerName +
                    " concurrency option is only supported for lazy task functions, not pre-started promises",
            );
        }

        let concurrency = Infinity;
        if (rawConcurrency !== undefined) {
            if (typeof rawConcurrency !== "number") {
                throw new NativeTypeError(callerName + " concurrency must be a number");
            }
            if (
                rawConcurrency !== Infinity &&
                (!numberIsInteger(rawConcurrency) || rawConcurrency < 1)
            ) {
                throw new NativeRangeError(
                    callerName +
                        " concurrency must be a positive integer or Infinity",
                );
            }
            concurrency = rawConcurrency;
        }

        if (signal !== undefined) {
            validateAbortSignal(signal);
        }

        return { concurrency, signal };
    }

    function runAsyncBatch(
        entries,
        mode,
        concurrency,
        extSignal,
        shortCircuit,
        buildOk,
        ownedEntries = true,
    ) {
        const n = entries.length;
        if (n === 0) {
            if (extSignal !== undefined && extSignal.aborted) {
                return promiseReject(toCancelError(extSignal.reason));
            }
            return promiseResolve(buildOk([]));
        }

        if (extSignal !== undefined && extSignal.aborted) {
            return promiseReject(toCancelError(extSignal.reason));
        }

        let source;
        try {
            source = createInternalCancellationSource(undefined);
        } catch (err) {
            throw err;
        }

        return new NativePromise((resolve, reject) => {
            let stopping = false;
            let settled = false;
            let abandonOnCancel = false;
            let outcomeKind = "";
            let outcomeValue;
            let completed = 0;
            let active = 0;
            let nextIdx = 0;
            const results = new NativeArray(n);
            const limit =
                mode === "tasks"
                    ? concurrency === Infinity
                        ? n
                        : mathMin(concurrency, n)
                    : n;
            let unsubCancel = noop;

            function unlink() {
                if (typeof source.unlinkParent === "function") {
                    source.unlinkParent();
                }
            }

            function clearResults() {
                for (let i = 0; i < results.length; i++) results[i] = undefined;
                results.length = 0;
            }

            function maybeFinish() {
                if (settled) return;
                if (mode === "tasks") {
                    if (!stopping) return;
                    if (active > 0 && !abandonOnCancel) return;
                } else {
                    if (!stopping) return;
                }
                settled = true;
                if (outcomeKind !== "ok") {
                    clearResults();
                }
                if (ownedEntries) {
                    entries.length = 0;
                }
                // Listener removal is cleanup. A throwing AbortSignal must not
                // mark the batch settled and then skip both settlers.
                try {
                    unsubCancel();
                } catch {
                    // Preserve the primary outcome.
                }
                try {
                    unlink();
                } catch {
                    // Preserve the primary outcome.
                }
                if (outcomeKind === "reject") {
                    reject(outcomeValue);
                } else {
                    resolve(outcomeValue);
                }
            }

            function finishReject(err) {
                if (stopping) {
                    maybeFinish();
                    return;
                }
                stopping = true;
                outcomeKind = "reject";
                outcomeValue = err;
                clearResults();
                try {
                    source.cancel(err);
                } catch {
                    // Preserve primary failure if listener throws.
                }
                maybeFinish();
            }

            function failSetup(err) {
                if (settled) return;
                stopping = true;
                outcomeKind = "reject";
                outcomeValue = err;
                clearResults();
                try {
                    source.cancel(err);
                } catch {
                    // Preserve the setup error if a listener throws.
                }
                maybeFinish();
            }

            function finishFail(failRes) {
                if (stopping) {
                    maybeFinish();
                    return;
                }
                stopping = true;
                outcomeKind = "fail";
                outcomeValue = failRes;
                clearResults();
                try {
                    source.cancel(failRes.error);
                } catch {
                    // Preserve primary Fail if listener throws.
                }
                maybeFinish();
            }

            if (extSignal !== undefined) {
                let addListener = null;
                let bridgeFired = false;
                let externalRegistered = false;
                const onExternalAbort = () => {
                    bridgeFired = true;
                    if (settled) return;
                    // An external abort releases a batch even when an earlier
                    // failure already set `stopping`: non-cooperative tasks may
                    // never settle, and the earlier failure remains the outcome.
                    abandonOnCancel = true;
                    let rawReason;
                    try {
                        rawReason = extSignal.reason;
                    } catch (err) {
                        rawReason = err;
                    }
                    let reason;
                    try {
                        reason = toCancelError(rawReason);
                    } catch {
                        reason = new CancelledError();
                    }
                    if (!stopping) {
                        stopping = true;
                        outcomeKind = "reject";
                        outcomeValue = reason;
                    }
                    try {
                        source.cancel(reason);
                    } catch {
                        // Preserve the batch outcome if a cancellation listener throws.
                    }
                    maybeFinish();
                };
                const detachExternal = () => {
                    if (!externalRegistered) return;
                    externalRegistered = false;
                    try {
                        const rm = extSignal.removeEventListener;
                        if (typeof rm === "function") {
                            uncurry(rm, extSignal, "abort", onExternalAbort);
                        }
                    } catch {
                        // Removal is best-effort during settlement.
                    }
                };
                try {
                    addListener = extSignal.addEventListener;
                } catch (err) {
                    failSetup(err);
                }
                if (!settled) {
                    if (typeof addListener !== "function") {
                        failSetup(
                            new NativeTypeError(
                                "signal.addEventListener must be a function",
                            ),
                        );
                    } else {
                        try {
                            uncurry(addListener, extSignal, "abort", onExternalAbort, {
                                __proto__: null,
                                once: true,
                            });
                            externalRegistered = true;
                        } catch (err) {
                            // Roll back a listener that may have been attached
                            // before the signal threw.
                            detachExternal();
                            try {
                                const rm = extSignal.removeEventListener;
                                if (typeof rm === "function") {
                                    uncurry(rm, extSignal, "abort", onExternalAbort);
                                }
                            } catch {
                                // Best-effort rollback.
                            }
                            failSetup(err);
                        }
                    }
                }
                if (!settled && externalRegistered) {
                    unsubCancel = detachExternal;
                    let abortedNow = false;
                    try {
                        abortedNow = extSignal.aborted === true;
                    } catch (err) {
                        failSetup(err);
                    }
                    if (!settled && (abortedNow || bridgeFired)) {
                        if (!bridgeFired) onExternalAbort();
                    }
                }
                if (settled && externalRegistered) {
                    detachExternal();
                }
            }

            function handleItemResult(idx, res) {
                active -= 1;
                if (stopping) {
                    maybeFinish();
                    return;
                }
                if (!isResult(res)) {
                    finishReject(
                        new Panic(
                            "Async Result combinator expected every task/promise to resolve to a Result",
                        ),
                    );
                    return;
                }
                if (shortCircuit && isFail(res)) {
                    finishFail(res);
                    return;
                }
                results[idx] = res;
                completed += 1;
                if (completed === n) {
                    stopping = true;
                    outcomeKind = "ok";
                    outcomeValue = buildOk(results);
                    maybeFinish();
                    return;
                }
                if (mode === "tasks") {
                    pumpTasks();
                }
            }

            function handleItemReject(err) {
                if (stopping) {
                    maybeFinish();
                    return;
                }
                finishReject(toDefect(err));
            }

            function pumpTasks() {
                while (!stopping && active < limit && nextIdx < n) {
                    const idx = nextIdx;
                    nextIdx += 1;
                    active += 1;
                    let p;
                    try {
                        const task = entries[idx];
                        p = promiseResolve(task(source.signal));
                    } catch (err) {
                        active -= 1;
                        handleItemReject(err);
                        return;
                    }
                    promiseThen(
                        p,
                        (res) => handleItemResult(idx, res),
                        (err) => {
                            active -= 1;
                            handleItemReject(err);
                        },
                    );
                }
            }

            if (!settled && !stopping) {
                if (mode === "promises") {
                    active = n;
                    for (let i = 0; i < n; i++) {
                        const idx = i;
                        const p = promiseResolve(entries[idx]);
                        promiseThen(
                            p,
                            (res) => handleItemResult(idx, res),
                            (err) => {
                                active -= 1;
                                handleItemReject(err);
                            },
                        );
                    }
                } else {
                    pumpTasks();
                }
            }
        });
    }

    function collectIterableEntries(inputs, callerName) {
        const entries = [];
        try {
            for (const item of inputs) {
                arrayPush(entries, item);
            }
        } catch (err) {
            observeBatchPromises(entries);
            throw err;
        }
        return entries;
    }

    function prepareAsyncInputs(entries, options, callerName) {
        const classified =
            entries.length === 0
                ? { mode: "tasks", entries }
                : classifyEntries(entries, callerName);
        if (classified.mode === "promises") {
            observeBatchPromises(classified.entries);
        }
        const parsed = parseAsyncOptions(options, classified.mode, callerName);
        return {
            mode: classified.mode,
            entries: classified.entries,
            concurrency: parsed.concurrency,
            signal: parsed.signal,
        };
    }

    /**
     * Async-first `all`: runs lazy task functions (with optional `concurrency`) or
     * awaits pre-started `PromiseLike<Result>` values, preserving tuple/array/record
     * shape and short-circuiting on the first `Fail`. Validation failures reject
     * with `TypeError`/`RangeError` (never throw synchronously).
     */
    async function all(inputs, options) {
        if (inputs === null || typeof inputs !== "object") {
            throw new NativeTypeError(
                "all expected an array, iterable, or record of tasks or promises",
            );
        }

        let isIterable = false;
        try {
            isIterable = typeof inputs[symbolIterator] === "function";
        } catch {
            throw new NativeTypeError(
                "all expected an iterable or plain record of tasks or promises",
            );
        }
        let keys = null;
        let entries = [];

        if (isIterable) {
            entries = collectIterableEntries(inputs, "all");
        } else {
            let plain = false;
            try {
                plain = isPlainRecord(inputs);
            } catch {
                plain = false;
            }
            if (!plain) {
                throw new NativeTypeError(
                    "all expected an iterable or plain record of tasks or promises",
                );
            }
            try {
                keys = objectKeys(inputs);
            } catch {
                throw new NativeTypeError(
                    "all expected an iterable or plain record of tasks or promises",
                );
            }
            try {
                for (let i = 0; i < keys.length; i++) {
                    arrayPush(entries, inputs[keys[i]]);
                }
            } catch (err) {
                observeBatchPromises(entries);
                throw err;
            }
        }

        const prepared = prepareAsyncInputs(entries, options, "all");
        const { mode, concurrency, signal } = prepared;
        const batchEntries = prepared.entries;
        return runAsyncBatch(
            batchEntries,
            mode,
            concurrency,
            signal,
            true,
            (results) => {
                if (keys === null) {
                    const values = new NativeArray(results.length);
                    for (let i = 0; i < results.length; i++) {
                        values[i] = results[i].value;
                    }
                    return new Ok(values);
                }
                const out = {};
                let rIdx = 0;
                for (let i = 0; i < keys.length; i++) {
                    const key = keys[i];
                    defineOwnData(out, key, results[rIdx].value, true, true);
                    rIdx += 1;
                }
                return new Ok(out);
            },
            true,
        );
    }

    /**
     * Async-first `allSettled`: runs lazy task functions or awaits pre-started
     * `PromiseLike<Result>` values without short-circuiting on `Fail`.
     * Validation failures reject with `TypeError`/`RangeError`.
     */
    async function allSettled(inputs, options) {
        requireIterable(
            inputs,
            "allSettled expected an iterable of tasks or promises",
        );
        const entries = collectIterableEntries(inputs, "allSettled");
        const prepared = prepareAsyncInputs(entries, options, "allSettled");
        return runAsyncBatch(
            prepared.entries,
            prepared.mode,
            prepared.concurrency,
            prepared.signal,
            false,
            (results) => results,
        );
    }

    /**
     * Async-first `partition`: runs lazy task functions or awaits pre-started
     * `PromiseLike<Result>` values and partitions outcomes into `{ ok, errors }`.
     * Validation failures reject with `TypeError`/`RangeError`.
     */
    async function partition(inputs, options) {
        requireIterable(
            inputs,
            "partition expected an iterable of tasks or promises",
        );
        const entries = collectIterableEntries(inputs, "partition");
        const prepared = prepareAsyncInputs(entries, options, "partition");
        return runAsyncBatch(
            prepared.entries,
            prepared.mode,
            prepared.concurrency,
            prepared.signal,
            false,
            (results) => {
                const okValues = [];
                const errors = [];
                for (let i = 0; i < results.length; i++) {
                    const res = results[i];
                    if (isOk(res)) {
                        arrayPush(okValues, res.value);
                    } else {
                        arrayPush(errors, res.error);
                    }
                }
                return { ok: okValues, errors };
            },
        );
    }

    return freeze({
        Fail,
        Ok,
        Result,
        ResultError,
        all,
        allSettled,
        allSettledSync,
        allSync,
        fail,
        failFrom,
        fromNullable,
        fromPredicate,
        gen,
        isFail,
        isOk,
        isResult,
        match,
        ok,
        partition,
        partitionSync,
        step,
        tryCatch,
        tryCatchSync,
    });
}
