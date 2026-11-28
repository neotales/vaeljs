    // -------------------------------------------------------------------------
    // node:timers & node:timers/promises (V8 only)
    // -------------------------------------------------------------------------
    let timersMod = null;
    let timersPromisesMod = null;

    if (hasTimers) {
        const makeAbortErrorTimer = (signal) => {
            if (signal && signal.reason !== undefined) return signal.reason;
            const err = new makeError("The operation was aborted");
            err.name = "AbortError";
            defineDataProp(err, "code", "ABORT_ERR");
            return err;
        };

        class Timeout {
            constructor(callback, delay, args, isRepeat) {
                this._callback = callback;
                this._delay = delay;
                this._args = args;
                this._isRepeat = isRepeat;
                this._destroyed = false;
                this._hasRef = true;
                this._id = null;
                this._schedule();
            }

            _schedule() {
                if (this._destroyed) return;
                const cb = wrapAsyncCallback ? wrapAsyncCallback(this._callback) : this._callback;
                this._id = host.timerSchedule(this._delay, this._isRepeat, () => {
                    if (this._destroyed) return;
                    if (!this._isRepeat) {
                        this._destroyed = true;
                    }
                    cb(...this._args);
                });
                if (!this._hasRef && typeof host.timerUnref === "function") {
                    host.timerUnref(this._id);
                }
            }

            ref() {
                this._hasRef = true;
                if (!this._destroyed && this._id !== null && typeof host.timerRef === "function") {
                    host.timerRef(this._id);
                }
                return this;
            }

            unref() {
                this._hasRef = false;
                if (!this._destroyed && this._id !== null && typeof host.timerUnref === "function") {
                    host.timerUnref(this._id);
                }
                return this;
            }

            hasRef() {
                return this._hasRef;
            }

            refresh() {
                if (this._id !== null) {
                    host.timerCancel(this._id);
                    this._id = null;
                }
                this._destroyed = false;
                this._schedule();
                return this;
            }

            [Symbol.dispose]() {
                clearTimeoutFn(this);
            }
        }

        class Immediate {
            constructor(callback, args) {
                this._destroyed = false;
                this._hasRef = true;
                const cb = wrapAsyncCallback ? wrapAsyncCallback(callback) : callback;
                this._id = host.timerImmediate(() => {
                    if (this._destroyed) return;
                    this._destroyed = true;
                    cb(...args);
                });
            }

            ref() {
                this._hasRef = true;
                if (!this._destroyed && this._id !== null && typeof host.timerRef === "function") {
                    host.timerRef(this._id);
                }
                return this;
            }

            unref() {
                this._hasRef = false;
                if (!this._destroyed && this._id !== null && typeof host.timerUnref === "function") {
                    host.timerUnref(this._id);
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

        function normalizeTimerDelay(delay) {
            if (delay === undefined) return 1;
            const n = Number(delay);
            if (!numberIsFinite(n) || n < 1) return 1;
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
                if (!id._destroyed && id._id !== null) {
                    id._destroyed = true;
                    host.timerCancel(id._id);
                }
            } else if (typeof id === "number" || typeof id === "string") {
                host.timerCancel(id);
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
                if (!id._destroyed && id._id !== null) {
                    id._destroyed = true;
                    host.timerCancel(id._id);
                }
            }
        }

        function promiseTimeout(delay = 1, value, options) {
            const opts = options && typeof options === "object" ? options : {};
            const signal = ownOpt(opts, "signal");
            if (signal !== undefined && (signal === null || typeof signal !== "object" || typeof signal.addEventListener !== "function")) {
                return Promise.reject(makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.signal must be an AbortSignal"));
            }
            if (signal && signal.aborted) {
                return Promise.reject(makeAbortErrorTimer(signal));
            }
            return new Promise((resolve, reject) => {
                let abortSub = null;
                const handle = setTimeoutFn(() => {
                    if (abortSub) abortSub[Symbol.dispose]();
                    resolve(value);
                }, delay);
                if (ownOpt(opts, "ref") === false) {
                    handle.unref();
                }
                if (signal) {
                    abortSub = addAbortListener(signal, () => {
                        clearTimeoutFn(handle);
                        reject(makeAbortErrorTimer(signal));
                    });
                }
            });
        }

        function promiseImmediate(value, options) {
            const opts = options && typeof options === "object" ? options : {};
            const signal = ownOpt(opts, "signal");
            if (signal !== undefined && (signal === null || typeof signal !== "object" || typeof signal.addEventListener !== "function")) {
                return Promise.reject(makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.signal must be an AbortSignal"));
            }
            if (signal && signal.aborted) {
                return Promise.reject(makeAbortErrorTimer(signal));
            }
            return new Promise((resolve, reject) => {
                let abortSub = null;
                const handle = setImmediateFn(() => {
                    if (abortSub) abortSub[Symbol.dispose]();
                    resolve(value);
                });
                if (ownOpt(opts, "ref") === false) {
                    handle.unref();
                }
                if (signal) {
                    abortSub = addAbortListener(signal, () => {
                        clearImmediateFn(handle);
                        reject(makeAbortErrorTimer(signal));
                    });
                }
            });
        }

        function promiseInterval(delay = 1, value, options) {
            const opts = options && typeof options === "object" ? options : {};
            const signal = ownOpt(opts, "signal");
            if (signal !== undefined && (signal === null || typeof signal !== "object" || typeof signal.addEventListener !== "function")) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.signal must be an AbortSignal");
            }
            if (signal && signal.aborted) {
                throw makeAbortErrorTimer(signal);
            }
            let closed = false;
            let pendingTicks = 0;
            const waiters = [];
            let abortSub = null;
            const handle = setIntervalFn(() => {
                if (closed) return;
                if (waiters.length > 0) {
                    waiters.shift().resolve({ value, done: false });
                } else {
                    pendingTicks++;
                }
            }, delay);
            if (ownOpt(opts, "ref") === false) {
                handle.unref();
            }
            const close = () => {
                if (closed) return;
                closed = true;
                clearIntervalFn(handle);
                if (abortSub) {
                    abortSub[Symbol.dispose]();
                    abortSub = null;
                }
            };
            if (signal) {
                abortSub = addAbortListener(signal, () => {
                    close();
                    const err = makeAbortErrorTimer(signal);
                    while (waiters.length > 0) {
                        waiters.shift().reject(err);
                    }
                });
            }
            return {
                next() {
                    if (signal && signal.aborted) {
                        close();
                        return Promise.reject(makeAbortErrorTimer(signal));
                    }
                    if (closed) {
                        return Promise.resolve({ value: undefined, done: true });
                    }
                    if (pendingTicks > 0) {
                        pendingTicks--;
                        return Promise.resolve({ value, done: false });
                    }
                    return new Promise((resolve, reject) => {
                        waiters.push({ resolve, reject });
                    });
                },
                return() {
                    close();
                    while (waiters.length > 0) {
                        waiters.shift().resolve({ value: undefined, done: true });
                    }
                    return Promise.resolve({ value: undefined, done: true });
                },
                [Symbol.asyncIterator]() {
                    return this;
                },
            };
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

        timersMod = Object.freeze({
            setTimeout: setTimeoutFn,
            clearTimeout: clearTimeoutFn,
            setInterval: setIntervalFn,
            clearInterval: clearIntervalFn,
            setImmediate: setImmediateFn,
            clearImmediate: clearImmediateFn,
            promises: timersPromisesMod,
        });
    }
