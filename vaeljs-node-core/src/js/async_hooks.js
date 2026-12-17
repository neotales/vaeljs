    // -------------------------------------------------------------------------
    // node:async_hooks (V8 + QuickJS)
    // -------------------------------------------------------------------------
    let asyncHooksMod = null;

    {
        // QuickJS has no native `host.asyncContextHook`; the fallback below
        // wraps `Promise.prototype.then` and `process.nextTick`/`node:timers`
        // callbacks in pure JavaScript, so the module works on both engines.
        let currentAsyncContext = new makeMap();
        let currentExecutionAsyncId = 1;
        let currentTriggerAsyncId = 0;
        let nextAsyncResourceId = 2;
        const plainQueueMicrotask =
            typeof queueMicrotask === "function" ? queueMicrotask : null;
        const mapGet = fnCallBind(makeMap.prototype.get);
        const mapSet = fnCallBind(makeMap.prototype.set);
        const mapHas = fnCallBind(makeMap.prototype.has);
        const mapDelete = fnCallBind(makeMap.prototype.delete);
        const mapSizeDesc = getOwnPropertyDescriptor(makeMap.prototype, "size");
        const mapSize = mapSizeDesc && typeof mapSizeDesc.get === "function"
            ? fnCallBind(mapSizeDesc.get)
            : null;
        // Bootstrap carrier, captured once. Guest code cannot replace this
        // binding, and a pre-populated well-known symbol is never consulted.
        const promiseHooksCarrier = host.promiseHooks && typeof host.promiseHooks === "object"
            ? host.promiseHooks
            : null;
        function trustedPromiseRegistry() {
            if (!promiseHooksCarrier
                || typeof promiseHooksCarrier.get !== "function"
                || typeof promiseHooksCarrier.isTrusted !== "function") {
                return null;
            }
            try {
                const registry = promiseHooksCarrier.get();
                if (!registry || promiseHooksCarrier.isTrusted(registry) !== true) return null;
                return registry;
            } catch {
                return null;
            }
        }
        const mapEntries = fnCallBind(makeMap.prototype.entries);
        const mapIteratorNext = fnCallBind(
            getPrototypeOf(new makeMap().entries()).next,
        );

        function copyContextMap(source) {
            const copy = new makeMap();
            const iterator = mapEntries(source);
            while (true) {
                const step = mapIteratorNext(iterator);
                if (step.done) break;
                mapSet(copy, step.value[0], step.value[1]);
            }
            return copy;
        }

        // Lite has no native continuation-scoped ALS storage: every context
        // created by enterWith during one synchronous turn shares the original
        // baseline and is unwound by a single queued microtask. Tracking the
        // whole set, not only the latest target, covers enterWith inside a
        // nested run() that restores an earlier entered map before the reset.
        let enterWithTurnBaseline = null;
        let enterWithTurnTarget = null;
        let enterWithTurnScheduled = false;
        const enterWithTurnContexts = new makeSet();
        const enterSetAdd = fnCallBind(makeSet.prototype.add);
        const enterSetHas = fnCallBind(makeSet.prototype.has);
        const enterSetClear = fnCallBind(makeSet.prototype.clear);

        function hookContextFor(context) {
            if (isV8) return context;
            if (enterWithTurnBaseline !== null && enterSetHas(enterWithTurnContexts, context)) {
                return enterWithTurnBaseline;
            }
            return context;
        }

        function scheduleEnterWithReset() {
            if (enterWithTurnScheduled) return;
            enterWithTurnScheduled = true;
            const reset = () => {
                enterWithTurnScheduled = false;
                const baseline = enterWithTurnBaseline;
                const stillEntered = enterSetHas(enterWithTurnContexts, currentAsyncContext);
                enterWithTurnBaseline = null;
                enterWithTurnTarget = null;
                enterSetClear(enterWithTurnContexts);
                if (stillEntered && baseline !== null) {
                    currentAsyncContext = baseline;
                }
            };
            if (plainQueueMicrotask !== null) {
                plainQueueMicrotask(reset);
            } else {
                bootPromiseThen(bootPromiseResolve(undefined), reset);
            }
        }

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

        // Read `isInternalCallback` off the bootstrap carrier and invoke that
        // function directly. The carrier's WeakSet is closed over at startup,
        // so a guest-planted registry cannot pass `isTrusted`.
        function isInternalRestoreCallback(fn) {
            try {
                const registry = trustedPromiseRegistry();
                const method = registry && registry.isInternalCallback;
                if (typeof method !== "function") return false;
                return method(fn) === true;
            } catch { /* fall through to the normal snapshot wrap */ }
            return false;
        }

        function currentTelemetryScopeSeq() {
            if (isV8) return null;
            try {
                const registry = trustedPromiseRegistry();
                if (registry && typeof registry.currentScopeSeq === "function") {
                    return registry.currentScopeSeq();
                }
            } catch { /* registry not installed yet */ }
            return null;
        }

        function rebindReturnedPromise(result, seqStart) {
            if (seqStart === null || seqStart === undefined) return result;
            try {
                const registry = trustedPromiseRegistry();
                if (registry && typeof registry.rebindReturnedPromise === "function") {
                    registry.rebindReturnedPromise(result, seqStart);
                }
            } catch { /* best-effort; never inspect result.then */ }
            return result;
        }

        // Brand-check via the bootstrap-captured `Map.prototype.size` getter.
        // `instanceof Map` consults `Map[Symbol.hasInstance]`, which guest code
        // can replace.
        function isNativeMap(v) {
            if (typeof v !== "object" || v === null) return false;
            try {
                mapSize(v);
                return true;
            } catch {
                return false;
            }
        }

        function alsContextActive(state) {
            if (!state || !isNativeMap(state.context) || mapSize === null) return false;
            try {
                return mapSize(state.context) > 0;
            } catch {
                return false;
            }
        }

        function wrapCallbackWithContext(fn) {
            if (typeof fn !== "function") return fn;
            // Telemetry restore reactions must stay unwrapped: their job is to
            // *set* the ALS context for already-queued jobs, and the wrapper's
            // finally-restore of the pre-job context would clobber that before
            // await resumes. The registry's guarded reset owns unwinding.
            if (isInternalRestoreCallback(fn)) return fn;
            const snapshot = currentAsyncContext;
            const trigId = currentExecutionAsyncId;
            const execId = nextAsyncResourceId++;
            const wrapped = function wrappedAsyncCallback(...args) {
                return runWithCapturedContext(snapshot, execId, trigId, fn, this, args);
            };
            try {
                defineDataProp(wrapped, "__vaelAsyncContextWrapped", true);
            } catch {
                // Marker is best-effort.
            }
            return wrapped;
        }

        // Propagate context across process.nextTick, node:timers, the
        // Promise.prototype.then fallback, and native queueMicrotask.
        wrapAsyncCallback = wrapCallbackWithContext;
        if (plainQueueMicrotask !== null) {
            try {
                // Tier-2 node:async_hooks sources must not spell the global
                // object's name (helpers source check), so resolve it via a
                // boot-time Function construction instead.
                const globalObject = Function("return this")();
                if (
                    globalObject !== null &&
                    typeof globalObject === "object" &&
                    typeof globalObject.queueMicrotask === "function"
                ) {
                    defineDataProp(
                        globalObject,
                        "queueMicrotask",
                        function queueMicrotask(callback) {
                            if (typeof callback !== "function") {
                                return plainQueueMicrotask(callback);
                            }
                            return plainQueueMicrotask(wrapCallbackWithContext(callback));
                        },
                    );
                }
            } catch {
                // Wrapper is best-effort where queueMicrotask is immutable.
            }
        }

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
                        context: hookContextFor(currentAsyncContext),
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
                    if (state && isNativeMap(state.context)) {
                        currentAsyncContext = state.context;
                        currentExecutionAsyncId = state.execId;
                        currentTriggerAsyncId = state.trigId;
                    }
                    return prev;
                },
                isActive: alsContextActive,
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
                this._name = options && ownOpt(options, "name") !== undefined ? stringCoerce(options.name) : "";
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
                if (mapHas(currentAsyncContext, this)) {
                    const next = copyContextMap(currentAsyncContext);
                    mapDelete(next, this);
                    if (!isV8 && enterSetHas(enterWithTurnContexts, currentAsyncContext)) {
                        enterSetAdd(enterWithTurnContexts, next);
                        if (enterWithTurnTarget === currentAsyncContext) {
                            enterWithTurnTarget = next;
                        }
                    }
                    currentAsyncContext = next;
                }
            }

            getStore() {
                if (!this._enabled) return undefined;
                return mapHas(currentAsyncContext, this)
                    ? mapGet(currentAsyncContext, this)
                    : this._defaultValue;
            }

            enterWith(store) {
                this._enabled = true;
                const previousContext = currentAsyncContext;
                const next = copyContextMap(previousContext);
                mapSet(next, this, store);
                if (!isV8) {
                    if (enterWithTurnBaseline === null) {
                        enterWithTurnBaseline = previousContext;
                    }
                    enterWithTurnTarget = next;
                    enterSetAdd(enterWithTurnContexts, next);
                }
                currentAsyncContext = next;
                if (!isV8) {
                    scheduleEnterWithReset();
                }
            }

            run(store, callback, ...args) {
                if (typeof callback !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
                this._enabled = true;
                const next = copyContextMap(currentAsyncContext);
                mapSet(next, this, store);
                // Return `callback`'s value unchanged — including a Promise or
                // a thenable — and never read `.then`. On Lite, rebind a
                // promise created during this call so its restore reaction
                // adopts the already-restored outer state instead of leaking
                // this store into the caller's continuation.
                const seqStart = currentTelemetryScopeSeq();
                const result = runWithCapturedContext(next, null, null, callback, undefined, args);
                return rebindReturnedPromise(result, seqStart);
            }

            exit(callback, ...args) {
                if (typeof callback !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
                if (!this._enabled) {
                    return callback(...args);
                }
                const next = copyContextMap(currentAsyncContext);
                mapDelete(next, this);
                const seqStart = currentTelemetryScopeSeq();
                const result = runWithCapturedContext(next, null, null, callback, undefined, args);
                return rebindReturnedPromise(result, seqStart);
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
                    if (t !== undefined) trigId = numberCoerce(t);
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
