    // -------------------------------------------------------------------------
    // node:diagnostics_channel (Shared: V8 & Lite)
    // -------------------------------------------------------------------------
    const dcArrayPush = bootProtos.arrayPushIntrinsic;
    const dcArrayIndexOf = bootProtos.arrayIndexOfIntrinsic;
    const dcArraySplice = bootProtos.arraySpliceIntrinsic;
    const dcArraySlice = bootProtos.arraySliceIntrinsic;
    const dcMapGet = bootProtos.mapGetIntrinsic;
    const dcMapSet = bootProtos.mapSetIntrinsic;
    const dcMapDelete = bootProtos.mapDeleteIntrinsic;
    const kTracingChannels = Symbol("kTracingChannels");
    const kBoundedChannel = Symbol("kBoundedChannel");
    const kBoundedContext = Symbol("kBoundedContext");
    const kBoundedDisposed = Symbol("kBoundedDisposed");

    // Registry maps a channel name to a box holding a WeakRef (or a strong
    // fallback when WeakRef is unavailable) so dead channel names can be
    // reclaimed instead of leaking for the lifetime of the process.
    const dcRegistry = new Map();
    let dcFinalizer = null;
    if (typeof NativeFinalizationRegistry === "function") {
        try {
            dcFinalizer = new NativeFinalizationRegistry((box) => {
                try {
                    if (box && box.name !== undefined && dcMapGet(dcRegistry, box.name) === box) {
                        dcMapDelete(dcRegistry, box.name);
                    }
                } catch {
                    // Finalizer eviction is best-effort.
                }
            });
        } catch {
            dcFinalizer = null;
        }
    }
    const dcChannelBoxes = new makeWeakMap();
    function dcRegistrySet(name, channel) {
        const useWeak = typeof NativeWeakRef === "function" && typeof weakRefDeref === "function";
        const box = objectCreate(null);
        box.name = name;
        box.ref = useWeak ? new NativeWeakRef(channel) : channel;
        box.weak = useWeak;
        box.strong = useWeak ? null : channel;
        dcMapSet(dcRegistry, name, box);
        weakMapSet(dcChannelBoxes, channel, box);
        if (useWeak && dcFinalizer !== null) {
            try {
                finalizationRegister(dcFinalizer, channel, box);
            } catch {
                // Registration is best-effort; a strong box remains.
            }
        }
    }
    function dcRegistryGet(name) {
        const box = dcMapGet(dcRegistry, name);
        if (box === undefined) return undefined;
        if (box.strong) return box.strong;
        if (box.weak) {
            let channel;
            try {
                channel = weakRefDeref(box.ref);
            } catch {
                dcMapDelete(dcRegistry, name);
                return undefined;
            }
            if (channel === null || channel === undefined) {
                // Lazy eviction of the dead WeakRef entry.
                dcMapDelete(dcRegistry, name);
                return undefined;
            }
            return channel;
        }
        return box.ref;
    }
    function dcPromoteChannel(channel) {
        const box = weakMapGet(dcChannelBoxes, channel);
        if (box) box.strong = channel;
    }
    function dcMaybeDemoteChannel(channel) {
        if (channel._subscribers.length > 0 || bootProtos.mapSizeGet(channel._stores) > 0) return;
        const box = weakMapGet(dcChannelBoxes, channel);
        if (box && box.weak) box.strong = null;
    }
    function dcDefineHidden(target, key, value) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = false;
        desc.enumerable = false;
        desc.configurable = false;
        objectDefineProperty(target, key, desc);
    }

    let dcCleanAlsSnapshot = null;
    try {
        if (typeof asyncHooksMod !== "undefined" && asyncHooksMod
            && asyncHooksMod.AsyncLocalStorage
            && typeof asyncHooksMod.AsyncLocalStorage.snapshot === "function") {
            dcCleanAlsSnapshot = asyncHooksMod.AsyncLocalStorage.snapshot();
        }
    } catch {
        dcCleanAlsSnapshot = null;
    }

    function reportSubscriberError(err) {
        // Always asynchronous: a throwing subscriber must never throw
        // synchronously out of publish()/runStores() nor leak the active
        // AsyncLocalStorage context into uncaughtException handling.
        const deliverInner = () => {
            try {
                if (
                    typeof processMod === "object"
                    && processMod !== null
                    && typeof processMod.listenerCount === "function"
                    && processMod.listenerCount("uncaughtException") > 0
                    && typeof processMod.emit === "function"
                ) {
                    processMod.emit("uncaughtException", err);
                    return;
                }
            } catch {
                // Fall through to the async rethrow reporter.
            }
            throw err;
        };
        const deliver = () => {
            if (dcCleanAlsSnapshot !== null) {
                dcCleanAlsSnapshot(deliverInner);
            } else {
                deliverInner();
            }
        };
        try {
            if (typeof bootQueueMicrotask === "function") {
                bootQueueMicrotask(deliver);
                return;
            }
        } catch {
            // Fall through to the wrapped microtask reporter.
        }
        try {
            scheduleMicrotask(deliver);
        } catch {
            // Diagnostics reporting must never affect the publisher.
        }
    }

    class Channel {
        constructor(name) {
            if (typeof name !== "string" && typeof name !== "symbol") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"channel\" argument must be of type string or symbol",
                );
            }
            this.name = name;
            this._subscribers = [];
            this._stores = new Map();
            dcRegistrySet(name, this);
        }

        get hasSubscribers() {
            return this._subscribers.length > 0 || bootProtos.mapSizeGet(this._stores) > 0;
        }

        subscribe(subscription) {
            if (typeof subscription !== "function") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"subscription\" argument must be of type function",
                );
            }
            const next = dcArraySlice(this._subscribers);
            dcArrayPush(next, subscription);
            this._subscribers = next;
            dcPromoteChannel(this);
        }

        unsubscribe(subscription) {
            const idx = dcArrayIndexOf(this._subscribers, subscription);
            if (idx === -1) return false;
            const next = dcArraySlice(this._subscribers);
            dcArraySplice(next, idx, 1);
            this._subscribers = next;
            dcMaybeDemoteChannel(this);
            return true;
        }

        publish(message) {
            const subscribers = this._subscribers;
            for (let i = 0; i < subscribers.length; i++) {
                try {
                    subscribers[i](message, this.name);
                } catch (err) {
                    reportSubscriberError(err);
                }
            }
        }

        bindStore(store, transform) {
            if (store === null || (typeof store !== "object" && typeof store !== "function")) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"store\" argument must be an object",
                );
            }
            let runFn;
            let withScopeFn;
            try {
                runFn = store.run;
            } catch {
                runFn = undefined;
            }
            try {
                withScopeFn = store.withScope;
            } catch {
                withScopeFn = undefined;
            }
            dcPromoteChannel(this);
            dcMapSet(this._stores, store, {
                store,
                run: typeof runFn === "function" ? runFn : null,
                withScope: typeof withScopeFn === "function" ? withScopeFn : null,
                transform: transform === undefined ? null : transform,
            });
        }

        unbindStore(store) {
            const removed = dcMapDelete(this._stores, store);
            if (removed) dcMaybeDemoteChannel(this);
            return removed;
        }

        runStores(context, fn, thisArg, ...args) {
            if (typeof fn !== "function") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"fn\" argument must be of type function",
                );
            }
            const invoke = () => {
                if (this._subscribers.length > 0) {
                    this.publish(context);
                }
                return reflectApplyIntrinsic(fn, thisArg, args);
            };
            if (bootProtos.mapSizeGet(this._stores) === 0) {
                return invoke();
            }
            const entries = [];
            const storeIter = bootProtos.mapValuesIntrinsic(this._stores);
            for (;;) {
                const step = bootProtos.mapIterProtoNext(storeIter);
                if (step.done) break;
                dcArrayPush(entries, step.value);
            }
            let runner = invoke;
            for (let i = entries.length - 1; i >= 0; i--) {
                const entry = entries[i];
                const nextRunner = runner;
                let val = context;
                if (entry.transform) {
                    try {
                        val = entry.transform(context);
                    } catch (err) {
                        reportSubscriberError(err);
                        continue;
                    }
                }
                runner = () => {
                    let nextCalled = false;
                    const guardedNext = () => {
                        nextCalled = true;
                        return nextRunner();
                    };
                    try {
                        if (entry.withScope !== null) {
                            // Node's `withScope(store)` enters the store and
                            // returns a disposable `RunScope` (a callback
                            // second argument is ignored). Legacy callback-form
                            // stores invoke the callback synchronously. Support
                            // both: if the callback already ran, return its
                            // result; otherwise run it inside the entered scope
                            // and dispose afterwards.
                            const scopeResult = reflectApplyIntrinsic(entry.withScope, entry.store, [val, guardedNext]);
                            if (!nextCalled) {
                                try {
                                    return guardedNext();
                                } finally {
                                    if (scopeResult !== null && typeof scopeResult === "object"
                                        && typeof scopeResult.dispose === "function") {
                                        scopeResult.dispose();
                                    }
                                }
                            }
                            return scopeResult;
                        }
                        if (entry.run !== null) {
                            return reflectApplyIntrinsic(entry.run, entry.store, [val, guardedNext]);
                        }
                        reportSubscriberError(makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_TYPE",
                            "The \"store\" argument must have a withScope() or run() method",
                        ));
                        return nextRunner();
                    } catch (err) {
                        if (!nextCalled) {
                            reportSubscriberError(err);
                            return nextRunner();
                        }
                        throw err;
                    }
                };
            }
            return runner();
        }
    }

    function dcChannel(name) {
        if (typeof name !== "string" && typeof name !== "symbol") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                "The \"channel\" argument must be of type string or symbol",
            );
        }
        const existing = dcRegistryGet(name);
        if (existing !== undefined) return existing;
        return new Channel(name);
    }

    function dcHasSubscribers(name) {
        const ch = dcRegistryGet(name);
        return ch !== undefined && ch.hasSubscribers;
    }

    function dcSubscribe(name, onMessage) {
        dcChannel(name).subscribe(onMessage);
    }

    function dcUnsubscribe(name, onMessage) {
        if (typeof name !== "string" && typeof name !== "symbol") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                "The \"channel\" argument must be of type string or symbol",
            );
        }
        const ch = dcRegistryGet(name);
        return ch !== undefined ? ch.unsubscribe(onMessage) : false;
    }

    const TRACING_CHANNEL_KEYS = ["start", "end", "asyncStart", "asyncEnd", "error"];

    function dcWarnNonThenableTracePromise() {
        try {
            if (processMod && typeof processMod.emitWarning === "function") {
                processMod.emitWarning(
                    "tracePromise was called with the function which returned a non-thenable.",
                );
            }
        } catch {
            // The warning path must never affect the traced call.
        }
    }

    function dcIsThenable(value) {
        if (value === null || (typeof value !== "object" && typeof value !== "function")) return false;
        try {
            return typeof value.then === "function";
        } catch {
            return false;
        }
    }

    class TracingChannel {
        constructor(nameOrChannels) {
            const channels = objectCreate(null);
            if (typeof nameOrChannels === "string") {
                for (let i = 0; i < TRACING_CHANNEL_KEYS.length; i++) {
                    const k = TRACING_CHANNEL_KEYS[i];
                    channels[k] = dcChannel(`tracing:${nameOrChannels}:${k}`);
                }
            } else if (nameOrChannels && typeof nameOrChannels === "object") {
                for (let i = 0; i < TRACING_CHANNEL_KEYS.length; i++) {
                    const k = TRACING_CHANNEL_KEYS[i];
                    const ch = ownOpt(nameOrChannels, k);
                    if (!(ch instanceof Channel)) {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_TYPE",
                            `TracingChannel "${k}" must be a Channel instance`,
                        );
                    }
                    channels[k] = ch;
                }
            } else {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "nameOrChannels must be a string or object of Channel instances",
                );
            }
            dcDefineHidden(this, kTracingChannels, channels);
            dcDefineHidden(this, "error", channels.error);
        }

        get hasSubscribers() {
            return (
                this.start.hasSubscribers
                || this.end.hasSubscribers
                || this.asyncStart.hasSubscribers
                || this.asyncEnd.hasSubscribers
                || this.error.hasSubscribers
            );
        }

        subscribe(subscribers) {
            if (!subscribers || typeof subscribers !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "subscribers must be an object");
            }
            const pending = [];
            for (let i = 0; i < TRACING_CHANNEL_KEYS.length; i++) {
                const k = TRACING_CHANNEL_KEYS[i];
                const fn = ownOpt(subscribers, k);
                if (fn !== undefined) {
                    if (typeof fn !== "function") {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_TYPE",
                            "The \"subscription\" argument must be of type function",
                        );
                    }
                    dcArrayPush(pending, [k, fn]);
                }
            }
            for (let i = 0; i < pending.length; i++) {
                this[pending[i][0]].subscribe(pending[i][1]);
            }
        }

        unsubscribe(subscribers) {
            if (!subscribers || typeof subscribers !== "object") {
                return false;
            }
            let ok = true;
            for (let i = 0; i < TRACING_CHANNEL_KEYS.length; i++) {
                const k = TRACING_CHANNEL_KEYS[i];
                const fn = ownOpt(subscribers, k);
                if (fn !== undefined) {
                    if (typeof fn !== "function" || !this[k].unsubscribe(fn)) {
                        ok = false;
                    }
                }
            }
            return ok;
        }

        traceSync(fn, context, thisArg, ...args) {
            if (context === undefined) context = objectCreate(null);
            if (!this.hasSubscribers) {
                return reflectApplyIntrinsic(fn, thisArg, args);
            }
            return this.start.runStores(context, () => {
                let result;
                try {
                    result = reflectApplyIntrinsic(fn, thisArg, args);
                } catch (err) {
                    context.error = err;
                    this.error.publish(context);
                    this.end.publish(context);
                    throw err;
                }
                context.result = result;
                this.end.publish(context);
                return result;
            });
        }

        tracePromise(fn, context, thisArg, ...args) {
            if (context === undefined) context = objectCreate(null);
            if (!this.hasSubscribers) {
                const fastResult = reflectApplyIntrinsic(fn, thisArg, args);
                if (!dcIsThenable(fastResult)) dcWarnNonThenableTracePromise();
                return fastResult;
            }
            return this.start.runStores(context, () => {
                let promise;
                try {
                    promise = reflectApplyIntrinsic(fn, thisArg, args);
                } catch (err) {
                    context.error = err;
                    this.error.publish(context);
                    this.end.publish(context);
                    throw err;
                }
                if (!dcIsThenable(promise)) {
                    context.result = promise;
                    this.end.publish(context);
                    dcWarnNonThenableTracePromise();
                    return promise;
                }
                this.end.publish(context);
                return bootPromiseThen(bootPromiseResolve(promise),
                    bindAsyncContinuation((result) => {
                        context.result = result;
                        this.asyncStart.runStores(context, () => {
                            this.asyncEnd.publish(context);
                        });
                        return result;
                    }),
                    bindAsyncContinuation((err) => {
                        context.error = err;
                        this.error.publish(context);
                        this.asyncStart.runStores(context, () => {
                            this.asyncEnd.publish(context);
                        });
                        throw err;
                    }),
                );
            });
        }

        traceCallback(fn, position = -1, context, thisArg, ...args) {
            if (context === undefined) context = objectCreate(null);
            let pos = Number(position);
            if (!(pos === pos)) pos = 0;
            pos = mathTrunc(pos);
            const cbIdx = pos < 0 ? args.length + pos : pos;
            if (!(cbIdx >= 0 && cbIdx < args.length)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"callback\" argument must be of type function",
                );
            }
            const origCb = args[cbIdx];
            if (typeof origCb !== "function") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"callback\" argument must be of type function",
                );
            }
            if (!this.hasSubscribers) {
                return reflectApplyIntrinsic(fn, thisArg, args);
            }
            const wrappedArgs = dcArraySlice(args);
            const tc = this;
            wrappedArgs[cbIdx] = function (...cbArgs) {
                const cbThis = this;
                if (cbArgs[0]) {
                    context.error = cbArgs[0];
                    tc.error.publish(context);
                } else {
                    context.result = cbArgs[1];
                }
                return tc.asyncStart.runStores(context, () => {
                    try {
                        return reflectApplyIntrinsic(origCb, cbThis, cbArgs);
                    } catch (cbErr) {
                        context.error = cbErr;
                        tc.error.publish(context);
                        throw cbErr;
                    } finally {
                        tc.asyncEnd.publish(context);
                    }
                });
            };
            return this.start.runStores(context, () => {
                let ret;
                try {
                    ret = reflectApplyIntrinsic(fn, thisArg, wrappedArgs);
                } catch (err) {
                    context.error = err;
                    this.error.publish(context);
                    this.end.publish(context);
                    throw err;
                }
                this.end.publish(context);
                return ret;
            });
        }
    }

    for (let i = 0; i < TRACING_CHANNEL_KEYS.length; i++) {
        const key = TRACING_CHANNEL_KEYS[i];
        if (key === "error") continue;
        objectDefineProperty(TracingChannel.prototype, key, {
            __proto__: null,
            enumerable: false,
            configurable: false,
            get() { return this[kTracingChannels][key]; },
        });
    }

    class BoundedChannelScope {
        constructor(channel, context) {
            dcDefineHidden(this, kBoundedChannel, channel);
            dcDefineHidden(this, kBoundedContext, context);
            const desc = objectCreate(null);
            desc.value = false;
            desc.writable = true;
            desc.enumerable = false;
            desc.configurable = true;
            objectDefineProperty(this, kBoundedDisposed, desc);
        }

        [Symbol.dispose]() {
            if (this[kBoundedDisposed]) return;
            this[kBoundedDisposed] = true;
            const channel = this[kBoundedChannel];
            channel.end.publish(this[kBoundedContext]);
        }
    }

    class BoundedChannel {
        constructor(nameOrChannels) {
            const channels = objectCreate(null);
            if (typeof nameOrChannels === "string") {
                channels.start = dcChannel(`tracing:${nameOrChannels}:start`);
                channels.end = dcChannel(`tracing:${nameOrChannels}:end`);
            } else if (nameOrChannels && typeof nameOrChannels === "object") {
                const startCh = ownOpt(nameOrChannels, "start");
                const endCh = ownOpt(nameOrChannels, "end");
                if (!(startCh instanceof Channel)) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "BoundedChannel \"start\" must be a Channel instance",
                    );
                }
                if (!(endCh instanceof Channel)) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "BoundedChannel \"end\" must be a Channel instance",
                    );
                }
                channels.start = startCh;
                channels.end = endCh;
            } else {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "nameOrChannels must be a string or object of Channel instances",
                );
            }
            dcDefineHidden(this, kTracingChannels, channels);
        }

        get hasSubscribers() {
            return this.start.hasSubscribers || this.end.hasSubscribers;
        }

        subscribe(subscription) {
            if (!subscription || typeof subscription !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "subscription must be an object");
            }
            const keys = ["start", "end"];
            const pending = [];
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                const fn = ownOpt(subscription, k);
                if (fn !== undefined) {
                    if (typeof fn !== "function") {
                        throw makeNodeError(
                            makeTypeError,
                            "ERR_INVALID_ARG_TYPE",
                            "The \"subscription\" argument must be of type function",
                        );
                    }
                    dcArrayPush(pending, [k, fn]);
                }
            }
            for (let i = 0; i < pending.length; i++) {
                this[pending[i][0]].subscribe(pending[i][1]);
            }
        }

        unsubscribe(subscription) {
            if (!subscription || typeof subscription !== "object") {
                return false;
            }
            let ok = true;
            const keys = ["start", "end"];
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                const fn = ownOpt(subscription, k);
                if (fn !== undefined) {
                    if (typeof fn !== "function" || !this[k].unsubscribe(fn)) {
                        ok = false;
                    }
                }
            }
            return ok;
        }

        withScope(context) {
            if (context === undefined) context = objectCreate(null);
            const scope = new BoundedChannelScope(this, context);
            this.start.runStores(context, () => scope);
            return scope;
        }

        run(context, fn, thisArg, ...args) {
            if (context === undefined) context = objectCreate(null);
            return this.start.runStores(context, () => {
                let result;
                try {
                    result = reflectApplyIntrinsic(fn, thisArg, args);
                } catch (err) {
                    context.error = err;
                    this.end.publish(context);
                    throw err;
                }
                context.result = result;
                this.end.publish(context);
                return result;
            });
        }
    }

    for (let i = 0; i < 2; i++) {
        const key = i === 0 ? "start" : "end";
        objectDefineProperty(BoundedChannel.prototype, key, {
            __proto__: null,
            enumerable: false,
            configurable: false,
            get() { return this[kTracingChannels][key]; },
        });
    }

    function tracingChannel(nameOrChannels) {
        return new TracingChannel(nameOrChannels);
    }

    function boundedChannel(nameOrChannels) {
        return new BoundedChannel(nameOrChannels);
    }

    const diagnosticsChannelMod = Object.freeze({
        Channel,
        TracingChannel,
        BoundedChannel,
        channel: dcChannel,
        hasSubscribers: dcHasSubscribers,
        subscribe: dcSubscribe,
        unsubscribe: dcUnsubscribe,
        tracingChannel,
        boundedChannel,
    });
    // Telemetry auto-instrumentation reaches this module through the host
    // provider (`host.getDiagnosticsChannelModule`), never through a stash
    // on the global object: factory sources must not touch globals.
