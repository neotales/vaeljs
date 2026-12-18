    // -------------------------------------------------------------------------
    // Shared MessageChannel, MessagePort, BroadcastChannel (Web & worker_threads)
    // -------------------------------------------------------------------------
    const _channels = (() => {
        const MAX_QUEUED_MESSAGES = 1024;
        const MAX_QUEUED_BYTES = 16 * 1024 * 1024;
        const MAX_BROADCAST_SUBSCRIBERS = 256;
        const MAX_BROADCAST_NAMES = 1024;
        const MAX_BROADCAST_TOTAL_CHANNELS = 4096;
        const MAX_BROADCAST_NAME_BYTES = 16 * 1024 * 1024;
        const MAX_BROADCAST_PENDING_BYTES = 16 * 1024 * 1024;
        const MAX_BROADCAST_PENDING_TASKS = 1024;
        const MIN_BROADCAST_TASK_BYTES = 16;

        const _chBp = typeof bootProtos === "object" && bootProtos !== null ? bootProtos : null;
        const reflectApplyIntrinsic = Reflect.apply;
        const weakMapGetIntrinsic = _chBp ? _chBp.weakMapGet : WeakMap.prototype.get;
        const weakMapSetIntrinsic = _chBp ? _chBp.weakMapSet : WeakMap.prototype.set;
        const weakMapHasIntrinsic = _chBp ? _chBp.weakMapHas : WeakMap.prototype.has;
        const weakMapDeleteIntrinsic = _chBp ? _chBp.weakMapDelete : WeakMap.prototype.delete;
        const weakSetAddIntrinsic = _chBp ? _chBp.weakSetAdd : WeakSet.prototype.add;
        const weakSetHasIntrinsic = _chBp ? _chBp.weakSetHas : WeakSet.prototype.has;
        const NativeMap = _chBp ? _chBp.NativeMap : Map;
        const NativeSet = _chBp ? _chBp.NativeSet : Set;
        const NativePromise = _chBp ? _chBp.NativePromise : Promise;
        const NativeWeakMap = _chBp ? _chBp.NativeWeakMap : WeakMap;
        const NativeWeakSet = _chBp ? _chBp.NativeWeakSet : WeakSet;
        const arrayCtor = _chBp ? _chBp.NativeArray : Array;
        const arrayIndexOfIntrinsic = _chBp ? _chBp.arrayIndexOfIntrinsic : fnCallBind(arrayCtor.prototype.indexOf);
        const arrayShiftIntrinsic = _chBp ? _chBp.arrayShiftIntrinsic : fnCallBind(arrayCtor.prototype.shift);
        const arraySpliceIntrinsic = _chBp ? _chBp.arraySpliceIntrinsic : fnCallBind(arrayCtor.prototype.splice);
        const mapSizeGet = _chBp
            ? _chBp.mapSizeGet
            : fnCallBind(getOwnPropertyDescriptor(NativeMap.prototype, "size").get);
        const mapGetIntrinsic = _chBp ? _chBp.mapGetIntrinsic : fnCallBind(NativeMap.prototype.get);
        const mapSetIntrinsic = _chBp ? _chBp.mapSetIntrinsic : fnCallBind(NativeMap.prototype.set);
        const mapDeleteIntrinsic = _chBp ? _chBp.mapDeleteIntrinsic : fnCallBind(NativeMap.prototype.delete);
        const setSizeGet = _chBp
            ? _chBp.setSizeGet
            : fnCallBind(getOwnPropertyDescriptor(NativeSet.prototype, "size").get);
        const setAddIntrinsic = _chBp ? _chBp.setAddIntrinsic : fnCallBind(NativeSet.prototype.add);
        const setHasIntrinsic = _chBp ? _chBp.setHasIntrinsic : fnCallBind(NativeSet.prototype.has);
        const setDeleteIntrinsic = _chBp ? _chBp.setDeleteIntrinsic : fnCallBind(NativeSet.prototype.delete);
        const setValuesIntrinsic = _chBp ? _chBp.setValuesIntrinsic : fnCallBind(NativeSet.prototype.values);
        const setIterProtoNext = _chBp
            ? _chBp.setIterProtoNext
            : fnCallBind(getPrototypeOf(new NativeSet().values()).next);
        const promiseThenIntrinsic = _chBp ? _chBp.promiseThen : NativePromise.prototype.then;
        const privateResolvedPromise = new NativePromise((resolve) => resolve(undefined));
        {
            const ctorDesc = objectCreate(null);
            ctorDesc.value = undefined;
            ctorDesc.writable = false;
            ctorDesc.enumerable = false;
            ctorDesc.configurable = false;
            objectDefineProperty(privateResolvedPromise, "constructor", ctorDesc);
        }
        function schedulePrivateMicrotask(fn) {
            const wrapped = bindAsyncContinuation(fn);
            reflectApplyIntrinsic(promiseThenIntrinsic, privateResolvedPromise, [wrapped]);
        }
        function makeCreationRun() {
            try {
                return captureCreationContextRun();
            } catch {
                // Standalone harness without the factory binding: fall back
                // to the continuation binder (never used in real factories,
                // where `captureCreationContextRunFn` is always installed).
                return bindAsyncContinuation((fn) => fn());
            }
        }

        const hostPortPost = typeof host.workerPortPost === "function" ? host.workerPortPost : null;
        const hostPortNext = typeof host.workerPortNext === "function" ? host.workerPortNext : null;
        const hostPortReceive = typeof host.workerPortReceive === "function" ? host.workerPortReceive : null;
        const hostPortClose = typeof host.workerPortClose === "function" ? host.workerPortClose : null;
        const hostPortRef = typeof host.workerPortRef === "function" ? host.workerPortRef : null;
        const hostChannelCreate = typeof host.workerChannelCreate === "function" ? host.workerChannelCreate : null;
        const workerPortBridge = (
            hostPortPost !== null
            && hostPortNext !== null
            && hostPortReceive !== null
            && hostPortClose !== null
        );

        const uncloneableValues = new NativeWeakSet();
        const untransferableValues = new NativeWeakSet();
        const portHandleStates = new NativeWeakMap();
        const detachedPortHandles = new NativeWeakSet();

        let wtTransportHooks = null;
        function setWtTransportHooks(hooks) {
            wtTransportHooks = hooks;
        }
        function requireWtTransport() {
            if (wtTransportHooks === null && typeof ensureGroup === "function") {
                ensureGroup("worker_threads");
            }
            if (wtTransportHooks === null) {
                throw makeNodeError(makeError, "ERR_INTERNAL_ASSERTION", "worker_threads transport unavailable");
            }
            return wtTransportHooks;
        }

        function arrayAppend(arr, value) {
            defineDataProp(arr, arr.length, value);
        }
        function copyArray(arr) {
            const out = [];
            for (let i = 0; i < arr.length; i += 1) {
                defineDataProp(out, i, arr[i]);
            }
            return out;
        }
        function filterArrayOut(arr, excluded) {
            const out = [];
            for (let i = 0; i < arr.length; i += 1) {
                if (arr[i] !== excluded) {
                    defineDataProp(out, out.length, arr[i]);
                }
            }
            return out;
        }
        function weakMapLookup(map, key) {
            return reflectApplyIntrinsic(weakMapGetIntrinsic, map, [key]);
        }
        function weakMapStore(map, key, value) {
            reflectApplyIntrinsic(weakMapSetIntrinsic, map, [key, value]);
        }
        function weakMapCheck(map, key) {
            return reflectApplyIntrinsic(weakMapHasIntrinsic, map, [key]);
        }
        function weakMapRemove(map, key) {
            reflectApplyIntrinsic(weakMapDeleteIntrinsic, map, [key]);
        }
        function markPortDetached(port) {
            reflectApplyIntrinsic(weakSetAddIntrinsic, detachedPortHandles, [port]);
        }
        function portHandleDetached(port) {
            return reflectApplyIntrinsic(weakSetHasIntrinsic, detachedPortHandles, [port]);
        }
        function makeDataCloneError(message) {
            const err = makeNodeError(makeError, "DataCloneError", message);
            defineDataProp(err, "name", "DataCloneError");
            return err;
        }
        function lookupPortState(port) {
            if (port === null || typeof port !== "object") return undefined;
            return weakMapLookup(portHandleStates, port);
        }
        function isMessagePortBrand(value) {
            if (value === null || typeof value !== "object") return false;
            return weakMapCheck(portHandleStates, value) || portHandleDetached(value);
        }

        function makePortState(isHost, hostId, peer) {
            const state = objectCreate(null);
            state.host = isHost;
            state.hostId = hostId;
            state.peer = peer;
            state.queue = [];
            state.queueBytes = 0;
            state.nextSeq = 0;
            state.drainScheduled = false;
            state.closed = false;
            state.started = false;
            state.pumping = false;
            state.owner = null;
            state.hasRef = true;
            state.listeners = new NativeMap();
            state.emitterListeners = new NativeMap();
            state.onmessageFn = null;
            state.messageerrorFn = null;
            state.closeFn = null;
            // Receiver-side async context captured at port creation
            // (NASYNC-03, SEC-H4): deliveries run in the creator's context,
            // never the poster's, matching Node's resource model. The
            // factory-private capturer always records the current head
            // (including `null` before any ALS exists) and always restores
            // it, so a sender inside `als.run(...)` cannot leak its store
            // into a port created before ALS activation.
            state.creationRun = makeCreationRun();
            return state;
        }
        function makeHostPortState(hostId) {
            return makePortState(true, hostId, null);
        }
        function makeLocalPortState(peer) {
            return makePortState(false, 0, peer || null);
        }
        function portStateOf(port) {
            const state = lookupPortState(port);
            if (state === undefined) {
                if (portHandleDetached(port)) {
                    throw makeDataCloneError("MessagePort is detached");
                }
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "Illegal invocation: object is not a MessagePort",
                );
            }
            return state;
        }
        function portHasMessageListener(state) {
            if (typeof state.onmessageFn === "function") return true;
            const eventListeners = mapGetIntrinsic(state.listeners, "message");
            if (eventListeners && eventListeners.length > 0) return true;
            const emitterListeners = mapGetIntrinsic(state.emitterListeners, "message");
            return !!(emitterListeners && emitterListeners.length > 0);
        }
        // Mirrors the JS `hasRef` flag into the native port so a listening,
        // ref'd port keeps the owning HostReactor alive even when the worker that
        // spawned it was unref'd.
        function syncHostPortRef(state) {
            if (state.host !== true || !hostPortRef) return;
            hostPortRef(state.hostId, state.hasRef !== false && portHasMessageListener(state));
        }

        function workerQueuePush(state, data, measureWorkerValue) {
            const bytes = measureWorkerValue(data, new NativeWeakSet());
            if (state.queue.length >= MAX_QUEUED_MESSAGES) {
                throw makeNodeError(makeError, "ERR_WORKER_MESSAGE_QUEUE_FULL", "MessagePort queue is full");
            }
            if (state.queueBytes + bytes > MAX_QUEUED_BYTES) {
                throw makeNodeError(makeError, "ERR_WORKER_MESSAGE_QUEUE_FULL", "MessagePort queue byte limit exceeded");
            }
            state.queueBytes += bytes;
            const entry = objectCreate(null);
            state.nextSeq = (state.nextSeq || 0) + 1;
            entry.seq = state.nextSeq;
            entry.data = data;
            entry.bytes = bytes;
            entry.delivered = false;
            arrayAppend(state.queue, entry);
            return entry;
        }
        function workerQueueShift(state) {
            const entry = arrayShiftIntrinsic(state.queue);
            if (entry === undefined) return undefined;
            const payload = entry.data;
            if (!entry.delivered) {
                entry.delivered = true;
                entry.data = null;
                state.queueBytes -= entry.bytes;
            }
            return payload;
        }
        function consumeLocalPortEntry(state, entry) {
            if (entry.delivered) return undefined;
            entry.delivered = true;
            if (state.queue[0] === entry) {
                arrayShiftIntrinsic(state.queue);
            } else {
                const idx = arrayIndexOfIntrinsic(state.queue, entry);
                if (idx !== -1) arraySpliceIntrinsic(state.queue, idx, 1);
            }
            state.queueBytes -= entry.bytes;
            const payload = entry.data;
            entry.data = null;
            return payload;
        }
        function scheduleLocalPortDrain(state) {
            if (state.drainScheduled || state.closed || !state.started || state.queue.length === 0) return;
            state.drainScheduled = true;
            try {
                // Do not bind the batch to its first sender; entries carry
                // their own bounded, enqueue-time continuation instead.
                reflectApplyIntrinsic(promiseThenIntrinsic, privateResolvedPromise, [() => {
                    try {
                        if (state.queue.length === 0) return;
                        // Synchronous receives may remove the original tail.
                        // Only deliver entries enqueued before this job began.
                        const batchMaxSeq = state.queue[state.queue.length - 1].seq;
                        while (!state.closed && state.started && state.queue.length > 0 && state.queue[0].seq <= batchMaxSeq) {
                            const entry = state.queue[0];
                            const payload = workerQueueShift(state);
                            entry.runInContext(() => {
                                if (state.owner) dispatchPortEvent(state.owner, "message", workerMessageEvent(payload));
                            });
                        }
                    } finally {
                        state.drainScheduled = false;
                        // Yield reentrant posts and do not strand a throwing
                        // listener's remaining queue. Each entry owns its context.
                        scheduleLocalPortDrain(state);
                    }
                }]);
            } catch (err) {
                state.drainScheduled = false;
                throw err;
            }
        }
        function workerMessageEvent(data) {
            return { data, ports: [] };
        }
        function dispatchPortEvent(port, type, event) {
            const state = portStateOf(port);
            if (type === "message" && typeof state.onmessageFn === "function") {
                reflectApplyIntrinsic(state.onmessageFn, port, [event]);
            } else if (type !== "message") {
                const prop = type === "messageerror" ? state.messageerrorFn : state.closeFn;
                if (typeof prop === "function") reflectApplyIntrinsic(prop, port, [event]);
            }
            const rawListeners = mapGetIntrinsic(state.listeners, type);
            if (rawListeners && rawListeners.length > 0) {
                const listenersCopy = copyArray(rawListeners);
                for (let i = 0; i < listenersCopy.length; i += 1) {
                    reflectApplyIntrinsic(listenersCopy[i], port, [event]);
                }
            }
            const emitterListeners = mapGetIntrinsic(state.emitterListeners, type);
            if (emitterListeners && emitterListeners.length > 0) {
                let args;
                if (type === "message") args = [ownOpt(event, "data")];
                else if (type === "messageerror") {
                    const errVal = ownOpt(event, "error");
                    args = [errVal !== undefined ? errVal : event];
                }
                else args = [];
                const copy = copyArray(emitterListeners);
                for (let i = 0; i < copy.length; i += 1) {
                    reflectApplyIntrinsic(copy[i], port, args);
                }
            }
        }
        function startHostPortPump(port, state) {
            if (state.host !== true || state.pumping || state.closed) return;
            const transport = requireWtTransport();
            state.pumping = true;
            syncHostPortRef(state);
            const pump = async () => {
                for (;;) {
                    let delivery;
                    try {
                        delivery = await hostPortNext(state.hostId);
                    } catch (err) {
                        state.pumping = false;
                        state.started = false;
                        if (!state.closed) {
                            state.closed = true;
                            state.creationRun(() => dispatchPortEvent(port, "messageerror", { data: err, error: err }));
                        }
                        return;
                    }
                    if (delivery === null || delivery === undefined) {
                        state.pumping = false;
                        state.started = false;
                        if (!state.closed) {
                            state.closed = true;
                            state.creationRun(() => dispatchPortEvent(port, "close", {}));
                        }
                        return;
                    }
                    let data;
                    try {
                        data = transport.decodeWorkerMessage(delivery);
                    } catch (err) {
                        state.creationRun(() => dispatchPortEvent(port, "messageerror", { data: err, error: err }));
                        continue;
                    }
                    state.creationRun(() => dispatchPortEvent(port, "message", workerMessageEvent(data)));
                }
            };
            const pumpPromise = pump();
            const ctorDesc = objectCreate(null);
            ctorDesc.value = undefined;
            ctorDesc.writable = false;
            ctorDesc.enumerable = false;
            ctorDesc.configurable = false;
            objectDefineProperty(pumpPromise, "constructor", ctorDesc);
            reflectApplyIntrinsic(promiseThenIntrinsic, pumpPromise, [undefined, (error) => {
                state.pumping = false;
                state.started = false;
                schedulePrivateMicrotask(() => { throw error; });
            }]);
        }

        const portConstructionToken = Symbol("MessagePort construction");
        class MessagePort {
            constructor(token, state) {
                if (token !== portConstructionToken) throw new makeTypeError("Illegal constructor");
                weakMapStore(portHandleStates, this, state);
            }
            get onmessage() {
                return portStateOf(this).onmessageFn;
            }
            set onmessage(listener) {
                const state = portStateOf(this);
                state.onmessageFn = typeof listener === "function" ? listener : null;
                if (typeof listener === "function") this.start();
                else syncHostPortRef(state);
            }
            get onmessageerror() {
                return portStateOf(this).messageerrorFn;
            }
            set onmessageerror(listener) {
                portStateOf(this).messageerrorFn = typeof listener === "function" ? listener : null;
            }
            get onclose() {
                return portStateOf(this).closeFn;
            }
            set onclose(listener) {
                portStateOf(this).closeFn = typeof listener === "function" ? listener : null;
            }
            addEventListener(type, listener) {
                const state = portStateOf(this);
                const list = mapGetIntrinsic(state.listeners, type) || [];
                arrayAppend(list, listener);
                mapSetIntrinsic(state.listeners, type, list);
                if (type === "message") this.start();
                else syncHostPortRef(state);
            }
            removeEventListener(type, listener) {
                const state = portStateOf(this);
                const list = mapGetIntrinsic(state.listeners, type) || [];
                mapSetIntrinsic(state.listeners, type, filterArrayOut(list, listener));
                if (type === "message") syncHostPortRef(state);
            }
            on(type, listener) {
                if (typeof listener !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"listener\" argument must be of type function");
                }
                const state = portStateOf(this);
                const list = mapGetIntrinsic(state.emitterListeners, type) || [];
                arrayAppend(list, listener);
                mapSetIntrinsic(state.emitterListeners, type, list);
                if (type === "message") this.start();
                else syncHostPortRef(state);
                return this;
            }
            addListener(type, listener) {
                return this.on(type, listener);
            }
            once(type, listener) {
                if (typeof listener !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"listener\" argument must be of type function");
                }
                let fired = false;
                const wrapper = (...args) => {
                    if (fired) return undefined;
                    fired = true;
                    this.removeListener(type, wrapper);
                    return reflectApplyIntrinsic(listener, this, args);
                };
                return this.on(type, wrapper);
            }
            removeListener(type, listener) {
                const state = portStateOf(this);
                const list = mapGetIntrinsic(state.emitterListeners, type) || [];
                mapSetIntrinsic(state.emitterListeners, type, filterArrayOut(list, listener));
                if (type === "message") syncHostPortRef(state);
                return this;
            }
            off(type, listener) {
                return this.removeListener(type, listener);
            }
            emit(type, ...args) {
                const state = portStateOf(this);
                const list = mapGetIntrinsic(state.emitterListeners, type);
                if (!list || list.length === 0) return false;
                const copy = copyArray(list);
                for (let i = 0; i < copy.length; i += 1) {
                    reflectApplyIntrinsic(copy[i], this, args);
                }
                return true;
            }
            postMessage(value, transferList) {
                const state = portStateOf(this);
                if (state.closed) {
                    throw makeNodeError(makeError, "ERR_CLOSED_MESSAGE_PORT", "MessagePort is closed");
                }
                const transport = requireWtTransport();
                if (state.host === true) {
                    const prepared = transport.encodeWorkerMessage(value, transferList);
                    hostPortPost(state.hostId, prepared.json, prepared.transferIds);
                    prepared.detach();
                    return;
                }
                if (!state.peer || state.peer.closed) {
                    throw makeNodeError(makeError, "ERR_CLOSED_MESSAGE_PORT", "MessagePort is closed");
                }
                const prepared = transport.prepareWorkerValue(value, transferList);
                const target = state.peer;
                const entry = workerQueuePush(target, prepared.cloned, transport.measureWorkerValue);
                // Deliver in the receiving port's creation context, not the
                // sender's (NASYNC-03).
                entry.runInContext = target.creationRun;
                if (target.started) {
                    try {
                        scheduleLocalPortDrain(target);
                    } catch (err) {
                        consumeLocalPortEntry(target, entry);
                        throw err;
                    }
                }
                prepared.detach();
            }
            start() {
                const state = portStateOf(this);
                if (state.started) {
                    syncHostPortRef(state);
                    return;
                }
                state.started = true;
                state.owner = this;
                if (state.host === true) {
                    startHostPortPump(this, state);
                    return;
                }
                scheduleLocalPortDrain(state);
            }
            close() {
                const state = portStateOf(this);
                if (state.closed) return;
                state.closed = true;
                state.queue.length = 0;
                state.queueBytes = 0;
                if (state.host === true && hostPortClose) {
                    try {
                        hostPortClose(state.hostId);
                    } catch (_err) {
                        // Closing is idempotent; a host-side close must not throw.
                    }
                }
                dispatchPortEvent(this, "close", {});
            }
            ref() {
                const state = portStateOf(this);
                state.hasRef = true;
                syncHostPortRef(state);
                return this;
            }
            unref() {
                const state = portStateOf(this);
                state.hasRef = false;
                syncHostPortRef(state);
                return this;
            }
            hasRef() {
                return portStateOf(this).hasRef !== false;
            }
            [Symbol.for("nodejs.util.inspect.custom")]() { return this; }
        }

        class MessageChannel {
            constructor() {
                if (workerPortBridge && hostChannelCreate) {
                    const pair = hostChannelCreate();
                    const first = arrayIsArray(pair) ? ownOpt(pair, 0) : (pair && ownOpt(pair, "port1"));
                    const second = arrayIsArray(pair) ? ownOpt(pair, 1) : (pair && ownOpt(pair, "port2"));
                    if (numberIsInteger(first) && numberIsInteger(second)) {
                        this.port1 = new MessagePort(portConstructionToken, makeHostPortState(first));
                        this.port2 = new MessagePort(portConstructionToken, makeHostPortState(second));
                        return;
                    }
                }
                const first = makeLocalPortState(null);
                const second = makeLocalPortState(first);
                first.peer = second;
                this.port1 = new MessagePort(portConstructionToken, first);
                this.port2 = new MessagePort(portConstructionToken, second);
                first.owner = this.port1;
                second.owner = this.port2;
            }
        }

        const broadcastChannels = new NativeMap();
        const broadcastStates = new NativeWeakMap();
        let broadcastPendingBytes = 0;
        let broadcastPendingTasks = 0;
        let broadcastTotalChannels = 0;
        let broadcastNameBytes = 0;

        function releaseBroadcastBytes(task) {
            if (task.bytesReleased) return;
            task.bytesReleased = true;
            task.data = null;
            broadcastPendingBytes -= task.bytes;
        }
        function retireBroadcastTask(task) {
            if (task.taskRetired) return;
            task.taskRetired = true;
            broadcastPendingTasks -= 1;
        }

        function broadcastStateOf(channel) {
            const state = weakMapLookup(broadcastStates, channel);
            if (state === undefined) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "Illegal invocation: object is not a BroadcastChannel",
                );
            }
            return state;
        }

        class BroadcastChannel {
            constructor(name) {
                if (typeof name !== "string") throw new makeTypeError("BroadcastChannel name must be a string");
                if (broadcastTotalChannels >= MAX_BROADCAST_TOTAL_CHANNELS) {
                    throw makeNodeError(
                        makeError,
                        "ERR_WORKER_MESSAGE_QUEUE_FULL",
                        "BroadcastChannel open channel limit exceeded",
                    );
                }
                let group = mapGetIntrinsic(broadcastChannels, name);
                let listeners = group ? group.members : undefined;
                const nameBytes = name.length * 2;
                if (listeners) {
                    if (setSizeGet(listeners) >= MAX_BROADCAST_SUBSCRIBERS) {
                        throw makeNodeError(
                            makeError,
                            "ERR_WORKER_MESSAGE_QUEUE_FULL",
                            "BroadcastChannel subscriber limit exceeded",
                        );
                    }
                } else {
                    if (mapSizeGet(broadcastChannels) >= MAX_BROADCAST_NAMES) {
                        throw makeNodeError(
                            makeError,
                            "ERR_WORKER_MESSAGE_QUEUE_FULL",
                            "BroadcastChannel name limit exceeded",
                        );
                    }
                    if (
                        nameBytes > MAX_BROADCAST_NAME_BYTES
                        || broadcastNameBytes + nameBytes > MAX_BROADCAST_NAME_BYTES
                    ) {
                        throw makeNodeError(
                            makeError,
                            "ERR_WORKER_MESSAGE_QUEUE_FULL",
                            "BroadcastChannel name byte limit exceeded",
                        );
                    }
                }
                if (group) name = group.canonicalName;
                defineDataProp(this, "name", name);
                defineDataProp(this, "onmessage", null);
                defineDataProp(this, "onmessageerror", null);
                const state = objectCreate(null);
                state.name = name;
                state.nameBytes = nameBytes;
                state.closed = false;
                state.listeners = [];
                state.pendingTasks = new NativeSet();
                // Creation-time receiver context (NASYNC-03, SEC-H4).
                state.creationRun = makeCreationRun();
                weakMapStore(broadcastStates, this, state);
                if (!listeners) {
                    listeners = new NativeSet();
                    group = objectCreate(null);
                    group.canonicalName = name;
                    group.members = listeners;
                    mapSetIntrinsic(broadcastChannels, name, group);
                    broadcastNameBytes += nameBytes;
                }
                setAddIntrinsic(listeners, this);
                broadcastTotalChannels += 1;
            }
            postMessage(value) {
                const state = broadcastStateOf(this);
                if (state.closed) throw makeNodeError(makeError, "ERR_CLOSED_MESSAGE_PORT", "BroadcastChannel is closed");
                const transport = requireWtTransport();
                const data = transport.cloneWorkerValue(value);
                const rawBytes = transport.measureWorkerValue(data, new NativeWeakSet());
                const taskBytes = rawBytes > MIN_BROADCAST_TASK_BYTES ? rawBytes : MIN_BROADCAST_TASK_BYTES;
                const group = mapGetIntrinsic(broadcastChannels, state.name);
                if (!group) return;
                const targets = [];
                const iter = setValuesIntrinsic(group.members);
                for (;;) {
                    const step = setIterProtoNext(iter);
                    if (step.done) break;
                    const target = step.value;
                    if (target !== this) {
                        const targetState = weakMapLookup(broadcastStates, target);
                        if (targetState && !targetState.closed) {
                            arrayAppend(targets, { target, targetState });
                        }
                    }
                }
                if (targets.length === 0) return;
                const neededTasks = targets.length;
                const neededBytes = neededTasks * taskBytes;
                if (
                    broadcastPendingTasks + neededTasks > MAX_BROADCAST_PENDING_TASKS
                    || broadcastPendingBytes + neededBytes > MAX_BROADCAST_PENDING_BYTES
                ) {
                    throw makeNodeError(
                        makeError,
                        "ERR_WORKER_MESSAGE_QUEUE_FULL",
                        "BroadcastChannel pending message limit exceeded",
                    );
                }
                broadcastPendingTasks += neededTasks;
                broadcastPendingBytes += neededBytes;
                const tasks = new arrayCtor(targets.length);
                try {
                    for (let i = 0; i < targets.length; i += 1) {
                        // Snapshot the sender once, then give each channel its own
                        // graph so one recipient cannot mutate another's message.
                        const task = objectCreate(null);
                        task.data = transport.cloneWorkerValue(data);
                        task.bytes = taskBytes;
                        task.bytesReleased = false;
                        task.taskRetired = false;
                        defineDataProp(tasks, i, task);
                    }
                } catch (err) {
                    broadcastPendingTasks -= neededTasks;
                    broadcastPendingBytes -= neededBytes;
                    throw err;
                }
                for (let i = 0; i < targets.length; i += 1) {
                    const { target, targetState } = targets[i];
                    const task = tasks[i];
                    defineDataProp(tasks, i, null);
                    setAddIntrinsic(targetState.pendingTasks, task);
                    try {
                        // Deliver in the receiving channel's creation
                        // context, not the publisher's (NASYNC-03).
                        reflectApplyIntrinsic(promiseThenIntrinsic, privateResolvedPromise, [() => {
                            targetState.creationRun(() => {
                                retireBroadcastTask(task);
                                if (task.bytesReleased) return;
                                const payload = task.data;
                                releaseBroadcastBytes(task);
                                setDeleteIntrinsic(targetState.pendingTasks, task);
                                if (targetState.closed) return;
                                const event = workerMessageEvent(payload);
                                try {
                                    if (typeof target.onmessage === "function") target.onmessage(event);
                                } finally {
                                    const copy = copyArray(targetState.listeners);
                                    for (let j = 0; j < copy.length; j += 1) {
                                        reflectApplyIntrinsic(copy[j], target, [event]);
                                    }
                                }
                            });
                        }]);
                    } catch (err) {
                        setDeleteIntrinsic(targetState.pendingTasks, task);
                        releaseBroadcastBytes(task);
                        retireBroadcastTask(task);
                        for (let rem = i + 1; rem < targets.length; rem += 1) {
                            const remTask = tasks[rem];
                            defineDataProp(tasks, rem, null);
                            releaseBroadcastBytes(remTask);
                            retireBroadcastTask(remTask);
                        }
                        throw err;
                    }
                }
            }
            addEventListener(type, listener) {
                const state = broadcastStateOf(this);
                if (type === "message") arrayAppend(state.listeners, listener);
            }
            removeEventListener(type, listener) {
                const state = broadcastStateOf(this);
                if (type === "message") {
                    state.listeners = filterArrayOut(state.listeners, listener);
                }
            }
            close() {
                const state = broadcastStateOf(this);
                if (state.closed) return;
                state.closed = true;
                const iter = setValuesIntrinsic(state.pendingTasks);
                for (;;) {
                    const step = setIterProtoNext(iter);
                    if (step.done) break;
                    releaseBroadcastBytes(step.value);
                }
                state.pendingTasks = new NativeSet();
                state.listeners = [];
                const group = mapGetIntrinsic(broadcastChannels, state.name);
                if (group && setHasIntrinsic(group.members, this)) {
                    setDeleteIntrinsic(group.members, this);
                    broadcastTotalChannels -= 1;
                    if (setSizeGet(group.members) === 0) {
                        mapDeleteIntrinsic(broadcastChannels, state.name);
                        broadcastNameBytes -= state.nameBytes;
                    }
                }
            }
            ref() {
                broadcastStateOf(this);
                return this;
            }
            unref() {
                broadcastStateOf(this);
                return this;
            }
        }

        return objectFreeze({
            __proto__: null,
            MessagePort,
            MessageChannel,
            BroadcastChannel,
            portConstructionToken,
            workerPortBridge,
            hostPortClose,
            hostPortReceive,
            uncloneableValues,
            untransferableValues,
            portHandleStates,
            detachedPortHandles,
            weakMapLookup,
            weakMapStore,
            weakMapCheck,
            weakMapRemove,
            markPortDetached,
            portHandleDetached,
            makeDataCloneError,
            lookupPortState,
            isMessagePortBrand,
            makeHostPortState,
            makeLocalPortState,
            portStateOf,
            workerQueueShift,
            schedulePrivateMicrotask,
            setWtTransportHooks,
        });
    })();
