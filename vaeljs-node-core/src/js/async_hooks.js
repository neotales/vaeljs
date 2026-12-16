    // -------------------------------------------------------------------------
    // node:async_hooks (V8 + QuickJS)
    // -------------------------------------------------------------------------
    let asyncHooksMod = null;

    {
        // QuickJS has no native `host.asyncContextHook`; the fallback below
        // wraps `Promise.prototype.then` and `process.nextTick`/`node:timers`
        // callbacks in pure JavaScript, so the module works on both engines.
        let currentAsyncContext = new Map();
        let currentExecutionAsyncId = 1;
        let currentTriggerAsyncId = 0;
        let nextAsyncResourceId = 2;

        function runWithCapturedContext(snapshot, asyncId, trigId, fn, thisArg, args) {
            const prevContext = currentAsyncContext;
            const prevExecId = currentExecutionAsyncId;
            const prevTrigId = currentTriggerAsyncId;
            currentAsyncContext = snapshot;
            if (asyncId !== null) currentExecutionAsyncId = asyncId;
            if (trigId !== null) currentTriggerAsyncId = trigId;
            try {
                return reflectApplyIntrinsic(fn, thisArg, args);
            } finally {
                currentAsyncContext = prevContext;
                currentExecutionAsyncId = prevExecId;
                currentTriggerAsyncId = prevTrigId;
            }
        }

        function wrapCallbackWithContext(fn) {
            if (typeof fn !== "function") return fn;
            // Telemetry restore reactions must stay unwrapped (see the
            // `then` patch below): their job is to *set* the ALS context
            // for already-queued jobs, and the wrapper's finally-restore
            // of the pre-job context would clobber that before await
            // resumes run. The registry's guarded reset owns unwinding.
            try {
                if (fn[Symbol.for("vael.telemetry.restoreReaction")] === true) return fn;
            } catch { /* fall through to the normal snapshot wrap */ }
            const snapshot = currentAsyncContext;
            const trigId = currentExecutionAsyncId;
            const execId = nextAsyncResourceId++;
            return function wrappedAsyncCallback(...args) {
                return runWithCapturedContext(snapshot, execId, trigId, fn, this, args);
            };
        }

        // Propagate context across process.nextTick and node:timers.
        wrapAsyncCallback = wrapCallbackWithContext;

        // Wire native V8 Promise/continuation hook if host provides one; otherwise
        // wrap Promise.prototype.then once so Promise chains preserve context.
        // On QuickJS (Lite) BOTH mechanisms are installed: the host hook feeds
        // the telemetry promise-hook multiplexer, whose restore-reaction
        // injection is the only thing that can restore context for native
        // `await` continuations, but that multiplexer only exists once a
        // telemetry module has been imported and its injection consults
        // guest-visible `promise.then`/`constructor`/`Symbol.species`. The
        // `then` snapshot patch below (the pre-telemetry fallback) covers
        // ALS whenever telemetry is absent and whenever those prototype
        // slots were mutated after this module loaded, because subscribers
        // capture the patched `then` (and its boot-time original) here.
        const hasAsyncContextHook = typeof host.asyncContextHook === "function";
        if (hasAsyncContextHook) {
            host.asyncContextHook({
                capture() {
                    return {
                        context: currentAsyncContext,
                        execId: currentExecutionAsyncId,
                        trigId: currentTriggerAsyncId,
                    };
                },
                restore(state) {
                    const prev = {
                        context: currentAsyncContext,
                        execId: currentExecutionAsyncId,
                        trigId: currentTriggerAsyncId,
                    };
                    if (state && state.context instanceof Map) {
                        currentAsyncContext = state.context;
                        currentExecutionAsyncId = state.execId;
                        currentTriggerAsyncId = state.trigId;
                    }
                    return prev;
                },
            });
        }
        if (!hasAsyncContextHook || host.isV8 !== true) {
            const origPromiseThen = Promise.prototype.then;
            objectDefineProperty(Promise.prototype, "then", {
                configurable: true,
                writable: true,
                value: function then(onFulfilled, onRejected) {
                    const wrappedFulfilled = typeof onFulfilled === "function"
                        ? wrapCallbackWithContext(onFulfilled)
                        : onFulfilled;
                    const wrappedRejected = typeof onRejected === "function"
                        ? wrapCallbackWithContext(onRejected)
                        : onRejected;
                    return origPromiseThen.call(this, wrappedFulfilled, wrappedRejected);
                },
            });
        }

        class AsyncLocalStorage {
            constructor(options) {
                if (options !== undefined && options !== null && typeof options !== "object") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
                }
                this._enabled = true;
                this._defaultValue = options ? ownOpt(options, "defaultValue") : undefined;
                this._name = options && ownOpt(options, "name") !== undefined ? String(options.name) : "";
            }

            get name() {
                return this._name;
            }

            static bind(fn) {
                if (typeof fn !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fn must be a function");
                }
                return wrapCallbackWithContext(fn);
            }

            static snapshot() {
                const snap = currentAsyncContext;
                const trigId = currentExecutionAsyncId;
                return function runSnapshot(fn, ...args) {
                    if (typeof fn !== "function") {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fn must be a function");
                    }
                    return runWithCapturedContext(snap, null, trigId, fn, undefined, args);
                };
            }

            disable() {
                this._enabled = false;
                if (currentAsyncContext.has(this)) {
                    const next = new Map(currentAsyncContext);
                    next.delete(this);
                    currentAsyncContext = next;
                }
            }

            getStore() {
                if (!this._enabled) return undefined;
                return currentAsyncContext.has(this) ? currentAsyncContext.get(this) : this._defaultValue;
            }

            enterWith(store) {
                this._enabled = true;
                const next = new Map(currentAsyncContext);
                next.set(this, store);
                currentAsyncContext = next;
            }

            run(store, callback, ...args) {
                if (typeof callback !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
                this._enabled = true;
                const next = new Map(currentAsyncContext);
                next.set(this, store);
                return runWithCapturedContext(next, null, null, callback, undefined, args);
            }

            exit(callback, ...args) {
                if (typeof callback !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
                if (!this._enabled) {
                    return callback(...args);
                }
                const next = new Map(currentAsyncContext);
                next.delete(this);
                return runWithCapturedContext(next, null, null, callback, undefined, args);
            }
        }

        class AsyncResource {
            constructor(type, triggerOrOpts) {
                if (typeof type !== "string" || type.length === 0) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "type must be a non-empty string");
                }
                let trigId = currentExecutionAsyncId;
                if (typeof triggerOrOpts === "number") {
                    trigId = triggerOrOpts;
                } else if (triggerOrOpts && typeof triggerOrOpts === "object") {
                    const t = ownOpt(triggerOrOpts, "triggerAsyncId");
                    if (t !== undefined) trigId = Number(t);
                }
                this._type = type;
                this._asyncId = nextAsyncResourceId++;
                this._triggerAsyncId = trigId;
                this._snapshot = currentAsyncContext;
                this._destroyed = false;
            }

            static bind(fn, type = "bound-anonymous-fn", thisArg) {
                if (typeof fn !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fn must be a function");
                }
                const resource = new AsyncResource(type);
                return resource.bind(fn, thisArg);
            }

            asyncId() {
                return this._asyncId;
            }

            triggerAsyncId() {
                return this._triggerAsyncId;
            }

            emitDestroy() {
                this._destroyed = true;
                return this;
            }

            runInAsyncScope(fn, thisArg, ...args) {
                if (typeof fn !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fn must be a function");
                }
                return runWithCapturedContext(
                    this._snapshot,
                    this._asyncId,
                    this._triggerAsyncId,
                    fn,
                    thisArg,
                    args,
                );
            }

            bind(fn, thisArg) {
                if (typeof fn !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fn must be a function");
                }
                const boundTarget = thisArg === undefined ? this : thisArg;
                const resource = this;
                const bound = function (...args) {
                    return resource.runInAsyncScope(fn, thisArg === undefined ? this : boundTarget, ...args);
                };
                defineDataProp(bound, "asyncResource", this);
                return bound;
            }
        }

        const ASYNC_HOOK_NAMES = ["init", "before", "after", "destroy", "promiseResolve"];

        function createHook(callbacks) {
            if (callbacks === null || callbacks === undefined || typeof callbacks !== "object" || arrayIsArray(callbacks)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callbacks must be an object");
            }
            for (let i = 0; i < ASYNC_HOOK_NAMES.length; i++) {
                const name = ASYNC_HOOK_NAMES[i];
                if (!hasOwn(callbacks, name)) continue;
                if (typeof callbacks[name] !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", name + " must be a function");
                }
            }
            const hook = {
                enable() {
                    return hook;
                },
                disable() {
                    return hook;
                },
            };
            return hook;
        }

        asyncHooksMod = Object.freeze({
            AsyncLocalStorage,
            AsyncResource,
            executionAsyncId() {
                return currentExecutionAsyncId;
            },
            triggerAsyncId() {
                return currentTriggerAsyncId;
            },
            createHook,
        });
    }
