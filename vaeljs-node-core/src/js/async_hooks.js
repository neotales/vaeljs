    // -------------------------------------------------------------------------
    // node:async_hooks (V8 + QuickJS)
    //
    // Context representation: a persistent linked list of `{als, store,
    // parent, skip}` cells (NASYNC-06). `run`/`enterWith`/`exit` push one
    // cell instead of copying a whole `Map`, so they are O(1) regardless of
    // how many `AsyncLocalStorage` instances are live. `AsyncLocalStorage`
    // state is always read through bootstrap-captured intrinsics
    // (`makeMap`/`makeSet` constructors and `fnCallBind`-bound prototype
    // methods), never the mutable globals, so replacing the global `Map` binding
    // cannot forge or drop stores (NASYNC-01).
    //
    // The promise/continuation hooks are installed lazily on first use
    // (first ALS/AsyncResource/createHook access) and not at all when
    // `node:async_hooks` is embedder-blocked (NASYNC-04/05), and callback
    // wrapping is skipped entirely while no ALS instance or hook is live
    // (NASYNC-07).
    //
    // QuickJS (Lite) has no native async-context continuation hook
    // (UP-QJS-09): native `await` continuations cannot be re-entered with
    // the captured context by pure JS once the async function suspends, so
    // ALS propagation on Lite is guaranteed for `.then`/`.catch`/`.finally`
    // chains, timers, nextTick, fs/net/http callbacks and explicit
    // `AsyncResource`/`bind` wrappers, but a store read after a bare
    // `await` inside `run()` may be lost. Everything reachable without a
    // native continuation hook is hardened identically on both engines.
    // -------------------------------------------------------------------------
    let asyncHooksMod = null;

    {
        let currentContextHead = null;
        let currentExecutionAsyncId = 1;
        let currentTriggerAsyncId = 0;
        let nextAsyncResourceId = 2;
        let currentExecutionResource = null;
        const EMPTY_EXECUTION_RESOURCE = objectFreeze(objectCreate(null));
        const plainQueueMicrotask =
            typeof queueMicrotask === "function" ? queueMicrotask : null;
        const asyncHooksBlocked = isBlockedBuiltin("node:async_hooks");
        let asyncHooksInstalled = false;
        let liveAlsCount = 0;
        const activeHookRecords = new makeSet();
        const hookSetAdd = fnCallBind(makeSet.prototype.add);
        const hookSetDelete = fnCallBind(makeSet.prototype.delete);
        const hookSetValues = fnCallBind(makeSet.prototype.values);
        const hookSetIterNext = fnCallBind(
            getPrototypeOf(new makeSet().values()).next,
        );
        const mapGet = fnCallBind(makeMap.prototype.get);
        const mapSet = fnCallBind(makeMap.prototype.set);
        const mapDelete = fnCallBind(makeMap.prototype.delete);
        const mapKeys = fnCallBind(makeMap.prototype.keys);
        const mapSizeOf = fnCallBind(getOwnPropertyDescriptor(makeMap.prototype, "size").get);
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

        // Private ALS state (SEC-H3): enabled/defaultValue/name live only in
        // this WeakMap, so `AsyncLocalStorage.prototype.disable.call({...})`
        // fails the brand check and `liveAlsCount` can never underflow.
        const alsStates = new makeWeakMap();
        function alsStateOf(instance) {
            let state;
            try {
                state = weakMapGet(alsStates, instance);
            } catch {
                state = undefined;
            }
            if (state === undefined) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_THIS", "Illegal invocation: receiver is not an AsyncLocalStorage");
            }
            return state;
        }
        function alsStateIf(instance) {
            try {
                return weakMapGet(alsStates, instance);
            } catch {
                return undefined;
            }
        }

        function makeCell(als, store, parent, skip) {
            const cell = objectCreate(null);
            cell.als = als;
            cell.store = store;
            cell.parent = parent;
            cell.skip = skip;
            // Frozen so a captured snapshot cell can never be mutated back
            // into a live context (SEC-H2).
            return objectFreeze(cell);
        }

        function contextHasLiveStore(head) {
            let cell = head;
            let steps = 0;
            while (cell !== null && cell !== undefined && steps < 128) {
                const state = cell.als ? alsStateIf(cell.als) : undefined;
                if (!cell.skip && state !== undefined && state.enabled === true) return true;
                cell = cell.parent;
                steps++;
            }
            return cell !== null;
        }

        // Lite `enterWith` turn scoping (NASYNC-02): contexts entered during
        // one synchronous turn are unwound by a single queued microtask so a
        // store installed by `enterWith` cannot leak into unrelated
        // continuations that run after the turn.
        let enterWithTurnBaseline = null;
        let enterWithTurnActive = false;
        let enterWithTurnTarget = null;
        let enterWithTurnScheduled = false;
        const enterWithTurnHeads = new makeSet();
        const enterSetAdd = fnCallBind(makeSet.prototype.add);
        const enterSetHas = fnCallBind(makeSet.prototype.has);
        const enterSetClear = fnCallBind(makeSet.prototype.clear);

        function hookContextFor(head) {
            if (isV8) return head;
            if (enterWithTurnActive && enterSetHas(enterWithTurnHeads, head)) {
                return enterWithTurnBaseline;
            }
            return head;
        }

        function scheduleEnterWithReset() {
            if (enterWithTurnScheduled) return;
            enterWithTurnScheduled = true;
            const reset = () => {
                enterWithTurnScheduled = false;
                const baseline = enterWithTurnBaseline;
                const wasActive = enterWithTurnActive;
                const stillEntered = enterSetHas(enterWithTurnHeads, currentContextHead);
                enterWithTurnBaseline = null;
                enterWithTurnActive = false;
                enterWithTurnTarget = null;
                enterSetClear(enterWithTurnHeads);
                if (wasActive && stillEntered) {
                    currentContextHead = baseline;
                }
            };
            if (plainQueueMicrotask !== null) {
                plainQueueMicrotask(reset);
            } else {
                bootPromiseThen(bootPromiseResolve(undefined), reset);
            }
        }

        function enterLiteCell(cell, previousHead) {
            if (!enterWithTurnActive) {
                enterWithTurnBaseline = previousHead;
                enterWithTurnActive = true;
            }
            enterWithTurnTarget = cell;
            enterSetAdd(enterWithTurnHeads, cell);
            currentContextHead = cell;
            scheduleEnterWithReset();
        }

        function runWithCapturedContext(snapshot, asyncId, trigId, fn, thisArg, args, hookAsyncId, resource) {
            const prevContext = currentContextHead;
            const prevExecId = currentExecutionAsyncId;
            const prevTrigId = currentTriggerAsyncId;
            const prevResource = currentExecutionResource;
            currentContextHead = snapshot;
            if (asyncId !== null) currentExecutionAsyncId = asyncId;
            if (trigId !== null) currentTriggerAsyncId = trigId;
            if (resource !== undefined) currentExecutionResource = resource;
            if (hookAsyncId !== undefined) emitHookBefore(hookAsyncId);
            try {
                return reflectApplyIntrinsic(fn, thisArg, args);
            } finally {
                if (hookAsyncId !== undefined) emitHookAfter(hookAsyncId);
                currentContextHead = prevContext;
                currentExecutionAsyncId = prevExecId;
                currentTriggerAsyncId = prevTrigId;
                currentExecutionResource = prevResource;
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

        let patchedPromiseThen = null;

        function installQueueMicrotaskWrap() {
            if (plainQueueMicrotask === null) return;
            try {
                // Tier-2 node:async_hooks sources must not spell the global
                // object's name (helpers source check), so resolve it via a
                // boot-time Function construction instead.
                const globalObject = bootProtos.globalObject;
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

        function installPromiseHooksNow() {
            // Wire native V8 Promise/continuation hook if host provides one;
            // otherwise wrap Promise.prototype.then once so Promise chains
            // preserve context. On QuickJS (Lite) BOTH mechanisms are
            // installed: the host hook feeds the telemetry promise-hook
            // multiplexer, whose restore-reaction injection is the only
            // thing that can restore context for native `await`
            // continuations, but that multiplexer only exists once a
            // telemetry module has been imported and its injection consults
            // guest-visible `promise.then`/`constructor`/`Symbol.species`.
            // The `then` snapshot patch below (the pre-telemetry fallback)
            // covers ALS whenever telemetry is absent and whenever those
            // prototype slots were mutated after this module loaded, because
            // subscribers capture the patched `then` (and its boot-time
            // original) here.
            const hasAsyncContextHook = typeof host.asyncContextHook === "function";
            if (hasAsyncContextHook) {
                host.asyncContextHook({
                    capture() {
                        return {
                            context: hookContextFor(currentContextHead),
                            execId: currentExecutionAsyncId,
                            trigId: currentTriggerAsyncId,
                        };
                    },
                    restore(state) {
                        const prev = {
                            context: currentContextHead,
                            execId: currentExecutionAsyncId,
                            trigId: currentTriggerAsyncId,
                        };
                        if (state && state.context !== undefined) {
                            currentContextHead = state.context;
                            currentExecutionAsyncId = state.execId;
                            currentTriggerAsyncId = state.trigId;
                        }
                        return prev;
                    },
                    isActive: (state) => state !== null && typeof state === "object"
                        && contextHasLiveStore(state.context),
                    // REV-4: the V8 resolve hook feeds `promiseResolve`
                    // hooks with the exec id captured at promise creation.
                    resolve(state) {
                        if (state && typeof state.execId === "number") emitHookPromiseResolve(state.execId);
                    },
                });
            }
            if (!hasAsyncContextHook || host.isV8 !== true) {
                if (patchedPromiseThen !== null) return;
                const origPromiseThen = bootProtos.promiseThen;
                patchedPromiseThen = function then(onFulfilled, onRejected) {
                    // Preserve the nextTick-before-promise checkpoint this
                    // patch replaces (see node_compat.js NPROC-16).
                    if (typeof enqueueNextTickCheckpoint === "function") enqueueNextTickCheckpoint();
                    const wrappedFulfilled = typeof onFulfilled === "function"
                        ? wrapCallbackWithContext(onFulfilled, true)
                        : onFulfilled;
                    const wrappedRejected = typeof onRejected === "function"
                        ? wrapCallbackWithContext(onRejected, true)
                        : onRejected;
                    return reflectApplyIntrinsic(origPromiseThen, this, [wrappedFulfilled, wrappedRejected]);
                };
                objectDefineProperty(bootProtos.NativePromise.prototype, "then", {
                    configurable: true,
                    writable: true,
                    value: patchedPromiseThen,
                });
            }
        }

        function ensureAsyncHooksInstalled() {
            if (asyncHooksInstalled || asyncHooksBlocked) return;
            asyncHooksInstalled = true;
            installQueueMicrotaskWrap();
            installPromiseHooksNow();
        }

        function hasLiveConsumers() {
            if (liveAlsCount > 0) return true;
            const iterator = hookSetValues(activeHookRecords);
            let step;
            while (!(step = hookSetIterNext(iterator)).done) {
                if (step.value.enabled === true) return true;
            }
            return false;
        }

        function wrapCallbackWithContext(fn, isPromiseReaction) {
            if (typeof fn !== "function") return fn;
            // Telemetry restore reactions must stay unwrapped: their job is to
            // *set* the ALS context for already-queued jobs, and the wrapper's
            // finally-restore of the pre-job context would clobber that before
            // await resumes. The registry's guarded reset owns unwinding.
            if (isInternalRestoreCallback(fn)) return fn;
            if (asyncHooksBlocked || !asyncHooksInstalled || !hasLiveConsumers()) return fn;
            const snapshot = currentContextHead;
            const trigId = currentExecutionAsyncId;
            const execId = nextAsyncResourceId++;
            emitHookInit(execId, isPromiseReaction === true ? "PROMISE" : "wrapCallback", trigId, undefined);
            const wrapped = function wrappedAsyncCallback(...args) {
                // REV-4 (Lite/no-native-hook path): a promise reaction only
                // runs because its promise resolved, so emit `promiseResolve`
                // here where the resolution is observable from JS.
                if (isPromiseReaction === true) emitHookPromiseResolve(execId);
                return runWithCapturedContext(snapshot, execId, trigId, fn, this, args, execId);
            };
            try {
                defineDataProp(wrapped, "__vaelAsyncContextWrapped", true);
            } catch {
                // Marker is best-effort.
            }
            return wrapped;
        }

        // Propagate context across process.nextTick, node:timers and host
        // callbacks. Assignment happens at bootstrap (identity until the
        // hooks are lazily installed) so internal schedulers can rely on a
        // callable being present.
        wrapAsyncCallback = wrapCallbackWithContext;

        // --- createHook emission (NASYNC-12) --------------------------------
        // Hooks are created disabled (matching Node); `enable()` activates.
        // Callback exceptions are swallowed, mirroring Node's hook runner,
        // so a broken observer cannot corrupt ALS propagation.
        function emitToHooks(phase, args) {
            const iterator = hookSetValues(activeHookRecords);
            let step;
            const records = [];
            while (!(step = hookSetIterNext(iterator)).done) {
                if (step.value.enabled === true) records[records.length] = step.value;
            }
            for (let i = 0; i < records.length; i++) {
                const cb = records[i].callbacks[phase];
                if (typeof cb !== "function") continue;
                try {
                    reflectApplyIntrinsic(cb, undefined, args);
                } catch {
                    // Hook failures never break the host operation.
                }
            }
        }

        function emitHookInit(asyncId, type, triggerAsyncId, resource) {
            emitToHooks("init", [asyncId, type, triggerAsyncId, resource]);
        }

        function emitHookBefore(asyncId) {
            emitToHooks("before", [asyncId]);
        }

        function emitHookAfter(asyncId) {
            emitToHooks("after", [asyncId]);
        }

        function emitHookDestroy(asyncId) {
            emitToHooks("destroy", [asyncId]);
        }

        function emitHookPromiseResolve(asyncId) {
            emitToHooks("promiseResolve", [asyncId]);
        }

        // SEC-H4: capture the creation-time context unconditionally
        // (including `null` before any ALS exists) and always restore it
        // around the delivered callback, regardless of install state.
        function captureCreationContextRunImpl() {
            const snapshot = currentContextHead;
            const execId = currentExecutionAsyncId;
            const trigId = currentTriggerAsyncId;
            return function creationRun(fn) {
                return runWithCapturedContext(snapshot, execId, trigId, fn, undefined, []);
            };
        }
        captureCreationContextRunFn = captureCreationContextRunImpl;

        // --- Node-API async context registry (NASYNC-11) --------------------
        // `napi_async_init` records the ALS snapshot for the native async id;
        // `napi_make_callback`/callback scopes dispatch through the
        // before/after functions below, which restore that snapshot (and the
        // execution async id) for the duration of the native callback.
        const napiContextSnapshots = new makeMap();
        const napiRestoreStack = [];
        const NAPI_CONTEXT_CAP = 100000;

        function napiAsyncInit(asyncId, type, triggerAsyncId, resource) {
            ensureAsyncHooksInstalled();
            const trig = typeof triggerAsyncId === "number" && triggerAsyncId > 0
                ? triggerAsyncId
                : currentExecutionAsyncId;
            if (mapSizeOf(napiContextSnapshots) >= NAPI_CONTEXT_CAP) {
                // Evict the oldest entry (Map preserves insertion order).
                const oldest = bootProtos.mapIterProtoNext(mapKeys(napiContextSnapshots)).value;
                if (oldest !== undefined) mapDelete(napiContextSnapshots, oldest);
            }
            mapSet(napiContextSnapshots, asyncId, currentContextHead);
            emitHookInit(asyncId, type, trig, resource);
        }

        function napiAsyncBefore(asyncId) {
            const prev = objectCreate(null);
            prev.head = currentContextHead;
            prev.execId = currentExecutionAsyncId;
            prev.trigId = currentTriggerAsyncId;
            napiRestoreStack[napiRestoreStack.length] = prev;
            const snapshot = mapGet(napiContextSnapshots, asyncId);
            if (snapshot !== undefined) currentContextHead = snapshot;
            if (typeof asyncId === "number") currentExecutionAsyncId = asyncId;
            emitHookBefore(asyncId);
        }

        function napiAsyncAfter(asyncId) {
            emitHookAfter(asyncId);
            const prev = napiRestoreStack[napiRestoreStack.length - 1];
            if (prev === undefined) return;
            napiRestoreStack.length -= 1;
            currentContextHead = prev.head;
            currentExecutionAsyncId = prev.execId;
            currentTriggerAsyncId = prev.trigId;
        }

        function napiAsyncDestroy(asyncId) {
            emitHookDestroy(asyncId);
            mapDelete(napiContextSnapshots, asyncId);
        }

        function enableAls(instance) {
            const state = alsStateOf(instance);
            ensureAsyncHooksInstalled();
            if (!state.enabled) {
                state.enabled = true;
                liveAlsCount++;
            }
        }

        class AsyncLocalStorage {
            constructor(options) {
                if (options !== undefined && options !== null && typeof options !== "object") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
                }
                ensureAsyncHooksInstalled();
                liveAlsCount++;
                // Direct property reads (NASYNC-16): Node honors inherited
                // options and prototype getters; own-only reads would drop them.
                // State is private (SEC-H3): no `_enabled`/`_defaultValue`/
                // `_name` own properties are ever exposed.
                weakMapSet(alsStates, this, {
                    enabled: true,
                    defaultValue: options ? options.defaultValue : undefined,
                    name: options && options.name !== undefined ? stringCoerce(options.name) : "",
                });
            }

            get name() {
                return alsStateOf(this).name;
            }

            static bind(fn) {
                if (typeof fn !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fn must be a function");
                }
                ensureAsyncHooksInstalled();
                return wrapCallbackWithContext(fn);
            }

            static snapshot() {
                const snap = currentContextHead;
                const trigId = currentExecutionAsyncId;
                return function runSnapshot(fn, ...args) {
                    if (typeof fn !== "function") {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fn must be a function");
                    }
                    return runWithCapturedContext(snap, null, trigId, fn, undefined, args);
                };
            }

            disable() {
                const state = alsStateOf(this);
                if (state.enabled) {
                    state.enabled = false;
                    if (liveAlsCount > 0) liveAlsCount--;
                }
            }

            getStore() {
                const state = alsStateOf(this);
                // Node's runtime returns the default value for a disabled
                // instance (NASYNC-16); captured snapshots keep referencing
                // this instance's cells, but the enabled flag gates them.
                if (!state.enabled) return state.defaultValue;
                let cell = currentContextHead;
                while (cell !== null && cell !== undefined) {
                    if (cell.als === this) {
                        return cell.skip ? state.defaultValue : cell.store;
                    }
                    cell = cell.parent;
                }
                return state.defaultValue;
            }

            enterWith(store) {
                enableAls(this);
                const cell = makeCell(this, store, currentContextHead, false);
                if (!isV8) {
                    enterLiteCell(cell, currentContextHead);
                } else {
                    currentContextHead = cell;
                }
            }

            withScope(store) {
                enableAls(this);
                const previousHead = currentContextHead;
                const cell = makeCell(this, store, previousHead, false);
                if (!isV8) {
                    enterLiteCell(cell, previousHead);
                } else {
                    currentContextHead = cell;
                }
                const scope = new RunScope(previousHead);
                return scope;
            }

            run(store, callback, ...args) {
                if (typeof callback !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
                enableAls(this);
                const cell = makeCell(this, store, currentContextHead, false);
                // Return `callback`'s value unchanged — including a Promise or
                // a thenable — and never read `.then`. On Lite, rebind a
                // promise created during this call so its restore reaction
                // adopts the already-restored outer state instead of leaking
                // this store into the caller's continuation.
                const seqStart = currentTelemetryScopeSeq();
                const result = runWithCapturedContext(cell, null, null, callback, undefined, args);
                return rebindReturnedPromise(result, seqStart);
            }

            exit(callback, ...args) {
                if (typeof callback !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
                }
                if (!alsStateOf(this).enabled) {
                    return reflectApplyIntrinsic(callback, undefined, args);
                }
                const cell = makeCell(this, undefined, currentContextHead, true);
                const seqStart = currentTelemetryScopeSeq();
                const result = runWithCapturedContext(cell, null, null, callback, undefined, args);
                return rebindReturnedPromise(result, seqStart);
            }
        }

        class RunScope {
            #previousHead;
            #disposed = false;

            constructor(previousHead) {
                this.#previousHead = previousHead;
            }

            dispose() {
                if (this.#disposed) return;
                this.#disposed = true;
                currentContextHead = this.#previousHead;
            }

            [Symbol.dispose]() {
                this.dispose();
            }
        }

        let asyncResourceRegistry = null;

        function ensureAsyncResourceRegistry() {
            if (asyncResourceRegistry !== null) return asyncResourceRegistry;
            if (typeof NativeFinalizationRegistry !== "function") return null;
            asyncResourceRegistry = new NativeFinalizationRegistry((asyncId) => {
                // SEC-H5: N-API snapshots are cleaned up only by N-API
                // `destroy`; a JS AsyncResource GC must never delete them.
                if (typeof asyncId === "number") {
                    emitHookDestroy(asyncId);
                }
            });
            return asyncResourceRegistry;
        }

        class AsyncResource {
            // Private internals (SEC-H2): zero public `_snapshot` etc.
            #snapshot;
            #asyncId;
            #triggerAsyncId;
            #destroyed;
            #type;
            #requireManualDestroy;

            constructor(type, triggerOrOpts) {
                if (typeof type !== "string") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "type must be a string");
                }
                let trigId = currentExecutionAsyncId;
                let requireManualDestroy = false;
                if (typeof triggerOrOpts === "number") {
                    trigId = triggerOrOpts;
                } else if (triggerOrOpts && typeof triggerOrOpts === "object") {
                    // Direct reads honor inherited options (NASYNC-16).
                    const t = triggerOrOpts.triggerAsyncId;
                    if (t !== undefined) {
                        if (typeof t !== "number" || !numberIsInteger(t) || t < 0) {
                            throw makeNodeError(
                                makeRangeError,
                                "ERR_INVALID_ASYNC_ID",
                                "triggerAsyncId must be a non-negative integer",
                            );
                        }
                        trigId = t;
                    }
                    requireManualDestroy = triggerOrOpts.requireManualDestroy === true;
                }
                ensureAsyncHooksInstalled();
                this.#type = type;
                this.#asyncId = nextAsyncResourceId++;
                this.#triggerAsyncId = trigId;
                this.#snapshot = currentContextHead;
                this.#destroyed = false;
                this.#requireManualDestroy = requireManualDestroy;
                emitHookInit(this.#asyncId, type, trigId, this);
                if (!requireManualDestroy) {
                    const registry = ensureAsyncResourceRegistry();
                    if (registry !== null && finalizationRegister !== null) {
                        try {
                            finalizationRegister(registry, this, this.#asyncId, this);
                        } catch {
                            // GC-based destroy emission is best-effort.
                        }
                    }
                }
            }

            static bind(fn, type = "bound-anonymous-fn", thisArg) {
                if (typeof fn !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fn must be a function");
                }
                const resource = new AsyncResource(type);
                return resource.bind(fn, thisArg);
            }

            asyncId() {
                return this.#asyncId;
            }

            triggerAsyncId() {
                return this.#triggerAsyncId;
            }

            emitDestroy() {
                if (this.#destroyed) return this;
                this.#destroyed = true;
                // REV-6 (Node v26): `emitDestroy()` marks destroyed and
                // emits `destroy` once WITHOUT clearing the captured
                // snapshot; `runInAsyncScope()` retains its context until
                // the resource is GC'd.
                emitHookDestroy(this.#asyncId);
                if (asyncResourceRegistry !== null && finalizationUnregister !== null) {
                    try {
                        finalizationUnregister(asyncResourceRegistry, this);
                    } catch {
                        // Best-effort.
                    }
                }
                return this;
            }

            runInAsyncScope(fn, thisArg, ...args) {
                if (typeof fn !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fn must be a function");
                }
                return runWithCapturedContext(
                    this.#snapshot,
                    this.#asyncId,
                    this.#triggerAsyncId,
                    fn,
                    thisArg,
                    args,
                    this.#asyncId,
                    this,
                );
            }

            bind(fn, thisArg) {
                if (typeof fn !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fn must be a function");
                }
                const resource = this;
                const boundTarget = thisArg === undefined ? this : thisArg;
                const bound = function (...args) {
                    return resource.runInAsyncScope(fn, thisArg === undefined ? this : boundTarget, ...args);
                };
                return bound;
            }
        }

        const ASYNC_HOOK_NAMES = ["init", "before", "after", "destroy", "promiseResolve"];

        function createHook(callbacks) {
            if (callbacks === null || callbacks === undefined || typeof callbacks !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callbacks must be an object");
            }
            const captured = objectCreate(null);
            for (let i = 0; i < ASYNC_HOOK_NAMES.length; i++) {
                const name = ASYNC_HOOK_NAMES[i];
                // Direct reads: Node accepts array callback bags and
                // prototype-provided callbacks (NASYNC-16).
                const value = callbacks[name];
                if (value === undefined) continue;
                if (typeof value !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_ASYNC_CALLBACK", name + " must be a function");
                }
                captured[name] = value;
            }
            ensureAsyncHooksInstalled();
            // Node creates hooks disabled (REV-4): the record joins the
            // active set only in `enable()` and leaves it in `disable()`,
            // so disabled hooks are never retained.
            const record = { callbacks: captured, enabled: false };
            const hook = {
                enable() {
                    if (!record.enabled) {
                        record.enabled = true;
                        hookSetAdd(activeHookRecords, record);
                    }
                    ensureAsyncHooksInstalled();
                    return hook;
                },
                disable() {
                    if (record.enabled) {
                        record.enabled = false;
                        hookSetDelete(activeHookRecords, record);
                    }
                    return hook;
                },
            };
            return hook;
        }

        const asyncWrapProviders = objectFreeze({
            NONE: 0, DIRHANDLE: 1, DNSCHANNEL: 2, ELDHISTOGRAM: 3, FILEHANDLE: 4,
            FILEHANDLECLOSEREQ: 5, BLOBREADER: 6, FSEVENTWRAP: 7, FSREQCALLBACK: 8,
            FSREQPROMISE: 9, GETADDRINFOREQWRAP: 10, GETNAMEINFOREQWRAP: 11,
            HEAPSNAPSHOT: 12, HTTP2SESSION: 13, HTTP2STREAM: 14, HTTP2PING: 15,
            HTTP2SETTINGS: 16, HTTPINCOMINGMESSAGE: 17, HTTPCLIENTREQUEST: 18,
            LOCKS: 19, DTLS_ENDPOINT: 20, DTLS_SESSION: 21, JSSTREAM: 22,
            MESSAGEPORT: 23, PIPECONNECTWRAP: 24, PIPESERVERWRAP: 25, PIPEWRAP: 26,
            PROCESSWRAP: 27, PROMISE: 28, QUERYWRAP: 29, QUIC_ENDPOINT: 30,
            QUIC_LOGSTREAM: 31, QUIC_SESSION: 32, QUIC_STREAM: 33, QUIC_UDP: 34,
            SHUTDOWNWRAP: 35, SIGNALWRAP: 36, STATWATCHER: 37, STREAMPIPE: 38,
            TCPCONNECTWRAP: 39, TCPSERVERWRAP: 40, TCPWRAP: 41, TTYWRAP: 42,
            UDPSENDWRAP: 43, UDPWRAP: 44, SIGINTWATCHDOG: 45, WORKER: 46,
            WORKERCPUPROFILE: 47, WORKERCPUUSAGE: 48, WORKERHEAPPROFILE: 49,
            WORKERHEAPSNAPSHOT: 50, WORKERHEAPSTATISTICS: 51, WRITEWRAP: 52,
            ZLIB: 53, CHECKPRIMEREQUEST: 54, PBKDF2REQUEST: 55, KEYPAIRGENREQUEST: 56,
            KEYGENREQUEST: 57, KEYEXPORTREQUEST: 58, ARGON2REQUEST: 59, CIPHERREQUEST: 60,
            DERIVEBITSREQUEST: 61, HASHREQUEST: 62, RANDOMBYTESREQUEST: 63,
            RANDOMPRIMEREQUEST: 64, SCRYPTREQUEST: 65, SIGNREQUEST: 66, TLSWRAP: 67,
            VERIFYREQUEST: 68,
        });

        asyncHooksMod = {
            AsyncLocalStorage,
            AsyncResource,
            executionAsyncId() {
                ensureAsyncHooksInstalled();
                return currentExecutionAsyncId;
            },
            triggerAsyncId() {
                ensureAsyncHooksInstalled();
                return currentTriggerAsyncId;
            },
            executionAsyncResource() {
                ensureAsyncHooksInstalled();
                return currentExecutionResource === null ? EMPTY_EXECUTION_RESOURCE : currentExecutionResource;
            },
            asyncWrapProviders,
            createHook,
        };
        // SEC-H1: pass the N-API dispatchers through the factory-private
        // lexical binding only (never a property on the public module).
        // Blocked `node:async_hooks` degrades them to `dlopen` no-ops.
        if (!asyncHooksBlocked) {
            vaelNapiHooks = objectFreeze({
                init: napiAsyncInit,
                before: napiAsyncBefore,
                after: napiAsyncAfter,
                destroy: napiAsyncDestroy,
            });
        }
        objectFreeze(asyncHooksMod);
    }
