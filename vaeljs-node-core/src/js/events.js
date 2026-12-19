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
    const evArrayPush = fnCallBind(Array.prototype.push);
    const evArrayUnshift = fnCallBind(Array.prototype.unshift);
    const evArraySplice = fnCallBind(Array.prototype.splice);
    const evReflectApply = reflectApplyIntrinsic;
    const evFnApply = fnCallBind(Function.prototype.apply);
    const evFnCall = fnCallBind(Function.prototype.call);
    const evPromiseCtor = bootProtos.NativePromise;
    // R3-M1: boot-captured dispose symbol — `addAbortListener` returns
    // are built at CALL time (after guest code), so the live
    // `Symbol.dispose` global must never be read there.
    const evDisposeSymbol = bootProtos.NativeSymbol.dispose;
    const evMapGet = bootProtos.mapGetIntrinsic;
    const evMapSet = bootProtos.mapSetIntrinsic;
    const evMapHas = bootProtos.mapHasIntrinsic;
    const evMapDelete = bootProtos.mapDeleteIntrinsic;
    const evMapForEach = bootProtos.mapForEach;
    const evMapSize = bootProtos.mapSizeGet;
    const evWeakSetHas = bootProtos.weakSetHasBound;
    const evWeakSetAdd = bootProtos.weakSetAddBound;
    const evWeakSetDelete = bootProtos.weakSetDeleteBound;
    const bootSymbolAsyncIterator = bootProtos.symbolAsyncIterator;
    const evWarnedLists = new bootProtos.NativeWeakSet();
    const evFacades = new makeWeakMap();

    function coerceEventName(name) {
        return typeof name === "symbol" ? name : stringCoerce(name);
    }

    function copyListenerArray(list) {
        const out = [];
        for (let i = 0; i < list.length; i++) defineDataProp(out, i, list[i]);
        return out;
    }

    function getOrCreateFacade(emitter) {
        let facade = weakMapGet(evFacades, emitter);
        if (facade === undefined) {
            facade = objectCreate(null);
            weakMapSet(evFacades, emitter, facade);
            try { emitter._events = facade; } catch { /* read-only facade target */ }
        }
        return facade;
    }

    // Incremental facade update for a single modified key only (O(list))
    // instead of rebuilding the whole _events object on every mutation.
    function syncEventsFacadeFor(emitter, eventName) {
        const events = getEventsMap(emitter);
        if (!events) return;
        const facade = getOrCreateFacade(emitter);
        const list = evMapGet(events, eventName);
        if (list && list.length > 0) {
            facade[eventName] = list.length === 1 ? list[0] : copyListenerArray(list);
        } else {
            delete facade[eventName];
        }
        try { emitter._eventsCount = evMapSize(events); } catch { /* ignore */ }
        try {
            emitter._maxListeners = hasOwn(emitter, kMaxListeners) ? emitter[kMaxListeners] : undefined;
        } catch { /* ignore */ }
    }

    function syncEventsFacade(emitter) {
        const events = getEventsMap(emitter);
        if (!events) return;
        const facade = getOrCreateFacade(emitter);
        // Clear/rebuild stale keys first so removed events never leak.
        {
            const existingKeys = reflectOwnKeys(facade);
            for (let i = 0; i < existingKeys.length; i++) {
                if (!evMapHas(events, existingKeys[i])) delete facade[existingKeys[i]];
            }
        }
        // Full rebuild is only used on init/removeAll paths.
        evMapForEach(events, (list, key) => {
            facade[key] = list.length === 1 ? list[0] : copyListenerArray(list);
        });
        try { emitter._eventsCount = evMapSize(events); } catch { /* ignore */ }
        try {
            emitter._maxListeners = hasOwn(emitter, kMaxListeners) ? emitter[kMaxListeners] : undefined;
        } catch { /* ignore */ }
    }

    function warnMaxListenersExceeded(emitter, eventName, list) {
        try {
            const max = typeof emitter.getMaxListeners === "function"
                ? emitter.getMaxListeners()
                : defaultMaxListenersValue;
            if (!(max > 0) || list.length <= max) return;
            if (hasOwn(list, "warned") && list.warned) return;
            if (evWeakSetHas(evWarnedLists, list)) return;
            evWeakSetAdd(evWarnedLists, list);
            try { list.warned = true; } catch { /* frozen lists stay WeakSet-tracked */ }
            let ctorName = "EventEmitter";
            try {
                const ctor = emitter.constructor;
                if (ctor && typeof ctor.name === "string" && ctor.name.length > 0) ctorName = ctor.name;
            } catch { /* keep default */ }
            const warnErr = new makeError(
                `Possible EventEmitter memory leak detected. ${list.length} ${stringCoerce(eventName)} listeners added to [${ctorName}]. MaxListeners is ${max}. Use emitter.setMaxListeners() to increase limit`,
            );
            warnErr.name = "MaxListenersExceededWarning";
            defineDataProp(warnErr, "code", "ERR_MAX_LISTENERS_EXCEEDED");
            if (typeof processMod !== "undefined" && processMod && typeof processMod.emitWarning === "function") {
                processMod.emitWarning(warnErr);
            }
        } catch {
            // Warning delivery must never break listener registration.
        }
    }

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
        if (hasOwn(fn, kOnceOriginal)) return fn[kOnceOriginal];
        try {
            if (typeof fn === "function") {
                const ownListener = ownOpt(fn, "listener");
                if (typeof ownListener === "function") return ownListener;
            }
        } catch { /* fall through */ }
        return fn;
    }

    function ensureEventsMap(emitter) {
        if (!hasOwn(emitter, kEvents) || !emitter[kEvents]) {
            defineInternalProp(emitter, kEvents, new makeMap());
        }
        return emitter[kEvents];
    }

    function addListenerInternal(emitter, eventName, listener, prepend) {
        checkListener(listener);
        eventName = coerceEventName(eventName);
        const events = ensureEventsMap(emitter);
        if (evMapHas(events, "newListener")) {
            emitter.emit("newListener", eventName, unwrapOnceListener(listener));
        }
        let list = evMapGet(events, eventName);
        if (!list) {
            list = [listener];
            evMapSet(events, eventName, list);
        } else if (prepend) {
            evArrayUnshift(list, listener);
        } else {
            evArrayPush(list, listener);
        }
        warnMaxListenersExceeded(emitter, eventName, list);
        syncEventsFacadeFor(emitter, eventName);
        return emitter;
    }

    function makeOnceWrapper(emitter, eventName, listener) {
        let fired = false;
        const wrapper = function onceWrapper(...args) {
            if (fired) return undefined;
            fired = true;
            emitter.removeListener(eventName, wrapper);
            return evFnApply(listener, this, args);
        };
        defineInternalProp(wrapper, kOnceOriginal, listener);
        try { wrapper.listener = listener; } catch { /* ignore */ }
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
            bootPromiseThen(ret, undefined, (err) => {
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
            options && typeof options === "object" && ownOpt(options, "captureRejections") !== undefined
                ? Boolean(ownOpt(options, "captureRejections"))
                : captureRejectionsValue,
        );
        syncEventsFacade(self);
        return self;
    }

    class EventEmitterImpl {
        constructor(options) {
            initEventEmitter(this, options);
        }

        setMaxListeners(n) {
            if (typeof n !== "number") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"n\" argument must be of type number");
            }
            if (bootNumberIsNaN(n) || n < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "n must be a non-negative number");
            }
            defineInternalProp(this, kMaxListeners, n);
            syncEventsFacade(this);
            return this;
        }

        getMaxListeners() {
            const max = hasOwn(this, kMaxListeners) ? this[kMaxListeners] : undefined;
            return max === undefined ? defaultMaxListenersValue : max;
        }

        emit(eventName, ...args) {
            eventName = coerceEventName(eventName);
            const events = getEventsMap(this);
            if (eventName === "error") {
                const monitors = events ? evMapGet(events, errorMonitor) : undefined;
                if (monitors && monitors.length === 1) {
                    evReflectApply(monitors[0], this, args);
                } else if (monitors && monitors.length > 1) {
                    const copy = copyListenerArray(monitors);
                    for (let i = 0; i < copy.length; i++) {
                        evReflectApply(copy[i], this, args);
                    }
                }
            }
            const listeners = events ? evMapGet(events, eventName) : undefined;
            if (!listeners || listeners.length === 0) {
                if (eventName === "error") {
                    const err = args[0];
                    if (err instanceof makeError) throw err;
                    let text;
                    try {
                        text = stringCoerce(err);
                    } catch {
                        text = "<error>";
                    }
                    const wrapped = makeNodeError(makeError, "ERR_UNHANDLED_ERROR", `Unhandled error. (${text})`);
                    wrapped.context = err;
                    throw wrapped;
                }
                return false;
            }
            const captureRejections = hasOwn(this, kCaptureRejections) && this[kCaptureRejections];
            if (listeners.length === 1) {
                const ret = evReflectApply(listeners[0], this, args);
                if (captureRejections) {
                    handleRejectedListenerPromise(this, eventName, args, ret);
                }
                return true;
            }
            const copy = copyListenerArray(listeners);
            for (let i = 0; i < copy.length; i++) {
                const ret = evReflectApply(copy[i], this, args);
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
            eventName = coerceEventName(eventName);
            const events = getEventsMap(this);
            if (!events) return this;
            const list = evMapGet(events, eventName);
            if (!list) return this;
            let removed = null;
            for (let i = list.length - 1; i >= 0; i--) {
                const entry = list[i];
                if (entry === listener || unwrapOnceListener(entry) === listener) {
                    removed = entry;
                    evArraySplice(list, i, 1);
                    break;
                }
            }
            if (list.length === 0) {
                evMapDelete(events, eventName);
            } else {
                const max = typeof this.getMaxListeners === "function" ? this.getMaxListeners() : 0;
                if (max > 0 && list.length <= max) { evWeakSetDelete(evWarnedLists, list); try { list.warned = false; } catch { /* ignore */ } }
            }
            syncEventsFacadeFor(this, eventName);
            if (removed !== null && evMapHas(events, "removeListener")) {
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
                const keys = [];
                let keysIdx = 0;
                evMapForEach(events, (_list, key) => { defineDataProp(keys, keysIdx, key); keysIdx += 1; });
                for (let i = 0; i < keys.length; i++) {
                    if (keys[i] !== "removeListener") {
                        this.removeAllListeners(keys[i]);
                    }
                }
                const rlList = evMapGet(events, "removeListener");
                if (rlList) {
                    const entries = copyListenerArray(rlList);
                    for (let i = entries.length - 1; i >= 0; i--) {
                        this.emit("removeListener", "removeListener", unwrapOnceListener(entries[i]));
                    }
                    evMapDelete(events, "removeListener");
                }
                syncEventsFacade(this);
                return this;
            }
            eventName = coerceEventName(eventName);
            const list = evMapGet(events, eventName);
            if (!list) return this;
            const entries = copyListenerArray(list);
            if (eventName === "removeListener") {
                for (let i = entries.length - 1; i >= 0; i--) {
                    this.emit("removeListener", "removeListener", unwrapOnceListener(entries[i]));
                }
                evMapDelete(events, eventName);
                syncEventsFacadeFor(this, eventName);
                return this;
            }
            evMapDelete(events, eventName);
            syncEventsFacadeFor(this, eventName);
            if (evMapHas(events, "removeListener")) {
                for (let i = entries.length - 1; i >= 0; i--) {
                    this.emit("removeListener", eventName, unwrapOnceListener(entries[i]));
                }
            }
            return this;
        }

        listeners(eventName) {
            eventName = coerceEventName(eventName);
            const events = getEventsMap(this);
            if (!events) return [];
            const list = evMapGet(events, eventName);
            if (!list) return [];
            const out = [];
            for (let i = 0; i < list.length; i++) defineDataProp(out, i, unwrapOnceListener(list[i]));
            return out;
        }

        rawListeners(eventName) {
            eventName = coerceEventName(eventName);
            const events = getEventsMap(this);
            if (!events) return [];
            const list = evMapGet(events, eventName);
            return list ? copyListenerArray(list) : [];
        }

        listenerCount(eventName, listener) {
            eventName = coerceEventName(eventName);
            const events = getEventsMap(this);
            if (!events) return 0;
            const list = evMapGet(events, eventName);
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
            if (!events) return [];
            const out = [];
            let idx = 0;
            evMapForEach(events, (_list, key) => { defineDataProp(out, idx, key); idx += 1; });
            return out;
        }
    }

    EventEmitterImpl.prototype._events = undefined;
    EventEmitterImpl.prototype._eventsCount = 0;
    EventEmitterImpl.prototype._maxListeners = undefined;
    EventEmitterImpl.prototype.on = EventEmitterImpl.prototype.addListener;
    EventEmitterImpl.prototype.off = EventEmitterImpl.prototype.removeListener;

    const EventEmitter = installLegacyCallable("EventEmitter", EventEmitterImpl, (self, args) => {
        initEventEmitter(self, args[0]);
    });

    function makeAbortError(signal) {
        const err = new makeError("The operation was aborted");
        err.name = "AbortError";
        defineDataProp(err, "code", "ABORT_ERR");
        try {
            err.cause = signal ? signal.reason : undefined;
        } catch {
            err.cause = undefined;
        }
        return err;
    }

    function isNodeEmitter(target) {
        return target !== null
            && (typeof target === "object" || typeof target === "function")
            && typeof target.on === "function";
    }

    function removeEmitterListener(emitter, name, fn) {
        if (emitter && typeof emitter.removeListener === "function") {
            emitter.removeListener(name, fn);
        }
    }

    function validateOnceOnOptions(options) {
        if (options !== undefined && (options === null || typeof options !== "object")) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                "The \"options\" argument must be of type object",
            );
        }
        return options ? ownOpt(options, "signal") : undefined;
    }

    function getEventTargetListeners(target, name) {
        if (!target || (typeof target !== "object" && typeof target !== "function")) return null;
        const holder = (typeof vaelEventTargetListenersHolder !== "undefined")
            ? vaelEventTargetListenersHolder
            : null;
        const reader = holder ? holder.getEventTargetListeners : null;
        if (typeof reader !== "function") return null;
        try {
            const result = evFnCall(reader, null, target, name);
            return arrayIsArray(result) ? result : null;
        } catch {
            return null;
        }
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
            let disposed = false;
            scheduleMicrotask(() => {
                if (!disposed) resource({ type: "abort", target: signal });
            });
            return {
                [evDisposeSymbol]() { disposed = true; },
            };
        }
        let removed = false;
        const handler = (ev) => {
            if (!removed) {
                removed = true;
                resource(ev === undefined ? { type: "abort", target: signal } : ev);
            }
        };
        let algoUnsubscribe = null;
        try {
            const wf = webFetchExports;
            if (wf && typeof wf.subscribeAbortAlgorithm === "function") {
                algoUnsubscribe = wf.subscribeAbortAlgorithm(signal, handler);
            }
        } catch {
            algoUnsubscribe = null;
        }
        // NTIM-09: `disposed` is tracked separately from the handler-fired
        // `removed` flag so disposing from inside the abort handler still
        // unsubscribes — cleanup must not depend on the signal honouring
        // `{ once: true }` (duck-typed AbortSignalLike in the d.ts).
        let disposed = false;
        if (algoUnsubscribe !== null && algoUnsubscribe !== undefined) {
            return {
                [evDisposeSymbol]() {
                    if (!disposed) {
                        disposed = true;
                        removed = true;
                        try { algoUnsubscribe(); } catch { /* ignore */ }
                    }
                },
            };
        }
        signal.addEventListener("abort", handler, { once: true });
        return {
            [evDisposeSymbol]() {
                if (!disposed) {
                    disposed = true;
                    removed = true;
                    if (typeof signal.removeEventListener === "function") {
                        signal.removeEventListener("abort", handler);
                    }
                }
            },
        };
    }

    function onceEvent(emitter, name, options) {
        let signal;
        try {
            signal = validateOnceOnOptions(options);
        } catch (err) {
            return bootPromiseReject(err);
        }
        if (signal !== undefined && (signal === null || typeof signal !== "object" || typeof signal.addEventListener !== "function")) {
            return bootPromiseReject(makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.signal must be an AbortSignal"));
        }
        if (signal && signal.aborted) {
            return bootPromiseReject(makeAbortError(signal));
        }
        return new evPromiseCtor((resolve, reject) => {
            let abortSub = null;
            const cleanup = () => {
                if (abortSub) abortSub[evDisposeSymbol]();
                if (isNodeEmitter(emitter)) {
                    removeEmitterListener(emitter, name, onEvent);
                    if (name !== "error") {
                        removeEmitterListener(emitter, "error", onError);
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
            try {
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
            } catch (setupErr) {
                cleanup();
                reject(setupErr);
            }
        });
    }

    function onEvent(emitter, name, options) {
        const signal = validateOnceOnOptions(options);
        let highWaterMark = 9007199254740991;
        let lowWaterMark = 9007199254740991;
        if (options !== undefined && options !== null) {
            const hwmOpt = ownOpt(options, "highWaterMark");
            if (hwmOpt !== undefined) {
                if (typeof hwmOpt !== "number") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"highWaterMark\" argument must be of type number");
                }
                if (!bootNumberIsSafeInteger(hwmOpt) || hwmOpt < 1) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "The value of \"highWaterMark\" is out of range. It must be a safe integer >= 1");
                }
                highWaterMark = hwmOpt;
                lowWaterMark = hwmOpt;
            }
            const lwmOpt = ownOpt(options, "lowWaterMark");
            if (lwmOpt !== undefined) {
                if (typeof lwmOpt !== "number") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"lowWaterMark\" argument must be of type number");
                }
                if (!bootNumberIsSafeInteger(lwmOpt) || lwmOpt < 1) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "The value of \"lowWaterMark\" is out of range. It must be a safe integer >= 1");
                }
                lowWaterMark = lwmOpt;
            }
            if (lowWaterMark > highWaterMark) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "The value of \"lowWaterMark\" is out of range. It must be <= highWaterMark");
            }
        }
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
        let eventsHead = 0;
        let promisesHead = 0;
        let error = null;
        let hasError = false;
        let finished = false;
        let abortSub = null;
        let pausedByWatermark = false;

        const eventsCount = () => unconsumedEvents.length - eventsHead;
        const promisesCount = () => unconsumedPromises.length - promisesHead;
        const eventsPush = (value) => { evArrayPush(unconsumedEvents, value); };
        const eventsShift = () => {
            if (eventsHead >= unconsumedEvents.length) return undefined;
            const value = unconsumedEvents[eventsHead];
            unconsumedEvents[eventsHead] = undefined;
            eventsHead += 1;
            if (eventsHead === unconsumedEvents.length) {
                unconsumedEvents.length = 0;
                eventsHead = 0;
            } else if (eventsHead > 64 && eventsHead * 2 >= unconsumedEvents.length) {
                evArraySplice(unconsumedEvents, 0, eventsHead);
                eventsHead = 0;
            }
            return value;
        };
        const eventsClear = () => {
            unconsumedEvents.length = 0;
            eventsHead = 0;
        };
        const promisesShift = () => {
            if (promisesHead >= unconsumedPromises.length) return undefined;
            const value = unconsumedPromises[promisesHead];
            unconsumedPromises[promisesHead] = undefined;
            promisesHead += 1;
            if (promisesHead === unconsumedPromises.length) {
                unconsumedPromises.length = 0;
                promisesHead = 0;
            } else if (promisesHead > 64 && promisesHead * 2 >= unconsumedPromises.length) {
                evArraySplice(unconsumedPromises, 0, promisesHead);
                promisesHead = 0;
            }
            return value;
        };

        const eventHandler = (...args) => {
            if (promisesCount() > 0) {
                const { resolve } = promisesShift();
                resolve({ value: args, done: false });
            } else {
                eventsPush(args);
                if (
                    !pausedByWatermark
                    && eventsCount() > highWaterMark
                    && isNodeEmitter(emitter)
                    && typeof emitter.pause === "function"
                ) {
                    pausedByWatermark = true;
                    emitter.pause();
                }
            }
        };
        const domHandler = (ev) => eventHandler(ev);
        const errorHandler = (err) => {
            finished = true;
            if (promisesCount() > 0) {
                // Reject ALL pending waiters, not just the first.
                while (promisesCount() > 0) {
                    const pending = promisesShift();
                    pending.reject(err);
                }
            } else {
                error = err;
                hasError = true;
            }
            cleanup();
        };

        const cleanup = () => {
            finished = true;
            if (abortSub) {
                abortSub[evDisposeSymbol]();
                abortSub = null;
            }
            if (isNodeEmitter(emitter)) {
                removeEmitterListener(emitter, name, eventHandler);
                if (name !== "error") {
                    removeEmitterListener(emitter, "error", errorHandler);
                }
            } else if (isDomEventTarget(emitter)) {
                emitter.removeEventListener(name, domHandler);
            }
        };

        try {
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
        } catch (setupErr) {
            cleanup();
            throw setupErr;
        }

        const iterator = {
            next() {
                if (eventsCount() > 0) {
                    const value = eventsShift();
                    if (
                        pausedByWatermark
                        && eventsCount() < lowWaterMark
                        && isNodeEmitter(emitter)
                        && typeof emitter.resume === "function"
                    ) {
                        pausedByWatermark = false;
                        emitter.resume();
                    }
                    return bootPromiseResolve({ value, done: false });
                }
                if (!finished && signal && signal.aborted) {
                    errorHandler(makeAbortError(signal));
                }
                if (hasError) {
                    const err = error;
                    hasError = false;
                    error = null;
                    return bootPromiseReject(err);
                }
                if (finished) {
                    return bootPromiseResolve({ value: undefined, done: true });
                }
                return new evPromiseCtor((resolve, reject) => {
                    evArrayPush(unconsumedPromises, { resolve, reject });
                });
            },
            return() {
                hasError = false;
                error = null;
                cleanup();
                eventsClear();
                while (promisesCount() > 0) {
                    const pending = promisesShift();
                    pending.resolve({ value: undefined, done: true });
                }
                return bootPromiseResolve({ value: undefined, done: true });
            },
            throw(err) {
                hasError = false;
                error = null;
                if (promisesCount() > 0) {
                    const pending = promisesShift();
                    pending.reject(err);
                }
                cleanup();
                eventsClear();
                while (promisesCount() > 0) {
                    const pending = promisesShift();
                    pending.resolve({ value: undefined, done: true });
                }
                return undefined;
            },
            [bootSymbolAsyncIterator]() {
                return this;
            },
        };
        return iterator;
    }

    function getEventListeners(emitter, name) {
        name = coerceEventName(name);
        if (emitter && typeof emitter.listeners === "function") {
            return emitter.listeners(name);
        }
        const events = getEventsMap(emitter);
        if (events) {
            const list = evMapGet(events, name);
            if (!list) return [];
            const out = [];
            for (let i = 0; i < list.length; i++) defineDataProp(out, i, unwrapOnceListener(list[i]));
            return out;
        }
        const targetListeners = getEventTargetListeners(emitter, name);
        if (targetListeners !== null) return targetListeners;
        throw makeNodeError(
            makeTypeError,
            "ERR_INVALID_ARG_TYPE",
            "The \"emitter\" argument must be an EventEmitter or EventTarget",
        );
    }

    function getMaxListenersFn(target) {
        if (target && typeof target.getMaxListeners === "function") {
            return target.getMaxListeners();
        }
        if (target && (typeof target === "object" || typeof target === "function")) {
            if (hasOwn(target, kMaxListeners)) return target[kMaxListeners];
            if (isDomEventTarget(target)) return defaultMaxListenersValue;
        }
        throw makeNodeError(
            makeTypeError,
            "ERR_INVALID_ARG_TYPE",
            "The \"target\" argument must be an EventEmitter or EventTarget",
        );
    }

    function setMaxListeners(n = defaultMaxListenersValue, ...eventTargets) {
        if (typeof n !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"n\" argument must be of type number");
        }
        if (bootNumberIsNaN(n) || n < 0) {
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
            } else if (
                target
                && (typeof target === "object" || typeof target === "function")
                && (getEventsMap(target) !== undefined || isDomEventTarget(target) || typeof target.on === "function")
            ) {
                defineInternalProp(target, kMaxListeners, n);
                syncEventsFacade(target);
            } else {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "eventTarget must be an EventEmitter");
            }
        }
    }

    function listenerCountFn(emitter, eventName) {
        if (emitter && typeof emitter.listenerCount === "function") {
            return emitter.listenerCount(coerceEventName(eventName));
        }
        const targetListeners = getEventTargetListeners(emitter, coerceEventName(eventName));
        if (targetListeners !== null) return targetListeners.length;
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "emitter must be an EventEmitter");
    }

    objectDefineProperty(EventEmitter, "defaultMaxListeners", {
        enumerable: true,
        configurable: true,
        get() { return defaultMaxListenersValue; },
        set(val) {
            if (typeof val !== "number") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"val\" argument must be of type number");
            }
            if (bootNumberIsNaN(val) || val < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "defaultMaxListeners must be a non-negative number");
            }
            defaultMaxListenersValue = val;
        },
    });
    objectDefineProperty(EventEmitter, "captureRejections", {
        enumerable: true,
        configurable: true,
        get() { return captureRejectionsValue; },
        set(val) {
            if (typeof val !== "boolean") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"val\" argument must be of type boolean");
            }
            captureRejectionsValue = val;
        },
    });
    let cachedAsyncResourceCtor = null;
    let asyncResourceLookupDone = false;
    function loadAsyncResourceCtor() {
        if (asyncResourceLookupDone) return cachedAsyncResourceCtor;
        asyncResourceLookupDone = true;
        try {
            let hooksMod = null;
            if (typeof getBuiltinModuleFn === "function") {
                hooksMod = getBuiltinModuleFn("node:async_hooks");
            }
            if (!hooksMod && !isBlockedNodeBuiltin("node:async_hooks")) {
                try {
                    if (typeof asyncHooksMod !== "undefined" && asyncHooksMod) hooksMod = asyncHooksMod;
                } catch { /* outer async_hooks binding unavailable in this factory */ }
            }
            if (hooksMod && typeof hooksMod.AsyncResource === "function") {
                cachedAsyncResourceCtor = hooksMod.AsyncResource;
            }
        } catch {
            cachedAsyncResourceCtor = null;
        }
        return cachedAsyncResourceCtor;
    }

    const earResources = new makeWeakMap();
    const earOptions = new makeWeakMap();

    class EventEmitterAsyncResourceImpl extends EventEmitterImpl {
        constructor(typeOrOptions, options) {
            let type;
            let opts;
            if (typeof typeOrOptions === "string") {
                type = typeOrOptions;
                opts = options && typeof options === "object" ? options : {};
            } else if (typeOrOptions !== null && typeof typeOrOptions === "object") {
                opts = typeOrOptions;
                const nameOpt = ownOpt(opts, "name");
                type = typeof nameOpt === "string" && nameOpt.length > 0 ? nameOpt : "EventEmitterAsyncResource";
            } else if (typeOrOptions === undefined || typeOrOptions === null) {
                opts = options && typeof options === "object" ? options : {};
                const nameOpt = ownOpt(opts, "name");
                type = typeof nameOpt === "string" && nameOpt.length > 0 ? nameOpt : "EventEmitterAsyncResource";
            } else {
                opts = options && typeof options === "object" ? options : {};
                type = "EventEmitterAsyncResource";
            }
            super(opts);
            weakMapSet(earOptions, this, opts);
            let resource = null;
            const AsyncResourceCtor = loadAsyncResourceCtor();
            if (AsyncResourceCtor) {
                try {
                    const arOpts = objectCreate(null);
                    const trig = ownOpt(opts, "triggerAsyncId");
                    if (trig !== undefined) arOpts.triggerAsyncId = trig;
                    const manual = ownOpt(opts, "requireManualDestroy");
                    if (manual !== undefined) arOpts.requireManualDestroy = manual;
                    resource = new AsyncResourceCtor(type, arOpts);
                } catch {
                    resource = null;
                }
            }
            if (resource) weakMapSet(earResources, this, resource);
        }

        runInAsyncScope(fn, thisArg, ...args) {
            const resource = weakMapGet(earResources, this);
            if (resource && typeof resource.runInAsyncScope === "function") {
                return evReflectApply(resource.runInAsyncScope, resource, [fn, thisArg, ...args]);
            }
            return evFnApply(fn, thisArg, args);
        }

        triggerAsyncId() {
            const resource = weakMapGet(earResources, this);
            if (resource && typeof resource.triggerAsyncId === "function") {
                return evReflectApply(resource.triggerAsyncId, resource, []);
            }
            const opts = weakMapGet(earOptions, this);
            const trig = opts ? ownOpt(opts, "triggerAsyncId") : undefined;
            return typeof trig === "number" ? trig : 0;
        }

        emitDestroy() {
            const resource = weakMapGet(earResources, this);
            if (resource && typeof resource.emitDestroy === "function") {
                evReflectApply(resource.emitDestroy, resource, []);
            }
        }

        emit(eventName, ...args) {
            const resource = weakMapGet(earResources, this);
            if (resource && typeof resource.runInAsyncScope === "function") {
                const self = this;
                return evReflectApply(resource.runInAsyncScope, resource, [
                    () => evReflectApply(EventEmitterImpl.prototype.emit, self, [eventName, ...args]),
                    undefined,
                ]);
            }
            return super.emit(eventName, ...args);
        }
    }

    const EventEmitterAsyncResource = EventEmitterAsyncResourceImpl;

    EventEmitter.init = function init(options) {
        initEventEmitter(this, options);
        return this;
    };
    EventEmitter.usingDomains = false;
    EventEmitter.getMaxListeners = getMaxListenersFn;
    EventEmitter.EventEmitterAsyncResource = EventEmitterAsyncResource;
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
    const processStartNanos = BigIntCtor(host.processHrtimeNanos());
    const processStartMs = typeof host.processHrtimeMs === "function"
        ? host.processHrtimeMs()
        : numberCoerce(processStartNanos) / 1e6;
    // Captured env-overlay intrinsics (NPROC-04): guest replacement of
    // Map/Set/Array.prototype methods must not change process.env reads.
    const envMapGet = fnCallBind(makeMap.prototype.get);
    const envMapSet = fnCallBind(makeMap.prototype.set);
    const envMapHas = fnCallBind(makeMap.prototype.has);
    const envMapDelete = fnCallBind(makeMap.prototype.delete);
    const envMapForEach = fnCallBind(makeMap.prototype.forEach);
    const envSetAdd = fnCallBind(makeSet.prototype.add);
    const envSetHas = fnCallBind(makeSet.prototype.has);
    const envSetDelete = fnCallBind(makeSet.prototype.delete);
    const envSetForEach = fnCallBind(makeSet.prototype.forEach);
    const envOverrides = new makeMap();
    const envDeleted = new makeSet();
    // Windows environment keys are case-insensitive (Node/libuv preserve
    // the first-written casing): the host store and the JS snapshot cache
    // must agree on that, so get/set/has/delete/ownKeys all resolve keys
    // case-insensitively when the platform is win32.
    const envIsWin32 = procMeta.platform === "win32";
    function envKeyEquals(a, b) {
        return envIsWin32 ? stringToLowerCase(a) === stringToLowerCase(b) : a === b;
    }
    function envCacheActualKey(key) {
        if (envCacheKeys === null) return undefined;
        if (!envIsWin32) return hasOwn(envCache, key) ? key : undefined;
        for (let i = 0; i < envCacheKeys.length; i++) {
            if (envKeyEquals(envCacheKeys[i], key)) return envCacheKeys[i];
        }
        return undefined;
    }
    function envOverrideActualKey(key) {
        if (!envIsWin32) return envMapHas(envOverrides, key) ? key : undefined;
        let found = undefined;
        envMapForEach(envOverrides, (_value, k) => {
            if (found === undefined && envKeyEquals(k, key)) found = k;
        });
        return found;
    }
    function envOverrideHas(key) {
        return envOverrideActualKey(key) !== undefined;
    }
    function envOverrideGet(key) {
        const actual = envOverrideActualKey(key);
        return actual === undefined ? undefined : envMapGet(envOverrides, actual);
    }
    function envOverrideDelete(key) {
        const actual = envOverrideActualKey(key);
        if (actual !== undefined) envMapDelete(envOverrides, actual);
    }
    function envOverrideSet(key, value) {
        const actual = envOverrideActualKey(key);
        envMapSet(envOverrides, actual === undefined ? key : actual, value);
    }
    function envDeletedHas(key) {
        if (!envIsWin32) return envSetHas(envDeleted, key);
        let found = false;
        envSetForEach(envDeleted, (k) => {
            if (envKeyEquals(k, key)) found = true;
        });
        return found;
    }
    function envDeletedDelete(key) {
        if (!envIsWin32) {
            envSetDelete(envDeleted, key);
            return;
        }
        // ES2015 §23.2.3.6: Set.prototype.forEach permits safe deletion
        // during iteration, so delete in place (no intermediate array
        // whose indexed appends an Array.prototype[0] trap could hijack).
        envSetForEach(envDeleted, (k) => {
            if (envKeyEquals(k, key)) envSetDelete(envDeleted, k);
        });
    }
    function envDeletedAdd(key) {
        if (!envIsWin32) {
            envSetAdd(envDeleted, key);
            return;
        }
        envDeletedDelete(key);
        envSetAdd(envDeleted, key);
    }
    const hostProcessEnvGet = host.processEnvGet;
    const hostProcessEnvEntries = host.processEnvEntries;
    const hostProcessEnvSet = typeof host.processEnvSet === "function" ? host.processEnvSet : null;
    const hostProcessEnvDelete = typeof host.processEnvDelete === "function" ? host.processEnvDelete : null;
    const hostProcessEnvVersion = typeof host.processEnvVersion === "function" ? host.processEnvVersion : null;
    // Rust permission gate for `process.env`: when a scoped engine is
    // installed this throws `ERR_ACCESS_DENIED` for denied keys before the
    // JS snapshot cache is consulted, so the cache can never serve a value
    // after `Vael.permissions.revokeSync`. Absent on pre-gate host bags.
    const hostProcessEnvGate = typeof host.processEnvGate === "function" ? host.processEnvGate : null;
    const hostProcessEnvListGate = typeof host.processEnvListGate === "function" ? host.processEnvListGate : null;
    // Direct per-key host read (`op_node_process_env_get_one` /
    // `host_process_env_get_one`): re-checks `env:read` for the single
    // key in Rust and reads it straight from the env store. The JS
    // snapshot cache is populated from entries filtered by BOTH
    // `env:list` and `env:read`, so a read-only grant without `list`
    // would otherwise make `process.env.KEY` come back `undefined`.
    const hostProcessEnvGetOne = typeof host.processEnvGetOne === "function"
        ? host.processEnvGetOne
        : (typeof host.processEnvGet === "function" ? host.processEnvGet : null);
    // Captured at factory time (after the fs.js npm-routing wrappers were
    // installed on the host bag) so `process.loadEnvFile` reads through an
    // unpatched internal helper, never the mutable `node:fs` module object.
    const hostFsReadFileSync = typeof host.fsReadFileSync === "function" ? host.fsReadFileSync : null;
    // Captured at bootstrap (SEC-M2): `loadEnvFile` must never resolve
    // `toFsPath` / `isNpmFsPath` through the mutable global object, where
    // guest pollution of the global object could hijack it.
    const hostFsIsNpmPath = typeof host.fsIsNpmPath === "function" ? host.fsIsNpmPath : null;
    // Host snapshot cache (NPROC-06): rebuilt only when the host store
    // version changes (process.env / vael:os/env mutations bump it), so
    // steady-state reads are plain JS object lookups with no FFI crossing.
    let envCache = null;
    let envCacheKeys = null;
    let envCacheHostVersion = -1;
    let envJsVersion = 0;
    function refreshEnvCache() {
        const version = hostProcessEnvVersion !== null ? hostProcessEnvVersion() : envJsVersion;
        if (envCache !== null && version === envCacheHostVersion) return;
        envCache = objectCreate(null);
        envCacheKeys = [];
        const entries = hostProcessEnvEntries();
        if (arrayIsArray(entries)) {
            for (let i = 0; i < entries.length; i++) {
                const pair = entries[i];
                if (!arrayIsArray(pair) || pair.length < 2) continue;
                defineDataProp(envCache, pair[0], pair[1]);
                arrayPushIntrinsic(envCacheKeys, pair[0]);
            }
        }
        envCacheHostVersion = version;
    }
    // V8's optional-string op represents an absent value as null; QuickJS
    // returns undefined. Both mean the property is absent.
    function processEnvGet(key) {
        if (hostProcessEnvGate !== null) hostProcessEnvGate(key, "read");
        refreshEnvCache();
        if (envIsWin32) {
            const actual = envCacheActualKey(key);
            if (actual !== undefined) return envCache[actual];
        } else if (hasOwn(envCache, key)) {
            return envCache[key];
        }
        // Cache miss: read the single key directly from the host store
        // (its Rust side re-checks `env:read` for this key). This is
        // what makes `--allow-env=read@key:K` (with zero `env:list`)
        // return K's value from `process.env.K`, `'K' in process.env`,
        // and its own-property descriptor, while enumeration still
        // throws. V8 absent values are `null`; normalize to undefined.
        if (hostProcessEnvGetOne !== null) {
            const direct = hostProcessEnvGetOne(key);
            return direct === null ? undefined : direct;
        }
        return undefined;
    }

    const processEnv = new Proxy(objectCreate(null), {
        get(_target, prop) {
            if (typeof prop === "symbol") return undefined;
            // The read gate runs before the JS override/cache layers so a
            // value captured earlier can never be served after revocation.
            if (hostProcessEnvGate !== null) hostProcessEnvGate(prop, "read");
            if (envOverrideHas(prop)) return envOverrideGet(prop);
            if (envDeletedHas(prop)) return undefined;
            return processEnvGet(prop);
        },
        set(_target, prop, value) {
            if (typeof prop === "symbol") return false;
            if (hostProcessEnvGate !== null) hostProcessEnvGate(prop, "write");
            let nextValue = stringCoerce(value);
            // Node truncates values at the first NUL (NPROC-15).
            const nulAt = reflectApplyIntrinsic(nativeStringIndexOf, nextValue, ["\0"]);
            if (nulAt !== -1) {
                nextValue = stringSlice(nextValue, 0, nulAt);
            }
            if (hostProcessEnvSet !== null && hostProcessEnvSet(prop, nextValue) === true) {
                envDeletedDelete(prop);
                envOverrideDelete(prop);
                envJsVersion += 1;
                return true;
            }
            // Without a host store, mirror its Node.js semantics: ignore
            // invalid-syntax writes and brand-new keys containing `=`, but keep
            // capacity failures as RangeError.
            if (!isValidProcessEnvKey(prop)) {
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
            // Prune no-op shadows (NPROC-10): an override equal to the host
            // value needs no tombstone or entry of its own.
            if (processEnvGet(prop) === nextValue) {
                envOverrideDelete(prop);
                envDeletedDelete(prop);
                return true;
            }
            envDeletedDelete(prop);
            envOverrideSet(prop, nextValue);
            envJsVersion += 1;
            return true;
        },
        has(_target, prop) {
            if (typeof prop === "symbol") return false;
            if (hostProcessEnvGate !== null) hostProcessEnvGate(prop, "read");
            if (envOverrideHas(prop)) return true;
            if (envDeletedHas(prop)) return false;
            return processEnvGet(prop) !== undefined;
        },
        deleteProperty(_target, prop) {
            if (typeof prop === "symbol") return false;
            if (hostProcessEnvGate !== null) hostProcessEnvGate(prop, "remove");
            if (!isValidProcessEnvKey(prop)) return true;
            if (hostProcessEnvDelete !== null && hostProcessEnvDelete(prop) === true) {
                envOverrideDelete(prop);
                envDeletedDelete(prop);
                envJsVersion += 1;
                return true;
            }
            envOverrideDelete(prop);
            // Only tombstone keys the host actually provides (NPROC-10).
            if (processEnvGet(prop) !== undefined) {
                envDeletedAdd(prop);
            }
            envJsVersion += 1;
            return true;
        },
        defineProperty(_target, prop, descriptor) {
            if (typeof prop === "symbol") return false;
            // Defining a `process.env` entry is a write: gate it in Rust
            // instead of mutating the proxy target ungated.
            if (hostProcessEnvGate !== null) hostProcessEnvGate(prop, "write");
            if (!isValidProcessEnvKey(prop)) return true;
            // Pre-validate the descriptor BEFORE any environment write:
            // process.env entries are always writable/enumerable/
            // configurable data properties, so any other attribute shape
            // (including accessor descriptors) is a TypeError and must
            // leave the environment untouched.
            if (descriptor === null || typeof descriptor !== "object"
                || hasOwn(descriptor, "get") || hasOwn(descriptor, "set")
                || descriptor.configurable !== true
                || descriptor.enumerable !== true
                || descriptor.writable !== true) {
                throw new makeTypeError(
                    "process.env properties must be defined as writable, enumerable, configurable data properties",
                );
            }
            if (!hasOwn(descriptor, "value")) {
                return false;
            }
            let nextValue = stringCoerce(descriptor.value);
            const nulAt = reflectApplyIntrinsic(nativeStringIndexOf, nextValue, ["\0"]);
            if (nulAt !== -1) {
                nextValue = stringSlice(nextValue, 0, nulAt);
            }
            if (hostProcessEnvSet !== null && hostProcessEnvSet(prop, nextValue) === true) {
                envDeletedDelete(prop);
                envOverrideDelete(prop);
                envJsVersion += 1;
                return true;
            }
            envDeletedDelete(prop);
            envOverrideSet(prop, nextValue);
            envJsVersion += 1;
            return true;
        },
        ownKeys() {
            // Zero `env:list` permission throws instead of silently
            // yielding no keys.
            if (hostProcessEnvListGate !== null) hostProcessEnvListGate();
            refreshEnvCache();
            const keys = [];
            const seen = new makeSet();
            for (let i = 0; i < envCacheKeys.length; i++) {
                const k = envCacheKeys[i];
                if (envDeletedHas(k)) continue;
                bootSetAdd(seen, k);
                arrayPushIntrinsic(keys, k);
            }
            envMapForEach(envOverrides, (_value, k) => {
                // On Windows a differently-cased override for a host key was
                // already emitted above under the host casing.
                if (envIsWin32 && envCacheActualKey(k) !== undefined) return;
                if (hostProcessEnvGate !== null) {
                    try {
                        hostProcessEnvGate(k, "list");
                    } catch {
                        return;
                    }
                }
                if (!bootSetHas(seen, k)) {
                    bootSetAdd(seen, k);
                    arrayPushIntrinsic(keys, k);
                }
            });
            return keys;
        },
        getOwnPropertyDescriptor(_target, prop) {
            if (typeof prop === "symbol") return undefined;
            if (hostProcessEnvGate !== null) hostProcessEnvGate(prop, "read");
            let value;
            if (envOverrideHas(prop)) {
                value = envOverrideGet(prop);
            } else if (envDeletedHas(prop)) {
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
    //
    // NCP-25 (documented limitation): the inherited environment is rebuilt
    // from JS strings, so POSIX env values that are not valid UTF-8 are
    // lossily replaced (U+FFFD) on their way to children, whereas Node
    // passes `envp` bytes through untouched. Explicit `options.env`
    // string values are unaffected.
    function snapshotProcessEnv() {
        if (hostProcessEnvListGate !== null) hostProcessEnvListGate();
        refreshEnvCache();
        const entries = [];
        const seen = new makeSet();
        for (let i = 0; i < envCacheKeys.length; i++) {
            const key = envCacheKeys[i];
            if (!isOsProcessEnvKey(key) || envDeletedHas(key)) continue;
            const value = envOverrideHas(key) ? envOverrideGet(key) : envCache[key];
            const text = stringCoerce(value);
            if (reflectApplyIntrinsic(nativeStringIndexOf, text, ["\0"]) !== -1) continue;
            arrayPushIntrinsic(entries, [key, text]);
            bootSetAdd(seen, key);
        }
        envMapForEach(envOverrides, (value, key) => {
            if (hostProcessEnvGate !== null) {
                try {
                    // Both `list` (key may be enumerated) and `read`
                    // (value may be copied into the child snapshot) must
                    // authorize the key before its override value leaks
                    // into `snapshotProcessEnv()`.
                    hostProcessEnvGate(key, "list");
                    hostProcessEnvGate(key, "read");
                } catch {
                    return;
                }
            }
            if (envIsWin32) {
                const actual = envCacheActualKey(key);
                if (actual !== undefined && bootSetHas(seen, actual)) return;
            }
            if (!isOsProcessEnvKey(key) || bootSetHas(seen, key) || envDeletedHas(key)) return;
            const text = stringCoerce(value);
            if (reflectApplyIntrinsic(nativeStringIndexOf, text, ["\0"]) !== -1) return;
            arrayPushIntrinsic(entries, [key, text]);
        });
        return entries;
    }

    function hrtime(prev) {
        if (prev !== undefined && (!arrayIsArray(prev) || prev.length !== 2)) {
            throw new makeTypeError("The \"time\" argument must be an array of [seconds, nanoseconds]");
        }
        if (typeof host.processHrtimeParts === "function") {
            const parts = host.processHrtimeParts();
            if (prev === undefined) {
                return [parts[0], parts[1]];
            }
            let nanos = BigIntCtor(parts[0]) * 1000000000n + BigIntCtor(parts[1]);
            nanos -= BigIntCtor(mathTrunc(prev[0])) * 1000000000n + BigIntCtor(mathTrunc(prev[1]));
            const secs = nanos / 1000000000n;
            const rem = nanos % 1000000000n;
            return [numberCoerce(secs), numberCoerce(rem)];
        }
        let nanos = BigIntCtor(host.processHrtimeNanos());
        if (prev !== undefined) {
            const prevNanos = BigIntCtor(mathTrunc(prev[0])) * 1000000000n + BigIntCtor(mathTrunc(prev[1]));
            nanos -= prevNanos;
        }
        const secs = nanos / 1000000000n;
        const rem = nanos % 1000000000n;
        return [numberCoerce(secs), numberCoerce(rem)];
    }
    hrtime.bigint = () => BigIntCtor(host.processHrtimeNanos());

    // Node v26 exitCode validation (NPROC-22): undefined/null clear the
    // code, numbers and numeric strings must be safe integers, everything
    // else is a type error. The stored value wraps through int32.
    function normalizeExitCode(code) {
        if (code === undefined || code === null) return undefined;
        let n;
        if (typeof code === "number") {
            n = code;
        } else if (typeof code === "string") {
            n = numberCoerce(code);
            if (bootNumberIsNaN(n)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "code" argument must be of type number.${formatArgTypeReceived(code)}`);
            }
        } else {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "code" argument must be of type number.${formatArgTypeReceived(code)}`);
        }
        if (!bootNumberIsSafeInteger(n)) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "code" is out of range. It must be a safe integer. Received ${n}`);
        }
        return n | 0;
    }

    // Node v26 getColorDepth port (NTTY-06/NTTY-10/NTTY-11). Env keys are
    // read exactly once into locals and all string operations use captured
    // intrinsics, so guest replacement of String/Number/String.prototype
    // methods cannot affect the decision.
    const ttyTermEnvs = objectCreate(null);
    defineDataProp(ttyTermEnvs, "eterm", 4);
    defineDataProp(ttyTermEnvs, "cons25", 4);
    defineDataProp(ttyTermEnvs, "console", 4);
    defineDataProp(ttyTermEnvs, "cygwin", 4);
    defineDataProp(ttyTermEnvs, "dtterm", 4);
    defineDataProp(ttyTermEnvs, "gnome", 4);
    defineDataProp(ttyTermEnvs, "hurd", 4);
    defineDataProp(ttyTermEnvs, "jfbterm", 4);
    defineDataProp(ttyTermEnvs, "konsole", 4);
    defineDataProp(ttyTermEnvs, "kterm", 4);
    defineDataProp(ttyTermEnvs, "mlterm", 4);
    defineDataProp(ttyTermEnvs, "mosh", 24);
    defineDataProp(ttyTermEnvs, "putty", 4);
    defineDataProp(ttyTermEnvs, "st", 4);
    defineDataProp(ttyTermEnvs, "rxvt-unicode-24bit", 24);
    defineDataProp(ttyTermEnvs, "terminator", 24);
    defineDataProp(ttyTermEnvs, "xterm-kitty", 24);
    const ttyCiEnvs = [
        ["APPVEYOR", 8],
        ["BUILDKITE", 8],
        ["CIRCLECI", 24],
        ["DRONE", 8],
        ["GITEA_ACTIONS", 24],
        ["GITHUB_ACTIONS", 24],
        ["GITLAB_CI", 8],
        ["TRAVIS", 8],
    ];
    const ttyTermEnvRegexps = [/ansi/, /color/, /linux/, /direct/, /^con[0-9]*x[0-9]/, /^rxvt/, /^screen/, /^xterm/, /^vt100/, /^vt220/];
    const ttyTruecolorRe = /truecolor/;
    const ttyXterm256Re = /^xterm-256/;
    const ttyTeamcityRe = /^(9\.(0*[1-9]\d*)\.|\d{2,}\.)/;
    const ttyITermOldRe = /^[0-2]\./;
    let ttyColorWarned = false;
    let ttyWindowsReleaseParts = null;
    function warnOnDeactivatedColors(nodeDisable, noColor) {
        if (ttyColorWarned) return;
        let name = "";
        if (nodeDisable !== undefined && nodeDisable !== "") name = "NODE_DISABLE_COLORS";
        if (noColor !== undefined && noColor !== "") {
            if (name !== "") name += "' and '";
            name += "NO_COLOR";
        }
        if (name !== "") {
            ttyColorWarned = true;
            try {
                if (typeof processMod !== "undefined" && processMod && typeof processMod.emitWarning === "function") {
                    processMod.emitWarning(`The '${name}' env is ignored due to the 'FORCE_COLOR' env being set.`, "Warning");
                }
            } catch { /* warning delivery must never break color queries */ }
        }
    }
    function computeTtyColorDepth(isTty, envArg) {
        const env = envArg && typeof envArg === "object" ? envArg : processMod.env;
        const forceColor = env.FORCE_COLOR;
        const nodeDisableColors = env.NODE_DISABLE_COLORS;
        const noColor = env.NO_COLOR;
        const termVal = env.TERM;
        const colorterm = env.COLORTERM;
        const tmux = env.TMUX;
        const termProgram = env.TERM_PROGRAM;
        const termProgramVersion = env.TERM_PROGRAM_VERSION;
        const teamcityVersion = env.TEAMCITY_VERSION;
        const ciName = env.CI_NAME;
        const wtSession = env.WT_SESSION;
        if (forceColor !== undefined) {
            if (forceColor === "" || forceColor === "1" || forceColor === "true") {
                warnOnDeactivatedColors(nodeDisableColors, noColor);
                return 4;
            }
            if (forceColor === "2") {
                warnOnDeactivatedColors(nodeDisableColors, noColor);
                return 8;
            }
            if (forceColor === "3") {
                warnOnDeactivatedColors(nodeDisableColors, noColor);
                return 24;
            }
            return 1;
        }
        if ((nodeDisableColors !== undefined && nodeDisableColors !== "")
            || (noColor !== undefined && noColor !== "")
            || termVal === "dumb") {
            return 1;
        }
        // NOTE: the win32 build-based depth below is a fallback only. The
        // env-driven checks (TMUX/CI/TERM_PROGRAM/COLORTERM/TERM) run first
        // so an explicit TERM such as "xterm-256color" reports 256-color
        // depth on Windows too, instead of the OS-build depth.
        if (tmux) {
            return 24;
        }
        if (hasOwn(env, "TF_BUILD") && hasOwn(env, "AGENT_NAME")) {
            return 4;
        }
        if (hasOwn(env, "CI")) {
            for (let i = 0; i < ttyCiEnvs.length; i++) {
                if (hasOwn(env, ttyCiEnvs[i][0])) return ttyCiEnvs[i][1];
            }
            if (ciName === "codeship") return 8;
            return 1;
        }
        if ("TEAMCITY_VERSION" in env) {
            return vmRegexExec(ttyTeamcityRe, stringCoerce(teamcityVersion)) !== null ? 4 : 1;
        }
        if (termProgram === "iTerm.app") {
            if (!termProgramVersion || vmRegexExec(ttyITermOldRe, stringCoerce(termProgramVersion)) !== null) {
                return 8;
            }
            return 24;
        }
        if (termProgram === "HyperTerm" || termProgram === "MacTerm") {
            return 24;
        }
        if (termProgram === "Apple_Terminal") {
            return 8;
        }
        if (colorterm === "truecolor" || colorterm === "24bit") {
            return 24;
        }
        if (termVal) {
            const termStr = stringCoerce(termVal);
            if (vmRegexExec(ttyTruecolorRe, termStr) !== null) {
                return 24;
            }
            if (vmRegexExec(ttyXterm256Re, termStr) !== null) {
                return 8;
            }
            const termEnv = stringToLowerCase(termStr);
            if (hasOwn(ttyTermEnvs, termEnv)) {
                return ttyTermEnvs[termEnv];
            }
            for (let i = 0; i < ttyTermEnvRegexps.length; i++) {
                if (vmRegexExec(ttyTermEnvRegexps[i], termEnv) !== null) {
                    return 4;
                }
            }
        }
        if (procMeta.platform === "win32") {
            // Windows Terminal always supports truecolor.
            if (wtSession) return 24;
            if (ttyWindowsReleaseParts === null) {
                let releaseStr = "";
                try {
                    releaseStr = typeof host.osRelease === "function" ? stringCoerce(host.osRelease()) : "";
                } catch { releaseStr = ""; }
                ttyWindowsReleaseParts = bootProtos.stringSplitIntrinsic(releaseStr, ".");
            }
            const major = numberCoerce(ttyWindowsReleaseParts[0]);
            if (major >= 10) {
                const build = numberCoerce(ttyWindowsReleaseParts[2]);
                if (build >= 14931) return 24;
                if (build >= 10586) return 8;
            }
            return 4;
        }
        if (colorterm) {
            return 4;
        }
        return 1;
    }

    function validateTtyColorCount(count) {
        if (typeof count !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "count" argument must be of type number.${formatArgTypeReceived(count)}`);
        }
        if (!numberIsInteger(count) || count < 2 || count > 9007199254740991) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "count" is out of range. It must be an integer >= 2. Received ${count}`);
        }
        return count;
    }

    function ttyHasColors(countOrEnv, maybeEnv) {
        let count = 16;
        let env = maybeEnv;
        if (maybeEnv === undefined && (countOrEnv === undefined || (typeof countOrEnv === "object" && countOrEnv !== null))) {
            env = countOrEnv;
        } else {
            count = validateTtyColorCount(countOrEnv);
        }
        return count <= 2 ** this.getColorDepth(env);
    }

    // Shared tty.WriteStream surface (NTTY-05/NTTY-08). Cursor/clear
    // argument semantics mirror Node's internal/readline/callbacks.
    function ttyValidateCallback(callback) {
        if (callback !== undefined && typeof callback !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "callback" argument must be of type function.${formatArgTypeReceived(callback)}`);
        }
    }
    function ttyWriteCursorTo(stream, x, y, callback) {
        ttyValidateCallback(callback);
        let cb = callback;
        let row = y;
        if (typeof row === "function") {
            cb = row;
            row = undefined;
        }
        if (bootNumberIsNaN(x)) {
            throw makeNodeError(makeRangeError, "ERR_INVALID_ARG_VALUE", `The argument 'x' must not be NaN. Received ${x}`);
        }
        if (bootNumberIsNaN(row)) {
            throw makeNodeError(makeRangeError, "ERR_INVALID_ARG_VALUE", `The argument 'y' must not be NaN. Received ${row}`);
        }
        if (typeof x !== "number" && typeof row !== "number") {
            if (typeof cb === "function") scheduleNextTick(cb, [null]);
            return true;
        }
        if (typeof x !== "number") {
            throw makeNodeError(makeRangeError, "ERR_INVALID_CURSOR_POS", "The cursor position must not have y without x");
        }
        const seq = typeof row !== "number" ? `\x1b[${x + 1}G` : `\x1b[${row + 1};${x + 1}H`;
        return stream.write(seq, cb);
    }
    function ttyWriteMoveCursor(stream, dx, dy, callback) {
        ttyValidateCallback(callback);
        if (!dx && !dy) {
            if (typeof callback === "function") scheduleNextTick(callback, [null]);
            return true;
        }
        let seq = "";
        if (dx < 0) {
            seq += `\x1b[${-dx}D`;
        } else if (dx > 0) {
            seq += `\x1b[${dx}C`;
        }
        if (dy < 0) {
            seq += `\x1b[${-dy}A`;
        } else if (dy > 0) {
            seq += `\x1b[${dy}B`;
        }
        if (seq.length > 0) {
            return stream.write(seq, callback);
        }
        if (typeof callback === "function") scheduleNextTick(callback, [null]);
        return true;
    }
    function ttyWriteClearLine(stream, dir, callback) {
        ttyValidateCallback(callback);
        const seq = dir < 0 ? "\x1b[1K" : dir > 0 ? "\x1b[0K" : "\x1b[2K";
        return stream.write(seq, callback);
    }
    function ttyWriteClearScreenDown(stream, callback) {
        ttyValidateCallback(callback);
        return stream.write("\x1b[0J", callback);
    }

    const liveTtyWriteStreams = new makeSet();
    let liveTtyWriteStreamsCount = 0;
    // SIGWINCH is subscribed internally by live-tty-stream refcount (and by
    // user "SIGWINCH" listeners) without attaching a user-visible listener
    // on `processMod`; dispatch refreshes every live stream (see
    // dispatchProcessSignal).
    function syncTtySigwinchSubscription() {
        try {
            if (typeof host.processSignalSubscribe !== "function") return;
            const userWants = typeof processEmitter !== "undefined"
                && processEmitter !== null && processEmitter !== undefined
                && typeof processEmitter.listenerCount === "function"
                && processEmitter.listenerCount("SIGWINCH") > 0;
            if (liveTtyWriteStreamsCount > 0 || userWants) {
                host.processSignalSubscribe("SIGWINCH");
            } else if (typeof host.processSignalUnsubscribe === "function") {
                host.processSignalUnsubscribe("SIGWINCH");
            }
        } catch { /* signal subscription is best-effort */ }
    }
    function ensureTtyResizeWatcher() {
        syncTtySigwinchSubscription();
    }
    function applyTtyWriteStreamSurface(stream, fd, emitResize) {
        let winSize = null;
        if (typeof host.ttyWindowSize === "function") {
            try {
                winSize = host.ttyWindowSize(fd);
            } catch {
                winSize = null;
            }
        }
        stream.columns = arrayIsArray(winSize) && numberIsInteger(winSize[0]) ? winSize[0] : undefined;
        stream.rows = arrayIsArray(winSize) && numberIsInteger(winSize[1]) ? winSize[1] : undefined;
        stream.getWindowSize = function getWindowSize() {
            if (typeof host.ttyWindowSize === "function") {
                let next = null;
                try {
                    next = host.ttyWindowSize(fd);
                } catch {
                    next = null;
                }
                if (arrayIsArray(next) && numberIsInteger(next[0]) && numberIsInteger(next[1])) {
                    stream.columns = next[0];
                    stream.rows = next[1];
                }
            }
            return [stream.columns, stream.rows];
        };
        stream._refreshSize = function _refreshSize() {
            const prevColumns = stream.columns;
            const prevRows = stream.rows;
            stream.getWindowSize();
            if ((stream.columns !== prevColumns || stream.rows !== prevRows)
                && typeof stream.emit === "function") {
                stream.emit("resize");
            }
        };
        stream.getColorDepth = (env) => computeTtyColorDepth(true, env);
        stream.hasColors = function hasColors(countOrEnv, maybeEnv) {
            return reflectApplyIntrinsic(ttyHasColors, this, [countOrEnv, maybeEnv]);
        };
        stream.cursorTo = function cursorTo(x, y, callback) {
            return ttyWriteCursorTo(this, x, y, callback);
        };
        stream.moveCursor = function moveCursor(dx, dy, callback) {
            return ttyWriteMoveCursor(this, dx, dy, callback);
        };
        stream.clearLine = function clearLine(dir, callback) {
            return ttyWriteClearLine(this, dir, callback);
        };
        stream.clearScreenDown = function clearScreenDown(callback) {
            return ttyWriteClearScreenDown(this, callback);
        };
        if (emitResize !== false) {
            if (!envSetHas(liveTtyWriteStreams, stream)) {
                envSetAdd(liveTtyWriteStreams, stream);
                liveTtyWriteStreamsCount += 1;
            }
        }
        syncTtySigwinchSubscription();
        if (emitResize !== false && typeof stream.on === "function") {
            try {
                stream.on("close", () => {
                    if (envSetHas(liveTtyWriteStreams, stream)) {
                        envSetDelete(liveTtyWriteStreams, stream);
                        liveTtyWriteStreamsCount -= 1;
                        if (liveTtyWriteStreamsCount < 0) liveTtyWriteStreamsCount = 0;
                    }
                    syncTtySigwinchSubscription();
                });
            } catch { /* close tracking is best-effort */ }
        }
        return stream;
    }

    function makeProcessWritableStream(fd, writeHostFn, writeStringHostFn, isTTY) {
        const stream = new EventEmitter();
        stream.fd = fd;
        stream.isTTY = Boolean(isTTY);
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
            // Fast path (NPROC-09): string writes skip the typed-array
            // round trip. Writes are synchronous and unbuffered, so the
            // return value honestly never signals backpressure.
            if (typeof chunk === "string"
                && (enc === "utf8" || enc === "utf-8")
                && typeof writeStringHostFn === "function") {
                writeStringHostFn(chunk);
            } else {
                const bytes = toBytes(chunk, enc);
                writeHostFn(bytes);
            }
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
        if (isTTY) {
            applyTtyWriteStreamSurface(stream, fd);
        }
        return stream;
    }

    // Real process.stdin (NPROC-19): backed by the host fd-0 reader (or the
    // embedder stdin sink when one is installed). Data is polled on a timer
    // only while flowing (a `data` listener, resume(), or async iteration
    // is active), so an idle stdin never keeps the process alive.
    const stdinState = {
        chunks: [],
        chunkOffset: 0,
        eof: false,
        ended: false,
        encoding: null,
        flowing: false,
        pollTimer: null,
        iteratorWaiters: [],
    };
    function stdinTakeRaw(size) {
        while (stdinState.chunks.length > 0) {
            const chunk = stdinState.chunks[0];
            const remaining = chunk.length - stdinState.chunkOffset;
            if (remaining <= 0) {
                bootProtos.arrayShiftIntrinsic(stdinState.chunks);
                stdinState.chunkOffset = 0;
                continue;
            }
            const count = size === undefined ? remaining : mathMin(size, remaining);
            const taken = uint8ViewSlice(chunk, stdinState.chunkOffset, stdinState.chunkOffset + count);
            stdinState.chunkOffset += count;
            if (stdinState.chunkOffset >= chunk.length) {
                bootProtos.arrayShiftIntrinsic(stdinState.chunks);
                stdinState.chunkOffset = 0;
            }
            return taken;
        }
        return null;
    }
    function stdinFormatChunk(raw) {
        if (stdinState.encoding !== null) {
            return bootBufferToString(toBuffer(raw), stdinState.encoding);
        }
        return toBuffer(raw);
    }
    function stdinFill() {
        if (stdinState.eof) return false;
        if (typeof host.processReadStdin !== "function") {
            stdinState.eof = true;
            return true;
        }
        let chunk = null;
        try {
            chunk = host.processReadStdin(65536);
        } catch {
            stdinState.eof = true;
            return true;
        }
        if (chunk === null || chunk === undefined) return false;
        if (chunk.length === 0) {
            stdinState.eof = true;
            return true;
        }
        arrayPushIntrinsic(stdinState.chunks, chunk);
        return true;
    }
    function stdinPump() {
        for (;;) {
            if (stdinState.chunks.length === 0 || stdinState.chunkOffset >= stdinState.chunks[0].length) {
                while (stdinState.chunks.length > 0 && stdinState.chunkOffset >= stdinState.chunks[0].length) {
                    bootProtos.arrayShiftIntrinsic(stdinState.chunks);
                    stdinState.chunkOffset = 0;
                }
                break;
            }
            if (stdinState.iteratorWaiters.length > 0) {
                const waiter = bootProtos.arrayShiftIntrinsic(stdinState.iteratorWaiters);
                waiter.resolve({ value: stdinFormatChunk(stdinTakeRaw(undefined)), done: false });
                continue;
            }
            if (stdinState.flowing && processStdin.listenerCount("data") > 0) {
                processStdin.emit("data", stdinFormatChunk(stdinTakeRaw(undefined)));
                continue;
            }
            break;
        }
        if (stdinState.eof && stdinState.chunks.length === 0) {
            while (stdinState.iteratorWaiters.length > 0) {
                bootProtos.arrayShiftIntrinsic(stdinState.iteratorWaiters).resolve({ value: undefined, done: true });
            }
            if (stdinState.flowing && !stdinState.ended) {
                stdinState.ended = true;
                stdinState.flowing = false;
                processStdin.emit("end");
            }
        }
    }
    function stdinStopPolling() {
        if (stdinState.pollTimer !== null) {
            try {
                if (typeof timersMod !== "undefined" && timersMod && typeof timersMod.clearTimeout === "function") {
                    timersMod.clearTimeout(stdinState.pollTimer);
                }
            } catch { /* timer already fired or cleared */ }
            stdinState.pollTimer = null;
        }
    }
    function stdinEnsurePolling() {
        if (stdinState.pollTimer !== null || stdinState.eof) return;
        if (typeof timersMod === "undefined" || !timersMod || typeof timersMod.setTimeout !== "function") return;
        stdinState.pollTimer = timersMod.setTimeout(() => {
            stdinState.pollTimer = null;
            stdinFill();
            stdinPump();
            if ((stdinState.flowing || stdinState.iteratorWaiters.length > 0) && !stdinState.eof) {
                stdinEnsurePolling();
            }
        }, 5);
    }
    function stdinStartFlowing() {
        if (stdinState.ended) return;
        stdinState.flowing = true;
        processStdin.readableFlowing = true;
        stdinFill();
        stdinPump();
        stdinEnsurePolling();
    }

    const processStdin = new EventEmitter();
    processStdin.fd = 0;
    processStdin.isTTY = Boolean(procMeta.stdinIsTTY);
    processStdin.readable = true;
    processStdin.readableFlowing = null;
    processStdin.setEncoding = function setEncoding(enc) {
        stdinState.encoding = normalizeEncoding(enc);
        return this;
    };
    processStdin.read = function read(size) {
        if (size !== undefined && (typeof size !== "number" || !numberIsInteger(size) || size < 0)) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "size" is out of range. It must be a non-negative integer. Received ${size}`);
        }
        if (size === 0) return null;
        for (;;) {
            const raw = stdinTakeRaw(size === 0 ? undefined : size);
            if (raw !== null) return stdinFormatChunk(raw);
            if (stdinState.eof) return null;
            if (!stdinFill()) return null;
        }
    };
    processStdin.pause = function pause() {
        stdinState.flowing = false;
        processStdin.readableFlowing = false;
        stdinStopPolling();
        return this;
    };
    processStdin.resume = function resume() {
        stdinStartFlowing();
        return this;
    };
    processStdin.isPaused = function isPaused() {
        return !stdinState.flowing;
    };
    {
        const eeOn = fnCallBind(EventEmitter.prototype.on);
        const eeAddListener = fnCallBind(EventEmitter.prototype.addListener);
        const eeOnce = fnCallBind(EventEmitter.prototype.once);
        processStdin.on = function on(eventName, listener) {
            const result = eeOn(processStdin, eventName, listener);
            if (eventName === "data") stdinStartFlowing();
            return result;
        };
        processStdin.addListener = function addListener(eventName, listener) {
            const result = eeAddListener(processStdin, eventName, listener);
            if (eventName === "data") stdinStartFlowing();
            return result;
        };
        processStdin.once = function once(eventName, listener) {
            const result = eeOnce(processStdin, eventName, listener);
            if (eventName === "data") stdinStartFlowing();
            return result;
        };
    }
    processStdin[bootSymbolAsyncIterator] = function stdinAsyncIterator() {
        return {
            next() {
                if (stdinState.chunks.length > 0 && stdinState.chunkOffset < stdinState.chunks[0].length) {
                    return bootPromiseResolve({ value: stdinFormatChunk(stdinTakeRaw(undefined)), done: false });
                }
                if (stdinState.eof) {
                    stdinFill();
                    stdinPump();
                    if (stdinState.chunks.length > 0 && stdinState.chunkOffset < stdinState.chunks[0].length) {
                        return bootPromiseResolve({ value: stdinFormatChunk(stdinTakeRaw(undefined)), done: false });
                    }
                    return bootPromiseResolve({ value: undefined, done: true });
                }
                stdinFill();
                stdinPump();
                if (stdinState.chunks.length > 0 && stdinState.chunkOffset < stdinState.chunks[0].length) {
                    return bootPromiseResolve({ value: stdinFormatChunk(stdinTakeRaw(undefined)), done: false });
                }
                if (stdinState.eof) {
                    return bootPromiseResolve({ value: undefined, done: true });
                }
                stdinEnsurePolling();
                return new bootProtos.NativePromise((resolve, reject) => {
                    arrayPushIntrinsic(stdinState.iteratorWaiters, { resolve, reject });
                    stdinEnsurePolling();
                });
            },
            return() {
                while (stdinState.iteratorWaiters.length > 0) {
                    bootProtos.arrayShiftIntrinsic(stdinState.iteratorWaiters).resolve({ value: undefined, done: true });
                }
                if (!stdinState.flowing) stdinStopPolling();
                return bootPromiseResolve({ value: undefined, done: true });
            },
            throw(error) {
                while (stdinState.iteratorWaiters.length > 0) {
                    bootProtos.arrayShiftIntrinsic(stdinState.iteratorWaiters).reject(error);
                }
                if (!stdinState.flowing) stdinStopPolling();
                return bootPromiseReject(error);
            },
            [bootSymbolAsyncIterator]() {
                return this;
            },
        };
    };

    const processStdout = makeProcessWritableStream(
        1,
        (b) => host.processWriteStdout(b),
        typeof host.processWriteStdoutString === "function" ? (s) => host.processWriteStdoutString(s) : null,
        procMeta.stdoutIsTTY,
    );
    const processStderr = makeProcessWritableStream(
        2,
        (b) => host.processWriteStderr(b),
        typeof host.processWriteStderrString === "function" ? (s) => host.processWriteStderrString(s) : null,
        procMeta.stderrIsTTY,
    );

    const processEmitter = new EventEmitter();
    let sourceMapsEnabledState = false;
    let uncaughtCaptureCallbacks = [];
    let processExitEmitted = false;
    let processTitleState = stringCoerce(procMeta.execPath ?? procMeta.argv0 ?? procMeta.argv[0] ?? "vjs");

    function dispatchProcessUncaught(err) {
        try {
            if (uncaughtCaptureCallbacks.length > 0) {
                const callbacks = [];
                for (let i = 0; i < uncaughtCaptureCallbacks.length; i++) {
                    arrayPushIntrinsic(callbacks, uncaughtCaptureCallbacks[i]);
                }
                for (let i = 0; i < callbacks.length; i++) {
                    reflectApplyIntrinsic(callbacks[i], undefined, [err]);
                }
                return true;
            }
            if (processEmitter.listenerCount("uncaughtExceptionMonitor") > 0) {
                processEmitter.emit("uncaughtExceptionMonitor", err);
            }
            if (processEmitter.listenerCount("uncaughtException") > 0) {
                processEmitter.emit("uncaughtException", err);
                return true;
            }
            return false;
        } catch {
            return false;
        }
    }
    function dispatchProcessUnhandledRejection(reason, promise) {
        try {
            if (processEmitter.listenerCount("unhandledRejection") > 0) {
                processEmitter.emit("unhandledRejection", reason, promise);
                return true;
            }
            return false;
        } catch {
            return false;
        }
    }
    function finishProcessLifecycle(explicitCode, isExplicitExit) {
        if (processExitEmitted) return;
        processExitEmitted = true;
        try {
            if (typeof host.ttyRestoreAllRawModes === "function") host.ttyRestoreAllRawModes();
        } catch { /* terminal restore must never block exit */ }
        let finalCode = explicitCode !== undefined ? explicitCode : host.processGetExitCode();
        if (finalCode === undefined || finalCode === null) finalCode = 0;
        // Only materialize the host exit code for an explicit code: Node
        // keeps `process.exitCode` undefined when it was never set, even
        // though the event argument defaults to 0.
        if (explicitCode !== undefined) {
            try {
                host.processSetExitCode(finalCode);
            } catch { /* host exit-code store unavailable */ }
        }
        if (!isExplicitExit) {
            try {
                processEmitter.emit("beforeExit", finalCode);
            } catch (err) {
                dispatchProcessUncaught(err);
            }
            const afterBefore = host.processGetExitCode();
            if (afterBefore !== undefined && afterBefore !== null) finalCode = afterBefore;
        }
        try {
            processEmitter.emit("exit", finalCode);
        } catch { /* exit handlers must not mask the exit code */ }
    }
    function dispatchProcessSignal(signalName) {
        try {
            if (signalName === "SIGWINCH") {
                bootSetForEach(liveTtyWriteStreams, (stream) => {
                    try {
                        if (typeof stream._refreshSize === "function") stream._refreshSize();
                    } catch { /* one broken stream must not block resizing others */ }
                });
            }
            if (processEmitter.listenerCount(signalName) > 0) {
                processEmitter.emit(signalName, signalName);
                return true;
            }
            return false;
        } catch {
            return false;
        }
    }
    function syncProcessSignalSubscription(eventName) {
        if (typeof eventName !== "string") return;
        if (eventName === "SIGKILL" || eventName === "SIGSTOP") return;
        if (eventName === "SIGWINCH") {
            syncTtySigwinchSubscription();
            return;
        }
        try {
            if (processEmitter.listenerCount(eventName) > 0) {
                if (typeof host.processSignalSubscribe === "function") host.processSignalSubscribe(eventName);
            } else if (typeof host.processSignalUnsubscribe === "function") {
                host.processSignalUnsubscribe(eventName);
            }
        } catch { /* signal subscription is best-effort */ }
    }
    function assertProcessSignalRegistration(eventName) {
        if (eventName === "SIGKILL" || eventName === "SIGSTOP") {
            throw makeNodeError(makeError, "EINVAL", "uv_signal_start EINVAL");
        }
    }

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
        if (processMod.throwDeprecation && wName === "DeprecationWarning") {
            throw warnErr;
        }
        scheduleMicrotask(() => {
            if (processEmitter.listenerCount("warning") > 0) {
                processEmitter.emit("warning", warnErr);
            }
            const wMsg = warnErr.message !== undefined ? stringCoerce(warnErr.message) : "";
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
        if (flags !== undefined && typeof flags !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "dlopen flags must be a number");
        }
        // Numeric flags are accepted (Node parity) but not honored:
        // VaelJS always loads with RTLD_NOW semantics through its
        // verified-image loader (NMOD-14).
        const exports = mod.exports;
        if (exports === null || typeof exports !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "dlopen requires module.exports to be an object");
        }
        try {
            // Real Node-API async-hook dispatchers (NASYNC-11): native
            // `napi_async_init`/`napi_make_callback` executions record and
            // restore the ALS snapshot for their async id instead of firing
            // into a no-op. When `node:async_hooks` is blocked they degrade
            // to no-ops (the addon still loads).
            let napiHooks = null;
            try {
                if (typeof vaelNapiHooks !== "undefined" && vaelNapiHooks) napiHooks = vaelNapiHooks;
            } catch { /* factory-private binding unavailable in this factory */ }
            // SEC-H1: blocked `node:async_hooks` (policy check or an
            // undefined `getBuiltinModuleFn("node:async_hooks")`) degrades
            // the dispatchers to no-ops; the addon still loads.
            let asyncHooksBlockedNow = false;
            try {
                asyncHooksBlockedNow = typeof isBlockedBuiltin === "function"
                    && isBlockedBuiltin("node:async_hooks");
            } catch { /* policy lookup unavailable */ }
            if (!asyncHooksBlockedNow && typeof getBuiltinModuleFn === "function") {
                try {
                    if (getBuiltinModuleFn("node:async_hooks") === undefined) asyncHooksBlockedNow = true;
                } catch { /* lookup failure leaves dispatchers in place */ }
            }
            if (asyncHooksBlockedNow) napiHooks = null;
            const noopHook = () => {};
            const loaded = nativeOpen(filename, exports, (buffer) => new nativeBuffer(buffer),
                nativeIsBuffer, (error) => { throw error; },
                napiHooks?.init ?? noopHook, napiHooks?.before ?? noopHook,
                napiHooks?.after ?? noopHook, napiHooks?.destroy ?? noopHook);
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

    // `process` is a genuine EventEmitter instance (NPROC-23): the
    // internal emitter above becomes the public object, augmented with
    // the process fields. Registration wrappers keep OS signal
    // subscriptions in sync with listener counts (NPROC-18).
    const processMod = processEmitter;
    {
        const eeOn = fnCallBind(EventEmitter.prototype.on);
        const eeOnce = fnCallBind(EventEmitter.prototype.once);
        const eeAddListener = fnCallBind(EventEmitter.prototype.addListener);
        const eePrependListener = fnCallBind(EventEmitter.prototype.prependListener);
        const eePrependOnceListener = fnCallBind(EventEmitter.prototype.prependOnceListener);
        const eeRemoveListener = fnCallBind(EventEmitter.prototype.removeListener);
        const eeOff = fnCallBind(EventEmitter.prototype.off);
        const eeRemoveAllListeners = fnCallBind(EventEmitter.prototype.removeAllListeners);
        processMod.on = function on(eventName, listener) {
            eventName = coerceEventName(eventName);
            assertProcessSignalRegistration(eventName);
            const result = eeOn(processMod, eventName, listener);
            if (eventName === "SIGWINCH") ensureTtyResizeWatcher();
            syncProcessSignalSubscription(eventName);
            return result;
        };
        processMod.addListener = function addListener(eventName, listener) {
            eventName = coerceEventName(eventName);
            assertProcessSignalRegistration(eventName);
            const result = eeAddListener(processMod, eventName, listener);
            syncProcessSignalSubscription(eventName);
            return result;
        };
        processMod.once = function once(eventName, listener) {
            eventName = coerceEventName(eventName);
            assertProcessSignalRegistration(eventName);
            const result = eeOnce(processMod, eventName, listener);
            syncProcessSignalSubscription(eventName);
            return result;
        };
        processMod.prependListener = function prependListener(eventName, listener) {
            eventName = coerceEventName(eventName);
            assertProcessSignalRegistration(eventName);
            const result = eePrependListener(processMod, eventName, listener);
            syncProcessSignalSubscription(eventName);
            return result;
        };
        processMod.prependOnceListener = function prependOnceListener(eventName, listener) {
            eventName = coerceEventName(eventName);
            assertProcessSignalRegistration(eventName);
            const result = eePrependOnceListener(processMod, eventName, listener);
            syncProcessSignalSubscription(eventName);
            return result;
        };
        processMod.removeListener = function removeListener(eventName, listener) {
            const result = eeRemoveListener(processMod, eventName, listener);
            syncProcessSignalSubscription(eventName);
            return result;
        };
        processMod.off = function off(eventName, listener) {
            const result = eeOff(processMod, eventName, listener);
            syncProcessSignalSubscription(eventName);
            return result;
        };
        processMod.removeAllListeners = function removeAllListeners(eventName) {
            const before = eventName === undefined ? processMod.eventNames() : [eventName];
            const result = eeRemoveAllListeners(processMod, eventName);
            for (let i = 0; i < before.length; i++) syncProcessSignalSubscription(before[i]);
            return result;
        };
        // Own enumerable delegates for the remaining EventEmitter surface
        // exported on `node:process` (namespace/default parity): without
        // these, `emit`/`listeners`/`listenerCount`/`rawListeners` would
        // only be inherited from EventEmitter.prototype.
        const eeEmit = fnCallBind(EventEmitter.prototype.emit);
        const eeListeners = fnCallBind(EventEmitter.prototype.listeners);
        const eeListenerCount = fnCallBind(EventEmitter.prototype.listenerCount);
        const eeRawListeners = fnCallBind(EventEmitter.prototype.rawListeners);
        processMod.emit = function emit(eventName, ...args) {
            return eeEmit(processMod, eventName, ...args);
        };
        processMod.listeners = function listeners(eventName) {
            return eeListeners(processMod, eventName);
        };
        processMod.listenerCount = function listenerCount(eventName, listener) {
            return eeListenerCount(processMod, eventName, listener);
        };
        processMod.rawListeners = function rawListeners(eventName) {
            return eeRawListeners(processMod, eventName);
        };
    }
    processMod.dlopen = nativeDlopen;
    processMod.argv = [];
    if (arrayIsArray(procMeta.argv)) {
        for (let i = 0; i < procMeta.argv.length; i++) {
            arrayPushIntrinsic(processMod.argv, procMeta.argv[i]);
        }
    }
    processMod.argv0 = procMeta.argv0 ?? procMeta.argv[0] ?? "vjs";
    processMod.execPath = typeof host.processExecPath === "function"
        ? host.processExecPath()
        : (procMeta.execPath ?? procMeta.argv[0] ?? "vjs");
    processMod.execArgv = [];
    if (arrayIsArray(procMeta.execArgv)) {
        for (let i = 0; i < procMeta.execArgv.length; i++) {
            arrayPushIntrinsic(processMod.execArgv, procMeta.execArgv[i]);
        }
    }
    processMod.cwd = () => host.processCwd();
    processMod.chdir = (dir) => host.processChdir(assertString(dir, "directory"));
    processMod.env = processEnv;
    processMod.exit = (code) => {
        const normalized = normalizeExitCode(code);
        finishProcessLifecycle(normalized, true);
        host.processExit(undefined);
    };
    processMod.reallyExit = (code) => {
        const normalized = normalizeExitCode(code);
        processExitEmitted = true;
        try {
            if (typeof host.ttyRestoreAllRawModes === "function") host.ttyRestoreAllRawModes();
        } catch { /* best-effort restore */ }
        host.processExit(normalized);
    };
    processMod.abort = () => {
        if (typeof host.processAbort === "function") {
            host.processAbort();
        }
        throw makeNodeError(makeError, "ERR_UNSUPPORTED", "process.abort is not supported on this platform");
    };
    processMod.platform = procMeta.platform;
    processMod.arch = procMeta.arch;
    processMod.pid = procMeta.pid;
    processMod.ppid = typeof host.processPpid === "function" ? host.processPpid() : 0;
    processMod.version = procMeta.version;
    {
        const versionsCopy = { ...procMeta.versions };
        versionsCopy.vjs = versionsCopy.vjs ?? versionsCopy.vaeljs;
        versionsCopy.vaeljs = versionsCopy.vaeljs ?? versionsCopy.vjs;
        processMod.versions = Object.freeze(versionsCopy);
    }
    processMod.release = Object.freeze({
        name: "node",
        lts: "",
        sourceUrl: "https://nodejs.org/download/release/",
        headersUrl: "https://nodejs.org/download/release/",
    });
    processMod.config = Object.freeze({
        variables: Object.freeze({
            node_prefix: "/",
            node_use_node_code_cache: false,
            node_use_node_snapshot: false,
            node_shared_v8: false,
            node_shared_zlib: false,
            node_shared_http_parser: false,
            node_shared_libuv: false,
            node_shared_cares: false,
            node_shared_openssl: false,
            host_arch: procMeta.arch,
            target_arch: procMeta.arch,
            node_byteorder: osMeta.endianness === "BE" ? "big" : "little",
            node_module_version: 147,
            napi_build_version: 10,
            node_use_builtins: true,
        }),
    });
    processMod.allowedNodeEnvironmentFlags = new makeSet([
        "--max-old-space-size",
        "--trace-warnings",
        "--no-trace-warnings",
        "--trace-deprecation",
        "--no-trace-deprecation",
        "--throw-deprecation",
        "--no-deprecation",
        "--experimental-vm-modules",
        "--experimental-fetch",
        "--experimental-strip-types",
        "--env-file",
        "--test",
        "--test-reporter",
        "--test-reporter-destination",
        "--input-type",
        "--eval",
        "--print",
        "--check",
        "--watch",
        "--conditions",
        "--import",
        "--require",
        "--inspect",
        "--inspect-brk",
        "--title",
    ]);
    processMod.debugPort = 9229;
    processMod.channel = undefined;
    processMod.permission = undefined;
    processMod.moduleLoadList = [];
    processMod.binding = (name) => {
        throw new makeError(`No such module: ${stringCoerce(name)}`);
    };
    processMod.execve = () => {
        throw makeNodeError(makeError, "ERR_UNSUPPORTED", "process.execve is not supported");
    };
    processMod.ref = () => undefined;
    processMod.unref = () => undefined;
    processMod.openStdin = () => processStdin;
    processMod.getActiveResourcesInfo = () => [];
    processMod.hasUncaughtExceptionCaptureCallback = () => uncaughtCaptureCallbacks.length > 0;
    processMod.setUncaughtExceptionCaptureCallback = (fn) => {
        if (fn === null || fn === undefined) {
            uncaughtCaptureCallbacks = [];
            return;
        }
        if (typeof fn !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "fn" argument must be of type function.${formatArgTypeReceived(fn)}`);
        }
        uncaughtCaptureCallbacks = [fn];
    };
    processMod.addUncaughtExceptionCaptureCallback = (fn) => {
        if (typeof fn !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "fn" argument must be of type function.${formatArgTypeReceived(fn)}`);
        }
        arrayPushIntrinsic(uncaughtCaptureCallbacks, fn);
    };
    processMod.report = {
        getReport: () => ({
            header: {
                processId: procMeta.pid,
                versions: { ...processMod.versions },
            },
            javascriptStack: { message: "", errorProperties: {} },
            javascriptHeap: { totalMemory: 0, totalCommittedMemory: 0, usedMemory: 0, availableMemory: 0, memoryLimit: 0, heapSpaceStatistics: [] },
            nativeStack: [],
            resourceUsage: {},
            uvthreadResourceUsage: {},
            libuv: [],
            workers: [],
            environmentVariables: {},
            userLimits: [],
            sharedObjects: [],
        }),
        writeReport: () => "",
        directory: ".",
        filename: "",
        compact: true,
        excludeNetwork: false,
        signal: "",
        reportOnFatalError: false,
        reportOnSignal: false,
        reportOnUncaughtException: false,
        excludeEnv: false,
    };
    processMod.loadEnvFile = (pathArg) => {
        let filePath = pathArg;
        if (filePath === undefined) {
            filePath = ".env";
        } else if (typeof filePath !== "string") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "path" argument must be of type string.${formatArgTypeReceived(filePath)}`);
        }
        // Internal read path (SEC-M7): gated on the fs policy, resolved
        // through the captured host helper (with npm virtual-path routing),
        // never through the mutable `node:fs` module object a guest could
        // have patched (`fsMod.readFileSync = ...`).
        if (typeof isBlockedBuiltin === "function" && isBlockedBuiltin("node:fs")) {
            throw makeNodeError(makeError, "ERR_UNKNOWN_BUILTIN_MODULE", "No such built-in module: node:fs");
        }
        if (hostFsReadFileSync === null) {
            throw makeNodeError(makeError, "ERR_UNKNOWN_BUILTIN_MODULE", "No such built-in module: node:fs");
        }
        // `filePath` is already validated as a string above, so no
        // `toFsPath` conversion (and no global lookup) is needed here.
        const resolvedPath = filePath;
        const rawBytes = (hostFsIsNpmPath !== null && hostFsIsNpmPath(resolvedPath)
            && typeof host.fsNpmRead === "function")
            ? host.fsNpmRead(resolvedPath)
            : hostFsReadFileSync(resolvedPath);
        let content;
        if (typeof rawBytes === "string") {
            content = rawBytes;
        } else if (typeof host.bufferEncode === "function") {
            content = stringCoerce(host.bufferEncode(rawBytes, "utf8"));
        } else {
            content = bootBufferToString(toBuffer(rawBytes), "utf8");
        }
        // Node-compatible dotenv parsing (`util.parseEnv` semantics):
        // `A=abc#comment`, multiline quoted values, `export KEY=val`,
        // single/double/backtick quotes, `\n` escapes in double quotes.
        if (typeof parseEnvFn !== "function") return;
        const parsed = parseEnvFn(content);
        const keys = reflectOwnKeys(parsed);
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            if (typeof key !== "string") continue;
            if (processEnvGet(key) === undefined && !envOverrideHas(key) && !envDeletedHas(key)) {
                // Write to the private captured env store directly, not
                // whatever object `processMod.env` currently references.
                processEnv[key] = parsed[key];
            }
        }
    };
    processMod.umask = (mask) => {
        if (mask === undefined) {
            return typeof host.processUmask === "function" ? host.processUmask(null) : 0;
        }
        let value;
        if (typeof mask === "number") {
            if (!numberIsInteger(mask) || mask < 0 || mask > 4294967295) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "mask" is out of range. It must be >= 0 && <= 4294967295. Received ${mask}`);
            }
            value = mask >>> 0;
        } else if (typeof mask === "string") {
            // Node parses string masks as OCTAL (`"22"` -> 0o22; `"0o22"`
            // and `"18"` are invalid because `o`/`8` are not octal digits).
            let parsed = 0;
            let valid = mask.length > 0;
            for (let i = 0; i < mask.length; i++) {
                const code = bootStringCharCodeAt(mask, i);
                if (code < 48 || code > 55) {
                    valid = false;
                    break;
                }
                parsed = parsed * 8 + (code - 48);
                if (parsed > 4294967295) {
                    valid = false;
                    break;
                }
            }
            if (!valid) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", `The argument 'mask' must be a 32-bit unsigned integer or an octal string. Received '${mask}'`);
            }
            value = parsed >>> 0;
        } else {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "mask" argument must be of type number.${formatArgTypeReceived(mask)}`);
        }
        return typeof host.processUmask === "function" ? host.processUmask(value & 0o777) : 0;
    };
    processMod.kill = (pid, signal) => {
        if (typeof pid !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "pid" argument must be of type number.${formatArgTypeReceived(pid)}`);
        }
        if (!numberIsInteger(pid) || pid < -2147483648 || pid > 2147483647) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "pid" is out of range. It must be >= -2147483648 && <= 2147483647. Received ${pid}`);
        }
        let sigNumber;
        if (signal === undefined) {
            sigNumber = 15;
        } else if (typeof signal === "number") {
            if (!numberIsInteger(signal) || signal < -2147483648 || signal > 2147483647) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "signal" is out of range. Received ${signal}`);
            }
            sigNumber = signal;
        } else if (typeof signal === "string") {
            if (hasOwn(osConstants.signals, signal)) {
                sigNumber = osConstants.signals[signal];
            } else if (procMeta.platform === "win32" && signal === "SIGKILL") {
                sigNumber = 9;
            } else {
                throw makeNodeError(makeTypeError, "ERR_UNKNOWN_SIGNAL", `Unknown signal: ${signal}`);
            }
        } else {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "signal" argument must be of type number or string.${formatArgTypeReceived(signal)}`);
        }
        if (typeof host.processKill !== "function") {
            throw makeNodeError(makeError, "ERR_UNSUPPORTED", "process.kill is not supported on this platform");
        }
        try {
            host.processKill(pid, sigNumber);
        } catch (err) {
            const code = err && ownOpt(err, "code");
            if (code === "ESRCH" || code === "EPERM" || code === "EINVAL" || code === "EACCES") {
                throw makeNodeError(makeError, code, `kill ${code}`);
            }
            throw err;
        }
        return true;
    };
    processMod.memoryUsage = () => {
        let heapTotal = 0;
        let heapUsed = 0;
        try {
            if (typeof host.v8Heap === "function") {
                const heap = host.v8Heap();
                heapTotal = heap && typeof heap.total_heap_size === "number" ? heap.total_heap_size : 0;
                heapUsed = heap && typeof heap.used_heap_size === "number" ? heap.used_heap_size : 0;
            }
        } catch { /* heap stats are best-effort */ }
        return {
            rss: typeof host.processRss === "function" ? host.processRss() : 0,
            heapTotal,
            heapUsed,
            external: 0,
            arrayBuffers: 0,
        };
    };
    // Node v26 `cpuUsage`/`threadCpuUsage` previousValue validation:
    // an optional `{ user, system }` object (the shape those functions
    // return), with finite non-negative numbers.
    function validateCpuUsagePrev(prev) {
        if (prev === undefined || prev === null) return null;
        if (typeof prev !== "object" || arrayIsArray(prev)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "prevValue" argument must be of type object.${formatArgTypeReceived(prev)}`);
        }
        const user = prev.user;
        const system = prev.system;
        if (typeof user !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "prevValue.user" property must be of type number.${formatArgTypeReceived(user)}`);
        }
        if (typeof system !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "prevValue.system" property must be of type number.${formatArgTypeReceived(system)}`);
        }
        if (!numberIsFinite(user) || user < 0) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", `The property 'prevValue.user' is invalid. Received ${user}`);
        }
        if (!numberIsFinite(system) || system < 0) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", `The property 'prevValue.system' is invalid. Received ${system}`);
        }
        return { user, system };
    }
    function cpuUsageSince(current, prev) {
        if (prev === null) return current;
        return {
            user: current.user - prev.user,
            system: current.system - prev.system,
        };
    }
    processMod.cpuUsage = (prev) => {
        const prevValue = validateCpuUsagePrev(prev);
        const usage = typeof host.processResourceUsage === "function"
            ? host.processResourceUsage()
            : { userCPUTime: 0, systemCPUTime: 0 };
        return cpuUsageSince(
            { user: usage.userCPUTime, system: usage.systemCPUTime },
            prevValue,
        );
    };
    processMod.threadCpuUsage = (prev) => {
        const prevValue = validateCpuUsagePrev(prev);
        let current = { user: 0, system: 0 };
        if (typeof host.processThreadCpuUsage === "function") {
            const raw = host.processThreadCpuUsage();
            if (arrayIsArray(raw)) {
                current = { user: raw[0], system: raw[1] };
            } else if (raw !== null && typeof raw === "object") {
                current = { user: raw.user, system: raw.system };
            }
        } else {
            const usage = typeof host.processResourceUsage === "function"
                ? host.processResourceUsage()
                : { userCPUTime: 0, systemCPUTime: 0 };
            current = { user: usage.userCPUTime, system: usage.systemCPUTime };
        }
        return cpuUsageSince(current, prevValue);
    };
    processMod.resourceUsage = () => (typeof host.processResourceUsage === "function"
        ? host.processResourceUsage()
        : {
            userCPUTime: 0, systemCPUTime: 0, maxRSS: 0, sharedMemorySize: 0,
            unsharedDataSize: 0, unsharedStackSize: 0, minorPageFault: 0,
            majorPageFault: 0, swappedOut: 0, fsRead: 0, fsWrite: 0,
            ipcSent: 0, ipcReceived: 0, signalsCount: 0,
            voluntaryContextSwitches: 0, involuntaryContextSwitches: 0,
        });
    processMod.availableMemory = () => (typeof host.osAvailableMemory === "function"
        ? host.osAvailableMemory()
        : (typeof host.osFreemem === "function" ? host.osFreemem() : 0));
    processMod.constrainedMemory = () => (typeof host.processConstrainedMemory === "function"
        ? host.processConstrainedMemory()
        : 0);
    // Node-compatible capability flags. `require_module` is true because
    // confined `require(esm)` is supported on both engines; the TLS flags
    // are true only where the native TLS backend exists (V8).
    processMod.features = Object.freeze({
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
    });
    processMod.hrtime = hrtime;
    processMod.stdin = processStdin;
    processMod.stdout = processStdout;
    processMod.stderr = processStderr;
    processMod.nextTick = function nextTick(callback, ...args) {
        if (typeof callback !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "Callback must be a function");
        }
        scheduleNextTick(callback, args);
    };
    processMod.uptime = () => {
        if (typeof host.processHrtimeMs === "function") {
            return (host.processHrtimeMs() - processStartMs) / 1000;
        }
        const elapsed = BigIntCtor(host.processHrtimeNanos()) - processStartNanos;
        return numberCoerce(elapsed) / 1e9;
    };
    processMod.setSourceMapsEnabled = setSourceMapsEnabledFn;
    processMod.emitWarning = emitWarningFn;
    if (procMeta.hasUnixIdentity === true) {
        const credentialError = (err) => {
            const code = err && ownOpt(err, "code");
            if (code === "VAEL_NODE_PERMISSION_DENIED" || code === "EPERM") {
                throw makeNodeError(makeError, "EPERM", "EPERM, Operation not permitted");
            }
            if (code === "VAEL_NODE_NOT_FOUND" || code === "ENOENT") {
                throw makeNodeError(makeError, "ENOENT", "ENOENT, no such file or directory");
            }
            throw err;
        };
        const validateCredentialId = (value, name) => {
            if (typeof value !== "number") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "${name}" argument must be of type number.${formatArgTypeReceived(value)}`);
            }
            if (!numberIsInteger(value) || value < 0 || value > 4294967295) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "${name}" is out of range. It must be >= 0 && <= 4294967295. Received ${value}`);
            }
            return value >>> 0;
        };
        processMod.getuid = () => host.processGetuid();
        processMod.geteuid = () => host.processGeteuid();
        processMod.getgid = () => host.processGetgid();
        processMod.getegid = () => host.processGetegid();
        processMod.getgroups = () => host.processGetgroups();
        processMod.setuid = (uid) => {
            try {
                if (typeof uid === "string") host.processSetuidByName(uid);
                else host.processSetuid(validateCredentialId(uid, "uid"));
            } catch (err) { credentialError(err); }
        };
        processMod.seteuid = (uid) => {
            try {
                host.processSeteuid(validateCredentialId(uid, "uid"));
            } catch (err) { credentialError(err); }
        };
        processMod.setgid = (gid) => {
            try {
                if (typeof gid === "string") host.processSetgidByName(gid);
                else host.processSetgid(validateCredentialId(gid, "gid"));
            } catch (err) { credentialError(err); }
        };
        processMod.setegid = (gid) => {
            try {
                host.processSetegid(validateCredentialId(gid, "gid"));
            } catch (err) { credentialError(err); }
        };
        processMod.setgroups = (groups) => {
            if (!arrayIsArray(groups)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "groups" argument must be of type array.${formatArgTypeReceived(groups)}`);
            }
            const validated = [];
            for (let i = 0; i < groups.length; i++) {
                arrayPushIntrinsic(validated, validateCredentialId(groups[i], "gid"));
            }
            try {
                host.processSetgroups(validated);
            } catch (err) { credentialError(err); }
        };
        processMod.initgroups = (user, gid) => {
            if (typeof user !== "string") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "user" argument must be of type string.${formatArgTypeReceived(user)}`);
            }
            const validatedGid = validateCredentialId(gid, "gid");
            try {
                host.processInitgroups(user, validatedGid);
            } catch (err) { credentialError(err); }
        };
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
    Object.defineProperty(processMod, "title", {
        enumerable: true,
        configurable: true,
        get() {
            return processTitleState;
        },
        set(val) {
            processTitleState = stringCoerce(val);
        },
    });
    // No guest-visible dispatch hook: `vael:test` reaches
    // `dispatchProcessUnhandledRejection` through the private host
    // lifecycle registration below (V8 op / Lite Rust dispatch), so guest
    // code cannot spoof rejection reporting via a process property.
    // Engine lifecycle registration (NPROC-13/NPROC-14/NPROC-18): the host
    // stores these dispatchers and invokes them from the runtime drain.
    try {
        if (typeof host.processRegisterLifecycle === "function") {
            host.processRegisterLifecycle({
                __proto__: null,
                uncaught: dispatchProcessUncaught,
                unhandled: dispatchProcessUnhandledRejection,
                finish: (code) => finishProcessLifecycle(code, false),
                finishFatal: (code) => finishProcessLifecycle(code === undefined ? 1 : code, true),
                signal: dispatchProcessSignal,
            });
        }
    } catch { /* lifecycle wiring is best-effort on hosts without it */ }
    try {
        if (typeof host.coreSetReportExceptionCallback === "function") {
            host.coreSetReportExceptionCallback((err) => {
                if (!dispatchProcessUncaught(err)) {
                    // Delegate to deno_core's fatal dispatcher so the
                    // runtime terminates non-zero (throwing here would be
                    // swallowed by the microtask wrapper).
                    if (typeof host.coreReportUnhandledException === "function") {
                        host.coreReportUnhandledException(err);
                    } else {
                        throw err;
                    }
                }
            });
        }
    } catch { /* deno_core report callback unavailable */ }
    try {
        if (typeof host.coreSetUnhandledPromiseRejectionHandler === "function") {
            host.coreSetUnhandledPromiseRejectionHandler((promise, reason) => {
                if (dispatchProcessUnhandledRejection(reason, promise)) return true;
                // deno_core also routes module-evaluation throws here;
                // surface those through uncaughtException (see NPROC-14).
                return dispatchProcessUncaught(reason);
            });
        }
    } catch { /* deno_core rejection handler unavailable */ }
