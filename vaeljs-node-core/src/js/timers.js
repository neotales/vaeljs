    // -------------------------------------------------------------------------
    // node:timers & node:timers/promises (V8 and Lite)
    // -------------------------------------------------------------------------
    let timersMod = null;
    let timersPromisesMod = null;
    // Boot-captured `Timeout.prototype.unref`, assigned below at class
    // definition time (before any guest code can run) for internal
    // consumers such as the WebSocket implementation. Capturing the
    // bound method here -- rather than reading it off a timer handle
    // later -- keeps a guest replacement of `Timeout.prototype.unref`
    // from hijacking those internal calls.
    let bootTimeoutUnref = null;

    if (hasTimers) {
        // NTIM-02: capture the Promise constructor/intrinsics at factory
        // time so guest replacement of the ambient Promise binding cannot
        // change the settlement path of promise timers.
        const NativePromiseCtor = bootProtos.NativePromise;

        const makeAbortErrorTimer = (signal) => {
            // NTIM-14: always an AbortError carrying the reason as `cause`
            // (Node: `new AbortError(undefined, { cause })`), never the raw
            // reason itself.
            const err = new makeError("The operation was aborted");
            err.name = "AbortError";
            defineDataProp(err, "code", "ABORT_ERR");
            const reason = signal ? signal.reason : undefined;
            if (reason !== undefined) {
                objectDefineProperty(err, "cause", {
                    __proto__: null,
                    value: reason,
                    writable: true,
                    enumerable: false,
                    configurable: true,
                });
            }
            return err;
        };

        // NTIM-03/NTIM-16: numeric/string timer ids are honoured only when
        // the owner coerced the handle through `[Symbol.toPrimitive]`
        // (Node's `knownTimersById`), never for guessed sequential ids.
        const knownTimersById = new makeMap();
        const mapGetIntrinsic = bootProtos.mapGetIntrinsic;
        const mapSetIntrinsic = bootProtos.mapSetIntrinsic;
        const mapDeleteIntrinsic = bootProtos.mapDeleteIntrinsic;
        // SEC-M2: native timer IDs live in a module-private WeakMap, never
        // in a writable `this._id` field guest code can forge
        // (`mine._id = victimId; clearTimeout(mine)` must not cancel the
        // victim). `publicId` is the numeric id first returned by
        // `[Symbol.toPrimitive]`; it is preserved across `refresh()` so
        // `clearTimeout(id)` keeps cancelling the re-armed timer.
        const timerPrivateState = new makeWeakMap();
        const timerDisposeSymbol = bootProtos.NativeSymbol.dispose;
        // R3-M1: disposing an abort subscription must NEVER block the
        // critical teardown that follows (clearTimeout/clearImmediate/
        // kill/reject). Swallow dispose faults at this single choke point.
        function disposeAbortSub(sub) {
            if (!sub) return;
            try {
                sub[timerDisposeSymbol]();
            } catch {
                // Ignore: callers run their critical cleanup regardless.
            }
        }
        function timerStateOf(handle) {
            let state = weakMapGet(timerPrivateState, handle);
            if (!state) {
                state = { nativeId: null, publicId: null };
                weakMapSet(timerPrivateState, handle, state);
            }
            return state;
        }
        function getTimerNativeId(handle) {
            const state = weakMapGet(timerPrivateState, handle);
            return state ? state.nativeId : null;
        }
        function setTimerNativeId(handle, id) {
            timerStateOf(handle).nativeId = id;
        }
        function unrefTimerHandle(handle) {
            handle._hasRef = false;
            const nativeId = getTimerNativeId(handle);
            if (nativeId !== null && typeof host.timerUnref === "function") {
                host.timerUnref(nativeId);
            }
        }
        function unregisterKnownTimer(handle) {
            const state = weakMapGet(timerPrivateState, handle);
            const publicId = state ? state.publicId : null;
            if (publicId !== null && publicId !== undefined
                && mapGetIntrinsic(knownTimersById, publicId) === handle) {
                mapDeleteIntrinsic(knownTimersById, publicId);
            }
        }

        // NTIM-15: a throwing timer/immediate callback goes to
        // `uncaughtException` when a listener is installed (and the timer
        // keeps its Node scheduling semantics — intervals continue). With
        // no listener the throw propagates to the engine fallback (V8's
        // rejection bridge / Lite's fatal error), preserving prior behavior.
        function reportTimerCallbackThrow(err) {
            try {
                if (typeof processMod !== "undefined" && processMod !== null
                    && typeof processMod.emit === "function"
                    && typeof processMod.listenerCount === "function"
                    && processMod.listenerCount("uncaughtException") > 0) {
                    processMod.emit("uncaughtException", err);
                    return true;
                }
            } catch {
                // SEC-L1: a throwing `uncaughtException` listener is NOT
                // handled — return false so the original error escalates
                // to the runtime instead of being swallowed.
                return false;
            }
            return false;
        }

        class Timeout {
            constructor(callback, delay, args, isRepeat) {
                this._callback = callback;
                this._delay = delay;
                this._args = args;
                this._isRepeat = isRepeat;
                this._destroyed = false;
                this._hasRef = true;
                timerStateOf(this);
                this._schedule();
            }

            _schedule() {
                if (this._destroyed || typeof this._callback !== "function") return;
                const cb = wrapAsyncCallback ? wrapAsyncCallback(this._callback) : this._callback;
                const args = this._args;
                const nativeId = host.timerSchedule(this._delay, this._isRepeat, () => {
                    if (this._destroyed) return;
                    if (!this._isRepeat) {
                        this._destroyed = true;
                        unregisterKnownTimer(this);
                        setTimerNativeId(this, null);
                    }
                    try {
                        reflectApplyIntrinsic(cb, undefined, args);
                    } catch (err) {
                        if (!reportTimerCallbackThrow(err)) throw err;
                    }
                });
                setTimerNativeId(this, nativeId);
                if (!this._hasRef && typeof host.timerUnref === "function") {
                    host.timerUnref(nativeId);
                }
            }

            ref() {
                this._hasRef = true;
                const nativeId = getTimerNativeId(this);
                if (!this._destroyed && nativeId !== null && typeof host.timerRef === "function") {
                    host.timerRef(nativeId);
                }
                return this;
            }

            unref() {
                this._hasRef = false;
                const nativeId = getTimerNativeId(this);
                if (!this._destroyed && nativeId !== null && typeof host.timerUnref === "function") {
                    host.timerUnref(nativeId);
                }
                return this;
            }

            hasRef() {
                return this._hasRef;
            }

            refresh() {
                // Node: after `clearTimeout` the callback/args are released
                // and `refresh()` is a no-op; after firing they are retained
                // so the timer can be re-armed.
                if (typeof this._callback !== "function") return this;
                const nativeId = getTimerNativeId(this);
                if (nativeId !== null) {
                    // REV-3: preserve the previously registered public
                    // numeric id (`knownTimersById` still maps it to this
                    // handle); only the underlying native handle changes,
                    // so `const id = +t; t.refresh(); clearTimeout(id)`
                    // cancels the refreshed timer (Node v26.14.0).
                    host.timerCancel(nativeId);
                    setTimerNativeId(this, null);
                }
                this._destroyed = false;
                this._schedule();
                // R3-REV-2: when a fired timer unregistered its public
                // id (see `_schedule`), rearming must re-register the
                // EXISTING publicId so `clearTimeout(id)` with the id
                // obtained via `+t` BEFORE firing still cancels the
                // refreshed timer (Node v26.14.0 fires once).
                const state = weakMapGet(timerPrivateState, this);
                if (state && state.publicId !== null && state.publicId !== undefined) {
                    mapSetIntrinsic(knownTimersById, state.publicId, this);
                }
                return this;
            }

            close() {
                clearTimeoutFn(this);
                return this;
            }

            [Symbol.toPrimitive]() {
                // NTIM-16: register in the known-timers table (so
                // `clearTimeout(Number(t))` / `` `${t}` `` work) and return
                // the host-visible numeric id, as Node does.
                const state = timerStateOf(this);
                if (state.publicId !== null) {
                    // REV-4: a destroyed handle returns its existing public
                    // id WITHOUT re-registering in `knownTimersById`
                    // (re-registering would leak the handle forever).
                    if (!this._destroyed) {
                        mapSetIntrinsic(knownTimersById, state.publicId, this);
                    }
                    return state.publicId;
                }
                if (this._destroyed || state.nativeId === null || state.nativeId === undefined) {
                    return 0;
                }
                state.publicId = state.nativeId;
                mapSetIntrinsic(knownTimersById, state.publicId, this);
                return state.publicId;
            }

            [Symbol.dispose]() {
                clearTimeoutFn(this);
            }
        }

        bootTimeoutUnref = fnCallBind(Timeout.prototype.unref);

        class Immediate {
            constructor(callback, args) {
                this._callback = callback;
                this._args = args;
                this._destroyed = false;
                this._hasRef = true;
                timerStateOf(this);
                const cb = wrapAsyncCallback ? wrapAsyncCallback(callback) : callback;
                const nativeId = host.timerImmediate(() => {
                    if (this._destroyed) return;
                    this._destroyed = true;
                    setTimerNativeId(this, null);
                    // NTIM-08: immediates have no `refresh()`, so release the
                    // callback/args once fired (mirrors Node's cleanImmediate).
                    this._callback = null;
                    this._args = null;
                    try {
                        reflectApplyIntrinsic(cb, undefined, args);
                    } catch (err) {
                        if (!reportTimerCallbackThrow(err)) throw err;
                    }
                });
                setTimerNativeId(this, nativeId);
            }

            ref() {
                this._hasRef = true;
                const nativeId = getTimerNativeId(this);
                if (!this._destroyed && nativeId !== null && typeof host.timerRef === "function") {
                    host.timerRef(nativeId);
                }
                return this;
            }

            unref() {
                this._hasRef = false;
                const nativeId = getTimerNativeId(this);
                if (!this._destroyed && nativeId !== null && typeof host.timerUnref === "function") {
                    host.timerUnref(nativeId);
                }
                return this;
            }

            hasRef() {
                return this._hasRef;
            }

            [Symbol.dispose]() {
                clearImmediateFn(this);
            }
        }

        // NTIM-12/NTIM-21: Node emits `TimeoutOverflowWarning` on every
        // overflow (> 2^31-1, including Infinity) and clamps the delay to
        // 1 ms; `TimeoutNaNWarning`/`TimeoutNegativeWarning` fire only once.
        const TIMER_MAX_DELAY = 2147483647;
        let timerNaNWarned = false;
        let timerNegativeWarned = false;
        function emitTimerWarning(message, name) {
            try {
                if (typeof processMod !== "undefined" && processMod !== null
                    && typeof processMod.emitWarning === "function") {
                    processMod.emitWarning(message, { type: name });
                }
            } catch {
                // Warning delivery must never break scheduling.
            }
        }

        function normalizeTimerDelay(delay) {
            if (delay === undefined) return 1;
            if (typeof delay === "bigint") {
                // Node: `after *= 1` throws for BigInt delays.
                throw new makeTypeError("Cannot mix BigInt and other types, use explicit conversions");
            }
            const n = bootProtos.NativeNumber(delay);
            if (numberIsNaN(n)) {
                if (!timerNaNWarned) {
                    timerNaNWarned = true;
                    emitTimerWarning("NaN is not a number.\nTimeout duration was set to 1.", "TimeoutNaNWarning");
                }
                return 1;
            }
            if (!numberIsFinite(n)) {
                emitTimerWarning(`${n} does not fit into a 32-bit signed integer.\nTimeout duration was set to 1.`, "TimeoutOverflowWarning");
                return 1;
            }
            if (n < 0) {
                if (!timerNegativeWarned) {
                    timerNegativeWarned = true;
                    emitTimerWarning(`${n} is a negative number.\nTimeout duration was set to 1.`, "TimeoutNegativeWarning");
                }
                return 1;
            }
            if (n < 1) return 1;
            if (n > TIMER_MAX_DELAY) {
                emitTimerWarning(`${n} does not fit into a 32-bit signed integer.\nTimeout duration was set to 1.`, "TimeoutOverflowWarning");
                return 1;
            }
            return mathTrunc(n);
        }

        function setTimeoutFn(callback, delay, ...args) {
            if (typeof callback !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "Callback must be a function");
            }
            return new Timeout(callback, normalizeTimerDelay(delay), args, false);
        }

        function clearTimeoutFn(id) {
            if (id instanceof Timeout) {
                unregisterKnownTimer(id);
                const nativeId = getTimerNativeId(id);
                id._destroyed = true;
                if (nativeId !== null) {
                    setTimerNativeId(id, null);
                    host.timerCancel(nativeId);
                }
                // NTIM-08: release callback/args on clear (Node's cleanTimer
                // on unenroll) so retained handles do not pin closures/args.
                id._callback = null;
                id._args = null;
            } else if (typeof id === "number" || typeof id === "string") {
                // NTIM-03: only ids the owner coerced via
                // `[Symbol.toPrimitive]` (registered in knownTimersById)
                // resolve; guessed ids are a no-op, matching Node.
                const numId = typeof id === "string" ? bootProtos.NativeNumber(id) : id;
                const handle = mapGetIntrinsic(knownTimersById, numId);
                if (handle !== undefined) clearTimeoutFn(handle);
            }
        }

        function setIntervalFn(callback, delay, ...args) {
            if (typeof callback !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "Callback must be a function");
            }
            return new Timeout(callback, normalizeTimerDelay(delay), args, true);
        }

        function clearIntervalFn(id) {
            clearTimeoutFn(id);
        }

        function setImmediateFn(callback, ...args) {
            if (typeof callback !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "Callback must be a function");
            }
            return new Immediate(callback, args);
        }

        function clearImmediateFn(id) {
            if (id instanceof Immediate) {
                const nativeId = getTimerNativeId(id);
                id._destroyed = true;
                if (nativeId !== null) {
                    setTimerNativeId(id, null);
                    host.timerCancel(nativeId);
                }
                id._callback = null;
                id._args = null;
            }
        }

        // NTIM-17: strict promise-timer validation (Node rejects, never
        // silently coerces). All option fields are read into locals before
        // arming (NTIM-04) so a throwing getter cannot leak a ref'd timer.
        function validatePromiseTimerOptions(options) {
            if (options !== undefined) {
                if (options === null || typeof options !== "object" || arrayIsArray(options)) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        `The "options" argument must be of type object.${formatArgTypeReceived(options)}`,
                    );
                }
            }
            const opts = options === undefined ? {} : options;
            const signal = ownOpt(opts, "signal");
            if (signal !== undefined
                && (signal === null || typeof signal !== "object" || typeof signal.addEventListener !== "function")) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "options.signal" property must be an instance of AbortSignal.${formatArgTypeReceived(signal)}`,
                );
            }
            const ref = ownOpt(opts, "ref");
            if (ref !== undefined && typeof ref !== "boolean") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "options.ref" property must be of type boolean.${formatArgTypeReceived(ref)}`,
                );
            }
            return { signal, ref };
        }

        function validatePromiseTimerDelay(delay) {
            if (typeof delay !== "number") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "delay" argument must be of type number.${formatArgTypeReceived(delay)}`,
                );
            }
            return delay;
        }

        function promiseTimeout(delay = 1, value, options) {
            let signal;
            let ref;
            try {
                validatePromiseTimerDelay(delay);
                ({ signal, ref } = validatePromiseTimerOptions(options));
            } catch (err) {
                return bootPromiseReject(err);
            }
            if (signal && signal.aborted) {
                return bootPromiseReject(makeAbortErrorTimer(signal));
            }
            return new NativePromiseCtor((resolve, reject) => {
                let abortSub = null;
                let handle = null;
                try {
                    handle = setTimeoutFn(() => {
                        disposeAbortSub(abortSub);
                        resolve(value);
                    }, delay);
                    if (ref === false) {
                        unrefTimerHandle(handle);
                    }
                    if (signal) {
                        abortSub = addAbortListener(signal, () => {
                            // NTIM-09: dispose even on the abort path.
                            disposeAbortSub(abortSub);
                            clearTimeoutFn(handle);
                            reject(makeAbortErrorTimer(signal));
                        });
                    }
                } catch (err) {
                    if (handle !== null) clearTimeoutFn(handle);
                    disposeAbortSub(abortSub);
                    reject(err);
                }
            });
        }

        function promiseImmediate(value, options) {
            let signal;
            let ref;
            try {
                ({ signal, ref } = validatePromiseTimerOptions(options));
            } catch (err) {
                return bootPromiseReject(err);
            }
            if (signal && signal.aborted) {
                return bootPromiseReject(makeAbortErrorTimer(signal));
            }
            return new NativePromiseCtor((resolve, reject) => {
                let abortSub = null;
                let handle = null;
                try {
                    handle = setImmediateFn(() => {
                        disposeAbortSub(abortSub);
                        resolve(value);
                    });
                    if (ref === false) {
                        unrefTimerHandle(handle);
                    }
                    if (signal) {
                        abortSub = addAbortListener(signal, () => {
                            disposeAbortSub(abortSub);
                            clearImmediateFn(handle);
                            reject(makeAbortErrorTimer(signal));
                        });
                    }
                } catch (err) {
                    if (handle !== null) clearImmediateFn(handle);
                    disposeAbortSub(abortSub);
                    reject(err);
                }
            });
        }

        // NTIM-13: `setInterval` is a lazy async generator — validation and
        // the first host interval happen on the first `next()`, aborted
        // signals reject the pending `next()` and complete the generator,
        // and `throw()`/`return()` (`for await` teardown) work natively.
        async function* promiseInterval(delay = 1, value, options) {
            validatePromiseTimerDelay(delay);
            const { signal, ref } = validatePromiseTimerOptions(options);
            if (signal && signal.aborted) {
                throw makeAbortErrorTimer(signal);
            }
            let closed = false;
            let pendingTicks = 0;
            const waiters = [];
            let abortSub = null;
            let handle = null;
            const close = () => {
                if (closed) return;
                closed = true;
                pendingTicks = 0;
                if (handle !== null) clearIntervalFn(handle);
                if (abortSub) {
                    disposeAbortSub(abortSub);
                    abortSub = null;
                }
            };
            // R3-M2: `try` opens BEFORE arming the interval and the abort
            // subscription (matching promiseTimeout/promiseImmediate), so
            // a throwing `signal.addEventListener` still runs
            // `finally { close(); }` and clears the repeating interval
            // instead of leaking it and hanging the event loop.
            try {
                handle = setIntervalFn(() => {
                    if (closed) return;
                    if (waiters.length > 0) {
                        // SEC-M3: resolve with `undefined`, never an object
                        // whose `then` could be hijacked via `Object.prototype`.
                        bootProtos.arrayShiftIntrinsic(waiters).resolve(undefined);
                    } else {
                        pendingTicks++;
                    }
                }, delay);
                if (ref === false) {
                    unrefTimerHandle(handle);
                }
                if (signal) {
                    abortSub = addAbortListener(signal, () => {
                        // R3-L1: clear the repeating interval FIRST, then
                        // build the abort error (a throwing
                        // `signal.reason` getter falls back to the
                        // caught error) before rejecting waiters.
                        close();
                        let err;
                        try {
                            err = makeAbortErrorTimer(signal);
                        } catch (caught) {
                            err = caught;
                        }
                        while (waiters.length > 0) {
                            bootProtos.arrayShiftIntrinsic(waiters).reject(err);
                        }
                    });
                }
                while (true) {
                    if (signal && signal.aborted) {
                        throw makeAbortErrorTimer(signal);
                    }
                    if (closed) return;
                    if (pendingTicks > 0) {
                        pendingTicks--;
                        yield value;
                        continue;
                    }
                    await new NativePromiseCtor((resolve, reject) => {
                        bootProtos.arrayPushIntrinsic(waiters, { resolve, reject });
                    });
                    // A tick resolved the waiter above; yield its value.
                    yield value;
                }
            } finally {
                close();
            }
        }

        const scheduler = Object.freeze({
            wait(delay = 0, options) {
                return promiseTimeout(delay === 0 ? 1 : delay, undefined, options);
            },
            yield() {
                return promiseImmediate(undefined);
            },
        });

        timersPromisesMod = Object.freeze({
            setTimeout: promiseTimeout,
            setInterval: promiseInterval,
            setImmediate: promiseImmediate,
            scheduler,
        });

        // SEC-M1: honor `blocked_builtins: ["node:timers/promises"]` on
        // both the `timers.promises` property and `util.promisify.custom`
        // (`isBuiltinBlocked` reads the boot-time blocked set populated
        // from `host.blockedBuiltins` on V8 and Lite alike).
        const timersPromisesBlocked = typeof isBuiltinBlocked === "function"
            && isBuiltinBlocked("node:timers/promises");
        if (!timersPromisesBlocked) {
            // NTIM-16: `util.promisify(setTimeout)` / `(setImmediate)` resolve
            // through the promise timers (Node's `promisify.custom`).
            const customPromisifySymbol = Symbol.for("nodejs.util.promisify.custom");
            objectDefineProperty(setTimeoutFn, customPromisifySymbol, {
                __proto__: null,
                value: (delay, value) => promiseTimeout(delay, value),
                writable: true,
                enumerable: false,
                configurable: true,
            });
            objectDefineProperty(setImmediateFn, customPromisifySymbol, {
                __proto__: null,
                value: (value) => promiseImmediate(value),
                writable: true,
                enumerable: false,
                configurable: true,
            });
        }

        timersMod = Object.freeze({
            setTimeout: setTimeoutFn,
            clearTimeout: clearTimeoutFn,
            setInterval: setIntervalFn,
            clearInterval: clearIntervalFn,
            setImmediate: setImmediateFn,
            clearImmediate: clearImmediateFn,
            promises: timersPromisesBlocked ? undefined : timersPromisesMod,
        });
    }
