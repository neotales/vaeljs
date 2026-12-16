    // -------------------------------------------------------------------------
    // node:diagnostics_channel (Shared: V8 & Lite)
    // -------------------------------------------------------------------------
    const dcRegistry = new Map();

    function reportSubscriberError(err) {
        const rethrow = () => {
            throw err;
        };
        try {
            if (
                typeof processMod === "object" &&
                processMod !== null &&
                typeof processMod.nextTick === "function"
            ) {
                processMod.nextTick(rethrow);
                return;
            }
        } catch {
            // Fall through to the microtask reporter.
        }
        try {
            scheduleMicrotask(rethrow);
        } catch {
            // Diagnostics reporting must never affect the publisher.
        }
    }

    class Channel {
        constructor(name) {
            this.name = name;
            this._subscribers = [];
            this._stores = [];
        }

        get hasSubscribers() {
            return this._subscribers.length > 0 || this._stores.length > 0;
        }

        subscribe(subscription) {
            if (typeof subscription !== "function") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"subscription\" argument must be of type function",
                );
            }
            this._subscribers.push(subscription);
        }

        unsubscribe(subscription) {
            const idx = this._subscribers.indexOf(subscription);
            if (idx === -1) return false;
            this._subscribers.splice(idx, 1);
            return true;
        }

        publish(message) {
            if (this._subscribers.length === 0) return;
            const snapshot = this._subscribers.slice();
            for (let i = 0; i < snapshot.length; i++) {
                try {
                    snapshot[i](message, this.name);
                } catch (err) {
                    reportSubscriberError(err);
                }
            }
        }

        bindStore(store, transform) {
            if (store === null || typeof store !== "object" || typeof store.run !== "function") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"store\" argument must have a run() method",
                );
            }
            if (transform !== undefined && typeof transform !== "function") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"transform\" argument must be of type function",
                );
            }
            this._stores.push({ store, transform: transform || null });
        }

        unbindStore(store) {
            for (let i = 0; i < this._stores.length; i++) {
                if (this._stores[i].store === store) {
                    this._stores.splice(i, 1);
                    return true;
                }
            }
            return false;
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
                return fn.apply(thisArg, args);
            };
            if (this._stores.length === 0) {
                return invoke();
            }
            let runner = invoke;
            for (let i = this._stores.length - 1; i >= 0; i--) {
                const entry = this._stores[i];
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
                        return entry.store.run(val, guardedNext);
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
        let ch = dcRegistry.get(name);
        if (ch === undefined) {
            ch = new Channel(name);
            dcRegistry.set(name, ch);
        }
        return ch;
    }

    function dcHasSubscribers(name) {
        const ch = dcRegistry.get(name);
        return ch !== undefined && ch.hasSubscribers;
    }

    function dcSubscribe(name, onMessage) {
        dcChannel(name).subscribe(onMessage);
    }

    function dcUnsubscribe(name, onMessage) {
        const ch = dcRegistry.get(name);
        return ch !== undefined ? ch.unsubscribe(onMessage) : false;
    }

    const TRACING_CHANNEL_KEYS = ["start", "end", "asyncStart", "asyncEnd", "error"];

    class TracingChannel {
        constructor(nameOrChannels) {
            if (typeof nameOrChannels === "string") {
                for (let i = 0; i < TRACING_CHANNEL_KEYS.length; i++) {
                    const k = TRACING_CHANNEL_KEYS[i];
                    this[k] = dcChannel(`tracing:${nameOrChannels}:${k}`);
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
                    this[k] = ch;
                }
            } else {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "nameOrChannels must be a string or object of Channel instances",
                );
            }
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
            for (let i = 0; i < TRACING_CHANNEL_KEYS.length; i++) {
                const k = TRACING_CHANNEL_KEYS[i];
                const fn = ownOpt(subscribers, k);
                if (typeof fn === "function") {
                    this[k].subscribe(fn);
                }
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
                if (typeof fn === "function" && !this[k].unsubscribe(fn)) {
                    ok = false;
                }
            }
            return ok;
        }

        traceSync(fn, context = {}, thisArg, ...args) {
            if (!this.hasSubscribers) {
                return fn.apply(thisArg, args);
            }
            return this.start.runStores(context, () => {
                try {
                    const result = fn.apply(thisArg, args);
                    context.result = result;
                    this.end.publish(context);
                    return result;
                } catch (err) {
                    context.error = err;
                    this.error.publish(context);
                    throw err;
                }
            });
        }

        tracePromise(fn, context = {}, thisArg, ...args) {
            if (!this.hasSubscribers) {
                return fn.apply(thisArg, args);
            }
            return this.start.runStores(context, () => {
                let promise;
                try {
                    promise = fn.apply(thisArg, args);
                } catch (err) {
                    context.error = err;
                    this.error.publish(context);
                    throw err;
                }
                this.end.publish(context);
                return bootPromiseResolve(promise).then(
                    (result) => {
                        context.result = result;
                        this.asyncStart.runStores(context, () => {
                            this.asyncEnd.publish(context);
                        });
                        return result;
                    },
                    (err) => {
                        context.error = err;
                        this.error.publish(context);
                        this.asyncStart.runStores(context, () => {
                            this.asyncEnd.publish(context);
                        });
                        throw err;
                    },
                );
            });
        }

        traceCallback(fn, position = -1, context = {}, thisArg, ...args) {
            if (!this.hasSubscribers) {
                return fn.apply(thisArg, args);
            }
            const cbIdx = position < 0 ? args.length + position : position;
            const origCb = args[cbIdx];
            if (typeof origCb !== "function") {
                return this.traceSync(fn, context, thisArg, ...args);
            }
            const wrappedArgs = args.slice();
            wrappedArgs[cbIdx] = (...cbArgs) => {
                if (cbArgs[0]) {
                    context.error = cbArgs[0];
                    this.error.publish(context);
                } else {
                    context.result = cbArgs[1];
                }
                return this.asyncStart.runStores(context, () => {
                    try {
                        return origCb(...cbArgs);
                    } finally {
                        this.asyncEnd.publish(context);
                    }
                });
            };
            return this.start.runStores(context, () => {
                try {
                    const ret = fn.apply(thisArg, wrappedArgs);
                    this.end.publish(context);
                    return ret;
                } catch (err) {
                    context.error = err;
                    this.error.publish(context);
                    throw err;
                }
            });
        }
    }

    function tracingChannel(nameOrChannels) {
        return new TracingChannel(nameOrChannels);
    }

    const diagnosticsChannelMod = Object.freeze({
        Channel,
        TracingChannel,
        channel: dcChannel,
        hasSubscribers: dcHasSubscribers,
        subscribe: dcSubscribe,
        unsubscribe: dcUnsubscribe,
        tracingChannel,
    });
    // Telemetry auto-instrumentation reaches this module through the host
    // provider (`host.getDiagnosticsChannelModule`), never through a stash
    // on the global object: factory sources must not touch globals.
