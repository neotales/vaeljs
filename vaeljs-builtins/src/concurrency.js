function installVaelConcurrency(host, promiseHooks) {
    "use strict";

    const NativeError = Error;
    const NativeTypeError = TypeError;
    const NativeRangeError = RangeError;
    const NativeArray = Array;
    const NativePromise = Promise;
    const NativeSymbol = Symbol;
    const NativeAggregateError =
        typeof AggregateError === "function" ? AggregateError : null;
    const NativeSuppressedError =
        typeof SuppressedError === "function" ? SuppressedError : null;
    const defineProperty = Object.defineProperty;
    const setPrototypeOf = Object.setPrototypeOf;
    const freeze = Object.freeze;
    const create = Object.create;
    const hasOwn =
        typeof Object.hasOwn === "function"
            ? Object.hasOwn
            : Function.prototype.call.bind(Object.prototype.hasOwnProperty);
    const arrayPush = Function.prototype.call.bind(Array.prototype.push);
    const arraySlice = Function.prototype.call.bind(Array.prototype.slice);
    const arraySplice = Function.prototype.call.bind(Array.prototype.splice);
    const arrayIsArray = Array.isArray;
    const makeWeakSet = WeakSet;
    const weakSetHas = Function.prototype.call.bind(WeakSet.prototype.has);
    const weakSetAdd = Function.prototype.call.bind(WeakSet.prototype.add);
    const makeWeakMap = WeakMap;
    const weakMapGet = Function.prototype.call.bind(WeakMap.prototype.get);
    const weakMapHas = Function.prototype.call.bind(WeakMap.prototype.has);
    const weakMapSet = Function.prototype.call.bind(WeakMap.prototype.set);
    const makeSet = Set;
    const NativeSet = makeSet;
    const setAdd = Function.prototype.call.bind(NativeSet.prototype.add);
    const setDelete = Function.prototype.call.bind(NativeSet.prototype.delete);
    const setClear = Function.prototype.call.bind(NativeSet.prototype.clear);
    const setForEach = Function.prototype.call.bind(NativeSet.prototype.forEach);
    const NativeMap = Map;
    const mapSet = Function.prototype.call.bind(NativeMap.prototype.set);
    const mapGet = Function.prototype.call.bind(NativeMap.prototype.get);
    const mapDelete = Function.prototype.call.bind(NativeMap.prototype.delete);
    const mapHas = Function.prototype.call.bind(NativeMap.prototype.has);
    const mapClear = Function.prototype.call.bind(NativeMap.prototype.clear);
    const mapForEach = Function.prototype.call.bind(NativeMap.prototype.forEach);
    const toNativeString = String;
    const numberIsInteger = Number.isInteger;
    const numberIsFinite = Number.isFinite;
    const mathMin = Math.min;
    const mathMax = Math.max;
    const promiseResolve = NativePromise.resolve.bind(NativePromise);
    const promiseReject = NativePromise.reject.bind(NativePromise);
    const promiseAllSettled = NativePromise.allSettled.bind(NativePromise);
    const promiseThen = Function.prototype.call.bind(NativePromise.prototype.then);
    const captureStackTrace = NativeError.captureStackTrace;
    const symbolIterator = NativeSymbol.iterator;
    const symbolAsyncIterator = NativeSymbol.asyncIterator;
    const symbolDispose =
        typeof NativeSymbol.dispose === "symbol" ? NativeSymbol.dispose : null;
    const symbolAsyncDispose =
        typeof NativeSymbol.asyncDispose === "symbol" ? NativeSymbol.asyncDispose : null;
    const uncurry = Function.prototype.call.bind(Function.prototype.call);
    const toBoolean = Boolean;
    const NativeWeakRef = typeof WeakRef === "function" ? WeakRef : null;

    if (!host || typeof host !== "object") {
        throw new NativeTypeError("vael:concurrency host must be an object");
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
        typeof errMod.CancelledError !== "function" ||
        typeof errMod.TimeoutError !== "function" ||
        typeof errMod.CancelledError.is !== "function" ||
        typeof errMod.TimeoutError.is !== "function"
    ) {
        throw new NativeTypeError(
            "vael:concurrency host requires vael:error exports (CancelledError, TimeoutError)",
        );
    }

    const CancelledError = errMod.CancelledError;
    const TimeoutError = errMod.TimeoutError;
    const isCancelledError = CancelledError.is.bind(CancelledError);
    const TaggedError = typeof errMod.TaggedError === "function" ? errMod.TaggedError : null;

    let resMod = null;
    if (typeof host.results === "object" && host.results !== null) {
        resMod = host.results;
    } else if (typeof host.getModule === "function") {
        try {
            const candidate = host.getModule("vael:results");
            if (candidate && typeof candidate === "object") {
                resMod = candidate;
            }
        } catch {
            resMod = null;
        }
    }

    const hostIsNativePromise =
        typeof host.isNativePromise === "function" ? host.isNativePromise : () => false;
    const hostCreateTimer =
        typeof host.createTimer === "function" ? host.createTimer : null;
    const hostCancelTimer =
        typeof host.cancelTimer === "function" ? host.cancelTimer : null;
    const hasTimers = hostCreateTimer !== null && hostCancelTimer !== null;

    const MAX_TIMER_MS = 2147483647;
    const DEFAULT_MAX_WAITERS = 65536;
    const SIGNAL_TOKEN = NativeSymbol("vael.concurrency.signal");
    const closeCancelErrors = new makeWeakSet();
    const cascadeCancelErrors = new makeWeakSet();
    const concurrencyErrors = new makeWeakSet();
    const sourceUnlinkers = new makeWeakMap();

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

    function createWaiterRing() {
        return { __proto__: null, head: null, tail: null, count: 0 };
    }
    function ringPush(list, waiter) {
        waiter.prev = list.tail;
        waiter.next = null;
        waiter.linked = true;
        if (list.tail !== null) list.tail.next = waiter;
        else list.head = waiter;
        list.tail = waiter;
        list.count += 1;
    }
    function ringPeek(list) {
        return list.head;
    }
    function ringUnlink(list, waiter) {
        if (!waiter.linked) return false;
        waiter.linked = false;
        const prev = waiter.prev;
        const next = waiter.next;
        if (prev !== null) prev.next = next;
        else list.head = next;
        if (next !== null) next.prev = prev;
        else list.tail = prev;
        waiter.prev = null;
        waiter.next = null;
        list.count -= 1;
        return true;
    }
    function ringShift(list) {
        const waiter = list.head;
        if (waiter === null) return null;
        ringUnlink(list, waiter);
        return waiter;
    }
    function ringRemove(list, waiter) {
        return ringUnlink(list, waiter);
    }
    function ringClear(list) {
        const out = [];
        let current = list.head;
        list.head = null;
        list.tail = null;
        list.count = 0;
        while (current !== null) {
            const next = current.next;
            current.prev = null;
            current.next = null;
            current.linked = false;
            arrayPush(out, current);
            current = next;
        }
        return out;
    }
    function validateMaxWaiters(raw, callerName) {
        if (raw === undefined) return DEFAULT_MAX_WAITERS;
        if (raw === Infinity) return Infinity;
        if (typeof raw !== "number" || !numberIsInteger(raw) || raw < 1) {
            throw new ConcurrencyError(
                "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                callerName + " maxWaiters must be a positive integer",
            );
        }
        return raw;
    }
    function parseWaitTimeout(options, callerName) {
        const raw = options != null ? readOwn(options, "timeoutMs") : undefined;
        if (raw === undefined) return undefined;
        return validateTimeoutRange(raw, callerName + " timeoutMs");
    }
    function probeThenable(value) {
        if (value === null || (typeof value !== "object" && typeof value !== "function")) {
            return { state: 0 };
        }
        let thenFn;
        try {
            thenFn = value.then;
        } catch (error) {
            return { state: 2, error };
        }
        if (typeof thenFn === "function") return { state: 1, thenFn };
        return { state: 0 };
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
    function armWaitTimeout(timeoutMs, onFire) {
        if (timeoutMs === undefined) return noop;
        if (!hasTimers) {
            throw new ConcurrencyError(
                "VAEL_CONCURRENCY_NO_TIMER",
                "Timers are not available in this runtime",
            );
        }
        let fired = false;
        let handle = null;
        try {
            handle = hostCreateTimer(timeoutMs, () => {
                if (fired) return;
                fired = true;
                onFire();
            });
        } catch (err) {
            throw new ConcurrencyError(
                "VAEL_CONCURRENCY_NO_TIMER",
                "Could not create timeout timer",
                { __proto__: null, cause: err },
            );
        }
        return () => {
            if (fired) return;
            fired = true;
            safeCancelTimer(handle);
        };
    }

    function assertOptionalOptions(options, name) {
        if (options !== undefined && options !== null && typeof options !== "object") {
            throw new NativeTypeError(name + " options must be an object when provided");
        }
    }

    function isPromiseLike(value) {
        if (value === null || (typeof value !== "object" && typeof value !== "function")) {
            return false;
        }
        try {
            return typeof value.then === "function";
        } catch {
            return false;
        }
    }

    function safeCancelTimer(handle) {
        if (hostCancelTimer === null || handle === undefined || handle === null) return;
        try {
            hostCancelTimer(handle);
        } catch {
            // Ignore already-fired or unknown timer handles.
        }
    }

    function makeAggregate(errors, message) {
        if (NativeAggregateError !== null) {
            return new NativeAggregateError(errors, message);
        }
        const err = new NativeError(message);
        defineOwnData(err, "errors", errors, true, true);
        return err;
    }

    function combineErrors(primary, suppressed) {
        if (NativeSuppressedError !== null) {
            return new NativeSuppressedError(
                suppressed,
                primary,
                "An error was suppressed during cleanup",
            );
        }
        return makeAggregate([primary, suppressed], "Primary and cleanup errors occurred");
    }

    /**
     * Error raised by `vael:concurrency` primitives for invalid arguments, closed
     * queues/scopes, or unavailable host timers.
     */
    const ConcurrencyErrorBase =
        TaggedError !== null
            ? TaggedError("ConcurrencyError", { code: "VAEL_CONCURRENCY_INVALID_ARGUMENT" })
            : NativeError;
    class ConcurrencyError extends ConcurrencyErrorBase {
        constructor(code, message, options) {
            if (typeof code !== "string" || code.length === 0) {
                throw new NativeTypeError("ConcurrencyError code must be a non-empty string");
            }
            assertOptionalOptions(options, "ConcurrencyError");
            const msg = message === undefined ? code : toNativeString(message);
            const hasCause = options != null && hasOwn(options, "cause");
            if (TaggedError !== null) {
                const props = { __proto__: null, message: msg, code };
                if (hasCause) props.cause = options.cause;
                super(props);
            } else {
                super(msg, hasCause ? { __proto__: null, cause: options.cause } : undefined);
                defineOwnData(this, "name", "ConcurrencyError", false, false, false);
                defineOwnData(this, "code", code, true, false, false);
                if (typeof captureStackTrace === "function" && new.target !== undefined) {
                    captureStackTrace(this, new.target);
                }
                setPrototypeOf(this, new.target.prototype);
            }
            weakSetAdd(concurrencyErrors, this);
        }
    }
    freeze(ConcurrencyError.prototype);
    freeze(ConcurrencyError);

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

    function cancelErrorFromSignal(signal) {
        try {
            return toCancelError(signal.reason);
        } catch {
            return new CancelledError();
        }
    }

    function preAbortRejection(signal) {
        if (signal === undefined) return null;
        try {
            if (signal.aborted) return promiseReject(cancelErrorFromSignal(signal));
        } catch (err) {
            return promiseReject(err);
        }
        return null;
    }

    function validatePositiveLimit(value, name, allowInfinity) {
        if (typeof value !== "number") {
            throw new ConcurrencyError(
                "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                name + " must be a number",
            );
        }
        if (allowInfinity && value === Infinity) {
            return value;
        }
        if (!numberIsInteger(value) || value < 1) {
            throw new ConcurrencyError(
                "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                name + " must be a positive integer" + (allowInfinity ? " or Infinity" : ""),
            );
        }
        return value;
    }

    function validateTimeoutRange(ms, callerName) {
        if (typeof ms !== "number" || !numberIsFinite(ms) || ms < 0 || ms > MAX_TIMER_MS) {
            throw new ConcurrencyError(
                "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                callerName + " ms must be a finite number between 0 and " + MAX_TIMER_MS,
            );
        }
        return ms;
    }

    function requireResultsMod(callerName) {
        if (
            !resMod ||
            typeof resMod.ok !== "function" ||
            typeof resMod.failFrom !== "function"
        ) {
            throw new NativeTypeError(
                callerName + " requires vael:results exports (ok, failFrom) on host",
            );
        }
        return resMod;
    }

    // -------------------------------------------------------------------------
    // CancellationSignal, CancellationSource, linkSignals
    // -------------------------------------------------------------------------

    const signalControllers = new makeWeakMap();

    /**
     * Read-only cancellation token implementing `AbortSignalLike` with
     * `onCancel` subscriptions and `throwIfAborted()`.
     */
    class CancellationSignal {
        #state;

        constructor(token, state) {
            if (token !== SIGNAL_TOKEN) {
                throw new NativeTypeError(
                    "CancellationSignal cannot be constructed directly; use CancellationSource",
                );
            }
            this.#state = state;
            weakMapSet(signalControllers, this, state);
        }

        get aborted() {
            return this.#state.aborted;
        }

        get reason() {
            return this.#state.reason;
        }

        addEventListener(type, listener, _options) {
            if (type !== "abort") return;
            if (
                typeof listener !== "function" &&
                !(
                    listener !== null &&
                    typeof listener === "object" &&
                    typeof listener.handleEvent === "function"
                )
            ) {
                throw new NativeTypeError(
                    "abort listener must be a function or { handleEvent } object",
                );
            }
            const state = this.#state;
            if (state.aborted) return;
            if (mapHas(state.abortListeners, listener)) return;
            mapSet(state.abortListeners, listener, { listener });
        }

        removeEventListener(type, listener) {
            if (type !== "abort") return;
            mapDelete(this.#state.abortListeners, listener);
        }

        onCancel(listener) {
            if (typeof listener !== "function") {
                throw new NativeTypeError("onCancel listener must be a function");
            }
            const state = this.#state;
            if (state.aborted) {
                listener(state.reason);
                return noop;
            }
            const entry = { fn: listener };
            setAdd(state.cancelListeners, entry);
            let active = true;
            return () => {
                if (!active) return;
                active = false;
                setDelete(state.cancelListeners, entry);
            };
        }

        throwIfAborted() {
            if (!this.#state.aborted) return;
            throw toCancelError(this.#state.reason);
        }

        /** Create an already-aborted `CancellationSignal`. */
        static aborted(reason) {
            const source = new CancellationSource();
            source.cancel(reason === undefined ? new CancelledError() : reason);
            return source.signal;
        }

        /** Create a `CancellationSignal` that aborts when any input signal aborts. */
        static any(signals) {
            const source = linkSignals(signals);
            const signal = source.signal;
            const dispose = function dispose() {
                source.cancel(
                    new CancelledError({
                        __proto__: null,
                        message: "Composite cancellation signal disposed",
                    }),
                );
            };
            defineOwnData(signal, "dispose", dispose, false, true);
            if (symbolDispose !== null) {
                defineOwnData(signal, symbolDispose, dispose, false, true);
            }
            return signal;
        }

        /** Create a `CancellationSignal` that aborts with `TimeoutError` after `ms`. */
        static timeout(ms) {
            validateTimeoutRange(ms, "CancellationSignal.timeout");
            if (!hasTimers) {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_NO_TIMER",
                    "Timers are not available in this runtime",
                );
            }
            const source = new CancellationSource();
            let timerHandle = null;
            let fired = false;
            let disposeFn = noop;
            try {
                timerHandle = hostCreateTimer(
                    ms,
                    () => {
                        if (fired) return;
                        fired = true;
                        timerHandle = null;
                        try {
                            source.cancel(new TimeoutError({ __proto__: null, timeoutMs: ms }));
                        } catch {
                            // Ignore listener errors on timer expiry.
                        }
                    },
                    true,
                );
            } catch (err) {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_NO_TIMER",
                    "Could not create timeout timer",
                    { __proto__: null, cause: err },
                );
            }
            const signal = source.signal;
            disposeFn = () => {
                if (fired) return;
                fired = true;
                safeCancelTimer(timerHandle);
                timerHandle = null;
                try {
                    source.cancel(
                        new CancelledError({
                            __proto__: null,
                            message: "Timeout signal disposed",
                        }),
                    );
                } catch {
                    // Ignore listener errors during disposal.
                }
            };
            defineOwnData(signal, "dispose", disposeFn, false, true);
            if (symbolDispose !== null) {
                defineOwnData(signal, symbolDispose, disposeFn, false, true);
            }
            void ms;
            return signal;
        }
    }
    freeze(CancellationSignal.prototype);

    /**
     * Disposable controller for a `CancellationSignal`, optionally linked to a
     * parent `AbortSignalLike` whose listener is automatically unlinked on
     * cancellation or disposal.
     */
    class CancellationSource {
        #state;
        #signal;
        #unlinkFns;

        constructor(options) {
            assertOptionalOptions(options, "CancellationSource");
            const parentSignal = options != null ? readOwn(options, "signal") : undefined;
            if (parentSignal !== undefined) {
                validateAbortSignal(parentSignal);
            }

            const state = {
                aborted: false,
                reason: undefined,
                abortListeners: new NativeMap(),
                cancelListeners: new NativeSet(),
            };
            this.#state = state;
            this.#signal = new CancellationSignal(SIGNAL_TOKEN, state);
            this.#unlinkFns = [];

            const unlinkAll = () => {
                const fns = arraySlice(this.#unlinkFns);
                this.#unlinkFns.length = 0;
                for (let i = 0; i < fns.length; i++) {
                    try {
                        fns[i]();
                    } catch {
                        // Ignore parent removeEventListener errors during teardown.
                    }
                }
            };
            weakMapSet(sourceUnlinkers, this, {
                unlinkAll,
                addUnlink: (fn) => arrayPush(this.#unlinkFns, fn),
            });

            if (parentSignal !== undefined) {
                if (parentSignal.aborted) {
                    state.aborted = true;
                    state.reason =
                        parentSignal.reason !== undefined
                            ? parentSignal.reason
                            : new CancelledError();
                } else {
                    let registered = false;
                    let unlinked = false;
                    const onParentAbort = () => {
                        const reason =
                            parentSignal.reason !== undefined
                                ? parentSignal.reason
                                : new CancelledError();
                        this.cancel(reason);
                    };
                    const detachParent = () => {
                        try {
                            const rm = parentSignal.removeEventListener;
                            if (typeof rm === "function") {
                                uncurry(rm, parentSignal, "abort", onParentAbort);
                            }
                        } catch {
                            // Ignore removal errors during teardown.
                        }
                    };
                    const unlinkParent = () => {
                        if (unlinked) return;
                        unlinked = true;
                        if (registered) {
                            registered = false;
                            detachParent();
                        }
                    };
                    arrayPush(this.#unlinkFns, unlinkParent);
                    try {
                        parentSignal.addEventListener("abort", onParentAbort, {
                            __proto__: null,
                            once: true,
                        });
                        registered = true;
                    } catch (err) {
                        unlinked = true;
                        detachParent();
                        this.#unlinkFns.length = 0;
                        throw err;
                    }
                    if (state.aborted || unlinked) {
                        if (registered) {
                            registered = false;
                            detachParent();
                        }
                        unlinked = true;
                    }
                }
            }
        }

        get signal() {
            return this.#signal;
        }

        cancel(reason) {
            const state = this.#state;
            if (state.aborted) return;
            state.aborted = true;
            state.reason = reason === undefined ? new CancelledError() : reason;

            const unlinker = weakMapGet(sourceUnlinkers, this);
            try {
                if (unlinker) unlinker.unlinkAll();
            } finally {
                const thrown = [];
                const abortKeys = [];
                mapForEach(state.abortListeners, (_entry, listenerKey) => {
                    arrayPush(abortKeys, listenerKey);
                });
                const event = {
                    __proto__: null,
                    type: "abort",
                    target: this.#signal,
                    currentTarget: this.#signal,
                };
                for (let i = 0; i < abortKeys.length; i++) {
                    const key = abortKeys[i];
                    if (!mapHas(state.abortListeners, key)) continue;
                    const entry = mapGet(state.abortListeners, key);
                    mapDelete(state.abortListeners, key);
                    try {
                        if (typeof entry.listener === "function") {
                            uncurry(entry.listener, this.#signal, event);
                        } else {
                            uncurry(entry.listener.handleEvent, entry.listener, event);
                        }
                    } catch (err) {
                        arrayPush(thrown, err);
                    }
                }
                mapClear(state.abortListeners);
                const cancelSnapshot = [];
                setForEach(state.cancelListeners, (entry) => {
                    arrayPush(cancelSnapshot, entry);
                });
                setClear(state.cancelListeners);
                for (let i = 0; i < cancelSnapshot.length; i++) {
                    try {
                        cancelSnapshot[i].fn(state.reason);
                    } catch (err) {
                        arrayPush(thrown, err);
                    }
                }
                if (thrown.length === 1) {
                    throw thrown[0];
                }
                if (thrown.length > 1) {
                    throw makeAggregate(thrown, "Cancellation listeners threw");
                }
            }
        }
    }

    if (symbolDispose !== null) {
        defineOwnData(
            CancellationSource.prototype,
            symbolDispose,
            function disposeCancellationSource() {
                this.cancel(
                    new CancelledError({
                        __proto__: null,
                        message: "CancellationSource disposed",
                    }),
                );
            },
            false,
            true,
        );
    }
    freeze(CancellationSource.prototype);

    /**
     * Create a composite `CancellationSource` that cancels on the first aborted
     * input signal and unlinks all parent listeners when cancelled or disposed.
     */
    function linkSignals(signals) {
        if (
            signals === null ||
            signals === undefined ||
            typeof signals[symbolIterator] !== "function"
        ) {
            throw new NativeTypeError("linkSignals expected an iterable of AbortSignalLike");
        }
        const list = [];
        for (const sig of signals) {
            validateAbortSignal(sig);
            arrayPush(list, sig);
        }

        const source = new CancellationSource();
        for (let i = 0; i < list.length; i++) {
            const sig = list[i];
            if (sig.aborted) {
                source.cancel(
                    sig.reason !== undefined ? sig.reason : new CancelledError(),
                );
                return source;
            }
        }

        const unlinker = weakMapGet(sourceUnlinkers, source);
        for (let i = 0; i < list.length; i++) {
            const sig = list[i];
            let registered = false;
            let fired = false;
            let removed = false;
            const onAbort = () => {
                if (fired) return;
                fired = true;
                source.cancel(
                    sig.reason !== undefined ? sig.reason : new CancelledError(),
                );
            };
            const detach = () => {
                try {
                    const rm = sig.removeEventListener;
                    if (typeof rm === "function") {
                        uncurry(rm, sig, "abort", onAbort);
                    }
                } catch {
                    // Ignore removal errors during teardown.
                }
            };
            const removeListener = () => {
                if (removed) return;
                removed = true;
                if (registered) {
                    registered = false;
                    detach();
                }
            };
            unlinker.addUnlink(removeListener);
            try {
                sig.addEventListener("abort", onAbort, {
                    __proto__: null,
                    once: true,
                });
                registered = true;
            } catch (err) {
                removed = true;
                detach();
                unlinker.unlinkAll();
                throw err;
            }
            if (source.signal.aborted || removed) {
                if (registered) {
                    registered = false;
                    detach();
                }
                removed = true;
                if (source.signal.aborted) {
                    unlinker.unlinkAll();
                    return source;
                }
            }
        }
        return source;
    }

    // -------------------------------------------------------------------------
    // Deferred, Permit, Semaphore, Mutex, Latch, Queue
    // -------------------------------------------------------------------------

    /**
     * Externally resolvable/rejectable Promise wrapper with idempotent `resolve`
     * and `reject` methods returning whether this call settled the deferred.
     */
    class Deferred {
        #promise;
        #resolve;
        #reject;
        #settled;

        constructor() {
            this.#settled = false;
            this.#promise = new NativePromise((resolve, reject) => {
                this.#resolve = resolve;
                this.#reject = reject;
            });
        }

        get promise() {
            return this.#promise;
        }

        get settled() {
            return this.#settled;
        }

        resolve(value) {
            if (this.#settled) return false;
            this.#settled = true;
            this.#resolve(value);
            return true;
        }

        reject(reason) {
            if (this.#settled) return false;
            this.#settled = true;
            this.#reject(reason);
            return true;
        }
    }
    freeze(Deferred.prototype);

    class Permit {
        #released;
        #onRelease;

        constructor(onRelease) {
            this.#released = false;
            this.#onRelease = onRelease;
        }

        get released() {
            return this.#released;
        }

        release() {
            if (this.#released) return;
            this.#released = true;
            const cb = this.#onRelease;
            this.#onRelease = null;
            if (cb !== null) cb();
        }
    }

    if (symbolDispose !== null) {
        defineOwnData(
            Permit.prototype,
            symbolDispose,
            function disposePermit() {
                this.release();
            },
            false,
            true,
        );
    }
    freeze(Permit.prototype);

    function subscribeAbortOnce(signal, onAbort) {
        if (signal === undefined) return noop;
        let registered = false;
        let closed = false;
        const detach = () => {
            try {
                const rm = signal.removeEventListener;
                if (typeof rm === "function") {
                    uncurry(rm, signal, "abort", handler);
                }
            } catch {
                // Isolate listener removal errors from primary outcomes.
            }
        };
        const remove = () => {
            if (!registered) return;
            registered = false;
            detach();
        };
        const unsubscribe = () => {
            if (closed) return;
            closed = true;
            remove();
        };
        const handler = () => {
            if (closed) return;
            closed = true;
            try {
                onAbort();
            } finally {
                remove();
            }
        };
        try {
            signal.addEventListener("abort", handler, {
                __proto__: null,
                once: true,
            });
            registered = true;
        } catch (err) {
            closed = true;
            detach();
            throw err;
        }
        if (closed) {
            remove();
            return noop;
        }
        return unsubscribe;
    }

    /**
     * Counting semaphore with strict head-of-line FIFO waiter scheduling and
     * cancellable `acquire()`.
     */
    class Semaphore {
        #maxPermits;
        #available;
        #waiters;
        #maxWaiters;

        constructor(maxPermitsOrOptions, maybeOptions) {
            let maxPermits = maxPermitsOrOptions;
            let options = maybeOptions;
            if (
                maxPermitsOrOptions !== null &&
                typeof maxPermitsOrOptions === "object"
            ) {
                options = maxPermitsOrOptions;
                maxPermits = readOwn(options, "maxPermits");
            }
            assertOptionalOptions(options, "Semaphore");
            validatePositiveLimit(maxPermits, "Semaphore maxPermits", false);
            this.#maxPermits = maxPermits;
            this.#available = maxPermits;
            this.#waiters = createWaiterRing();
            this.#maxWaiters = validateMaxWaiters(
                options != null ? readOwn(options, "maxWaiters") : undefined,
                "Semaphore",
            );
        }

        get maxPermits() {
            return this.#maxPermits;
        }

        get maxWaiters() {
            return this.#maxWaiters;
        }

        get available() {
            return this.#available;
        }

        get waiting() {
            return this.#waiters.count;
        }

        #validatePermits(permits) {
            const count = permits === undefined ? 1 : permits;
            if (
                typeof count !== "number" ||
                !numberIsInteger(count) ||
                count < 1 ||
                count > this.#maxPermits
            ) {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                    "Semaphore permits must be an integer between 1 and maxPermits",
                );
            }
            return count;
        }

        #releasePermits(count) {
            this.#available += count;
            this.#drainWaiters();
        }

        #drainWaiters() {
            while (this.#waiters.count > 0) {
                const waiter = ringPeek(this.#waiters);
                if (waiter === null || this.#available < waiter.permits) break;
                ringShift(this.#waiters);
                waiter.done = true;
                this.#available -= waiter.permits;
                try {
                    waiter.unsub();
                } catch {
                    // Ignore abort listener removal errors on grant.
                }
                waiter.cancelTimeout();
                waiter.resolve(new Permit(() => this.#releasePermits(waiter.permits)));
            }
        }

        tryAcquire(permits) {
            const count = this.#validatePermits(permits);
            if (this.#waiters.count === 0 && this.#available >= count) {
                this.#available -= count;
                return new Permit(() => this.#releasePermits(count));
            }
            return null;
        }

        acquire(options) {
            let count;
            let signal;
            let timeoutMs;
            try {
                assertOptionalOptions(options, "Semaphore.acquire");
                count = this.#validatePermits(
                    options != null ? readOwn(options, "permits") : undefined,
                );
                signal = options != null ? readOwn(options, "signal") : undefined;
                if (signal !== undefined) {
                    validateAbortSignal(signal);
                }
                timeoutMs = parseWaitTimeout(options, "Semaphore.acquire");
            } catch (err) {
                return promiseReject(err);
            }

            const preAborted = preAbortRejection(signal);
            if (preAborted !== null) return preAborted;

            if (this.#waiters.count === 0 && this.#available >= count) {
                this.#available -= count;
                return promiseResolve(new Permit(() => this.#releasePermits(count)));
            }
            if (this.#waiters.count >= this.#maxWaiters) {
                return promiseReject(
                    new ConcurrencyError(
                        "VAEL_CONCURRENCY_TOO_MANY_WAITERS",
                        "Semaphore waiter limit exceeded",
                    ),
                );
            }

            return new NativePromise((resolve, reject) => {
                const waiter = {
                    permits: count,
                    resolve,
                    reject,
                    unsub: noop,
                    cancelTimeout: noop,
                    prev: null,
                    next: null,
                    linked: false,
                    done: false,
                };
                ringPush(this.#waiters, waiter);
                const failWaiter = (err) => {
                    if (waiter.done) return;
                    waiter.done = true;
                    ringRemove(this.#waiters, waiter);
                    try {
                        waiter.unsub();
                    } catch {
                        // Ignore removal errors.
                    }
                    waiter.cancelTimeout();
                    waiter.unsub = noop;
                    waiter.cancelTimeout = noop;
                    this.#drainWaiters();
                    reject(err);
                };
                if (signal !== undefined) {
                    let unsub;
                    try {
                        unsub = subscribeAbortOnce(signal, () => {
                            failWaiter(cancelErrorFromSignal(signal));
                            this.#drainWaiters();
                        });
                    } catch (err) {
                        failWaiter(err);
                        return;
                    }
                    waiter.unsub = unsub;
                    if (waiter.done) {
                        try {
                            unsub();
                        } catch {
                            // Ignore abort listener removal errors.
                        }
                        waiter.unsub = noop;
                        return;
                    }
                }
                try {
                    waiter.cancelTimeout = armWaitTimeout(timeoutMs, () => {
                        failWaiter(new TimeoutError({ __proto__: null, timeoutMs }));
                        this.#drainWaiters();
                    });
                } catch (err) {
                    failWaiter(err);
                }
            });
        }

        async withPermit(fn, options) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Semaphore.withPermit expected a function");
            }
            const permit = await this.acquire(options);
            try {
                return await fn();
            } finally {
                permit.release();
            }
        }
    }
    freeze(Semaphore.prototype);

    /** Mutual-exclusion lock backed by a 1-permit FIFO `Semaphore`. */
    class Mutex {
        #sem;

        constructor() {
            this.#sem = new Semaphore(1);
        }

        get locked() {
            return this.#sem.available === 0;
        }

        tryAcquire() {
            return this.#sem.tryAcquire(1);
        }

        acquire(options) {
            try {
                assertOptionalOptions(options, "Mutex.acquire");
            } catch (err) {
                return promiseReject(err);
            }
            const signal = options != null ? readOwn(options, "signal") : undefined;
            const timeoutMs = options != null ? readOwn(options, "timeoutMs") : undefined;
            return this.#sem.acquire(
                signal !== undefined || timeoutMs !== undefined
                    ? {
                          __proto__: null,
                          permits: 1,
                          signal,
                          timeoutMs,
                      }
                    : undefined,
            );
        }

        async withLock(fn, options) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Mutex.withLock expected a function");
            }
            assertOptionalOptions(options, "Mutex.withLock");
            const signal = options != null ? readOwn(options, "signal") : undefined;
            const timeoutMs = options != null ? readOwn(options, "timeoutMs") : undefined;
            const permit = await this.acquire(
                signal !== undefined || timeoutMs !== undefined
                    ? { __proto__: null, signal, timeoutMs }
                    : undefined,
            );
            try {
                return await fn();
            } finally {
                permit.release();
            }
        }
    }
    freeze(Mutex.prototype);

    /** Reusable async gate supporting `open()`, `close()`, `release()`, and `wait()`. */
    class Latch {
        #isOpen;
        #waiters;
        #maxWaiters;

        constructor(initialOpen, options) {
            let isOpenArg = initialOpen;
            let opts = options;
            if (initialOpen !== undefined && typeof initialOpen !== "boolean") {
                if (initialOpen !== null && typeof initialOpen === "object") {
                    opts = initialOpen;
                    isOpenArg = readOwn(opts, "initialOpen");
                } else {
                    throw new NativeTypeError("Latch initialOpen must be a boolean");
                }
            }
            if (isOpenArg !== undefined && typeof isOpenArg !== "boolean") {
                throw new NativeTypeError("Latch initialOpen must be a boolean");
            }
            assertOptionalOptions(opts, "Latch");
            this.#isOpen = toBoolean(isOpenArg);
            this.#waiters = createWaiterRing();
            this.#maxWaiters = validateMaxWaiters(
                opts != null ? readOwn(opts, "maxWaiters") : undefined,
                "Latch",
            );
        }

        get isOpen() {
            return this.#isOpen;
        }

        get maxWaiters() {
            return this.#maxWaiters;
        }

        open() {
            if (this.#isOpen) return;
            this.#isOpen = true;
            this.release();
        }

        close() {
            this.#isOpen = false;
        }

        release() {
            if (this.#waiters.count === 0) return;
            const snapshot = ringClear(this.#waiters);
            for (let i = 0; i < snapshot.length; i++) {
                const waiter = snapshot[i];
                waiter.done = true;
                try {
                    waiter.unsub();
                } catch {
                    // Ignore abort listener removal errors.
                }
                waiter.cancelTimeout();
                waiter.resolve(undefined);
            }
        }

        wait(options) {
            let signal;
            let timeoutMs;
            try {
                assertOptionalOptions(options, "Latch.wait");
                signal = options != null ? readOwn(options, "signal") : undefined;
                if (signal !== undefined) {
                    validateAbortSignal(signal);
                }
                timeoutMs = parseWaitTimeout(options, "Latch.wait");
            } catch (err) {
                return promiseReject(err);
            }

            const preAborted = preAbortRejection(signal);
            if (preAborted !== null) return preAborted;
            if (this.#isOpen) {
                return promiseResolve(undefined);
            }
            if (this.#waiters.count >= this.#maxWaiters) {
                return promiseReject(
                    new ConcurrencyError(
                        "VAEL_CONCURRENCY_TOO_MANY_WAITERS",
                        "Latch waiter limit exceeded",
                    ),
                );
            }

            return new NativePromise((resolve, reject) => {
                const waiter = {
                    resolve,
                    reject,
                    unsub: noop,
                    cancelTimeout: noop,
                    prev: null,
                    next: null,
                    linked: false,
                    done: false,
                };
                ringPush(this.#waiters, waiter);
                const failWaiter = (err) => {
                    if (waiter.done) return;
                    waiter.done = true;
                    ringRemove(this.#waiters, waiter);
                    try {
                        waiter.unsub();
                    } catch {
                        // Ignore removal errors.
                    }
                    waiter.cancelTimeout();
                    waiter.unsub = noop;
                    waiter.cancelTimeout = noop;
                    reject(err);
                };
                if (signal !== undefined) {
                    let unsub;
                    try {
                        unsub = subscribeAbortOnce(signal, () => {
                            failWaiter(cancelErrorFromSignal(signal));
                        });
                    } catch (err) {
                        failWaiter(err);
                        return;
                    }
                    waiter.unsub = unsub;
                    if (waiter.done) {
                        try {
                            unsub();
                        } catch {
                            // Ignore abort listener removal errors.
                        }
                        waiter.unsub = noop;
                        return;
                    }
                }
                try {
                    waiter.cancelTimeout = armWaitTimeout(timeoutMs, () => {
                        failWaiter(new TimeoutError({ __proto__: null, timeoutMs }));
                    });
                } catch (err) {
                    failWaiter(err);
                }
            });
        }
    }
    freeze(Latch.prototype);

    /**
     * Bounded async FIFO queue supporting `"block"`, `"drop-newest"`,
     * `"drop-oldest"`, and `"reject"` overflow strategies, backpressure,
     * `close()`, `fail()`, and `[Symbol.asyncIterator]()`.
     */
    class Queue {
        #capacity;
        #overflow;
        #items;
        #head;
        #pushWaiters;
        #takeWaiters;
        #maxWaiters;
        #closed;
        #failed;
        #failError;

        constructor(options) {
            assertOptionalOptions(options, "Queue");
            const rawCap = options != null ? readOwn(options, "capacity") : undefined;
            const capacity = rawCap === undefined ? 64 : rawCap;
            validatePositiveLimit(capacity, "Queue capacity", true);

            const rawOverflow =
                options != null ? readOwn(options, "overflow") : undefined;
            let overflow;
            if (rawOverflow === undefined || rawOverflow === "block") {
                overflow = "block";
            } else if (rawOverflow === "drop-newest") {
                overflow = "drop-newest";
            } else if (rawOverflow === "drop-oldest") {
                overflow = "drop-oldest";
            } else if (rawOverflow === "reject") {
                overflow = "reject";
            } else {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                    "Queue overflow must be 'block', 'drop-newest', 'drop-oldest', or 'reject'",
                );
            }

            this.#capacity = capacity;
            this.#overflow = overflow;
            this.#items = [];
            this.#head = 0;
            this.#pushWaiters = createWaiterRing();
            this.#takeWaiters = createWaiterRing();
            this.#maxWaiters = validateMaxWaiters(
                options != null ? readOwn(options, "maxWaiters") : undefined,
                "Queue",
            );
            this.#closed = false;
            this.#failed = false;
            this.#failError = undefined;
        }

        get capacity() {
            return this.#capacity;
        }

        get maxWaiters() {
            return this.#maxWaiters;
        }

        get size() {
            return this.#items.length - this.#head;
        }

        get closed() {
            return this.#closed;
        }

        #enqueueItem(value) {
            arrayPush(this.#items, value);
        }

        #dequeueItem() {
            const val = this.#items[this.#head];
            this.#items[this.#head] = undefined;
            this.#head += 1;
            if (this.#head > 64 && this.#head * 2 >= this.#items.length) {
                this.#items = arraySlice(this.#items, this.#head);
                this.#head = 0;
            }
            return val;
        }

        #resolveTakeWaiter(waiter, value) {
            waiter.cancelTimeout();
            waiter.resolve({ __proto__: null, value });
            try {
                waiter.unsub();
            } catch {
                // Ignore abort listener removal errors.
            }
        }

        #popTakeWaiterFor(value) {
            if (this.#takeWaiters.count === 0) return false;
            let waiter = ringPeek(this.#takeWaiters);
            while (waiter !== null && waiter.done) {
                ringShift(this.#takeWaiters);
                waiter = ringPeek(this.#takeWaiters);
            }
            if (waiter === null) return false;
            ringShift(this.#takeWaiters);
            waiter.done = true;
            this.#resolveTakeWaiter(waiter, value);
            return true;
        }

        #popPushWaiterForSpace() {
            if (this.#pushWaiters.count === 0) return;
            let waiter = ringPeek(this.#pushWaiters);
            while (waiter !== null && waiter.done) {
                ringShift(this.#pushWaiters);
                waiter = ringPeek(this.#pushWaiters);
            }
            if (waiter === null) return;
            ringShift(this.#pushWaiters);
            waiter.done = true;
            waiter.cancelTimeout();
            this.#enqueueItem(waiter.value);
            waiter.resolve(true);
            try {
                waiter.unsub();
            } catch {
                // Ignore abort listener removal errors.
            }
        }

        tryPush(value) {
            if (this.#closed || this.#failed) {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_CLOSED",
                    "Cannot push to a closed Queue",
                );
            }
            if (this.#popTakeWaiterFor(value)) {
                return true;
            }
            if (this.size < this.#capacity) {
                this.#enqueueItem(value);
                return true;
            }
            if (this.#overflow === "drop-oldest") {
                this.#dequeueItem();
                this.#enqueueItem(value);
                return true;
            }
            return false;
        }

        push(value, options) {
            let signal;
            let timeoutMs;
            try {
                assertOptionalOptions(options, "Queue.push");
                signal = options != null ? readOwn(options, "signal") : undefined;
                if (signal !== undefined) {
                    validateAbortSignal(signal);
                }
                timeoutMs = parseWaitTimeout(options, "Queue.push");
            } catch (err) {
                return promiseReject(err);
            }

            const preAborted = preAbortRejection(signal);
            if (preAborted !== null) return preAborted;
            if (this.#closed || this.#failed) {
                return promiseReject(
                    new ConcurrencyError(
                        "VAEL_CONCURRENCY_CLOSED",
                        "Cannot push to a closed Queue",
                    ),
                );
            }
            if (this.#popTakeWaiterFor(value)) {
                return promiseResolve(true);
            }
            if (this.size < this.#capacity) {
                this.#enqueueItem(value);
                return promiseResolve(true);
            }
            if (this.#overflow === "drop-newest") {
                return promiseResolve(false);
            }
            if (this.#overflow === "drop-oldest") {
                this.#dequeueItem();
                this.#enqueueItem(value);
                return promiseResolve(true);
            }
            if (this.#overflow === "reject") {
                return promiseReject(
                    new ConcurrencyError(
                        "VAEL_CONCURRENCY_FULL",
                        "Queue is full",
                    ),
                );
            }
            if (
                this.#pushWaiters.count + this.#takeWaiters.count >=
                this.#maxWaiters
            ) {
                return promiseReject(
                    new ConcurrencyError(
                        "VAEL_CONCURRENCY_TOO_MANY_WAITERS",
                        "Queue waiter limit exceeded",
                    ),
                );
            }

            return new NativePromise((resolve, reject) => {
                const waiter = {
                    value,
                    resolve,
                    reject,
                    unsub: noop,
                    cancelTimeout: noop,
                    prev: null,
                    next: null,
                    linked: false,
                    done: false,
                };
                ringPush(this.#pushWaiters, waiter);
                const failWaiter = (err) => {
                    if (waiter.done) return;
                    waiter.done = true;
                    ringRemove(this.#pushWaiters, waiter);
                    try {
                        waiter.unsub();
                    } catch {
                        // Ignore removal errors.
                    }
                    waiter.cancelTimeout();
                    waiter.unsub = noop;
                    waiter.cancelTimeout = noop;
                    reject(err);
                };
                if (signal !== undefined) {
                    let unsub;
                    try {
                        unsub = subscribeAbortOnce(signal, () => {
                            failWaiter(cancelErrorFromSignal(signal));
                        });
                    } catch (err) {
                        failWaiter(err);
                        return;
                    }
                    waiter.unsub = unsub;
                    if (waiter.done) {
                        try {
                            unsub();
                        } catch {
                            // Ignore abort listener removal errors.
                        }
                        waiter.unsub = noop;
                        return;
                    }
                }
                try {
                    waiter.cancelTimeout = armWaitTimeout(timeoutMs, () => {
                        failWaiter(new TimeoutError({ __proto__: null, timeoutMs }));
                    });
                } catch (err) {
                    failWaiter(err);
                }
            });
        }

        tryTake() {
            if (this.size > 0) {
                const value = this.#dequeueItem();
                this.#popPushWaiterForSpace();
                return { ok: true, value };
            }
            if (this.#failed) {
                throw this.#failError;
            }
            return { ok: false };
        }

        #takeEnvelope(options, callerName) {
            let signal;
            let timeoutMs;
            try {
                assertOptionalOptions(options, callerName);
                signal = options != null ? readOwn(options, "signal") : undefined;
                if (signal !== undefined) {
                    validateAbortSignal(signal);
                }
                timeoutMs = parseWaitTimeout(options, callerName);
            } catch (err) {
                return promiseReject(err);
            }

            const preAborted = preAbortRejection(signal);
            if (preAborted !== null) return preAborted;
            if (this.size > 0) {
                const value = this.#dequeueItem();
                this.#popPushWaiterForSpace();
                return promiseResolve({ __proto__: null, value });
            }
            if (this.#failed) {
                return promiseReject(this.#failError);
            }
            if (this.#closed) {
                return promiseReject(
                    new ConcurrencyError(
                        "VAEL_CONCURRENCY_CLOSED",
                        "Queue is closed and empty",
                    ),
                );
            }
            if (
                this.#pushWaiters.count + this.#takeWaiters.count >=
                this.#maxWaiters
            ) {
                return promiseReject(
                    new ConcurrencyError(
                        "VAEL_CONCURRENCY_TOO_MANY_WAITERS",
                        "Queue waiter limit exceeded",
                    ),
                );
            }

            return new NativePromise((resolve, reject) => {
                const waiter = {
                    resolve,
                    reject,
                    unsub: noop,
                    cancelTimeout: noop,
                    prev: null,
                    next: null,
                    linked: false,
                    done: false,
                };
                ringPush(this.#takeWaiters, waiter);
                const failWaiter = (err) => {
                    if (waiter.done) return;
                    waiter.done = true;
                    ringRemove(this.#takeWaiters, waiter);
                    try {
                        waiter.unsub();
                    } catch {
                        // Ignore removal errors.
                    }
                    waiter.cancelTimeout();
                    waiter.unsub = noop;
                    waiter.cancelTimeout = noop;
                    reject(err);
                };
                if (signal !== undefined) {
                    let unsub;
                    try {
                        unsub = subscribeAbortOnce(signal, () => {
                            failWaiter(cancelErrorFromSignal(signal));
                        });
                    } catch (err) {
                        failWaiter(err);
                        return;
                    }
                    waiter.unsub = unsub;
                    if (waiter.done) {
                        try {
                            unsub();
                        } catch {
                            // Ignore abort listener removal errors.
                        }
                        waiter.unsub = noop;
                        return;
                    }
                }
                try {
                    waiter.cancelTimeout = armWaitTimeout(timeoutMs, () => {
                        failWaiter(new TimeoutError({ __proto__: null, timeoutMs }));
                    });
                } catch (err) {
                    failWaiter(err);
                }
            });
        }

        /**
         * Dequeue the next item as a raw `{ value }` envelope, waiting until
         * available or rejecting on close/fail/cancel.
         *
         * The returned Promise always resolves with a null-prototype envelope
         * object, so the payload is never assimilated even when
         * `Object.prototype.then` is poisoned or `value` itself is thenable.
         *
         * @param {object} [options]
         * @returns {Promise<{ readonly value: T }>}
         */
        takeEnvelope(options) {
            return this.#takeEnvelope(options, "Queue.takeEnvelope");
        }

        /**
         * Dequeue the next item, waiting until available or rejecting on
         * close/fail/cancel.
         *
         * Native Promise resolution is used, so a thenable payload is
         * assimilated by the returned Promise. Use `takeEnvelope()` to retrieve
         * the raw value without Promise assimilation.
         *
         * @param {object} [options]
         * @returns {Promise<T>}
         */
        take(options) {
            return promiseThen(
                this.#takeEnvelope(options, "Queue.take"),
                (envelope) => envelope.value,
            );
        }

        close() {
            if (this.#closed) return;
            this.#closed = true;
            const pushes = ringClear(this.#pushWaiters);
            for (let i = 0; i < pushes.length; i++) {
                const waiter = pushes[i];
                waiter.done = true;
                try {
                    waiter.unsub();
                } catch {
                    // Ignore removal errors.
                }
                waiter.cancelTimeout();
                waiter.reject(
                    new ConcurrencyError("VAEL_CONCURRENCY_CLOSED", "Queue closed"),
                );
            }
            const takes = ringClear(this.#takeWaiters);
            for (let i = 0; i < takes.length; i++) {
                const waiter = takes[i];
                waiter.done = true;
                try {
                    waiter.unsub();
                } catch {
                    // Ignore removal errors.
                }
                waiter.cancelTimeout();
                waiter.reject(
                    new ConcurrencyError("VAEL_CONCURRENCY_CLOSED", "Queue closed"),
                );
            }
        }

        fail(error) {
            if (this.#failed) return;
            this.#closed = true;
            this.#failed = true;
            this.#failError = error;
            const pushes = ringClear(this.#pushWaiters);
            for (let i = 0; i < pushes.length; i++) {
                const waiter = pushes[i];
                waiter.done = true;
                try {
                    waiter.unsub();
                } catch {
                    // Ignore removal errors.
                }
                waiter.cancelTimeout();
                waiter.reject(
                    new ConcurrencyError("VAEL_CONCURRENCY_CLOSED", "Queue failed", {
                        __proto__: null,
                        cause: error,
                    }),
                );
            }
            const takes = ringClear(this.#takeWaiters);
            for (let i = 0; i < takes.length; i++) {
                const waiter = takes[i];
                waiter.done = true;
                try {
                    waiter.unsub();
                } catch {
                    // Ignore removal errors.
                }
                waiter.cancelTimeout();
                waiter.reject(error);
            }
        }

        [symbolAsyncIterator]() {
            const queue = this;
            const iter = {
                async next() {
                    try {
                        const value = await queue.take();
                        return { done: false, value };
                    } catch (err) {
                        if (
                            !queue.#failed &&
                            weakSetHas(concurrencyErrors, err) &&
                            err.code === "VAEL_CONCURRENCY_CLOSED"
                        ) {
                            return { done: true, value: undefined };
                        }
                        throw err;
                    }
                },
                [symbolAsyncIterator]() {
                    return iter;
                },
            };
            return iter;
        }
    }
    freeze(Queue.prototype);

    // -------------------------------------------------------------------------
    // Scope, Task, scoped
    // -------------------------------------------------------------------------

    function isInternalCancel(err) {
        return (
            err !== null &&
            typeof err === "object" &&
            (weakSetHas(closeCancelErrors, err) || weakSetHas(cascadeCancelErrors, err))
        );
    }

    const scopeInternalCancel = new makeWeakMap();
    const promiseHooksCarrier = promiseHooks && typeof promiseHooks === "object"
        ? promiseHooks
        : null;
    let currentTaskExec = null;

    function captureTaskContext() {
        return currentTaskExec === null ? undefined : currentTaskExec;
    }

    function restoreTaskContext(state) {
        const prev = currentTaskExec;
        currentTaskExec = state === undefined || state === null ? null : state;
        return prev === null ? undefined : prev;
    }

    function isTaskContextActive(state) {
        return state !== undefined && state !== null;
    }

    function installTaskContextHook() {
        try {
            if (promiseHooksCarrier
                && typeof promiseHooksCarrier.get === "function"
                && typeof promiseHooksCarrier.isTrusted === "function") {
                let existing = null;
                try {
                    existing = promiseHooksCarrier.get();
                } catch {
                    existing = null;
                }
                if (existing && promiseHooksCarrier.isTrusted(existing) === true
                    && typeof existing.register === "function") {
                    existing.register(captureTaskContext, restoreTaskContext, isTaskContextActive);
                    return;
                }
            }
            const subs = [];
            const states = new makeWeakMap();
            const internalCallbacks = new makeWeakSet();
            let stackTop = null;
            let scopeSeq = 0;
            let activeRestoreDepth = 0;
            let rootPrevs = null;
            let lastRestored = null;
            // Mutable injection flag stays in this closure. The published
            // registry is frozen so guest code cannot flip it or replace
            // `isInternalCallback`.
            let injecting = false;

            function captureSubscriberState() {
                const m = create(null);
                for (let i = 0; i < subs.length; i += 1) {
                    try {
                        m[i] = subs[i].capture();
                    } catch {
                        m[i] = undefined;
                    }
                }
                return m;
            }

            function subscriberStateActive(m) {
                if (!m) return false;
                for (let i = 0; i < subs.length; i += 1) {
                    const sub = subs[i];
                    let active = m[i] !== undefined;
                    if (sub.isActive) {
                        try {
                            active = sub.isActive(m[i]) === true;
                        } catch {
                            active = false;
                        }
                    }
                    if (active) return true;
                }
                return false;
            }

            function sameCaptured(now, saved) {
                return (
                    now === saved ||
                    (now &&
                        saved &&
                        typeof now === "object" &&
                        typeof saved === "object" &&
                        now.context === saved.context)
                );
            }

            const registry = {
                __proto__: null,
                register(capture, restore, isActive) {
                    if (typeof capture !== "function" || typeof restore !== "function") return;
                    arrayPush(subs, {
                        __proto__: null,
                        capture,
                        restore,
                        isActive: typeof isActive === "function" ? isActive : null,
                    });
                },
                currentScopeSeq() {
                    return scopeSeq;
                },
                isInternalCallback(fn) {
                    try {
                        return weakSetHas(internalCallbacks, fn) === true;
                    } catch {
                        return false;
                    }
                },
                rebindReturnedPromise(promise, seqStart) {
                    if (typeof promise !== "object" || promise === null) return;
                    let stored = null;
                    try {
                        if (weakMapHas(states, promise) !== true) return;
                        stored = weakMapGet(states, promise);
                    } catch {
                        return;
                    }
                    if (!stored || typeof stored.seq !== "number" || !(stored.seq > seqStart)) return;
                    const outer = captureSubscriberState();
                    stored.vals = outer;
                    // Always recompute. An inactive rebind followed by an active
                    // rebind of the same promise must clear `cancelled`.
                    stored.cancelled = !subscriberStateActive(outer);
                },
                __init(promise) {
                    scopeSeq += 1;
                    const seq = scopeSeq;
                    if (subs.length === 0) return;
                    const vals = captureSubscriberState();
                    const stored = create(null);
                    stored.vals = vals;
                    stored.seq = seq;
                    stored.cancelled = false;
                    try {
                        weakMapSet(states, promise, stored);
                    } catch {
                        return;
                    }
                    if (!subscriberStateActive(vals) || injecting || !promise) return;
                    injecting = true;
                    try {
                        const restoreReaction = () => {
                            // A cancelled rebind must not apply any snapshot.
                            // Applying one without scheduling `reset` sticks
                            // that store into the caller's continuation.
                            if (stored.cancelled === true) return;
                            const m = stored.vals;
                            const wasZero = activeRestoreDepth === 0;
                            const prevLast = lastRestored;
                            const prevRoot = rootPrevs;
                            let callPrevs = null;
                            if (wasZero) {
                                rootPrevs = create(null);
                                for (let i = 0; i < subs.length; i += 1) {
                                    try {
                                        rootPrevs[i] = subs[i].restore(m[i]);
                                    } catch {
                                        rootPrevs[i] = undefined;
                                    }
                                }
                            } else {
                                callPrevs = create(null);
                                for (let i = 0; i < subs.length; i += 1) {
                                    try {
                                        callPrevs[i] = subs[i].restore(m[i]);
                                    } catch {
                                        callPrevs[i] = undefined;
                                    }
                                }
                            }
                            lastRestored = m;
                            activeRestoreDepth += 1;
                            // One-shot: a scheduler that both queues `reset` and
                            // throws must not decrement `activeRestoreDepth` twice.
                            let resetDone = false;
                            const reset = () => {
                                if (resetDone) return;
                                resetDone = true;
                                activeRestoreDepth -= 1;
                                if (activeRestoreDepth !== 0) return;
                                const baseline = rootPrevs;
                                const restored = lastRestored;
                                rootPrevs = null;
                                lastRestored = null;
                                if (!baseline || !restored) return;
                                for (let i = subs.length - 1; i >= 0; i -= 1) {
                                    try {
                                        const now = subs[i].capture();
                                        if (sameCaptured(now, restored[i])) subs[i].restore(baseline[i]);
                                    } catch {
                                        // Best-effort context unwind.
                                    }
                                }
                            };
                            weakSetAdd(internalCallbacks, reset);
                            injecting = true;
                            try {
                                promiseHooksCarrier.scheduleMicrotask(reset);
                            } catch (err) {
                                if (!resetDone) {
                                    resetDone = true;
                                    activeRestoreDepth -= 1;
                                    const rollback = activeRestoreDepth === 0 ? rootPrevs : callPrevs;
                                    if (rollback) {
                                        for (let i = subs.length - 1; i >= 0; i -= 1) {
                                            try {
                                                subs[i].restore(rollback[i]);
                                            } catch {
                                                // Best-effort context rollback.
                                            }
                                        }
                                    }
                                    if (activeRestoreDepth === 0) rootPrevs = prevRoot;
                                    lastRestored = prevLast;
                                }
                                throw err;
                            } finally {
                                injecting = false;
                            }
                        };
                        weakSetAdd(internalCallbacks, restoreReaction);
                        const derived = promiseThen(promise, restoreReaction);
                        if (derived) promiseThen(derived, undefined, noop);
                    } catch {
                        // Best-effort context propagation.
                    } finally {
                        injecting = false;
                    }
                },
                __before(promise) {
                    let stored = null;
                    try {
                        stored = weakMapGet(states, promise);
                    } catch {
                        stored = null;
                    }
                    const m = stored && stored.cancelled !== true ? stored.vals : null;
                    if (!m) {
                        stackTop = { __proto__: null, prevs: null, count: 0, prev: stackTop };
                        return;
                    }
                    const prevs = create(null);
                    for (let i = 0; i < subs.length; i += 1) {
                        try {
                            prevs[i] = subs[i].restore(m[i]);
                        } catch {
                            prevs[i] = undefined;
                        }
                    }
                    stackTop = { __proto__: null, prevs, count: subs.length, prev: stackTop };
                },
                __after() {
                    const node = stackTop;
                    if (!node) return;
                    stackTop = node.prev;
                    const prevs = node.prevs;
                    if (!prevs) return;
                    for (let i = node.count - 1; i >= 0; i -= 1) {
                        try {
                            subs[i].restore(prevs[i]);
                        } catch {
                            // Isolate failing context hooks.
                        }
                    }
                },
            };
            // `adopt` freezes with the bootstrap `Object.freeze`. Do not pass
            // this registry through the factory-time `freeze` captured above.
            let published = registry;
            if (promiseHooksCarrier && typeof promiseHooksCarrier.adopt === "function") {
                try {
                    const adopted = promiseHooksCarrier.adopt(registry);
                    if (adopted && promiseHooksCarrier.isTrusted(adopted) === true) {
                        published = adopted;
                    } else if (typeof promiseHooksCarrier.freeze === "function") {
                        promiseHooksCarrier.freeze(registry);
                    }
                } catch {
                    // Fall through to the local registry when adopt fails.
                    if (typeof promiseHooksCarrier.freeze === "function") {
                        try {
                            promiseHooksCarrier.freeze(registry);
                        } catch {
                            // Best-effort freeze when adopt fails.
                        }
                    }
                }
            } else if (promiseHooksCarrier && typeof promiseHooksCarrier.freeze === "function") {
                try {
                    promiseHooksCarrier.freeze(registry);
                } catch {
                    // Best-effort freeze when adopt is unavailable.
                }
            }
            published.register(captureTaskContext, restoreTaskContext, isTaskContextActive);
        } catch {
            // Context tracking is best-effort where no promise hook exists.
        }
    }

    installTaskContextHook();

    /**
     * Structured concurrency scope tracking spawned tasks and LIFO `defer`/`use`
     * cleanups with fail-fast sibling cancellation and deterministic close.
     */
    class Scope {
        #source;
        #sem;
        #closed;
        #closePromise;
        #tasks;
        #cleanups;
        #cleanupErrors;

        constructor(options) {
            assertOptionalOptions(options, "Scope");
            const signal = options != null ? readOwn(options, "signal") : undefined;
            const rawConcurrency =
                options != null ? readOwn(options, "concurrency") : undefined;
            let sem = null;
            if (rawConcurrency !== undefined) {
                validatePositiveLimit(rawConcurrency, "Scope concurrency", true);
                if (rawConcurrency !== Infinity) {
                    sem = new Semaphore(rawConcurrency);
                }
            }
            this.#source = new CancellationSource(
                signal !== undefined ? { __proto__: null, signal } : undefined,
            );
            this.#sem = sem;
            this.#closed = false;
            this.#closePromise = null;
            this.#tasks = new makeSet();
            this.#cleanups = [];
            this.#cleanupErrors = [];

            weakMapSet(scopeInternalCancel, this, (causeErr) => {
                if (!this.#source.signal.aborted) {
                    const cancelErr = new CancelledError({
                        __proto__: null,
                        message: "Scope body failed",
                        cause: causeErr,
                    });
                    weakSetAdd(cascadeCancelErrors, cancelErr);
                    try {
                        this.#source.cancel(cancelErr);
                    } catch (listenerErr) {
                        arrayPush(this.#cleanupErrors, listenerErr);
                    }
                }
            });
        }

        get signal() {
            return this.#source.signal;
        }

        get closed() {
            return this.#closed;
        }

        spawn(fn) {
            if (this.#closed) {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_SCOPE_CLOSED",
                    "Cannot spawn task on a closed Scope",
                );
            }
            if (typeof fn !== "function") {
                throw new NativeTypeError("Scope.spawn expected a function");
            }

            const taskSource = new CancellationSource({
                __proto__: null,
                signal: this.#source.signal,
            });
            const taskUnlinker = weakMapGet(sourceUnlinkers, taskSource);

            let status = "running";
            let observed = false;
            let failureHandled = false;
            let selfCancelled = false;
            let settled = false;

            const record = {
                execPromise: null,
                status: "running",
                scope: this,
                isObserved: () => observed,
            };
            setAdd(this.#tasks, record);
            let recordRemoved = false;
            const removeRecord = () => {
                // Unobserved failures stay in the task set until close() can
                // report them; successful/cancelled/observed tasks are dropped
                // immediately so a long-lived Scope does not retain them.
                const keepForClose =
                    record.status === "failed" && !observed && !failureHandled;
                if (keepForClose) return;
                if (recordRemoved) return;
                recordRemoved = true;
                setDelete(this.#tasks, record);
            };

            let execPromise = (async () => {
                let permit = null;
                try {
                    if (this.#sem !== null) {
                        permit = await this.#sem.acquire({
                            __proto__: null,
                            permits: 1,
                            signal: taskSource.signal,
                        });
                    }
                    taskSource.signal.throwIfAborted();
                    const prevFnTask = currentTaskExec;
                    currentTaskExec = record;
                    let valuePromise;
                    try {
                        valuePromise = fn(taskSource.signal);
                    } finally {
                        currentTaskExec = prevFnTask;
                    }
                    const value = await valuePromise;
                    if (!settled) {
                        settled = true;
                        status = "succeeded";
                        record.status = "succeeded";
                    }
                    return value;
                } catch (err) {
                    if (!settled) {
                        settled = true;
                        const wasCancelled =
                            selfCancelled ||
                            isInternalCancel(err) ||
                            (taskSource.signal.aborted &&
                                (err === taskSource.signal.reason ||
                                    isCancelledError(err)));
                        if (wasCancelled) {
                            status = "cancelled";
                            record.status = "cancelled";
                        } else {
                            status = "failed";
                            record.status = "failed";
                            if (!failureHandled && !this.#closed && !this.#source.signal.aborted) {
                                promiseThen(promiseResolve(undefined), () => {
                                    if (
                                        !failureHandled &&
                                        !this.#closed &&
                                        !this.#source.signal.aborted
                                    ) {
                                        const siblingErr = new CancelledError({
                                            __proto__: null,
                                            message: "Sibling task failed in Scope",
                                            cause: err,
                                        });
                                        weakSetAdd(cascadeCancelErrors, siblingErr);
                                        try {
                                            this.#source.cancel(siblingErr);
                                        } catch (listenerErr) {
                                            arrayPush(this.#cleanupErrors, listenerErr);
                                        }
                                    }
                                });
                            }
                        }
                    }
                    throw err;
                } finally {
                    if (permit !== null) {
                        permit.release();
                    }
                    if (taskUnlinker) {
                        taskUnlinker.unlinkAll();
                    }
                    removeRecord();
                }
            })();

            record.execPromise = execPromise;

            // Observe immediately so unjoined task failures never trigger
            // unhandled-rejection process aborts.
            promiseThen(execPromise, noop, noop);

            // Anti-Thenable Task object: `"then" in task === false`.
            const task = create(null);
            defineProperty(task, "status", {
                __proto__: null,
                get() {
                    return status;
                },
                enumerable: true,
                configurable: true,
            });
            defineOwnData(
                task,
                "join",
                function join() {
                    observed = true;
                    if (settled) removeRecord();
                    return execPromise;
                },
                true,
                true,
            );
            defineOwnData(
                task,
                "result",
                function result() {
                    const r = requireResultsMod("Task.result");
                    observed = true;
                    failureHandled = true;
                    if (settled) removeRecord();
                    return promiseThen(
                        execPromise,
                        (val) => r.ok(val),
                        (err) => r.failFrom(err),
                    );
                },
                true,
                true,
            );
            defineOwnData(
                task,
                "cancel",
                function cancel(reason) {
                    if (!settled) {
                        selfCancelled = true;
                    }
                    taskSource.cancel(reason);
                },
                true,
                true,
            );

            if (symbolAsyncDispose !== null) {
                defineOwnData(
                    task,
                    symbolAsyncDispose,
                    function disposeTask() {
                        if (settled) {
                            return promiseThen(execPromise, noop, noop);
                        }
                        selfCancelled = true;
                        observed = true;
                        let cancelErr;
                        let hasCancelErr = false;
                        try {
                            taskSource.cancel(
                                new CancelledError({
                                    __proto__: null,
                                    message: "Task disposed",
                                }),
                            );
                        } catch (err) {
                            cancelErr = err;
                            hasCancelErr = true;
                        }
                        return promiseThen(
                            execPromise,
                            () => {
                                if (hasCancelErr) throw cancelErr;
                            },
                            () => {
                                if (hasCancelErr) throw cancelErr;
                            },
                        );
                    },
                    false,
                    true,
                );
            }

            return freeze(task);
        }

        defer(cleanup) {
            if (this.#closed) {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_SCOPE_CLOSED",
                    "Cannot register defer on a closed Scope",
                );
            }
            if (typeof cleanup !== "function") {
                throw new NativeTypeError("Scope.defer expected a function");
            }
            arrayPush(this.#cleanups, cleanup);
        }

        use(resource) {
            if (this.#closed) {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_SCOPE_CLOSED",
                    "Cannot register resource on a closed Scope",
                );
            }
            if (resource === null || typeof resource !== "object") {
                throw new NativeTypeError(
                    "Scope.use expected a Disposable or AsyncDisposable resource",
                );
            }
            let disposeFn = null;
            if (symbolAsyncDispose !== null) {
                const candidate = resource[symbolAsyncDispose];
                if (typeof candidate === "function") disposeFn = candidate;
            }
            if (disposeFn === null && symbolDispose !== null) {
                const candidate = resource[symbolDispose];
                if (typeof candidate === "function") disposeFn = candidate;
            }
            if (disposeFn === null) {
                throw new NativeTypeError(
                    "Scope.use expected a resource with [Symbol.dispose] or [Symbol.asyncDispose]",
                );
            }
            arrayPush(this.#cleanups, () => uncurry(disposeFn, resource));
            return resource;
        }

        close() {
            if (
                currentTaskExec !== null &&
                currentTaskExec.scope === this &&
                currentTaskExec.status === "running"
            ) {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_DEADLOCK",
                    "Scope.close() cannot be called from inside a spawned task",
                );
            }
            if (this.#closePromise !== null) {
                return this.#closePromise;
            }
            this.#closed = true;
            const closeDeferred = new Deferred();
            this.#closePromise = closeDeferred.promise;

            promiseThen(
                (async () => {
                    if (!this.#source.signal.aborted) {
                        const closeErr = new CancelledError({
                            __proto__: null,
                            message: "Scope closed",
                        });
                        weakSetAdd(closeCancelErrors, closeErr);
                        try {
                            this.#source.cancel(closeErr);
                        } catch (listenerErr) {
                            arrayPush(this.#cleanupErrors, listenerErr);
                        }
                    } else {
                        const unlinker = weakMapGet(sourceUnlinkers, this.#source);
                        if (unlinker) unlinker.unlinkAll();
                    }

                    const taskRecords = [];
                    setForEach(this.#tasks, (entry) => {
                        arrayPush(taskRecords, entry);
                    });
                    setClear(this.#tasks);
                    const taskPromises = [];
                    for (let i = 0; i < taskRecords.length; i++) {
                        if (taskRecords[i].execPromise !== null) {
                            arrayPush(taskPromises, taskRecords[i].execPromise);
                        }
                    }
                    const settled = await promiseAllSettled(taskPromises);

                    const cleanups = arraySlice(this.#cleanups);
                    this.#cleanups.length = 0;
                    for (let i = cleanups.length - 1; i >= 0; i--) {
                        try {
                            await cleanups[i]();
                        } catch (err) {
                            arrayPush(this.#cleanupErrors, err);
                        }
                    }

                    const taskErrors = [];
                    for (let i = 0; i < settled.length; i++) {
                        const entry = settled[i];
                        if (entry.status !== "rejected") continue;
                        if (taskRecords[i].isObserved()) continue;
                        if (taskRecords[i].status === "cancelled") continue;
                        arrayPush(taskErrors, entry.reason);
                    }

                    const hasPrimary = taskErrors.length > 0;
                    const primary =
                        taskErrors.length === 1
                            ? taskErrors[0]
                            : taskErrors.length > 1
                              ? makeAggregate(taskErrors, "Multiple tasks failed in Scope")
                              : undefined;

                    const cleanupErrors = this.#cleanupErrors;
                    const hasCleanupErr = cleanupErrors.length > 0;
                    const cleanupErr =
                        cleanupErrors.length === 1
                            ? cleanupErrors[0]
                            : cleanupErrors.length > 1
                              ? makeAggregate(cleanupErrors, "Scope cleanup threw")
                              : undefined;
                    this.#cleanupErrors.length = 0;

                    if (hasPrimary && hasCleanupErr) {
                        throw combineErrors(primary, cleanupErr);
                    }
                    if (hasPrimary) {
                        throw primary;
                    }
                    if (hasCleanupErr) {
                        throw cleanupErr;
                    }
                })(),
                (val) => closeDeferred.resolve(val),
                (err) => closeDeferred.reject(err),
            );

            return this.#closePromise;
        }
    }

    if (symbolAsyncDispose !== null) {
        defineOwnData(
            Scope.prototype,
            symbolAsyncDispose,
            function disposeScope() {
                return this.close();
            },
            false,
            true,
        );
    }
    freeze(Scope.prototype);

    /**
     * Create a `Scope`, run `fn(scope)`, cancel siblings if `fn` throws, and
     * deterministically await `scope.close()` in `finally` without masking the
     * primary body error.
     */
    async function scoped(fn, options) {
        if (typeof fn !== "function") {
            throw new NativeTypeError("scoped expected a function");
        }
        const scope = new Scope(options);
        let bodyResult;
        let bodyError;
        let hasBodyError = false;
        try {
            bodyResult = await fn(scope);
        } catch (err) {
            bodyError = err;
            hasBodyError = true;
            const cancelOnErr = weakMapGet(scopeInternalCancel, scope);
            if (cancelOnErr) cancelOnErr(err);
        }

        // The scope's own tasks may have just resumed through promise-hook
        // context restoration; clear any resumed task context before the
        // external close so it is not mistaken for a self-close.
        const prevTaskExec =
            currentTaskExec !== null && currentTaskExec.scope !== scope
                ? currentTaskExec
                : null;
        currentTaskExec = null;
        try {
            await scope.close();
        } catch (closeErr) {
            if (hasBodyError) {
                throw combineErrors(bodyError, closeErr);
            }
            throw closeErr;
        } finally {
            currentTaskExec = prevTaskExec;
        }

        if (hasBodyError) {
            throw bodyError;
        }
        return bodyResult;
    }

    // -------------------------------------------------------------------------
    // Bounded parallel combinators: all, map, allSettled, race, raceOk
    // -------------------------------------------------------------------------

    function collectTasks(tasks, callerName) {
        if (
            tasks === null ||
            tasks === undefined ||
            typeof tasks[symbolIterator] !== "function"
        ) {
            throw new ConcurrencyError(
                "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                callerName + " expected an iterable of task functions",
            );
        }
        let iterator;
        try {
            iterator = uncurry(tasks[symbolIterator], tasks);
        } catch (err) {
            if (weakSetHas(concurrencyErrors, err)) throw err;
            throw new ConcurrencyError(
                "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                callerName + " expected an iterable of task functions",
            );
        }
        const list = [];
        try {
            while (true) {
                const step = uncurry(iterator.next, iterator);
                if (!step || step.done) break;
                const task = step.value;
                if (typeof task !== "function") {
                    throw new ConcurrencyError(
                        "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                        callerName + " expected every element to be a function",
                    );
                }
                arrayPush(list, task);
            }
        } catch (err) {
            if (iterator !== null && typeof iterator === "object") {
                try {
                    const returnFn = iterator.return;
                    if (typeof returnFn === "function") uncurry(returnFn, iterator);
                } catch {
                    // Preserve the primary error when iterator closing throws.
                }
            }
            throw err;
        }
        return list;
    }

    function parseCombinatorOptions(
        options,
        defaultConcurrency,
        allowConcurrency,
        callerName,
        defaultAwaitLosers = true,
    ) {
        assertOptionalOptions(options, callerName);
        const signal = options != null ? readOwn(options, "signal") : undefined;
        if (signal !== undefined) {
            validateAbortSignal(signal);
        }
        let concurrency = defaultConcurrency;
        if (allowConcurrency) {
            const rawConcurrency =
                options != null ? readOwn(options, "concurrency") : undefined;
            if (rawConcurrency !== undefined) {
                concurrency = validatePositiveLimit(
                    rawConcurrency,
                    callerName + " concurrency",
                    true,
                );
            }
        }
        let awaitLosers = defaultAwaitLosers;
        const rawAwait = options != null ? readOwn(options, "awaitLosers") : undefined;
        if (rawAwait !== undefined) {
            if (typeof rawAwait !== "boolean") {
                throw new NativeTypeError(callerName + " awaitLosers must be a boolean");
            }
            awaitLosers = rawAwait;
        }
        return { concurrency, signal, awaitLosers };
    }

    async function runFailFastLazy(taskSource, concurrency, extSignal, awaitLosers) {
        let hasFailure = false;
        let inNext = false;
        let pendingClose = false;
        let pendingPrimaryError;
        let pendingHasFailure = false;
        function performClose(primaryError, hadFailure) {
            if (typeof taskSource.close !== "function") return;
            try {
                taskSource.close(primaryError, hadFailure);
            } catch (err) {
                if (!hadFailure) throw err;
            }
        }
        function flushPendingClose() {
            if (!pendingClose) return;
            pendingClose = false;
            const primaryError = pendingPrimaryError;
            const hadFailure = pendingHasFailure;
            pendingPrimaryError = undefined;
            pendingHasFailure = false;
            performClose(primaryError, hadFailure);
        }
        function closeSource(primaryError, hadFailure) {
            if (inNext) {
                pendingClose = true;
                pendingPrimaryError = primaryError;
                pendingHasFailure = hadFailure;
                return;
            }
            performClose(primaryError, hadFailure);
        }
        let source;
        let cancelledBeforeStart = false;
        let cancelError;
        try {
            if (extSignal !== undefined && extSignal.aborted) {
                hasFailure = true;
                cancelError = toCancelError(extSignal.reason);
                cancelledBeforeStart = true;
            }
            if (!cancelledBeforeStart) {
                source = new CancellationSource(
                    extSignal !== undefined
                        ? { __proto__: null, signal: extSignal }
                        : undefined,
                );
            }
        } catch (err) {
            try {
                closeSource(err, true);
            } catch {
                // Preserve the cancellation-source setup error.
            }
            throw err;
        }
        if (cancelledBeforeStart) {
            closeSource(cancelError, hasFailure);
            throw cancelError;
        }
        const unlinker = weakMapGet(sourceUnlinkers, source);

        const limit =
            concurrency === Infinity ? Infinity : mathMax(1, concurrency);
        const results = [];
        let failed = false;
        let firstError;
        let completed = 0;
        let active = 0;
        let started = 0;
        let done = false;

        await new NativePromise((resolveDone) => {
            let unsubCancel = noop;
            let resolvedDone = false;

            function maybeResolve() {
                if (resolvedDone) return;
                const fatal = failed || source.signal.aborted;
                if (fatal) {
                    if (!awaitLosers || active === 0) {
                        resolvedDone = true;
                        unsubCancel();
                        resolveDone();
                    }
                    return;
                }
                if (done && active === 0) {
                    resolvedDone = true;
                    unsubCancel();
                    resolveDone();
                }
            }

            if (extSignal !== undefined) {
                unsubCancel = source.signal.onCancel((reason) => {
                    if (!failed) {
                        failed = true;
                        hasFailure = true;
                        firstError = toCancelError(reason);
                        closeSource(firstError, hasFailure);
                    }
                    maybeResolve();
                });
            }

            function triggerFailure(err) {
                if (!failed) {
                    failed = true;
                    hasFailure = true;
                    firstError = err;
                    closeSource(err, hasFailure);
                    try {
                        source.cancel(
                            new CancelledError({
                                __proto__: null,
                                message: "Sibling task failed",
                                cause: err,
                            }),
                        );
                    } catch {
                        // Preserve primary failure if listener throws.
                    }
                }
                maybeResolve();
            }

            function pump() {
                while (
                    !failed &&
                    !source.signal.aborted &&
                    !done &&
                    active < limit
                ) {
                    let step;
                    let nextThrew = false;
                    let nextError;
                    inNext = true;
                    try {
                        step = taskSource.next();
                    } catch (err) {
                        nextThrew = true;
                        nextError = err;
                    }
                    inNext = false;
                    if (pendingClose) {
                        try {
                            flushPendingClose();
                        } catch (closeErr) {
                            if (!nextThrew) {
                                nextThrew = true;
                                nextError = closeErr;
                            }
                        }
                    }
                    if (nextThrew) {
                        done = true;
                        triggerFailure(nextError);
                        return;
                    }
                    if (failed || source.signal.aborted) {
                        maybeResolve();
                        return;
                    }
                    if (!step || step.done) {
                        done = true;
                        break;
                    }
                    const task = step.value;
                    if (typeof task !== "function") {
                        done = true;
                        triggerFailure(
                            new ConcurrencyError(
                                "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                                taskSource.callerName +
                                    " expected every element to be a function",
                            ),
                        );
                        return;
                    }
                    const idx = started;
                    started += 1;
                    active += 1;
                    let p;
                    try {
                        p = promiseResolve(task(source.signal));
                    } catch (err) {
                        active -= 1;
                        triggerFailure(err);
                        return;
                    }
                    promiseThen(
                        p,
                        (val) => {
                            active -= 1;
                            if (!failed && !source.signal.aborted) {
                                results[idx] = val;
                                completed += 1;
                            }
                            if (!failed && !source.signal.aborted) {
                                pump();
                            }
                            maybeResolve();
                        },
                        (err) => {
                            active -= 1;
                            triggerFailure(err);
                        },
                    );
                }
                maybeResolve();
            }

            pump();
        });

        if (unlinker) unlinker.unlinkAll();
        if (failed) throw firstError;
        if (source.signal.aborted) throw toCancelError(source.signal.reason);
        void completed;
        return results;
    }

    async function runFailFastBatch(taskFns, concurrency, extSignal, awaitLosers) {
        const n = taskFns.length;
        let index = 0;
        const taskSource = {
            callerName: "all",
            next() {
                if (index >= n) return { done: true, value: undefined };
                const value = taskFns[index];
                index += 1;
                return { done: false, value };
            },
        };
        return runFailFastLazy(taskSource, concurrency, extSignal, awaitLosers);
    }

    function makeIterableTaskSource(tasks, callerName, mapper) {
        let iter = null;
        try {
            if (
                tasks === null ||
                tasks === undefined ||
                typeof tasks[symbolIterator] !== "function"
            ) {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                    callerName + " expected an iterable of task functions",
                );
            }
            iter = uncurry(tasks[symbolIterator], tasks);
        } catch (err) {
            if (weakSetHas(concurrencyErrors, err)) throw err;
            throw new ConcurrencyError(
                "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                callerName + " expected an iterable of task functions",
            );
        }
        let itemIndex = 0;
        let closed = false;
        return {
            callerName,
            next() {
                if (closed) return { done: true, value: undefined };
                const stepResult = uncurry(iter.next, iter);
                if (!stepResult || stepResult.done) {
                    closed = true;
                    return { done: true, value: undefined };
                }
                const index = itemIndex;
                itemIndex += 1;
                if (mapper !== undefined) {
                    const item = stepResult.value;
                    return {
                        done: false,
                        value: (sig) => mapper(item, index, sig),
                    };
                }
                return { done: false, value: stepResult.value };
            },
            close(primaryError, hasFailure) {
                if (closed) return;
                closed = true;
                if (iter === null) return;
                let returnFn;
                try {
                    returnFn = iter.return;
                } catch (err) {
                    if (!hasFailure) throw err;
                    return;
                }
                if (typeof returnFn !== "function") return;
                try {
                    uncurry(returnFn, iter);
                } catch (err) {
                    if (!hasFailure) throw err;
                }
            },
        };
    }

    /**
     * Run task functions in parallel (with optional `concurrency` cap and
     * fail-fast sibling cancellation) and return results in input order.
     */
    async function all(tasks, options) {
        const { concurrency, signal, awaitLosers } = parseCombinatorOptions(
            options,
            Infinity,
            true,
            "all",
        );
        let arrayTasks = false;
        try {
            arrayTasks = arrayIsArray(tasks);
        } catch {
            arrayTasks = false;
        }
        if (arrayTasks) {
            const list = collectTasks(tasks, "all");
            return runFailFastBatch(list, concurrency, signal, awaitLosers);
        }
        const source = makeIterableTaskSource(tasks, "all", undefined);
        return runFailFastLazy(source, concurrency, signal, awaitLosers);
    }

    /**
     * Map `items` through async `fn(item, index, signal)` with bounded
     * concurrency (default `16`) and fail-fast sibling cancellation.
     */
    async function map(items, fn, options) {
        if (typeof fn !== "function") {
            throw new NativeTypeError("map expected a mapper function");
        }
        const { concurrency, signal, awaitLosers } = parseCombinatorOptions(
            options,
            16,
            true,
            "map",
        );
        const source = makeIterableTaskSource(items, "map", fn);
        return runFailFastLazy(source, concurrency, signal, awaitLosers);
    }

    /**
     * Run task functions with optional `concurrency` cap, returning `Result<T, Error>[]`
     * without short-circuiting on task failures.
     */
    async function allSettled(tasks, options) {
        const r = requireResultsMod("allSettled");
        const taskFns = collectTasks(tasks, "allSettled");
        const { concurrency, signal, awaitLosers } = parseCombinatorOptions(
            options,
            Infinity,
            true,
            "allSettled",
        );
        if (signal !== undefined && signal.aborted) {
            throw toCancelError(signal.reason);
        }
        const n = taskFns.length;
        if (n === 0) {
            return [];
        }

        const source = new CancellationSource(
            signal !== undefined ? { __proto__: null, signal } : undefined,
        );
        const unlinker = weakMapGet(sourceUnlinkers, source);

        const limit = concurrency === Infinity ? n : mathMin(concurrency, n);
        const results = new NativeArray(n);
        let aborted = false;
        let abortError;
        let completed = 0;
        let active = 0;
        let nextIdx = 0;

        await new NativePromise((resolveDone) => {
            let unsubCancel = noop;
            let resolvedDone = false;

            function maybeResolve() {
                if (resolvedDone) return;
                if (aborted) {
                    if (!awaitLosers || active === 0) {
                        resolvedDone = true;
                        unsubCancel();
                        resolveDone();
                    }
                    return;
                }
                if (active === 0 && nextIdx >= n) {
                    resolvedDone = true;
                    unsubCancel();
                    resolveDone();
                }
            }

            if (signal !== undefined) {
                unsubCancel = source.signal.onCancel((reason) => {
                    aborted = true;
                    abortError = toCancelError(reason);
                    maybeResolve();
                });
            }

            function pump() {
                while (!aborted && active < limit && nextIdx < n) {
                    const idx = nextIdx;
                    nextIdx += 1;
                    active += 1;
                    let p;
                    try {
                        p = promiseResolve(taskFns[idx](source.signal));
                    } catch (err) {
                        results[idx] = r.failFrom(err);
                        completed += 1;
                        active -= 1;
                        continue;
                    }
                    promiseThen(
                        p,
                        (val) => {
                            results[idx] = r.ok(val);
                            completed += 1;
                            active -= 1;
                            if (!aborted) pump();
                            maybeResolve();
                        },
                        (err) => {
                            results[idx] = r.failFrom(err);
                            completed += 1;
                            active -= 1;
                            if (!aborted) pump();
                            maybeResolve();
                        },
                    );
                }
                maybeResolve();
            }

            pump();
        });

        if (unlinker) unlinker.unlinkAll();

        if (aborted) {
            throw abortError;
        }
        void completed;
        return results;
    }

    /**
     * Race `tasks`, cancelling all remaining tasks when the first task settles
     * and awaiting in-flight settlement before returning or rejecting.
     */
    async function race(tasks, options) {
        const list = collectTasks(tasks, "race");
        const { signal, awaitLosers } = parseCombinatorOptions(
            options,
            Infinity,
            false,
            "race",
            false,
        );
        if (list.length === 0) {
            throw new ConcurrencyError(
                "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                "race expected at least one task",
            );
        }
        if (signal !== undefined && signal.aborted) {
            throw toCancelError(signal.reason);
        }

        const source = new CancellationSource(
            signal !== undefined ? { __proto__: null, signal } : undefined,
        );
        const unlinker = weakMapGet(sourceUnlinkers, source);

        const startedPromises = awaitLosers ? [] : null;
        let won = false;
        let winStatus;
        let winValue;

        await new NativePromise((resolveWinner) => {
            let unsubCancel = noop;
            function finish(status, value) {
                if (won) return;
                won = true;
                winStatus = status;
                winValue = value;
                unsubCancel();
                try {
                    source.cancel(
                        new CancelledError({
                            __proto__: null,
                            message: "Race settled",
                        }),
                    );
                } catch {
                    // Preserve winner outcome if listener throws.
                }
                resolveWinner();
            }

            if (signal !== undefined) {
                unsubCancel = source.signal.onCancel((reason) => {
                    finish("rejected", toCancelError(reason));
                });
            }

            for (let i = 0; i < list.length; i++) {
                if (won) break;
                let p;
                try {
                    p = promiseResolve(list[i](source.signal));
                } catch (err) {
                    finish("rejected", err);
                    break;
                }
                if (startedPromises !== null) arrayPush(startedPromises, p);
                promiseThen(
                    p,
                    (val) => finish("fulfilled", val),
                    (err) => finish("rejected", err),
                );
            }
        });

        if (startedPromises !== null && startedPromises.length > 0) {
            await promiseAllSettled(startedPromises);
        }
        if (unlinker) unlinker.unlinkAll();

        if (winStatus === "fulfilled") {
            return winValue;
        }
        throw winValue;
    }

    /**
     * Race `tasks` for the first fulfillment, cancelling losers and rejecting with
     * `AggregateError` if every task fails.
     */
    async function raceOk(tasks, options) {
        const list = collectTasks(tasks, "raceOk");
        const { signal, awaitLosers } = parseCombinatorOptions(
            options,
            Infinity,
            false,
            "raceOk",
            false,
        );
        const n = list.length;
        if (n === 0) {
            throw new ConcurrencyError(
                "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                "raceOk expected at least one task",
            );
        }
        if (signal !== undefined && signal.aborted) {
            throw toCancelError(signal.reason);
        }

        const source = new CancellationSource(
            signal !== undefined ? { __proto__: null, signal } : undefined,
        );
        const unlinker = weakMapGet(sourceUnlinkers, source);

        const startedPromises = awaitLosers ? [] : null;
        const errors = new NativeArray(n);
        let rejectedCount = 0;
        let settled = false;
        let winStatus;
        let winValue;

        await new NativePromise((resolveWinner) => {
            let unsubCancel = noop;
            function finish(status, value) {
                if (settled) return;
                settled = true;
                winStatus = status;
                winValue = value;
                unsubCancel();
                try {
                    source.cancel(
                        new CancelledError({
                            __proto__: null,
                            message: "raceOk settled",
                        }),
                    );
                } catch {
                    // Preserve outcome if listener throws.
                }
                resolveWinner();
            }

            if (signal !== undefined) {
                unsubCancel = source.signal.onCancel((reason) => {
                    finish("rejected", toCancelError(reason));
                });
            }

            for (let i = 0; i < n; i++) {
                if (settled) break;
                const idx = i;
                let p;
                try {
                    p = promiseResolve(list[idx](source.signal));
                } catch (err) {
                    errors[idx] = err;
                    rejectedCount += 1;
                    if (rejectedCount === n) {
                        finish(
                            "rejected",
                            makeAggregate(errors, "All tasks failed in raceOk"),
                        );
                    }
                    continue;
                }
                if (startedPromises !== null) arrayPush(startedPromises, p);
                promiseThen(
                    p,
                    (val) => finish("fulfilled", val),
                    (err) => {
                        if (settled) return;
                        errors[idx] = err;
                        rejectedCount += 1;
                        if (rejectedCount === n) {
                            finish(
                                "rejected",
                                makeAggregate(errors, "All tasks failed in raceOk"),
                            );
                        }
                    },
                );
            }
        });

        if (startedPromises !== null && startedPromises.length > 0) {
            await promiseAllSettled(startedPromises);
        }
        if (unlinker) unlinker.unlinkAll();

        if (winStatus === "fulfilled") {
            return winValue;
        }
        throw winValue;
    }

    // -------------------------------------------------------------------------
    // sleep & timeout
    // -------------------------------------------------------------------------

    /**
     * Asynchronously sleep for `ms` milliseconds using the host timer hook,
     * cancelling the timer immediately if `options.signal` aborts.
     */
    function sleep(ms, options) {
        let signal;
        try {
            assertOptionalOptions(options, "sleep");
            signal = options != null ? readOwn(options, "signal") : undefined;
            if (signal !== undefined) {
                validateAbortSignal(signal);
            }
        } catch (err) {
            return promiseReject(err);
        }

        if (typeof ms !== "number" || !numberIsFinite(ms) || ms < 0 || ms > MAX_TIMER_MS) {
            return promiseReject(
                new ConcurrencyError(
                    "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                    "sleep ms must be a finite number between 0 and " + MAX_TIMER_MS,
                ),
            );
        }

        if (signal !== undefined && signal.aborted) {
            return promiseReject(toCancelError(signal.reason));
        }

        if (!hasTimers) {
            return promiseReject(
                new ConcurrencyError(
                    "VAEL_CONCURRENCY_NO_TIMER",
                    "Timers are not available in this runtime",
                ),
            );
        }

        return new NativePromise((resolve, reject) => {
            let done = false;
            let timerHandle = null;
            let unsub = noop;

            unsub = subscribeAbortOnce(signal, () => {
                if (done) return;
                done = true;
                safeCancelTimer(timerHandle);
                reject(toCancelError(signal.reason));
            });

            if (done) return;

            try {
                timerHandle = hostCreateTimer(ms, () => {
                    if (done) return;
                    done = true;
                    unsub();
                    resolve(undefined);
                });
            } catch (err) {
                if (!done) {
                    done = true;
                    unsub();
                    reject(err);
                }
            }
        });
    }

    /**
     * Race `taskOrPromise` against a `ms` deadline, cancelling the child signal
     * and rejecting with `TimeoutError` on expiration.
     */
    function timeout(taskOrPromise, ms, options) {
        const isFn = typeof taskOrPromise === "function";
        let opPromise = null;
        if (!isFn) {
            if (hostIsNativePromise(taskOrPromise)) {
                opPromise = taskOrPromise;
            } else {
                const probe = probeThenable(taskOrPromise);
                if (probe.state === 1) {
                    opPromise = assimilateThenable(taskOrPromise, probe.thenFn);
                }
            }
        }
        const isProm = !isFn && opPromise !== null;

        const rejectObserved = (err) => {
            if (opPromise !== null) {
                try {
                    promiseThen(opPromise, noop, noop);
                } catch {
                    // Ignore observation errors.
                }
            }
            return promiseReject(err);
        };

        let signal;
        let customMessage;
        let timeoutMs;
        try {
            if (!isFn && !isProm) {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                    "timeout expected a Promise or task function",
                );
            }
            validateTimeoutRange(ms, "timeout");
            assertOptionalOptions(options, "timeout");
            signal = options != null ? readOwn(options, "signal") : undefined;
            if (signal !== undefined) {
                validateAbortSignal(signal);
            }
            const rawMsg = options != null ? readOwn(options, "message") : undefined;
            if (rawMsg !== undefined) {
                customMessage = toNativeString(rawMsg);
            }
        } catch (err) {
            return rejectObserved(err);
        }
        timeoutMs = ms;

        if (signal !== undefined && signal.aborted) {
            return rejectObserved(toCancelError(signal.reason));
        }

        if (!hasTimers) {
            return rejectObserved(
                new ConcurrencyError(
                    "VAEL_CONCURRENCY_NO_TIMER",
                    "Timers are not available in this runtime",
                ),
            );
        }

        let childSource;
        try {
            childSource = new CancellationSource(
                signal !== undefined ? { __proto__: null, signal } : undefined,
            );
        } catch (err) {
            return rejectObserved(err);
        }
        const childUnlinker = weakMapGet(sourceUnlinkers, childSource);

        return new NativePromise((resolve, reject) => {
            let settled = false;
            let timerHandle = null;
            let unsubCancel = noop;

            function cleanup() {
                unsubCancel();
                safeCancelTimer(timerHandle);
                if (childUnlinker) childUnlinker.unlinkAll();
            }

            unsubCancel = childSource.signal.onCancel((reason) => {
                if (settled) return;
                settled = true;
                cleanup();
                reject(toCancelError(reason));
            });

            if (settled) return;

            try {
                timerHandle = hostCreateTimer(timeoutMs, () => {
                    if (settled) return;
                    settled = true;
                    unsubCancel();
                    const timeoutErr = new TimeoutError(
                        customMessage !== undefined
                            ? { __proto__: null, timeoutMs, message: customMessage }
                            : { __proto__: null, timeoutMs },
                    );
                    try {
                        childSource.cancel(timeoutErr);
                    } catch {
                        // Preserve TimeoutError even if a listener throws.
                    }
                    reject(timeoutErr);
                });
            } catch (err) {
                if (!settled) {
                    settled = true;
                    cleanup();
                    reject(err);
                }
                return;
            }

            let resultPromise;
            if (isFn) {
                try {
                    resultPromise = promiseResolve(taskOrPromise(childSource.signal));
                } catch (err) {
                    if (!settled) {
                        settled = true;
                        cleanup();
                        reject(err);
                    }
                    return;
                }
            } else {
                resultPromise = opPromise;
            }

            promiseThen(
                resultPromise,
                (val) => {
                    if (settled) return;
                    settled = true;
                    cleanup();
                    resolve(val);
                },
                (err) => {
                    if (settled) return;
                    settled = true;
                    cleanup();
                    reject(err);
                },
            );
        });
    }

    const mod = create(null);
    mod.CancellationSignal = freeze(CancellationSignal);
    mod.CancellationSource = freeze(CancellationSource);
    mod.ConcurrencyError = ConcurrencyError;
    mod.Deferred = freeze(Deferred);
    mod.Latch = freeze(Latch);
    mod.Mutex = freeze(Mutex);
    mod.Queue = freeze(Queue);
    mod.Scope = freeze(Scope);
    mod.Semaphore = freeze(Semaphore);
    mod.all = freeze(all);
    mod.allSettled = freeze(allSettled);
    mod.hasTimers = hasTimers;
    mod.linkSignals = freeze(linkSignals);
    mod.map = freeze(map);
    mod.race = freeze(race);
    mod.raceOk = freeze(raceOk);
    mod.scoped = freeze(scoped);
    mod.sleep = freeze(sleep);
    mod.timeout = freeze(timeout);
    return freeze(mod);
}
