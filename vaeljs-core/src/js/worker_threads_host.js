// Installs the V8 worker host over the shared `node:worker_threads` module.
//
// This file is evaluated by `vaeljs-core` while the shared node compatibility
// factory's bootstrap object is still on `globalThis`. It runs by default; the
// only way to skip it is an explicit `RuntimeOptions::with_worker_host(false)`,
// which restores the shared Phase 1A transport. The shared implementation stays
// the engine-neutral fallback used by QuickJS.
function installWorkerThreadsHost(root, config, hostEnv) {
    "use strict";

    const mod = root["node:worker_threads"];
    const events = root["node:events"];
    if (mod === null || mod === undefined || events === null || events === undefined) {
        return;
    }
    const hasEnv = typeof hostEnv === "object" && hostEnv !== null;
    const EventEmitter =
        hasEnv && typeof hostEnv.EventEmitterCtor === "function"
            ? hostEnv.EventEmitterCtor
            : typeof root.EventEmitter === "function"
              ? root.EventEmitter
              : events.EventEmitter;
    const ops = hasEnv ? hostEnv.ops : Deno.core.ops;
    const unrefOpPromise = hasEnv ? hostEnv.unrefOpPromise : Deno.core.unrefOpPromise;
    const setReportExceptionCallback = hasEnv
        ? hostEnv.setReportExceptionCallback
        : (typeof Deno.core.setReportExceptionCallback === "function"
            ? Deno.core.setReportExceptionCallback.bind(Deno.core)
            : null);

    // Boot-captured intrinsics. Every private handle lookup uses these, so
    // replacing a prototype method after bootstrap cannot forge a worker or a
    // parentPort handle.
    const bi = hasEnv && hostEnv.intrinsics ? hostEnv.intrinsics : null;
    const apply = bi ? bi.apply : Reflect.apply;
    const weakMapGet = bi ? bi.weakMapGet : WeakMap.prototype.get;
    const weakMapSet = bi ? bi.weakMapSet : WeakMap.prototype.set;
    const WeakMapCtor = bi ? bi.WeakMapCtor : WeakMap;
    const MapCtor = bi ? bi.MapCtor : Map;
    const mapGet = bi ? bi.mapGet : Map.prototype.get;
    const mapSet = bi ? bi.mapSet : Map.prototype.set;
    const arrayIsArray = bi ? bi.arrayIsArray : Array.isArray;
    const objectKeys = bi ? bi.objectKeys : Object.keys;
    const objectCreate = bi ? bi.objectCreate : Object.create;
    const objectFreeze = bi ? bi.objectFreeze : Object.freeze;
    const objectProto = bi ? bi.objectProto : Object.prototype;
    const getPrototypeOf = bi ? bi.getPrototypeOf : Object.getPrototypeOf;
    const setPrototypeOf = bi ? bi.setPrototypeOf : Object.setPrototypeOf;
    const jsonStringify = bi ? bi.jsonStringify : JSON.stringify;
    const stringOf = bi ? bi.stringOf : String;
    const defineProperty = bi ? bi.defineProperty : Object.defineProperty;
    const hasOwnProperty = bi ? bi.hasOwnProperty : Object.prototype.hasOwnProperty;
    const ErrorCtor = bi ? bi.ErrorCtor : Error;
    const TypeErrorCtor = bi ? bi.TypeErrorCtor : TypeError;
    const RangeErrorCtor = bi ? bi.RangeErrorCtor : RangeError;
    const PromiseCtor = bi ? bi.PromiseCtor : Promise;
    const promiseResolve = bi ? bi.promiseResolve : Promise.resolve;
    const promiseReject = bi ? bi.promiseReject : Promise.reject;
    const promiseThen = bi ? bi.promiseThen : Promise.prototype.then;
    const mathFloor = bi ? bi.mathFloor : Math.floor;
    const numberIsFinite = bi ? bi.numberIsFinite : Number.isFinite;
    const numberIsSafeInteger = bi ? bi.numberIsSafeInteger : Number.isSafeInteger;
    // R5: append to a fresh array via the boot-captured
    // `defineProperty`/`dataDesc`, so a polluted
    // `Array.prototype[<index>]` setter cannot intercept the write.
    // (`dataDesc` is a hoisted function declaration below.)
    const appendIndex = (arr, v) => { defineProperty(arr, arr.length, dataDesc(v, true)); };
    // R4 L2: pure indexed loops over fresh arrays. `Array.prototype
    // .slice`/`.filter` consult `Array[Symbol.species]` (and the
    // methods themselves are guest-tamperable), so copies are built
    // via `appendIndex` only — no species, no prototype method.
    function sliceCopy(list) {
        const out = [];
        for (let i = 0; i < list.length; i += 1) {
            appendIndex(out, list[i]);
        }
        return out;
    }
    function filterNot(list, excluded) {
        const out = [];
        for (let i = 0; i < list.length; i += 1) {
            const item = list[i];
            if (item !== excluded) appendIndex(out, item);
        }
        return out;
    }
    const listenerCountIntrinsic = hasEnv ? hostEnv.listenerCountIntrinsic : EventEmitter.prototype.listenerCount;
    const onceIntrinsic = hasEnv ? hostEnv.onceIntrinsic : EventEmitter.prototype.once;
    const nodeProcess = root["node:process"];
    const queueMicrotaskFn = hasEnv ? hostEnv.queueMicrotaskFn : (typeof queueMicrotask === "function" ? queueMicrotask : null);

    const opSpawn = ops.op_vael_worker_spawn;
    const opPost = ops.op_vael_worker_post;
    const opRecv = ops.op_vael_worker_recv;
    const opWait = ops.op_vael_worker_wait;
    const opRecvMessage = ops.op_vael_worker_recv_message;
    const opWaitMessage = ops.op_vael_worker_wait_message;
    const opRelease = ops.op_vael_worker_release;
    const opRollback = ops.op_vael_worker_rollback;
    const opHold = ops.op_vael_worker_hold;
    const opTerminate = ops.op_vael_worker_terminate;
    const opSetRef = ops.op_vael_worker_set_ref;
    const opParentPost = ops.op_vael_worker_parent_post;
    const opParentTryRecv = ops.op_vael_worker_parent_try_recv;
    const opParentWait = ops.op_vael_worker_parent_wait;
    const opParentClose = ops.op_vael_worker_parent_close;
    const opEnvSet = ops.op_vael_worker_env_set;
    const opEnvDelete = ops.op_vael_worker_env_delete;
    const opEnvGet = ops.op_vael_worker_env_get;
    const opUncaught = ops.op_vael_worker_uncaught;
    const opMarkUncloneable = ops.op_vael_worker_mark_uncloneable;
    const opMarkUntransferable = ops.op_vael_worker_mark_untransferable;
    const opIsUntransferable = ops.op_vael_worker_is_untransferable;
    function own(object, key) {
        return object !== null && object !== undefined
            && apply(hasOwnProperty, object, [key]);
    }
    function field(object, key) {
        return own(object, key) ? object[key] : undefined;
    }

    function wmGet(map, key) {
        return apply(weakMapGet, map, [key]);
    }
    function wmSet(map, key, value) {
        apply(weakMapSet, map, [key, value]);
    }
    function mapLookup(map, key) {
        return apply(mapGet, map, [key]);
    }
    function mapStore(map, key, value) {
        apply(mapSet, map, [key, value]);
    }

    const workerStates = new WeakMapCtor();
    const parentPortStates = new WeakMapCtor();

    function dataDesc(value, enumerable) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = true;
        desc.enumerable = enumerable;
        desc.configurable = true;
        return desc;
    }

    function accessorDesc(getFn, setFn, enumerable, configurable) {
        const desc = objectCreate(null);
        if (getFn !== undefined) desc.get = getFn;
        if (setFn !== undefined) desc.set = setFn;
        desc.enumerable = enumerable;
        desc.configurable = configurable;
        return desc;
    }

    function makeBridgeError(info) {
        const errorClass = field(info, "class");
        const error = errorClass === "TypeError"
            ? new TypeErrorCtor(field(info, "message"))
            : errorClass === "RangeError"
                ? new RangeErrorCtor(field(info, "message"))
                : new ErrorCtor(field(info, "message"));
        if (field(info, "name")) {
            defineProperty(error, "name", dataDesc(field(info, "name"), false));
        }
        if (field(info, "code")) {
            defineProperty(error, "code", dataDesc(field(info, "code"), true));
        }
        return error;
    }

    function check(result) {
        const error = field(result, "error");
        if (result !== null && typeof result === "object" && error) {
            throw makeBridgeError(error);
        }
        return result;
    }

    function throwAsUncaught(error) {
        if (queueMicrotaskFn !== null) {
            queueMicrotaskFn(() => {
                throw error;
            });
            return;
        }
        apply(promiseThen, apply(promiseResolve, PromiseCtor, []), [() => {
            throw error;
        }]);
    }

    function emitSafely(target, type, ...args) {
        try {
            target.emit(type, ...args);
        } catch (error) {
            throwAsUncaught(error);
        }
    }

    function errorFromEvent(event) {
        const message = field(event, "message");
        const name = field(event, "name");
        const stack = field(event, "stack");
        const error = new ErrorCtor(typeof message === "string" ? message : "Worker error");
        if (typeof name === "string") {
            defineProperty(error, "name", dataDesc(name, false));
        }
        if (typeof stack === "string") {
            defineProperty(error, "stack", dataDesc(stack, false));
        }
        return error;
    }

    function copyEnvironment(input, explicit) {
        if (input === null || typeof input !== "object" ||
            (explicit && getPrototypeOf(input) !== null &&
                getPrototypeOf(input) !== objectProto)) {
            throw makeBridgeError({
                class: "TypeError",
                code: "ERR_INVALID_ARG_TYPE",
                message: "options.env must be a plain object",
            });
        }
        const result = objectCreate(null);
        let count = 0;
        let bytes = 0;
        const inputKeys = objectKeys(input);
        for (let keyIndex = 0; keyIndex < inputKeys.length; keyIndex += 1) {
            const key = inputKeys[keyIndex];
            const value = input[key];
            if (value === undefined) continue;
            const text = stringOf(value);
            bytes += (key.length + text.length) * 3;
            if (++count > 65536 || bytes > 64 * 1024 * 1024) {
                throw makeBridgeError({
                    class: "RangeError",
                    code: "ERR_OUT_OF_RANGE",
                    message: "Worker environment exceeds supported limits",
                });
            }
            defineProperty(result, key, dataDesc(text, true));
        }
        return result;
    }

    function onceListener(target, type, listener) {
        const wrapped = function () {
            target.removeListener(type, wrapped);
            return apply(listener, this, arguments);
        };
        return wrapped;
    }

    function validateTransferListArg(transferList) {
        if (transferList !== undefined && !arrayIsArray(transferList)) {
            throw makeBridgeError({
                class: "TypeError",
                code: "ERR_INVALID_ARG_TYPE",
                message: "The \"transferList\" argument must be an array",
            });
        }
    }

    // -------------------------------------------------------------------------
    // Worker-side parentPort
    // -------------------------------------------------------------------------

    function parentPortState(port) {
        const state = wmGet(parentPortStates, port);
        if (state === undefined) {
            throw makeBridgeError({
                class: "TypeError",
                code: "ERR_INVALID_ARG_TYPE",
                message: "Illegal invocation",
            });
        }
        return state;
    }

    function dispatchParentPortMessage(state, port, data) {
        const event = { data };
        const onmessage = state.onmessage;
        if (typeof onmessage === "function") apply(onmessage, port, [event]);
        const eventListeners = sliceCopy(mapLookup(state.eventListeners, "message") || []);
        for (let i = 0; i < eventListeners.length; i += 1) {
            apply(eventListeners[i], port, [event]);
        }
        const emitterListeners = sliceCopy(mapLookup(state.emitterListeners, "message") || []);
        for (let i = 0; i < emitterListeners.length; i += 1) {
            apply(emitterListeners[i], port, [data]);
        }
    }

    function dispatchParentPort(state, port, type, event) {
        if (type === "message") {
            dispatchParentPortMessage(state, port, event.data);
            return;
        }
        const prop = port[`on${type}`];
        if (typeof prop === "function") apply(prop, port, [event]);
        const eventListeners = sliceCopy(mapLookup(state.eventListeners, type) || []);
        for (let i = 0; i < eventListeners.length; i += 1) {
            apply(eventListeners[i], port, [event]);
        }
        const emitterListeners = sliceCopy(mapLookup(state.emitterListeners, type) || []);
        for (let i = 0; i < emitterListeners.length; i += 1) {
            apply(emitterListeners[i], port, []);
        }
    }

    function addParentPortListener(state, map, type, listener, prepend) {
        if (typeof listener !== "function") {
            throw new TypeErrorCtor("The listener argument must be a function");
        }
        const list = mapLookup(map, type) || [];
        // R4 L2 / R5: build a fresh list via `appendIndex` instead of
        // the guest-tamperable `list.push`/`list.unshift` methods or
        // an indexed assignment a polluted prototype setter can trap.
        const next = [];
        if (prepend) {
            appendIndex(next, listener);
            for (let i = 0; i < list.length; i += 1) appendIndex(next, list[i]);
        } else {
            for (let i = 0; i < list.length; i += 1) appendIndex(next, list[i]);
            appendIndex(next, listener);
        }
        mapStore(map, type, next);
        if (type === "message") startParentPortPump(state);
    }

    async function startParentPortPump(state) {
        if (state.started || state.closed) return;
        state.started = true;
        try {
            while (!state.closed) {
                let ready;
                try {
                    ready = await opParentWait();
                } catch (error) {
                    throwAsUncaught(error);
                    break;
                }
                if (!ready) break;
                for (;;) {
                    let envelope;
                    try {
                        envelope = check(opParentTryRecv());
                    } catch (error) {
                        throwAsUncaught(error);
                        state.closed = true;
                        return;
                    }
                    if (envelope === null || field(envelope, "hasMessage") !== true) break;
                    try {
                        dispatchParentPortMessage(state, state.port, field(envelope, "value"));
                    } catch (error) {
                        // A throwing listener is a worker uncaught exception,
                        // not a transport failure.
                        throwAsUncaught(error);
                    }
                    if (state.closed) break;
                }
            }
        } finally {
            state.started = false;
        }
    }

    function createParentPort() {
        const state = {
            port: null,
            eventListeners: new MapCtor(),
            emitterListeners: new MapCtor(),
            onmessage: null,
            started: false,
            closed: false,
            // NWT-12: mirror the shared MessagePort ref state.
            hasRef: true,
        };
        const port = {
            onmessage: null,
            onmessageerror: null,
            onclose: null,
            addEventListener(type, listener) {
                addParentPortListener(parentPortState(this), state.eventListeners, type, listener, false);
                return this;
            },
            removeEventListener(type, listener) {
                const list = mapLookup(state.eventListeners, type) || [];
                mapStore(state.eventListeners, type, filterNot(list, listener));
                return this;
            },
            on(type, listener) {
                addParentPortListener(parentPortState(this), state.emitterListeners, type, listener, false);
                return this;
            },
            once(type, listener) {
                addParentPortListener(
                    parentPortState(this),
                    state.emitterListeners,
                    type,
                    onceListener(port, type, listener),
                    false,
                );
                return this;
            },
            prependListener(type, listener) {
                addParentPortListener(parentPortState(this), state.emitterListeners, type, listener, true);
                return this;
            },
            off(type, listener) {
                return this.removeListener(type, listener);
            },
            removeListener(type, listener) {
                const list = mapLookup(state.emitterListeners, type) || [];
                mapStore(state.emitterListeners, type, filterNot(list, listener));
                return this;
            },
            addListener(type, listener) {
                return this.on(type, listener);
            },
            emit(type, ...args) {
                const list = mapLookup(state.emitterListeners, type);
                if (!list || list.length === 0) return false;
                const copy = sliceCopy(list);
                for (let i = 0; i < copy.length; i += 1) apply(copy[i], port, args);
                return true;
            },
            listenerCount(type) {
                return (mapLookup(state.eventListeners, type) || []).length +
                    (mapLookup(state.emitterListeners, type) || []).length;
            },
            postMessage(value, transferList) {
                parentPortState(this);
                if (state.closed) {
                    throw makeBridgeError({
                        class: "Error",
                        code: "ERR_CLOSED_MESSAGE_PORT",
                        message: "MessagePort is closed",
                    });
                }
                validateTransferListArg(transferList);
                check(opParentPost(value, transferList));
            },
            start() {
                startParentPortPump(parentPortState(this));
            },
            close() {
                parentPortState(this);
                if (state.closed) return;
                state.closed = true;
                opParentClose();
                dispatchParentPort(state, port, "close", {});
            },
            ref() {
                parentPortState(this).hasRef = true;
                return port;
            },
            unref() {
                parentPortState(this).hasRef = false;
                return port;
            },
            hasRef() {
                return parentPortState(this).hasRef !== false;
            },
        };
        state.port = port;
        wmSet(parentPortStates, port, state);
        defineProperty(
            port,
            "onmessage",
            accessorDesc(
                () => state.onmessage,
                (listener) => {
                    state.onmessage = typeof listener === "function" ? listener : null;
                    if (typeof listener === "function") startParentPortPump(state);
                },
                true,
                true,
            ),
        );
        // Keep `parentPort instanceof MessagePort` true for Node compatibility
        // without handing the in-isolate backing store to the host object.
        setPrototypeOf(port, mod.MessagePort.prototype);
        return port;
    }

    // -------------------------------------------------------------------------
    // Parent-side Worker
    // -------------------------------------------------------------------------

    function workerState(worker) {
        const state = wmGet(workerStates, worker);
        if (state === undefined) {
            throw makeBridgeError({
                class: "TypeError",
                code: "ERR_INVALID_ARG_TYPE",
                message: "Illegal invocation",
            });
        }
        return state;
    }

    function releaseWorkerRecord(threadId) {
        try {
            opRelease(threadId);
        } catch (_ignored) {
            // Release is best-effort cleanup.
        }
    }

    function startLifecyclePump(worker, state) {
        if (state.lifecyclePumping) return;
        state.lifecyclePumping = true;
        void (async () => {
            try {
                while (!state.exited) {
                    let wait;
                    try {
                        wait = opWait(state.threadId);
                    } catch (error) {
                        throwAsUncaught(error);
                        break;
                    }
                    // The ref'd hold op keeps the isolate alive; this pump must
                    // not do it on its own.
                    unrefOpPromise(wait);
                    let ready;
                    try {
                        ready = await wait;
                    } catch (error) {
                        throwAsUncaught(error);
                        break;
                    }
                    if (!ready) break;
                    for (;;) {
                        let event;
                        try {
                            event = opRecv(state.threadId);
                        } catch (error) {
                            throwAsUncaught(error);
                            return;
                        }
                        if (event === null) break;
                        const kind = field(event, "kind");
                        if (kind === "online") {
                            try {
                                if (!state.online) {
                                    state.online = true;
                                    state.resolveOnline();
                                    emitSafely(worker, "online");
                                }
                            } catch (error) {
                                throwAsUncaught(error);
                            }
                        } else if (kind === "error") {
                            try {
                                emitSafely(worker, "error", errorFromEvent(event));
                            } catch (error) {
                                throwAsUncaught(error);
                            }
                        } else if (kind === "exit") {
                            state.exited = true;
                            state.exitCode = field(event, "code");
                            state.resolveOnline();
                            try {
                                // Drain messages produced before exit while the
                                // native worker handle is still present, using
                                // captured intrinsics so poisoned JS getters or
                                // prototypes cannot abort reaping.
                                if (apply(listenerCountIntrinsic, worker, ["message"]) > 0) {
                                    for (;;) {
                                        let message;
                                        try {
                                            message = opRecvMessage(state.threadId);
                                        } catch (error) {
                                            throwAsUncaught(error);
                                            break;
                                        }
                                        if (message === null) break;
                                        if (field(message, "kind") === "message") {
                                            emitSafely(worker, "message", field(message, "value"));
                                        }
                                        await apply(promiseResolve, PromiseCtor, []);
                                    }
                                }
                            } finally {
                                releaseWorkerRecord(state.threadId);
                            }
                            // Yield one microtask so continuations waiting on
                            // `startMessagePump`'s `message` emission can
                            // attach `exit` listeners before `exit` fires.
                            await apply(promiseResolve, PromiseCtor, []);
                            emitSafely(worker, "exit", field(event, "code"));
                            return;
                        }
                        // Let promise continuations run between native events so
                        // an exit listener registered from a message handler is
                        // observable before the batch ends.
                        await apply(promiseResolve, PromiseCtor, []);
                    }
                }
            } finally {
                state.exited = true;
                releaseWorkerRecord(state.threadId);
                state.lifecyclePumping = false;
            }
        })();
    }

    function startMessagePump(worker, state) {
        if (state.messagePumping || state.exited) return;
        state.messagePumping = true;
        void (async () => {
            try {
                if (!state.online && !state.exited) await state.onlinePromise;
                while (!state.exited && apply(listenerCountIntrinsic, worker, ["message"]) > 0) {
                    let wait;
                    try {
                        wait = opWaitMessage(state.threadId);
                    } catch (error) {
                        throwAsUncaught(error);
                        return;
                    }
                    unrefOpPromise(wait);
                    let ready;
                    try {
                        ready = await wait;
                    } catch (error) {
                        throwAsUncaught(error);
                        return;
                    }
                    if (!ready) break;
                    for (;;) {
                        if (state.exited || apply(listenerCountIntrinsic, worker, ["message"]) === 0) break;
                        let event;
                        try {
                            event = opRecvMessage(state.threadId);
                        } catch (error) {
                            throwAsUncaught(error);
                            return;
                        }
                        if (event === null) break;
                        if (field(event, "kind") !== "message") {
                            try {
                                emitSafely(worker, "messageerror", errorFromEvent(event));
                            } catch (error) {
                                throwAsUncaught(error);
                            }
                            continue;
                        }
                        emitSafely(worker, "message", field(event, "value"));
                        await apply(promiseResolve, PromiseCtor, []);
                    }
                }
            } finally {
                state.messagePumping = false;
            }
        })();
    }

    function startHold(worker, state) {
        if (state.holdRunning) return;
        state.holdRunning = true;
        void (async () => {
            try {
                while (state.ref && !state.exited) {
                    let held;
                    try {
                        held = await opHold(state.threadId);
                    } catch (error) {
                        throwAsUncaught(error);
                        break;
                    }
                    if (!held) break;
                }
            } finally {
                state.holdRunning = false;
            }
        })();
        void worker;
    }

    class HostWorker extends EventEmitter {
        constructor(filename, options) {
            super();
            if (typeof filename !== "string") {
                if (
                    filename !== null
                    && typeof filename === "object"
                    && typeof filename.href === "string"
                ) {
                    filename = filename.href;
                } else {
                    throw makeBridgeError({
                        class: "TypeError",
                        code: "ERR_INVALID_ARG_TYPE",
                        message: "The \"filename\" argument must be of type string or an instance of URL",
                    });
                }
            }
            const opts = options === undefined ? {} : options;
            if (opts === null || typeof opts !== "object") {
                throw makeBridgeError({
                    class: "TypeError",
                    code: "ERR_INVALID_ARG_TYPE",
                    message: "The \"options\" argument must be of type object",
                });
            }
            const evalMode = opts.eval === true;
            const rawEnv = opts.env;
            if (rawEnv === mod.SHARE_ENV) {
                throw makeBridgeError({
                    class: "Error",
                    code: "ERR_NOT_IMPLEMENTED",
                    message: "SHARE_ENV is not supported: workers inherit a cloned environment snapshot",
                });
            }
            const rawLimits = opts.resourceLimits;
            const rawName = opts.name;
            const rawWorkerData = opts.workerData;
            const rawTransferList = opts.transferList;
            const rawArgv = opts.argv;
            const rawExecArgv = opts.execArgv;
            if (rawTransferList !== undefined && !arrayIsArray(rawTransferList)) {
                throw makeBridgeError({
                    class: "TypeError",
                    code: "ERR_INVALID_ARG_TYPE",
                    message: "The \"options.transferList\" argument must be an array",
                });
            }

            let memoryLimitBytes;
            if (rawLimits !== undefined && rawLimits !== null) {
                const limits = rawLimits;
                if (typeof limits !== "object") {
                    throw makeBridgeError({
                        class: "TypeError",
                        code: "ERR_INVALID_ARG_TYPE",
                        message: "The \"options.resourceLimits\" argument must be an object",
                    });
                }
                const limitKeys = ["codeRangeSizeMb", "stackSizeMb", "maxYoungGenerationSizeMb", "maxOldGenerationSizeMb"];
                const limitNames = objectKeys(limits);
                for (let k = 0; k < limitNames.length; k += 1) {
                    const key = limitNames[k];
                    let known = false;
                    for (let j = 0; j < limitKeys.length; j += 1) {
                        if (limitKeys[j] === key) { known = true; break; }
                    }
                    if (!known) {
                        throw makeBridgeError({
                            class: "Error",
                            code: "ERR_INVALID_ARG_VALUE",
                            message: "Unknown resourceLimits option",
                        });
                    }
                }
                for (let k = 0; k < limitKeys.length; k += 1) {
                    const key = limitKeys[k];
                    const mb = limits[key];
                    if (mb === undefined) continue;
                    const bytes = typeof mb === "number" ? mathFloor(mb * 1024 * 1024) : NaN;
                    if (typeof mb !== "number" || !numberIsFinite(mb) || mb <= 0
                        || !numberIsSafeInteger(bytes) || bytes < 1) {
                        throw makeBridgeError({
                            class: "Error",
                            code: "ERR_INVALID_ARG_VALUE",
                            message: `options.resourceLimits.${key} must be a positive, representable number of megabytes`,
                        });
                    }
                    if (key !== "maxOldGenerationSizeMb") {
                        throw makeBridgeError({
                            class: "Error",
                            code: "ERR_NOT_IMPLEMENTED",
                            message: `options.resourceLimits.${key} is not supported`,
                        });
                    }
                    memoryLimitBytes = bytes;
                }
            }

            // NWT-02: options.argv / options.execArgv are honored (bounded
            // here, re-validated in the native spawn op).
            function copyStringArrayOption(value, optionName) {
                if (value === undefined) return [];
                if (!arrayIsArray(value)) {
                    throw makeBridgeError({
                        class: "TypeError",
                        code: "ERR_INVALID_ARG_TYPE",
                        message: `The "options.${optionName}" argument must be an array`,
                    });
                }
                if (value.length > 1024) {
                    throw makeBridgeError({
                        class: "RangeError",
                        code: "ERR_OUT_OF_RANGE",
                        message: `options.${optionName} exceeds supported limits`,
                    });
                }
                const out = [];
                let bytes = 0;
                // Indexed loop + defineProperty: never consult guest
                // Array.prototype[Symbol.iterator] / push (R2 M3); the
                // length bound above already rejected oversized arrays.
                for (let i = 0; i < value.length; i += 1) {
                    const text = stringOf(value[i]);
                    bytes += text.length * 3;
                    if (bytes > 1024 * 1024) {
                        throw makeBridgeError({
                            class: "RangeError",
                            code: "ERR_OUT_OF_RANGE",
                            message: `options.${optionName} exceeds supported limits`,
                        });
                    }
                    appendIndex(out, text);
                }
                return out;
            }

            // Native `opSpawn` validates `workerData` (with single-traversal private
            // mark checks) and `transferList` atomically before spawning.
            const name = typeof rawName === "string" ? rawName : stringOf(rawName === undefined ? "" : rawName);
            // R2 M4: reject oversized names BEFORE jsonStringify below.
            if (name.length > 4096) {
                throw makeBridgeError({
                    class: "RangeError",
                    code: "ERR_OUT_OF_RANGE",
                    message: "Worker name exceeds supported limits",
                });
            }
            const spawnEnv = copyEnvironment(rawEnv === undefined ? nodeProcess.env : rawEnv, rawEnv !== undefined);
            const spawnArgv = copyStringArrayOption(rawArgv, "argv");
            const spawnExecArgv = copyStringArrayOption(rawExecArgv, "execArgv");
            // Serialize the descriptor manually from primitives:
            // JSON.stringify would invoke guest-poisoned toJSON hooks
            // on the array/object fields (NWT-02 regression guard).
            function descriptorArrayJson(items) {
                let out = "[";
                for (let i = 0; i < items.length; i += 1) {
                    if (i > 0) out += ",";
                    out += jsonStringify(items[i]);
                }
                return out + "]";
            }
            function descriptorEnvJson(env) {
                let out = "{";
                const keys = objectKeys(env);
                for (let i = 0; i < keys.length; i += 1) {
                    if (i > 0) out += ",";
                    out += jsonStringify(keys[i]) + ":" + jsonStringify(env[keys[i]]);
                }
                return out + "}";
            }
            const descriptorJson = "{"
                + "\"name\":" + jsonStringify(name)
                + ",\"memoryLimitBytes\":" + (memoryLimitBytes === undefined ? "null" : stringOf(memoryLimitBytes))
                + ",\"argv\":" + descriptorArrayJson(spawnArgv)
                + ",\"execArgv\":" + descriptorArrayJson(spawnExecArgv)
                + ",\"env\":" + descriptorEnvJson(spawnEnv)
                + "}";
            const result = check(opSpawn(
                filename,
                evalMode,
                descriptorJson,
                rawWorkerData,
                rawTransferList,
            ));

            let resolveOnline = null;
            const onlinePromise = new PromiseCtor((resolve) => {
                resolveOnline = resolve;
            });
            const id = field(result, "threadId");
            try {
                const state = {
                    threadId: id,
                    threadName: field(result, "threadName"),
                    resourceLimits: objectFreeze(field(result, "resourceLimits") || {}),
                    ref: true,
                    exited: false,
                    exitCode: 0,
                    lifecyclePumping: false,
                    messagePumping: false,
                    holdRunning: false,
                    online: false,
                    onlinePromise,
                    resolveOnline,
                    onmessage: null,
                    onmessageWrapper: null,
                };
                wmSet(workerStates, this, state);
                startLifecyclePump(this, state);
                startHold(this, state);
            } catch (error) {
                try {
                    if (!opRollback(id)) {
                        try {
                            opTerminate(id);
                        } finally {
                            releaseWorkerRecord(id);
                        }
                    }
                } catch (_rollbackErr) {
                    try {
                        opTerminate(id);
                    } finally {
                        releaseWorkerRecord(id);
                    }
                }
                throw error;
            }
        }

        on(type, listener) {
            super.on(type, listener);
            if (type === "message") startMessagePump(this, workerState(this));
            return this;
        }

        addListener(type, listener) {
            return this.on(type, listener);
        }

        prependListener(type, listener) {
            super.prependListener(type, listener);
            if (type === "message") startMessagePump(this, workerState(this));
            return this;
        }

        get onmessage() {
            return workerState(this).onmessage;
        }

        set onmessage(listener) {
            const state = workerState(this);
            if (state.onmessageWrapper !== null) {
                this.removeListener("message", state.onmessageWrapper);
                state.onmessageWrapper = null;
            }
            state.onmessage = typeof listener === "function" ? listener : null;
            if (state.onmessage !== null) {
                state.onmessageWrapper = (value) => apply(state.onmessage, this, [{ data: value }]);
                this.on("message", state.onmessageWrapper);
            }
        }

        postMessage(value, transferList) {
            const state = workerState(this);
            if (state.exited) {
                throw makeBridgeError({
                    class: "Error",
                    code: "ERR_WORKER_NOT_RUNNING",
                    message: "Worker is not running",
                });
            }
            validateTransferListArg(transferList);
            check(opPost(state.threadId, value, transferList));
        }

        terminate() {
            const state = workerState(this);
            opTerminate(state.threadId);
            if (state.exited) return apply(promiseResolve, PromiseCtor, [state.exitCode]);
            return new PromiseCtor((resolve) => {
                apply(onceIntrinsic, this, ["exit", resolve]);
            });
        }

        ref() {
            const state = workerState(this);
            if (!state.ref) {
                state.ref = true;
                opSetRef(state.threadId, true);
                startHold(this, state);
            }
            return this;
        }

        unref() {
            const state = workerState(this);
            if (state.ref) {
                state.ref = false;
                opSetRef(state.threadId, false);
            }
            return this;
        }

        hasRef() {
            return workerState(this).ref;
        }

        getHeapSnapshot() {
            return apply(promiseReject, PromiseCtor, [makeBridgeError({
                class: "Error",
                code: "ERR_NOT_IMPLEMENTED",
                message: "Worker.getHeapSnapshot is not implemented",
            })]);
        }
    }

    defineProperty(
        HostWorker.prototype,
        "threadId",
        accessorDesc(
            function getThreadId() {
                return workerState(this).threadId;
            },
            undefined,
            true,
            false,
        ),
    );
    defineProperty(
        HostWorker.prototype,
        "threadName",
        accessorDesc(
            function getThreadName() {
                return workerState(this).threadName;
            },
            undefined,
            true,
            false,
        ),
    );
    defineProperty(
        HostWorker.prototype,
        "resourceLimits",
        accessorDesc(
            function getResourceLimits() {
                return workerState(this).resourceLimits;
            },
            undefined,
            true,
            false,
        ),
    );

    if (config.isMainThread === false) {
        mod.parentPort = createParentPort();
        mod.isMainThread = false;
        mod.isInternalThread = false;
        mod.threadId = config.threadId;
        mod.threadName = config.threadName;
        mod.workerData = undefined;
        if (config.resourceLimits !== null && typeof config.resourceLimits === "object") {
            mod.resourceLimits = objectFreeze(config.resourceLimits);
        }
        // Route the synchronous drain op to the native parentPort.
        const sharedReceiveMessageOnPort = mod.receiveMessageOnPort;
        mod.receiveMessageOnPort = function receiveMessageOnPort(port) {
            const state = wmGet(parentPortStates, port);
            if (state !== undefined) {
                if (state.closed) return undefined;
                const envelope = check(opParentTryRecv());
                if (envelope === null || field(envelope, "hasMessage") !== true) return undefined;
                return { message: field(envelope, "value") };
            }
            return sharedReceiveMessageOnPort(port);
        };
    }
    if (config.isMainThread === false && typeof setReportExceptionCallback === "function") {
        // `deno_core` routes errors thrown by timers, nextTick callbacks, and
        // other event-loop tasks here. Node turns those into a Worker `error`
        // event and a non-zero exit; record the first one so the host thread can
        // report it after the worker's event loop drains.
        setReportExceptionCallback((error) => {
            let name = "Error";
            let message = "";
            let stack = "";
            try {
                if (error !== null && typeof error === "object") {
                    if (typeof error.name === "string") name = error.name;
                    if (typeof error.message === "string") message = error.message;
                    else message = stringOf(error);
                    if (typeof error.stack === "string") stack = error.stack;
                } else {
                    message = stringOf(error);
                }
            } catch (_ignored) {
                message = "worker threw an uncaught exception";
            }
            opUncaught(name, message, stack);
        });
    }
    if (config.hostEnabled === true || config.isMainThread === false) {
        const sharedMarkUncloneable = mod.markAsUncloneable;
        const sharedMarkUntransferable = mod.markAsUntransferable;
        mod.markAsUncloneable = function markAsUncloneable(value) {
            sharedMarkUncloneable(value);
            opMarkUncloneable(value);
        };
        mod.markAsUntransferable = function markAsUntransferable(value) {
            sharedMarkUntransferable(value);
            opMarkUntransferable(value);
        };
        mod.isMarkedAsUntransferable = function isMarkedAsUntransferable(value) {
            if (value === null || typeof value !== "object") return false;
            return opIsUntransferable(value) === true;
        };
        mod.setEnvironmentData = function setEnvironmentData(key, value) {
            if (value === undefined) {
                opEnvDelete(stringOf(key));
                return;
            }
            check(opEnvSet(stringOf(key), value));
        };
        mod.getEnvironmentData = function getEnvironmentData(key) {
            const result = opEnvGet(stringOf(key));
            if (result === null || result === undefined || result.found !== true) return undefined;
            return result.value;
        };
    }
    if (config.hostEnabled === true) {
        mod.Worker = HostWorker;
    }
}
