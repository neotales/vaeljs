function installVaelConcurrency(host) {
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
    const makeWeakSet = WeakSet;
    const weakSetHas = Function.prototype.call.bind(WeakSet.prototype.has);
    const weakSetAdd = Function.prototype.call.bind(WeakSet.prototype.add);
    const makeWeakMap = WeakMap;
    const weakMapGet = Function.prototype.call.bind(WeakMap.prototype.get);
    const weakMapSet = Function.prototype.call.bind(WeakMap.prototype.set);
    const makeSet = Set;
    const NativeSet = makeSet;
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
    const numberIsFinite = Number.isFinite;
    const mathMin = Math.min;
    const promiseResolve = NativePromise.resolve.bind(NativePromise);
    const promiseReject = NativePromise.reject.bind(NativePromise);
    const promiseAllSettled = NativePromise.allSettled.bind(NativePromise);
    const promiseThen = Function.prototype.call.bind(NativePromise.prototype.then);
    const captureStackTrace = NativeError.captureStackTrace;
    const symbolIterator = NativeSymbol.iterator;
    const symbolAsyncIterator = NativeSymbol.asyncIterator;
    const symbolFor = NativeSymbol.for;
    const symbolDispose =
        typeof NativeSymbol.dispose === "symbol" ? NativeSymbol.dispose : null;
    const symbolAsyncDispose =
        typeof NativeSymbol.asyncDispose === "symbol" ? NativeSymbol.asyncDispose : null;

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
    class ConcurrencyError extends NativeError {
        constructor(code, message, options) {
            if (typeof code !== "string" || code.length === 0) {
                throw new NativeTypeError("ConcurrencyError code must be a non-empty string");
            }
            assertOptionalOptions(options, "ConcurrencyError");
            const msg = message === undefined ? code : toNativeString(message);
            const hasCause = options != null && hasOwn(options, "cause");
            super(msg, hasCause ? { __proto__: null, cause: options.cause } : undefined);

            defineOwnData(this, "name", "ConcurrencyError", false, false);
            defineOwnData(this, "code", code, true, false, false);

            if (typeof captureStackTrace === "function" && new.target !== undefined) {
                captureStackTrace(this, new.target);
            }
            setPrototypeOf(this, new.target.prototype);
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
        if (reason instanceof NativeError) {
            return reason;
        }
        if (reason === undefined) {
            return new CancelledError();
        }
        return new CancelledError({ __proto__: null, reason });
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

        addEventListener(type, listener, options) {
            if (type !== "abort" || typeof listener !== "function") return;
            const state = this.#state;
            if (state.aborted) return;
            if (mapHas(state.abortListeners, listener)) return;
            mapSet(state.abortListeners, listener, {
                listener,
                once: Boolean(options && options.once),
            });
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
            return linkSignals(signals).signal;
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
            hostCreateTimer(
                ms,
                () => {
                    try {
                        source.cancel(new TimeoutError({ __proto__: null, timeoutMs: ms }));
                    } catch {
                        // Ignore listener errors on timer expiry.
                    }
                },
                true,
            );
            return source.signal;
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
                    const onParentAbort = () => {
                        const reason =
                            parentSignal.reason !== undefined
                                ? parentSignal.reason
                                : new CancelledError();
                        this.cancel(reason);
                    };
                    arrayPush(this.#unlinkFns, () => {
                        if (typeof parentSignal.removeEventListener === "function") {
                            parentSignal.removeEventListener("abort", onParentAbort);
                        }
                    });
                    parentSignal.addEventListener("abort", onParentAbort, {
                        __proto__: null,
                        once: true,
                    });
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
                const abortSnapshot = [];
                mapForEach(state.abortListeners, (entry) => {
                    arrayPush(abortSnapshot, entry);
                });
                mapClear(state.abortListeners);
                for (let i = 0; i < abortSnapshot.length; i++) {
                    try {
                        abortSnapshot[i].listener();
                    } catch (err) {
                        arrayPush(thrown, err);
                    }
                }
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
            const onAbort = () => {
                source.cancel(
                    sig.reason !== undefined ? sig.reason : new CancelledError(),
                );
            };
            unlinker.addUnlink(() => {
                if (typeof sig.removeEventListener === "function") {
                    sig.removeEventListener("abort", onAbort);
                }
            });
            sig.addEventListener("abort", onAbort, { __proto__: null, once: true });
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
        const handler = () => onAbort();
        signal.addEventListener("abort", handler, { __proto__: null, once: true });
        return () => {
            if (typeof signal.removeEventListener === "function") {
                signal.removeEventListener("abort", handler);
            }
        };
    }

    /**
     * Counting semaphore with strict head-of-line FIFO waiter scheduling and
     * cancellable `acquire()`.
     */
    class Semaphore {
        #maxPermits;
        #available;
        #waiters;

        constructor(maxPermits) {
            validatePositiveLimit(maxPermits, "Semaphore maxPermits", false);
            this.#maxPermits = maxPermits;
            this.#available = maxPermits;
            this.#waiters = [];
        }

        get maxPermits() {
            return this.#maxPermits;
        }

        get available() {
            return this.#available;
        }

        get waiting() {
            return this.#waiters.length;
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
            while (
                this.#waiters.length > 0 &&
                this.#available >= this.#waiters[0].permits
            ) {
                const waiter = this.#waiters[0];
                arraySplice(this.#waiters, 0, 1);
                this.#available -= waiter.permits;
                waiter.unsub();
                waiter.resolve(new Permit(() => this.#releasePermits(waiter.permits)));
            }
        }

        tryAcquire(permits) {
            const count = this.#validatePermits(permits);
            if (this.#waiters.length === 0 && this.#available >= count) {
                this.#available -= count;
                return new Permit(() => this.#releasePermits(count));
            }
            return null;
        }

        acquire(options) {
            let count;
            let signal;
            try {
                assertOptionalOptions(options, "Semaphore.acquire");
                count = this.#validatePermits(
                    options != null ? readOwn(options, "permits") : undefined,
                );
                signal = options != null ? readOwn(options, "signal") : undefined;
                if (signal !== undefined) {
                    validateAbortSignal(signal);
                }
            } catch (err) {
                return promiseReject(err);
            }

            if (signal !== undefined && signal.aborted) {
                return promiseReject(toCancelError(signal.reason));
            }

            if (this.#waiters.length === 0 && this.#available >= count) {
                this.#available -= count;
                return promiseResolve(new Permit(() => this.#releasePermits(count)));
            }

            return new NativePromise((resolve, reject) => {
                const waiter = {
                    permits: count,
                    resolve,
                    reject,
                    unsub: noop,
                };
                arrayPush(this.#waiters, waiter);
                if (signal !== undefined) {
                    waiter.unsub = subscribeAbortOnce(signal, () => {
                        for (let i = 0; i < this.#waiters.length; i++) {
                            if (this.#waiters[i] === waiter) {
                                arraySplice(this.#waiters, i, 1);
                                break;
                            }
                        }
                        waiter.unsub = noop;
                        reject(toCancelError(signal.reason));
                        this.#drainWaiters();
                    });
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
            return this.#sem.acquire(
                signal !== undefined ? { __proto__: null, permits: 1, signal } : undefined,
            );
        }

        async withLock(fn, options) {
            if (typeof fn !== "function") {
                throw new NativeTypeError("Mutex.withLock expected a function");
            }
            assertOptionalOptions(options, "Mutex.withLock");
            const signal = options != null ? readOwn(options, "signal") : undefined;
            const permit = await this.acquire(
                signal !== undefined ? { __proto__: null, signal } : undefined,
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

        constructor(initialOpen) {
            if (initialOpen !== undefined && typeof initialOpen !== "boolean") {
                throw new NativeTypeError("Latch initialOpen must be a boolean");
            }
            this.#isOpen = Boolean(initialOpen);
            this.#waiters = [];
        }

        get isOpen() {
            return this.#isOpen;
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
            if (this.#waiters.length === 0) return;
            const snapshot = arraySlice(this.#waiters);
            this.#waiters.length = 0;
            for (let i = 0; i < snapshot.length; i++) {
                snapshot[i].unsub();
                snapshot[i].resolve(undefined);
            }
        }

        wait(options) {
            let signal;
            try {
                assertOptionalOptions(options, "Latch.wait");
                signal = options != null ? readOwn(options, "signal") : undefined;
                if (signal !== undefined) {
                    validateAbortSignal(signal);
                }
            } catch (err) {
                return promiseReject(err);
            }

            if (signal !== undefined && signal.aborted) {
                return promiseReject(toCancelError(signal.reason));
            }
            if (this.#isOpen) {
                return promiseResolve(undefined);
            }

            return new NativePromise((resolve, reject) => {
                const waiter = { resolve, reject, unsub: noop };
                arrayPush(this.#waiters, waiter);
                if (signal !== undefined) {
                    waiter.unsub = subscribeAbortOnce(signal, () => {
                        for (let i = 0; i < this.#waiters.length; i++) {
                            if (this.#waiters[i] === waiter) {
                                arraySplice(this.#waiters, i, 1);
                                break;
                            }
                        }
                        waiter.unsub = noop;
                        reject(toCancelError(signal.reason));
                    });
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
            this.#pushWaiters = [];
            this.#takeWaiters = [];
            this.#closed = false;
            this.#failed = false;
            this.#failError = undefined;
        }

        get capacity() {
            return this.#capacity;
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

        tryPush(value) {
            if (this.#closed || this.#failed) {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_CLOSED",
                    "Cannot push to a closed Queue",
                );
            }
            if (this.#takeWaiters.length > 0) {
                const waiter = this.#takeWaiters[0];
                arraySplice(this.#takeWaiters, 0, 1);
                waiter.unsub();
                waiter.resolve(value);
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
            try {
                assertOptionalOptions(options, "Queue.push");
                signal = options != null ? readOwn(options, "signal") : undefined;
                if (signal !== undefined) {
                    validateAbortSignal(signal);
                }
            } catch (err) {
                return promiseReject(err);
            }

            if (signal !== undefined && signal.aborted) {
                return promiseReject(toCancelError(signal.reason));
            }
            if (this.#closed || this.#failed) {
                return promiseReject(
                    new ConcurrencyError(
                        "VAEL_CONCURRENCY_CLOSED",
                        "Cannot push to a closed Queue",
                    ),
                );
            }
            if (this.#takeWaiters.length > 0) {
                const waiter = this.#takeWaiters[0];
                arraySplice(this.#takeWaiters, 0, 1);
                waiter.unsub();
                waiter.resolve(value);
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
                        "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                        "Queue is full",
                    ),
                );
            }

            return new NativePromise((resolve, reject) => {
                const waiter = { value, resolve, reject, unsub: noop };
                arrayPush(this.#pushWaiters, waiter);
                if (signal !== undefined) {
                    waiter.unsub = subscribeAbortOnce(signal, () => {
                        for (let i = 0; i < this.#pushWaiters.length; i++) {
                            if (this.#pushWaiters[i] === waiter) {
                                arraySplice(this.#pushWaiters, i, 1);
                                break;
                            }
                        }
                        waiter.unsub = noop;
                        reject(toCancelError(signal.reason));
                    });
                }
            });
        }

        tryTake() {
            if (this.size > 0) {
                const value = this.#dequeueItem();
                if (this.#pushWaiters.length > 0) {
                    const waiter = this.#pushWaiters[0];
                    arraySplice(this.#pushWaiters, 0, 1);
                    waiter.unsub();
                    this.#enqueueItem(waiter.value);
                    waiter.resolve(true);
                }
                return { ok: true, value };
            }
            if (this.#failed) {
                throw this.#failError;
            }
            return { ok: false };
        }

        take(options) {
            let signal;
            try {
                assertOptionalOptions(options, "Queue.take");
                signal = options != null ? readOwn(options, "signal") : undefined;
                if (signal !== undefined) {
                    validateAbortSignal(signal);
                }
            } catch (err) {
                return promiseReject(err);
            }

            if (signal !== undefined && signal.aborted) {
                return promiseReject(toCancelError(signal.reason));
            }
            if (this.size > 0) {
                const value = this.#dequeueItem();
                if (this.#pushWaiters.length > 0) {
                    const waiter = this.#pushWaiters[0];
                    arraySplice(this.#pushWaiters, 0, 1);
                    waiter.unsub();
                    this.#enqueueItem(waiter.value);
                    waiter.resolve(true);
                }
                return promiseResolve(value);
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

            return new NativePromise((resolve, reject) => {
                const waiter = { resolve, reject, unsub: noop };
                arrayPush(this.#takeWaiters, waiter);
                if (signal !== undefined) {
                    waiter.unsub = subscribeAbortOnce(signal, () => {
                        for (let i = 0; i < this.#takeWaiters.length; i++) {
                            if (this.#takeWaiters[i] === waiter) {
                                arraySplice(this.#takeWaiters, i, 1);
                                break;
                            }
                        }
                        waiter.unsub = noop;
                        reject(toCancelError(signal.reason));
                    });
                }
            });
        }

        close() {
            if (this.#closed) return;
            this.#closed = true;
            const pushes = arraySlice(this.#pushWaiters);
            this.#pushWaiters.length = 0;
            for (let i = 0; i < pushes.length; i++) {
                pushes[i].unsub();
                pushes[i].reject(
                    new ConcurrencyError("VAEL_CONCURRENCY_CLOSED", "Queue closed"),
                );
            }
            const takes = arraySlice(this.#takeWaiters);
            this.#takeWaiters.length = 0;
            for (let i = 0; i < takes.length; i++) {
                takes[i].unsub();
                takes[i].reject(
                    new ConcurrencyError("VAEL_CONCURRENCY_CLOSED", "Queue closed"),
                );
            }
        }

        fail(error) {
            if (this.#closed) return;
            this.#closed = true;
            this.#failed = true;
            this.#failError = error;
            const pushes = arraySlice(this.#pushWaiters);
            this.#pushWaiters.length = 0;
            for (let i = 0; i < pushes.length; i++) {
                pushes[i].unsub();
                pushes[i].reject(
                    new ConcurrencyError("VAEL_CONCURRENCY_CLOSED", "Queue failed", {
                        __proto__: null,
                        cause: error,
                    }),
                );
            }
            const takes = arraySlice(this.#takeWaiters);
            this.#takeWaiters.length = 0;
            for (let i = 0; i < takes.length; i++) {
                takes[i].unsub();
                takes[i].reject(error);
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
    const promiseHooksKey = symbolFor("vael.telemetry.promiseHooks");
    const restoreReactionKey = symbolFor("vael.telemetry.restoreReaction");
    const rawQueueMicrotask =
        typeof globalThis === "object" &&
        globalThis !== null &&
        typeof globalThis.queueMicrotask === "function"
            ? globalThis.queueMicrotask
            : null;
    const bootResolvedPromise = promiseResolve(undefined);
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
            if (typeof globalThis !== "object" || globalThis === null) return;
            if (typeof symbolFor !== "function") return;
            const existing = globalThis[promiseHooksKey];
            if (existing && typeof existing.register === "function") {
                existing.register(captureTaskContext, restoreTaskContext, isTaskContextActive);
                return;
            }
            const subs = [];
            const states = new makeWeakMap();
            let stackTop = null;
            const registry = {
                __proto__: null,
                __vaelHookInstalled: false,
                __vaelInjecting: false,
                register(capture, restore, isActive) {
                    if (typeof capture !== "function" || typeof restore !== "function") return;
                    arrayPush(subs, {
                        __proto__: null,
                        capture,
                        restore,
                        isActive: typeof isActive === "function" ? isActive : null,
                    });
                },
                __init(promise) {
                    if (subs.length === 0) return;
                    const m = create(null);
                    for (let i = 0; i < subs.length; i += 1) {
                        try {
                            m[i] = subs[i].capture();
                        } catch {
                            m[i] = undefined;
                        }
                    }
                    try {
                        weakMapSet(states, promise, m);
                    } catch {
                        return;
                    }
                    let anyActive = false;
                    for (let i = 0; i < subs.length; i += 1) {
                        const sub = subs[i];
                        let active = m[i] !== undefined;
                        if (active && sub.isActive) {
                            try {
                                active = sub.isActive(m[i]) === true;
                            } catch {
                                active = false;
                            }
                        }
                        if (active) anyActive = true;
                    }
                    if (!anyActive || registry.__vaelInjecting || !promise) return;
                    registry.__vaelInjecting = true;
                    try {
                        const restoreReaction = () => {
                            const prevs = create(null);
                            for (let i = 0; i < subs.length; i += 1) {
                                try {
                                    prevs[i] = subs[i].restore(m[i]);
                                } catch {
                                    prevs[i] = undefined;
                                }
                            }
                            const reset = () => {
                                for (let i = subs.length - 1; i >= 0; i -= 1) {
                                    try {
                                        const now = subs[i].capture();
                                        const same =
                                            now === m[i] ||
                                            (now &&
                                                m[i] &&
                                                typeof now === "object" &&
                                                typeof m[i] === "object" &&
                                                now.context === m[i].context);
                                        if (same) subs[i].restore(prevs[i]);
                                    } catch {
                                        // Best-effort context unwind.
                                    }
                                }
                            };
                            defineProperty(reset, restoreReactionKey, {
                                __proto__: null,
                                value: true,
                                writable: false,
                                enumerable: false,
                                configurable: false,
                            });
                            registry.__vaelInjecting = true;
                            try {
                                if (rawQueueMicrotask !== null) {
                                    rawQueueMicrotask(reset);
                                } else {
                                    promiseThen(bootResolvedPromise, reset);
                                }
                            } finally {
                                registry.__vaelInjecting = false;
                            }
                        };
                        defineProperty(restoreReaction, restoreReactionKey, {
                            __proto__: null,
                            value: true,
                            writable: false,
                            enumerable: false,
                            configurable: false,
                        });
                        const derived = promiseThen(promise, restoreReaction);
                        if (derived) promiseThen(derived, undefined, noop);
                    } catch {
                        // Best-effort context propagation.
                    } finally {
                        registry.__vaelInjecting = false;
                    }
                },
                __before(promise) {
                    let m = null;
                    try {
                        m = weakMapGet(states, promise);
                    } catch {
                        m = null;
                    }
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
            defineProperty(globalThis, promiseHooksKey, {
                __proto__: null,
                value: registry,
                writable: false,
                configurable: false,
                enumerable: false,
            });
            registry.register(captureTaskContext, restoreTaskContext, isTaskContextActive);
            const pendingHooks = globalThis[symbolFor("vael.telemetry.pendingHooks")];
            if (
                pendingHooks &&
                typeof pendingHooks === "object" &&
                pendingHooks.list &&
                typeof pendingHooks.list.length === "number"
            ) {
                for (let i = 0; i < pendingHooks.list.length; i += 1) {
                    const entry = pendingHooks.list[i];
                    if (
                        entry &&
                        typeof entry.capture === "function" &&
                        typeof entry.restore === "function"
                    ) {
                        registry.register(entry.capture, entry.restore, entry.isActive);
                    }
                }
                pendingHooks.list.length = 0;
            }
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
                    observed = true;
                    failureHandled = true;
                    if (settled) removeRecord();
                    const r = requireResultsMod("Task.result");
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
            const hasAsync =
                symbolAsyncDispose !== null &&
                typeof resource[symbolAsyncDispose] === "function";
            const hasSync =
                symbolDispose !== null && typeof resource[symbolDispose] === "function";
            if (!hasAsync && !hasSync) {
                throw new NativeTypeError(
                    "Scope.use expected a resource with [Symbol.dispose] or [Symbol.asyncDispose]",
                );
            }
            arrayPush(this.#cleanups, () => {
                if (hasAsync) {
                    return resource[symbolAsyncDispose]();
                }
                return resource[symbolDispose]();
            });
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

                    const primary =
                        taskErrors.length === 1
                            ? taskErrors[0]
                            : taskErrors.length > 1
                              ? makeAggregate(taskErrors, "Multiple tasks failed in Scope")
                              : undefined;

                    const cleanupErrors = this.#cleanupErrors;
                    const cleanupErr =
                        cleanupErrors.length === 1
                            ? cleanupErrors[0]
                            : cleanupErrors.length > 1
                              ? makeAggregate(cleanupErrors, "Scope cleanup threw")
                              : undefined;
                    this.#cleanupErrors.length = 0;

                    if (primary !== undefined && cleanupErr !== undefined) {
                        throw combineErrors(primary, cleanupErr);
                    }
                    if (primary !== undefined) {
                        throw primary;
                    }
                    if (cleanupErr !== undefined) {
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
        const list = [];
        for (const task of tasks) {
            if (typeof task !== "function") {
                throw new ConcurrencyError(
                    "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                    callerName + " expected every element to be a function",
                );
            }
            arrayPush(list, task);
        }
        return list;
    }

    function parseCombinatorOptions(options, defaultConcurrency, allowConcurrency, callerName) {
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
        return { concurrency, signal };
    }

    async function runFailFastBatch(taskFns, concurrency, extSignal) {
        const n = taskFns.length;
        if (extSignal !== undefined && extSignal.aborted) {
            throw toCancelError(extSignal.reason);
        }
        if (n === 0) {
            return [];
        }

        const source = new CancellationSource(
            extSignal !== undefined ? { __proto__: null, signal: extSignal } : undefined,
        );
        const unlinker = weakMapGet(sourceUnlinkers, source);

        const limit = concurrency === Infinity ? n : mathMin(concurrency, n);
        const results = new NativeArray(n);
        const startedPromises = [];

        let failed = false;
        let firstError;
        let completed = 0;
        let active = 0;
        let nextIdx = 0;

        await new NativePromise((resolveDone) => {
            let unsubCancel = noop;
            let resolvedDone = false;

            function maybeResolve() {
                if (resolvedDone) return;
                if (active === 0 && (failed || source.signal.aborted || nextIdx >= n)) {
                    resolvedDone = true;
                    unsubCancel();
                    resolveDone();
                }
            }

            if (extSignal !== undefined) {
                unsubCancel = source.signal.onCancel((reason) => {
                    if (!failed) {
                        failed = true;
                        firstError = toCancelError(reason);
                    }
                    maybeResolve();
                });
            }

            function triggerFailure(err) {
                if (!failed) {
                    failed = true;
                    firstError = err;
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
                while (!failed && !source.signal.aborted && active < limit && nextIdx < n) {
                    const idx = nextIdx;
                    nextIdx += 1;
                    active += 1;
                    let p;
                    try {
                        p = promiseResolve(taskFns[idx](source.signal));
                    } catch (err) {
                        active -= 1;
                        triggerFailure(err);
                        return;
                    }
                    promiseThen(p, noop, noop);
                    arrayPush(startedPromises, p);
                    promiseThen(
                        p,
                        (val) => {
                            active -= 1;
                            if (!failed && !source.signal.aborted) {
                                results[idx] = val;
                                completed += 1;
                            }
                            if (completed === n) {
                                maybeResolve();
                            } else if (!failed && !source.signal.aborted) {
                                pump();
                                maybeResolve();
                            } else {
                                maybeResolve();
                            }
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

        if (startedPromises.length > 0) {
            await promiseAllSettled(startedPromises);
        }
        if (unlinker) unlinker.unlinkAll();

        if (failed) {
            throw firstError;
        }
        if (source.signal.aborted) {
            throw toCancelError(source.signal.reason);
        }
        return results;
    }

    /**
     * Run task functions in parallel (with optional `concurrency` cap and
     * fail-fast sibling cancellation) and return results in input order.
     */
    async function all(tasks, options) {
        const list = collectTasks(tasks, "all");
        const { concurrency, signal } = parseCombinatorOptions(
            options,
            Infinity,
            true,
            "all",
        );
        return runFailFastBatch(list, concurrency, signal);
    }

    /**
     * Map `items` through async `fn(item, index, signal)` with bounded
     * concurrency (default `16`) and fail-fast sibling cancellation.
     */
    async function map(items, fn, options) {
        if (
            items === null ||
            items === undefined ||
            typeof items[symbolIterator] !== "function"
        ) {
            throw new ConcurrencyError(
                "VAEL_CONCURRENCY_INVALID_ARGUMENT",
                "map expected an iterable of items",
            );
        }
        if (typeof fn !== "function") {
            throw new NativeTypeError("map expected a mapper function");
        }
        const { concurrency, signal } = parseCombinatorOptions(
            options,
            16,
            true,
            "map",
        );
        const taskFns = [];
        let index = 0;
        for (const item of items) {
            const idx = index;
            index += 1;
            arrayPush(taskFns, (sig) => fn(item, idx, sig));
        }
        return runFailFastBatch(taskFns, concurrency, signal);
    }

    /**
     * Run task functions with optional `concurrency` cap, returning `Result<T, Error>[]`
     * without short-circuiting on task failures.
     */
    async function allSettled(tasks, options) {
        const r = requireResultsMod("allSettled");
        const taskFns = collectTasks(tasks, "allSettled");
        const { concurrency, signal } = parseCombinatorOptions(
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
        const startedPromises = [];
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
                if (active === 0 && (aborted || nextIdx >= n)) {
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
                    promiseThen(p, noop, noop);
                    arrayPush(startedPromises, p);
                    promiseThen(
                        p,
                        (val) => {
                            results[idx] = r.ok(val);
                            completed += 1;
                            active -= 1;
                            if (completed === n) {
                                maybeResolve();
                            } else if (!aborted) {
                                pump();
                                maybeResolve();
                            } else {
                                maybeResolve();
                            }
                        },
                        (err) => {
                            results[idx] = r.failFrom(err);
                            completed += 1;
                            active -= 1;
                            if (completed === n) {
                                maybeResolve();
                            } else if (!aborted) {
                                pump();
                                maybeResolve();
                            } else {
                                maybeResolve();
                            }
                        },
                    );
                }
                maybeResolve();
            }

            pump();
        });

        if (startedPromises.length > 0) {
            await promiseAllSettled(startedPromises);
        }
        if (unlinker) unlinker.unlinkAll();

        if (aborted) {
            throw abortError;
        }
        return results;
    }

    /**
     * Race `tasks`, cancelling all remaining tasks when the first task settles
     * and awaiting in-flight settlement before returning or rejecting.
     */
    async function race(tasks, options) {
        const list = collectTasks(tasks, "race");
        const { signal } = parseCombinatorOptions(options, Infinity, false, "race");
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

        const startedPromises = [];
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
                promiseThen(p, noop, noop);
                arrayPush(startedPromises, p);
                promiseThen(
                    p,
                    (val) => finish("fulfilled", val),
                    (err) => finish("rejected", err),
                );
            }
        });

        if (startedPromises.length > 0) {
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
        const { signal } = parseCombinatorOptions(options, Infinity, false, "raceOk");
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

        const startedPromises = [];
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
                promiseThen(p, noop, noop);
                arrayPush(startedPromises, p);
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

        if (startedPromises.length > 0) {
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
                new NativeRangeError(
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
        const isProm =
            !isFn && (hostIsNativePromise(taskOrPromise) || isPromiseLike(taskOrPromise));

        if (isProm) {
            try {
                if (hostIsNativePromise(taskOrPromise)) {
                    promiseThen(taskOrPromise, noop, noop);
                } else {
                    promiseThen(promiseResolve(taskOrPromise), noop, noop);
                }
            } catch {
                // Ignore pathological thenable observation errors.
            }
        }

        let signal;
        let customMessage;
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
            return promiseReject(err);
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

        const childSource = new CancellationSource(
            signal !== undefined ? { __proto__: null, signal } : undefined,
        );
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
                timerHandle = hostCreateTimer(ms, () => {
                    if (settled) return;
                    settled = true;
                    unsubCancel();
                    const timeoutErr = new TimeoutError(
                        customMessage !== undefined
                            ? { __proto__: null, timeoutMs: ms, message: customMessage }
                            : { __proto__: null, timeoutMs: ms },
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

            let opPromise;
            if (isFn) {
                try {
                    opPromise = promiseResolve(taskOrPromise(childSource.signal));
                } catch (err) {
                    if (!settled) {
                        settled = true;
                        cleanup();
                        reject(err);
                    }
                    return;
                }
            } else {
                opPromise = promiseResolve(taskOrPromise);
            }

            promiseThen(opPromise, noop, noop);
            promiseThen(
                opPromise,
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
