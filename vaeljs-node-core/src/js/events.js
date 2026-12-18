    // -------------------------------------------------------------------------
    // node:events
    // -------------------------------------------------------------------------
    const errorMonitor = Symbol.for("nodejs.errorMonitor");
    const captureRejectionSymbol = Symbol.for("nodejs.rejection");
    const kEvents = Symbol("kEvents");
    const kMaxListeners = Symbol("kMaxListeners");
    const kCaptureRejections = Symbol("kCaptureRejections");
    const kOnceOriginal = Symbol("kOnceOriginal");
    // Captured at bootstrap so guest prototype pollution cannot substitute the
    // error-normalization primitives used by `process.dlopen`.
    const nativeStringStartsWith = String.prototype.startsWith;
    const nativeStringIndexOf = String.prototype.indexOf;

    const MAX_PROCESS_ENV_KEY_BYTES = 4096;
    const MAX_PROCESS_ENV_VALUE_BYTES = 1024 * 1024;

    function processEnvBytesWithinLimit(value, limit) {
        if (value.length > limit) return false;
        if (value.length * 3 <= limit) return true;
        return taByteLengthOf(toBytes(value, "utf8")) <= limit;
    }

    function isValidProcessEnvKey(key) {
        return typeof key === "string"
            && key.length > 0
            && reflectApplyIntrinsic(nativeStringIndexOf, key, ["\0"]) === -1;
    }

    function isValidProcessEnvValue(value) {
        return typeof value === "string"
            && reflectApplyIntrinsic(nativeStringIndexOf, value, ["\0"]) === -1;
    }

    function isOsProcessEnvKey(key) {
        return typeof key === "string"
            && key.length > 0
            && reflectApplyIntrinsic(nativeStringIndexOf, key, ["="]) === -1
            && reflectApplyIntrinsic(nativeStringIndexOf, key, ["\0"]) === -1;
    }

    let defaultMaxListenersValue = 10;
    let captureRejectionsValue = false;

    function checkListener(listener) {
        if (typeof listener !== "function") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "listener" argument must be of type function. Received type ${typeof listener}`,
            );
        }
    }

    function defineInternalProp(target, key, value) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = true;
        desc.enumerable = false;
        desc.configurable = true;
        objectDefineProperty(target, key, desc);
    }

    function getEventsMap(emitter) {
        return emitter && (typeof emitter === "object" || typeof emitter === "function") && hasOwn(emitter, kEvents)
            ? emitter[kEvents]
            : undefined;
    }

    function unwrapOnceListener(fn) {
        return hasOwn(fn, kOnceOriginal) ? fn[kOnceOriginal] : fn;
    }

    function ensureEventsMap(emitter) {
        if (!hasOwn(emitter, kEvents) || !emitter[kEvents]) {
            defineInternalProp(emitter, kEvents, new makeMap());
        }
        return emitter[kEvents];
    }

    function addListenerInternal(emitter, eventName, listener, prepend) {
        checkListener(listener);
        const events = ensureEventsMap(emitter);
        if (events.has("newListener")) {
            emitter.emit("newListener", eventName, unwrapOnceListener(listener));
        }
        let list = events.get(eventName);
        if (!list) {
            list = [listener];
            events.set(eventName, list);
        } else if (prepend) {
            list.unshift(listener);
        } else {
            list.push(listener);
        }
        return emitter;
    }

    function makeOnceWrapper(emitter, eventName, listener) {
        let fired = false;
        const wrapper = function onceWrapper(...args) {
            if (fired) return undefined;
            fired = true;
            emitter.removeListener(eventName, wrapper);
            return listener.apply(this, args);
        };
        defineInternalProp(wrapper, kOnceOriginal, listener);
        return wrapper;
    }

    // Return the exact registration so an async operation can undo its own
    // listener on failure, even if the same callback was registered elsewhere.
    function addTrackedOnce(emitter, eventName, listener) {
        const wrapper = makeOnceWrapper(emitter, eventName, listener);
        addListenerInternal(emitter, eventName, wrapper, false);
        return wrapper;
    }

    function handleRejectedListenerPromise(emitter, eventName, args, ret) {
        if (ret !== null && (typeof ret === "object" || typeof ret === "function") && typeof ret.then === "function") {
            ret.then(undefined, (err) => {
                if (typeof emitter[captureRejectionSymbol] === "function") {
                    emitter[captureRejectionSymbol](err, eventName, ...args);
                } else {
                    const prev = hasOwn(emitter, kCaptureRejections) ? emitter[kCaptureRejections] : undefined;
                    defineInternalProp(emitter, kCaptureRejections, false);
                    try {
                        emitter.emit("error", err);
                    } finally {
                        defineInternalProp(emitter, kCaptureRejections, prev);
                    }
                }
            });
        }
    }

    function initEventEmitter(self, options) {
        defineInternalProp(self, kEvents, new makeMap());
        defineInternalProp(self, kMaxListeners, undefined);
        defineInternalProp(
            self,
            kCaptureRejections,
            options && typeof options === "object" && options.captureRejections !== undefined
                ? Boolean(options.captureRejections)
                : captureRejectionsValue,
        );
        return self;
    }

    class EventEmitterImpl {
        constructor(options) {
            initEventEmitter(this, options);
        }

        setMaxListeners(n) {
            if (typeof n !== "number" || Number.isNaN(n) || n < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "n must be a non-negative number");
            }
            defineInternalProp(this, kMaxListeners, n);
            return this;
        }

        getMaxListeners() {
            const max = hasOwn(this, kMaxListeners) ? this[kMaxListeners] : undefined;
            return max === undefined ? defaultMaxListenersValue : max;
        }

        emit(eventName, ...args) {
            const events = getEventsMap(this);
            if (eventName === "error") {
                const monitors = events ? events.get(errorMonitor) : undefined;
                if (monitors && monitors.length > 0) {
                    const copy = monitors.slice();
                    for (let i = 0; i < copy.length; i++) {
                        copy[i].apply(this, args);
                    }
                }
            }
            const listeners = events ? events.get(eventName) : undefined;
            if (!listeners || listeners.length === 0) {
                if (eventName === "error") {
                    const err = args[0];
                    if (err instanceof Error) throw err;
                    const wrapped = makeNodeError(makeError, "ERR_UNHANDLED_ERROR", `Unhandled error. (${String(err)})`);
                    wrapped.context = err;
                    throw wrapped;
                }
                return false;
            }
            const captureRejections = hasOwn(this, kCaptureRejections) && this[kCaptureRejections];
            const copy = listeners.slice();
            for (let i = 0; i < copy.length; i++) {
                const ret = copy[i].apply(this, args);
                if (captureRejections) {
                    handleRejectedListenerPromise(this, eventName, args, ret);
                }
            }
            return true;
        }

        addListener(eventName, listener) {
            return addListenerInternal(this, eventName, listener, false);
        }

        on(eventName, listener) {
            return addListenerInternal(this, eventName, listener, false);
        }

        prependListener(eventName, listener) {
            return addListenerInternal(this, eventName, listener, true);
        }

        once(eventName, listener) {
            checkListener(listener);
            return this.on(eventName, makeOnceWrapper(this, eventName, listener));
        }

        prependOnceListener(eventName, listener) {
            checkListener(listener);
            return this.prependListener(eventName, makeOnceWrapper(this, eventName, listener));
        }

        removeListener(eventName, listener) {
            checkListener(listener);
            const events = getEventsMap(this);
            if (!events) return this;
            const list = events.get(eventName);
            if (!list) return this;
            let removed = null;
            for (let i = list.length - 1; i >= 0; i--) {
                const entry = list[i];
                if (entry === listener || unwrapOnceListener(entry) === listener) {
                    removed = entry;
                    list.splice(i, 1);
                    break;
                }
            }
            if (list.length === 0) {
                events.delete(eventName);
            }
            if (removed !== null && events.has("removeListener")) {
                this.emit("removeListener", eventName, unwrapOnceListener(removed));
            }
            return this;
        }

        off(eventName, listener) {
            return this.removeListener(eventName, listener);
        }

        removeAllListeners(eventName) {
            const events = getEventsMap(this);
            if (!events) return this;
            if (eventName === undefined) {
                const keys = Array.from(events.keys());
                for (let i = 0; i < keys.length; i++) {
                    if (keys[i] !== "removeListener") {
                        this.removeAllListeners(keys[i]);
                    }
                }
                events.clear();
                return this;
            }
            const list = events.get(eventName);
            if (!list) return this;
            events.delete(eventName);
            if (events.has("removeListener")) {
                for (let i = list.length - 1; i >= 0; i--) {
                    const entry = list[i];
                    this.emit("removeListener", eventName, unwrapOnceListener(entry));
                }
            }
            return this;
        }

        listeners(eventName) {
            const events = getEventsMap(this);
            if (!events) return [];
            const list = events.get(eventName);
            if (!list) return [];
            return list.map((fn) => unwrapOnceListener(fn));
        }

        rawListeners(eventName) {
            const events = getEventsMap(this);
            if (!events) return [];
            const list = events.get(eventName);
            return list ? list.slice() : [];
        }

        listenerCount(eventName, listener) {
            const events = getEventsMap(this);
            if (!events) return 0;
            const list = events.get(eventName);
            if (!list) return 0;
            if (listener === undefined) return list.length;
            let count = 0;
            for (let i = 0; i < list.length; i++) {
                if (list[i] === listener || unwrapOnceListener(list[i]) === listener) {
                    count++;
                }
            }
            return count;
        }

        eventNames() {
            const events = getEventsMap(this);
            return events ? Array.from(events.keys()) : [];
        }
    }

    const EventEmitter = installLegacyCallable("EventEmitter", EventEmitterImpl, (self, args) => {
        initEventEmitter(self, args[0]);
    });

    function makeAbortError(signal) {
        if (signal && signal.reason !== undefined) {
            return signal.reason;
        }
        const err = new makeError("The operation was aborted");
        err.name = "AbortError";
        defineDataProp(err, "code", "ABORT_ERR");
        return err;
    }

    function isNodeEmitter(target) {
        return target !== null && typeof target === "object" && typeof target.on === "function" && typeof target.removeListener === "function";
    }

    function isDomEventTarget(target) {
        return target !== null && typeof target === "object" && typeof target.addEventListener === "function" && typeof target.removeEventListener === "function";
    }

    function addAbortListener(signal, resource) {
        if (signal === null || typeof signal !== "object" || typeof signal.addEventListener !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"signal\" argument must be an AbortSignal");
        }
        if (typeof resource !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"resource\" argument must be a function");
        }
        if (signal.aborted) {
            scheduleMicrotask(() => resource({ type: "abort", target: signal }));
            return { [Symbol.dispose]() {} };
        }
        let removed = false;
        const handler = (ev) => {
            if (!removed) {
                removed = true;
                resource(ev);
            }
        };
        signal.addEventListener("abort", handler, { once: true });
        return {
            [Symbol.dispose]() {
                if (!removed) {
                    removed = true;
                    if (typeof signal.removeEventListener === "function") {
                        signal.removeEventListener("abort", handler);
                    }
                }
            },
        };
    }

    function onceEvent(emitter, name, options) {
        const signal = options && typeof options === "object" ? options.signal : undefined;
        if (signal !== undefined && (signal === null || typeof signal !== "object" || typeof signal.addEventListener !== "function")) {
            return Promise.reject(makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.signal must be an AbortSignal"));
        }
        if (signal && signal.aborted) {
            return Promise.reject(makeAbortError(signal));
        }
        return new Promise((resolve, reject) => {
            let abortSub = null;
            const cleanup = () => {
                if (abortSub) abortSub[Symbol.dispose]();
                if (isNodeEmitter(emitter)) {
                    emitter.removeListener(name, onEvent);
                    if (name !== "error") {
                        emitter.removeListener("error", onError);
                    }
                } else if (isDomEventTarget(emitter)) {
                    emitter.removeEventListener(name, onDomEvent);
                }
            };
            const onEvent = (...args) => {
                cleanup();
                resolve(args);
            };
            const onDomEvent = (ev) => {
                cleanup();
                resolve([ev]);
            };
            const onError = (err) => {
                cleanup();
                reject(err);
            };
            if (isNodeEmitter(emitter)) {
                emitter.on(name, onEvent);
                if (name !== "error") {
                    emitter.on("error", onError);
                }
            } else if (isDomEventTarget(emitter)) {
                emitter.addEventListener(name, onDomEvent, { once: true });
            } else {
                reject(makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "emitter must be an EventEmitter or EventTarget"));
                return;
            }
            if (signal) {
                abortSub = addAbortListener(signal, () => {
                    cleanup();
                    reject(makeAbortError(signal));
                });
            }
        });
    }

    function onEvent(emitter, name, options) {
        const signal = options && typeof options === "object" ? options.signal : undefined;
        if (signal !== undefined && (signal === null || typeof signal !== "object" || typeof signal.addEventListener !== "function")) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.signal must be an AbortSignal");
        }
        if (signal && signal.aborted) {
            throw makeAbortError(signal);
        }
        if (!isNodeEmitter(emitter) && !isDomEventTarget(emitter)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "emitter must be an EventEmitter or EventTarget");
        }

        const unconsumedEvents = [];
        const unconsumedPromises = [];
        let error = null;
        let finished = false;
        let abortSub = null;

        const eventHandler = (...args) => {
            if (unconsumedPromises.length > 0) {
                const { resolve } = unconsumedPromises.shift();
                resolve({ value: args, done: false });
            } else {
                unconsumedEvents.push(args);
            }
        };
        const domHandler = (ev) => eventHandler(ev);
        const errorHandler = (err) => {
            finished = true;
            if (unconsumedPromises.length > 0) {
                const { reject } = unconsumedPromises.shift();
                reject(err);
            } else {
                error = err;
            }
            cleanup();
        };

        const cleanup = () => {
            finished = true;
            if (abortSub) {
                abortSub[Symbol.dispose]();
                abortSub = null;
            }
            if (isNodeEmitter(emitter)) {
                emitter.removeListener(name, eventHandler);
                if (name !== "error") {
                    emitter.removeListener("error", errorHandler);
                }
            } else if (isDomEventTarget(emitter)) {
                emitter.removeEventListener(name, domHandler);
            }
        };

        if (isNodeEmitter(emitter)) {
            emitter.on(name, eventHandler);
            if (name !== "error") {
                emitter.on("error", errorHandler);
            }
        } else {
            emitter.addEventListener(name, domHandler);
        }

        if (signal) {
            abortSub = addAbortListener(signal, () => {
                errorHandler(makeAbortError(signal));
            });
        }

        const iterator = {
            next() {
                if (unconsumedEvents.length > 0) {
                    return Promise.resolve({ value: unconsumedEvents.shift(), done: false });
                }
                if (error !== null) {
                    const err = error;
                    error = null;
                    return Promise.reject(err);
                }
                if (finished) {
                    return Promise.resolve({ value: undefined, done: true });
                }
                return new Promise((resolve, reject) => {
                    unconsumedPromises.push({ resolve, reject });
                });
            },
            return() {
                cleanup();
                while (unconsumedPromises.length > 0) {
                    const { resolve } = unconsumedPromises.shift();
                    resolve({ value: undefined, done: true });
                }
                return Promise.resolve({ value: undefined, done: true });
            },
            throw(err) {
                cleanup();
                return Promise.reject(err);
            },
            [Symbol.asyncIterator]() {
                return this;
            },
        };
        return iterator;
    }

    function getEventListeners(emitter, name) {
        if (isNodeEmitter(emitter)) {
            if (typeof emitter.listeners === "function") {
                return emitter.listeners(name);
            }
        }
        const events = getEventsMap(emitter);
        if (events) {
            const list = events.get(name);
            return list ? list.map((fn) => unwrapOnceListener(fn)) : [];
        }
        return [];
    }

    function setMaxListeners(n = defaultMaxListenersValue, ...eventTargets) {
        if (typeof n !== "number" || Number.isNaN(n) || n < 0) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "n must be a non-negative number");
        }
        if (eventTargets.length === 0) {
            defaultMaxListenersValue = n;
            return;
        }
        for (let i = 0; i < eventTargets.length; i++) {
            const target = eventTargets[i];
            if (target && typeof target.setMaxListeners === "function") {
                target.setMaxListeners(n);
            } else if (target && typeof target === "object") {
                defineInternalProp(target, kMaxListeners, n);
            } else {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "eventTarget must be an EventEmitter");
            }
        }
    }

    function listenerCountFn(emitter, eventName) {
        if (!emitter || typeof emitter.listenerCount !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "emitter must be an EventEmitter");
        }
        return emitter.listenerCount(eventName);
    }

    objectDefineProperty(EventEmitter, "defaultMaxListeners", {
        enumerable: true,
        configurable: true,
        get() { return defaultMaxListenersValue; },
        set(val) {
            if (typeof val !== "number" || Number.isNaN(val) || val < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "defaultMaxListeners must be a non-negative number");
            }
            defaultMaxListenersValue = val;
        },
    });
    objectDefineProperty(EventEmitter, "captureRejections", {
        enumerable: true,
        configurable: true,
        get() { return captureRejectionsValue; },
        set(val) { captureRejectionsValue = Boolean(val); },
    });
    EventEmitter.EventEmitter = EventEmitter;
    EventEmitter.errorMonitor = errorMonitor;
    EventEmitter.captureRejectionSymbol = captureRejectionSymbol;
    EventEmitter.once = onceEvent;
    EventEmitter.on = onEvent;
    EventEmitter.getEventListeners = getEventListeners;
    EventEmitter.setMaxListeners = setMaxListeners;
    EventEmitter.addAbortListener = addAbortListener;
    EventEmitter.listenerCount = listenerCountFn;

    const eventsMod = EventEmitter;

    // -------------------------------------------------------------------------
    // node:process
    // -------------------------------------------------------------------------
    const procMeta = host.processInfo();
    const processStartNanos = BigInt(host.processHrtimeNanos());
    const envOverrides = new Map();
    const envDeleted = new Set();
    const hostProcessEnvGet = host.processEnvGet;
    const hostProcessEnvEntries = host.processEnvEntries;
    const hostProcessEnvSet = typeof host.processEnvSet === "function" ? host.processEnvSet : null;
    const hostProcessEnvDelete = typeof host.processEnvDelete === "function" ? host.processEnvDelete : null;
    // V8's optional-string op represents an absent value as null; QuickJS
    // returns undefined. Both mean the property is absent.
    function processEnvGet(key) {
        const value = hostProcessEnvGet(key);
        return value === null ? undefined : value;
    }

    const processEnv = new Proxy(objectCreate(null), {
        get(_target, prop) {
            if (typeof prop === "symbol") return undefined;
            if (envOverrides.has(prop)) return envOverrides.get(prop);
            if (envDeleted.has(prop)) return undefined;
            return processEnvGet(prop);
        },
        set(_target, prop, value) {
            if (typeof prop === "symbol") return false;
            const nextValue = String(value);
            if (hostProcessEnvSet !== null && hostProcessEnvSet(prop, nextValue) === true) {
                envDeleted.delete(prop);
                envOverrides.delete(prop);
                return true;
            }
            // Without a host store, mirror its Node.js semantics: ignore
            // invalid-syntax writes and brand-new keys containing `=`, but keep
            // capacity failures as RangeError.
            if (!isValidProcessEnvKey(prop) || !isValidProcessEnvValue(nextValue)) {
                return true;
            }
            // Per-drive Win32 cwd keys (`=C:`) are the one legal
            // `=`-containing key: Node stores them in the environment
            // block and `path.win32.resolve` reads them from there.
            const isDriveCwdKey = prop.length === 3
                && prop[0] === "="
                && prop[2] === ":"
                && ((prop[1] >= "A" && prop[1] <= "Z") || (prop[1] >= "a" && prop[1] <= "z"));
            if (!isDriveCwdKey
                && reflectApplyIntrinsic(nativeStringIndexOf, prop, ["="]) !== -1
                && processEnvGet(prop) === undefined) {
                return true;
            }
            if (!processEnvBytesWithinLimit(prop, MAX_PROCESS_ENV_KEY_BYTES)
                || !processEnvBytesWithinLimit(nextValue, MAX_PROCESS_ENV_VALUE_BYTES)) {
                throw makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    "process.env entry exceeds supported limits",
                );
            }
            envDeleted.delete(prop);
            envOverrides.set(prop, nextValue);
            return true;
        },
        has(_target, prop) {
            if (typeof prop === "symbol") return false;
            if (envOverrides.has(prop)) return true;
            if (envDeleted.has(prop)) return false;
            return processEnvGet(prop) !== undefined;
        },
        deleteProperty(_target, prop) {
            if (typeof prop === "symbol") return false;
            if (!isValidProcessEnvKey(prop)) return true;
            if (hostProcessEnvDelete !== null && hostProcessEnvDelete(prop) === true) {
                envOverrides.delete(prop);
                envDeleted.delete(prop);
                return true;
            }
            envOverrides.delete(prop);
            envDeleted.add(prop);
            return true;
        },
        ownKeys() {
            const keys = new Set();
            for (const [k] of hostProcessEnvEntries()) {
                if (!envDeleted.has(k)) keys.add(k);
            }
            for (const k of envOverrides.keys()) {
                keys.add(k);
            }
            return Array.from(keys);
        },
        getOwnPropertyDescriptor(_target, prop) {
            if (typeof prop === "symbol") return undefined;
            let value;
            if (envOverrides.has(prop)) {
                value = envOverrides.get(prop);
            } else if (envDeleted.has(prop)) {
                return undefined;
            } else {
                value = processEnvGet(prop);
                if (value === undefined) return undefined;
            }
            return {
                value,
                writable: true,
                enumerable: true,
                configurable: true,
            };
        },
    });

    // Effective `process.env` entries: host entries minus deletions, plus overrides.
    // Called later by `parseChildArgs` so child processes see the same map reads and keys do.
    function snapshotProcessEnv() {
        const entries = [];
        const seen = new Set();
        const hostEntries = hostProcessEnvEntries();
        for (let i = 0; i < hostEntries.length; i++) {
            const pair = hostEntries[i];
            const key = pair[0];
            if (!isOsProcessEnvKey(key) || envDeleted.has(key)) continue;
            const value = envOverrides.has(key) ? envOverrides.get(key) : pair[1];
            const text = String(value);
            if (reflectApplyIntrinsic(nativeStringIndexOf, text, ["\0"]) !== -1) continue;
            entries.push([key, text]);
            seen.add(key);
        }
        for (const key of envOverrides.keys()) {
            if (!isOsProcessEnvKey(key) || seen.has(key) || envDeleted.has(key)) continue;
            const text = String(envOverrides.get(key));
            if (reflectApplyIntrinsic(nativeStringIndexOf, text, ["\0"]) !== -1) continue;
            entries.push([key, text]);
        }
        return entries;
    }

    function hrtime(prev) {
        let nanos = BigInt(host.processHrtimeNanos());
        if (prev !== undefined) {
            if (!arrayIsArray(prev) || prev.length !== 2) {
                throw new makeTypeError("The \"time\" argument must be an array of [seconds, nanoseconds]");
            }
            const prevNanos = BigInt(mathTrunc(prev[0])) * 1000000000n + BigInt(mathTrunc(prev[1]));
            nanos -= prevNanos;
        }
        const secs = nanos / 1000000000n;
        const rem = nanos % 1000000000n;
        return [Number(secs), Number(rem)];
    }
    hrtime.bigint = () => BigInt(host.processHrtimeNanos());

    function normalizeExitCode(code) {
        if (code === undefined || code === null) return undefined;
        const n = Number(code);
        if (!numberIsFinite(n)) {
            throw new makeTypeError("exitCode must be a finite integer");
        }
        return n | 0;
    }

    function computeTtyColorDepth(isTty, envArg) {
        const env = envArg && typeof envArg === "object" ? envArg : processMod.env;
        if (env.NO_COLOR !== undefined && env.NO_COLOR !== "") return 1;
        if (env.FORCE_COLOR !== undefined) {
            const fc = String(env.FORCE_COLOR).trim();
            if (fc === "0" || fc === "false") return 1;
            if (fc === "2") return 8;
            if (fc === "3") return 24;
            if (fc === "1" || fc === "true" || fc === "") return 4;
        }
        if (!isTty) return 1;
        const colorterm = String(env.COLORTERM || "").toLowerCase();
        if (colorterm === "truecolor" || colorterm === "24bit") return 24;
        const term = String(env.TERM || "").toLowerCase();
        if (term.includes("256color")) return 8;
        if (term === "dumb") return 1;
        return 4;
    }

    function ttyHasColors(countOrEnv, maybeEnv) {
        let count = 16;
        let env = maybeEnv;
        if (typeof countOrEnv === "object" && countOrEnv !== null) {
            env = countOrEnv;
        } else if (countOrEnv !== undefined) {
            count = Number(countOrEnv);
        }
        if (!numberIsFinite(count) || count < 2) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "count must be >= 2");
        }
        return 2 ** this.getColorDepth(env) >= count;
    }

    function makeProcessWritableStream(fd, writeHostFn, isTTY) {
        const stream = new EventEmitter();
        stream.fd = fd;
        stream.isTTY = Boolean(isTTY);
        if (isTTY) {
            stream.getColorDepth = (env) => computeTtyColorDepth(true, env);
            stream.hasColors = ttyHasColors;
        }
        stream.writable = true;
        stream.write = (chunk, encodingOrCb, maybeCb) => {
            let enc = "utf8";
            let cb = null;
            if (typeof encodingOrCb === "function") {
                cb = encodingOrCb;
            } else {
                if (encodingOrCb !== undefined && encodingOrCb !== null) enc = encodingOrCb;
                if (typeof maybeCb === "function") cb = maybeCb;
            }
            const bytes = toBytes(chunk, enc);
            writeHostFn(bytes);
            if (cb) scheduleMicrotask(() => cb(null));
            return true;
        };
        stream.end = (chunk, encodingOrCb, maybeCb) => {
            if (typeof chunk === "function") {
                scheduleMicrotask(chunk);
            } else if (chunk !== undefined) {
                stream.write(chunk, encodingOrCb, maybeCb);
            }
            return stream;
        };
        return stream;
    }

    const processStdin = new EventEmitter();
    processStdin.fd = 0;
    processStdin.isTTY = Boolean(procMeta.stdinIsTTY);
    processStdin.readable = true;
    processStdin.setEncoding = function setEncoding(enc) {
        normalizeEncoding(enc);
        return this;
    };
    processStdin.read = () => null;
    processStdin.pause = function pause() { return this; };
    processStdin.resume = function resume() { return this; };
    processStdin[Symbol.asyncIterator] = async function* stdinIter() {};

    const processStdout = makeProcessWritableStream(1, (b) => host.processWriteStdout(b), procMeta.stdoutIsTTY);
    const processStderr = makeProcessWritableStream(2, (b) => host.processWriteStderr(b), procMeta.stderrIsTTY);

    const processEmitter = new EventEmitter();
    let sourceMapsEnabledState = false;

    function setSourceMapsEnabledFn(val) {
        if (typeof val !== "boolean") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "enabled" argument must be of type boolean.${formatArgTypeReceived(val)}`,
            );
        }
        sourceMapsEnabledState = val;
    }

    function emitWarningFn(warning, typeOrOptions, code, ctor) {
        const isError = typeof warning === "object" && warning !== null && warning instanceof makeError;
        if (typeof warning !== "string" && !isError) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "warning" argument must be of type string or an instance of Error.${formatArgTypeReceived(warning)}`,
            );
        }
        let warnErr;
        if (isError) {
            warnErr = warning;
        } else {
            let type = "Warning";
            let warnCode;
            let detail;
            let warnCtor = ctor;
            if (typeof typeOrOptions === "object" && typeOrOptions !== null) {
                const optType = ownOpt(typeOrOptions, "type");
                if (optType !== undefined) {
                    if (typeof optType !== "string") {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_TYPE",
                            `The "type" argument must be of type string.${formatArgTypeReceived(optType)}`,
                        );
                    }
                    type = optType;
                }
                const optCode = ownOpt(typeOrOptions, "code");
                if (optCode !== undefined) {
                    if (typeof optCode !== "string") {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_TYPE",
                            `The "code" argument must be of type string.${formatArgTypeReceived(optCode)}`,
                        );
                    }
                    warnCode = optCode;
                }
                const optDetail = ownOpt(typeOrOptions, "detail");
                if (typeof optDetail === "string") {
                    detail = optDetail;
                }
                const optCtor = ownOpt(typeOrOptions, "ctor");
                if (typeof optCtor === "function") {
                    warnCtor = optCtor;
                }
            } else {
                if (typeOrOptions !== undefined) {
                    if (typeof typeOrOptions !== "string") {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_TYPE",
                            `The "type" argument must be of type string.${formatArgTypeReceived(typeOrOptions)}`,
                        );
                    }
                    type = typeOrOptions;
                }
                if (typeof code === "function") {
                    warnCtor = code;
                } else if (code !== undefined) {
                    if (typeof code !== "string") {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_TYPE",
                            `The "code" argument must be of type string.${formatArgTypeReceived(code)}`,
                        );
                    }
                    warnCode = code;
                }
            }
            warnErr = new makeError(warning);
            defineDataProp(warnErr, "name", type);
            if (warnCode !== undefined) {
                defineDataProp(warnErr, "code", warnCode);
            }
            if (detail !== undefined) {
                defineDataProp(warnErr, "detail", detail);
            }
            if (bootErrorCaptureStackTrace) {
                bootErrorCaptureStackTrace(warnErr, typeof warnCtor === "function" ? warnCtor : emitWarningFn);
            }
        }
        const wName = warnErr.name || "Warning";
        if (processMod.noDeprecation && wName === "DeprecationWarning") {
            return;
        }
        scheduleMicrotask(() => {
            if (processEmitter.listenerCount("warning") > 0) {
                processEmitter.emit("warning", warnErr);
            }
            const wMsg = warnErr.message !== undefined ? String(warnErr.message) : "";
            const codeTag = typeof warnErr.code === "string" && warnErr.code.length > 0
                ? `[${warnErr.code}] `
                : "";
            let text = `(node:${procMeta.pid}) ${codeTag}${wName}: ${wMsg}\n`;
            if (typeof warnErr.detail === "string" && warnErr.detail.length > 0) {
                text += `${warnErr.detail}\n`;
            }
            processMod.stderr.write(text);
        });
    }

    const nativeOpen = host.nativeOpen;
    const nativeBuffer = Buffer;
    const nativeIsBuffer = Buffer.isBuffer;
    function nativeDlopen(mod, filename, flags) {
        if (typeof nativeOpen !== "function") {
            throw isV8
                ? makeNodeError(makeError, "ERR_NATIVE_NOT_BUILT", "ERR_NATIVE_NOT_BUILT: native addons were not built into vjs")
                : makeNodeError(makeError, "ERR_NATIVE_UNSUPPORTED_ENGINE", "ERR_NATIVE_UNSUPPORTED_ENGINE: native addons are not supported by QuickJS");
        }
        if (mod === null || typeof mod !== "object" || typeof filename !== "string") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "dlopen requires a module object and local filename");
        }
        if (flags !== undefined) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "dlopen flags are unsupported");
        }
        const exports = mod.exports;
        if (exports === null || typeof exports !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "dlopen requires module.exports to be an object");
        }
        try {
            const loaded = nativeOpen(filename, exports, (buffer) => new nativeBuffer(buffer),
                nativeIsBuffer, (error) => { throw error; }, () => {});
            defineDataProp(mod, "exports", loaded);
        } catch (error) {
            // Translate host errors without touching arbitrary addon exceptions.
            const msg = error?.message;
            if (typeof msg === "string") {
                const codes = [
                    "ERR_NATIVE_DENIED", "ERR_NATIVE_PATH", "ERR_NATIVE_LOAD",
                    "ERR_NATIVE_MODULE", "ERR_NATIVE_ABI",
                ];
                for (let index = 0; index < codes.length; index += 1) {
                    const code = codes[index];
                    if (reflectApplyIntrinsic(nativeStringStartsWith, msg, [code + ": "])) {
                        throw makeNodeError(makeError, code, msg);
                    }
                }
            }
            throw error;
        }
    }

    const processMod = {
        dlopen: nativeDlopen,
        argv: Object.freeze(procMeta.argv.slice()),
        argv0: procMeta.argv0 ?? procMeta.argv[0] ?? "vjs",
        execPath: typeof host.processExecPath === "function"
            ? host.processExecPath()
            : (procMeta.execPath ?? procMeta.argv[0] ?? "vjs"),
        execArgv: Object.freeze(arrayIsArray(procMeta.execArgv) ? procMeta.execArgv.slice() : []),
        cwd: () => host.processCwd(),
        chdir: (dir) => host.processChdir(assertString(dir, "directory")),
        env: processEnv,
        exit: (code) => {
            const normalized = code === undefined ? undefined : normalizeExitCode(code);
            host.processExit(normalized);
        },
        platform: procMeta.platform,
        arch: procMeta.arch,
        pid: procMeta.pid,
        version: procMeta.version,
        versions: Object.freeze({ ...procMeta.versions }),
        // Node-compatible capability flags. `require_module` is true because
        // confined `require(esm)` is supported on both engines; the TLS flags
        // are true only where the native TLS backend exists (V8).
        features: Object.freeze({
            inspector: false,
            debug: false,
            uv: false,
            ipv6: true,
            tls_alpn: typeof host.netTcpConnect === "function",
            tls_sni: typeof host.netTcpConnect === "function",
            tls_ocsp: false,
            tls: typeof host.netTcpConnect === "function",
            openssl_is_boringssl: false,
            cached_builtins: false,
            require_module: true,
            dtls: false,
            quic: host.hasQuic === true,
            typescript: "strip",
        }),
        hrtime,
        stdin: processStdin,
        stdout: processStdout,
        stderr: processStderr,
        nextTick(callback, ...args) {
            if (typeof callback !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "Callback must be a function");
            }
            const wrapped = wrapAsyncCallback ? wrapAsyncCallback(callback) : callback;
            scheduleMicrotask(() => wrapped(...args));
        },
        uptime() {
            const elapsed = BigInt(host.processHrtimeNanos()) - processStartNanos;
            return Number(elapsed) / 1e9;
        },
        setSourceMapsEnabled: setSourceMapsEnabledFn,
        emitWarning: emitWarningFn,
        on(eventName, listener) {
            processEmitter.on(eventName, listener);
            return processMod;
        },
        once(eventName, listener) {
            processEmitter.once(eventName, listener);
            return processMod;
        },
        off(eventName, listener) {
            processEmitter.off(eventName, listener);
            return processMod;
        },
        emit(eventName, ...args) {
            return processEmitter.emit(eventName, ...args);
        },
        addListener(eventName, listener) {
            processEmitter.addListener(eventName, listener);
            return processMod;
        },
        removeListener(eventName, listener) {
            processEmitter.removeListener(eventName, listener);
            return processMod;
        },
        removeAllListeners(eventName) {
            processEmitter.removeAllListeners(eventName);
            return processMod;
        },
        listeners(eventName) {
            return processEmitter.listeners(eventName);
        },
        listenerCount(eventName, listener) {
            return processEmitter.listenerCount(eventName, listener);
        },
    };
    if (procMeta.hasUnixIdentity === true) {
        processMod.getuid = () => host.processGetuid();
        processMod.geteuid = () => host.processGeteuid();
        processMod.getgid = () => host.processGetgid();
        processMod.getegid = () => host.processGetegid();
        processMod.getgroups = () => host.processGetgroups();
    }
    Object.defineProperty(processMod, Symbol.toStringTag, { value: "process", configurable: true });
    Object.defineProperty(processMod, "exitCode", {
        enumerable: true,
        configurable: false,
        get() {
            return host.processGetExitCode();
        },
        set(val) {
            host.processSetExitCode(normalizeExitCode(val));
        },
    });
    Object.defineProperty(processMod, "sourceMapsEnabled", {
        enumerable: true,
        configurable: true,
        get() {
            return sourceMapsEnabledState;
        },
    });
