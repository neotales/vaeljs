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
        // R4 L1: boot-captured well-known symbol + own-check so a
        // later `Symbol.species` replacement or `Object.prototype`
        // pollution cannot forge a pristine species descriptor.
        const symbolSpecies = Symbol.species;
        const objectGetOwnPropertyDescriptor = getOwnPropertyDescriptor;
        // Captured here (not via the factory `hasOwn` binding) so the
        // standalone harness, which supplies no `hasOwn`, also works.
        const objectHasOwn = typeof Object.hasOwn === "function"
            ? Object.hasOwn
            : fnCallBind(Object.prototype.hasOwnProperty);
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
        // NWT-14: cross-isolate BroadcastChannel routing. "wire" mode
        // (Lite) posts an encoded wire string and receives delivery
        // objects; "value" mode (V8) posts live JS values to the native
        // bridge and receives rendered values.
        const hostBroadcastSubscribe = typeof host.workerBroadcastSubscribe === "function" ? host.workerBroadcastSubscribe : null;
        const hostBroadcastHasRemote = typeof host.workerBroadcastHasRemote === "function" ? host.workerBroadcastHasRemote : null;
        const hostBroadcastPost = typeof host.workerBroadcastPost === "function" ? host.workerBroadcastPost : null;
        const hostBroadcastNext = typeof host.workerBroadcastNext === "function" ? host.workerBroadcastNext : null;
        const hostBroadcastReceive = typeof host.workerBroadcastReceive === "function" ? host.workerBroadcastReceive : null;
        const hostBroadcastClose = typeof host.workerBroadcastClose === "function" ? host.workerBroadcastClose : null;
        const hostBroadcastMode = typeof host.workerBroadcastMode === "string" ? host.workerBroadcastMode : null;
        const hostBroadcastAvailable = hostBroadcastSubscribe !== null
            && hostBroadcastPost !== null
            && hostBroadcastNext !== null
            && hostBroadcastClose !== null
            && (hostBroadcastMode === "wire" || hostBroadcastReceive !== null);
        const hostUnrefOpPromise = typeof host.unrefOpPromise === "function" ? host.unrefOpPromise : null;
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

        // NWT-14 helpers: surface a native bridge error object as a
        // coded Node error in this isolate.
        function throwBroadcastHostError(info) {
            const errClass = ownOpt(info, "class");
            const ctor = errClass === "TypeError" ? makeTypeError
                : errClass === "RangeError" ? makeRangeError
                : makeError;
            const code = ownOpt(info, "code");
            const message = ownOpt(info, "message");
            throw makeNodeError(
                ctor,
                typeof code === "string" ? code : "ERR_WORKER_INIT_FAILED",
                typeof message === "string" ? message : "BroadcastChannel host operation failed",
            );
        }

        // R2 M1: same-isolate broadcast filtering is native
        // (`owner != sender_owner` in the group/virtual table), so no
        // in-band origin envelope or Date/Math.random isolate tag is
        // needed (or forgeable by guest payloads) any more.

        // Captured timer intrinsics for the broadcast poll pump. Polling
        // with sync receives avoids promise machinery entirely, so
        // dispatch survives guest poisoning of Promise globals and
        // async-op species reads (NWT-14, existing poison tests).
        // R3 M2: schedule/cancel/ref/unref go through the host timer
        // bridge (`host.timerSchedule`/`timerCancel`/`timerRef`/
        // `timerUnref`, present on both engines) so `bc.unref()` truly
        // releases the event loop (a bare `setTimeout` handle's
        // `.unref()` only existed on some engines) while delivery
        // continues whenever other ref'd work keeps the isolate alive.
        // The bare `setTimeout` capture remains only as a fallback for
        // timer-less embedders without the host bridge.
        const hostTimerSchedule = typeof host.timerSchedule === "function" ? host.timerSchedule : null;
        const hostTimerCancel = typeof host.timerCancel === "function" ? host.timerCancel : null;
        const hostTimerRef = typeof host.timerRef === "function" ? host.timerRef : null;
        const hostTimerUnref = typeof host.timerUnref === "function" ? host.timerUnref : null;
        const broadcastPollTimer = typeof setTimeout === "function" ? setTimeout : null;
        const broadcastClearTimer = typeof clearTimeout === "function" ? clearTimeout : null;
        // R3 M2/NWT-14: the V8 host-timer wait is an async op whose
        // deno_core promise infra reads `Promise[Symbol.species]`.
        // Dispatch must survive poisoned Promise globals without ever
        // invoking the poisoned getter, so compare the species
        // descriptor against the boot-captured getter identity
        // (descriptor reads never invoke it) and fall back to the
        // captured web timer for that cycle only while tampered.
        const bootPromiseSpeciesGet = (() => {
            try {
                const desc = objectGetOwnPropertyDescriptor(NativePromise, symbolSpecies);
                const getter = desc ? ownOpt(desc, "get") : undefined;
                return typeof getter === "function" ? getter : null;
            } catch (_err) { return null; }
        })();
        function promiseSpeciesTampered() {
            if (bootPromiseSpeciesGet === null) return false;
            try {
                const desc = objectGetOwnPropertyDescriptor(NativePromise, symbolSpecies);
                // R4 L1: `ownOpt` reads the descriptor's OWN `get`
                // (never `desc.get`, which `Object.prototype.get`
                // pollution could forge), and a data descriptor
                // (`value` present) is always tampering.
                return !desc || objectHasOwn(desc, "value") || ownOpt(desc, "get") !== bootPromiseSpeciesGet;
            } catch (_err) { return true; }
        }

        function broadcastSchedulePoll(fn, state) {
            if (hostTimerSchedule !== null && !promiseSpeciesTampered()) {
                state.pollTimerFromHost = true;
                return hostTimerSchedule(16, false, fn);
            }
            state.pollTimerFromHost = false;
            if (broadcastPollTimer !== null) return broadcastPollTimer(fn, 16);
            return null;
        }

        function stopBroadcastPoll(state) {
            if (state.pollTimerId !== null && state.pollTimerId !== undefined) {
                try {
                    if (state.pollTimerFromHost && hostTimerCancel !== null) hostTimerCancel(state.pollTimerId);
                    else if (broadcastClearTimer !== null) broadcastClearTimer(state.pollTimerId);
                    else if (hostTimerCancel !== null && typeof state.pollTimerId === "number") hostTimerCancel(state.pollTimerId);
                } catch (_err) {}
            }
            state.pollTimerId = null;
            state.pollTimerFromHost = false;
            state.hostPumping = false;
        }

        // R2 M2: the host pump runs only while a message listener is
        // attached; an open channel with zero listeners must not spin a
        // 16 ms ref'd poll loop.
        function broadcastHasListener(state) {
            if (typeof state.onmessageFn === "function") return true;
            return state.listeners !== undefined && state.listeners.length > 0;
        }
        function maybeStartBroadcastPump(channel, state) {
            if (state.closed || !broadcastHasListener(state)) return;
            if (typeof state.hostSubId === "number") {
                startBroadcastPump(channel, state);
            }
        }
        function maybeStopBroadcastPump(state) {
            if (!broadcastHasListener(state)) {
                stopBroadcastPoll(state);
            }
        }
        function unrefTimerHandle(handle, state) {
            if (handle === null || handle === undefined) return;
            try {
                if (state && state.pollTimerFromHost && hostTimerUnref !== null) hostTimerUnref(handle);
                else if (hostTimerUnref !== null && typeof handle === "number" && (!state || state.pollTimerFromHost)) hostTimerUnref(handle);
                else if (typeof handle === "object" && typeof handle.unref === "function") handle.unref();
            } catch (_err) {}
        }
        function refTimerHandle(handle, state) {
            if (handle === null || handle === undefined) return;
            try {
                if (state && state.pollTimerFromHost && hostTimerRef !== null) hostTimerRef(handle);
                else if (hostTimerRef !== null && typeof handle === "number" && (!state || state.pollTimerFromHost)) hostTimerRef(handle);
                else if (typeof handle === "object" && typeof handle.ref === "function") handle.ref();
            } catch (_err) {}
        }

        function startBroadcastPump(channel, state) {
            if (state.hostSubId === null || state.hostSubId === undefined || state.hostPumping || state.closed) return;
            state.hostPumping = true;
            const transport = requireWtTransport();
            function handleData(data) {
                const payload = data;
                state.creationRun(() => {
                    if (state.closed) return;
                    const event = workerMessageEvent(payload);
                    try {
                        if (typeof channel.onmessage === "function") channel.onmessage(event);
                    } finally {
                        const copy = copyArray(state.listeners);
                        for (let j = 0; j < copy.length; j += 1) {
                            reflectApplyIntrinsic(copy[j], channel, [event]);
                        }
                    }
                });
            }
            function receiveOne() {
                if (hostBroadcastMode === "wire") {
                    const delivery = hostBroadcastReceive(state.hostSubId);
                    if (delivery === null || delivery === undefined) return false;
                    let data;
                    try {
                        data = transport.decodeWorkerMessage(delivery);
                    } catch (_err) {
                        return true;
                    }
                    handleData(data);
                    return true;
                }
                const envelope = hostBroadcastReceive(state.hostSubId);
                if (envelope === null || envelope === undefined || ownOpt(envelope, "found") !== true) return false;
                handleData(ownOpt(envelope, "value"));
                return true;
            }
            // Polling (sync receives only) on both bridges when a timer
            // intrinsic exists: it is listener-gated (R2 M2) so it can
            // be started and stopped precisely with listener attach /
            // detach, and unref() only unrefs the timer handle without
            // stopping delivery while other work keeps the isolate up.
            if ((hostTimerSchedule !== null || broadcastPollTimer !== null) && hostBroadcastReceive !== null) {
                const poll = () => {
                    if (state.closed || !broadcastHasListener(state)) {
                        stopBroadcastPoll(state);
                        return;
                    }
                    try {
                        while (receiveOne()) {
                            if (state.closed || !broadcastHasListener(state)) break;
                        }
                    } catch (_err) {
                        // A sync receive failure (e.g. subscription
                        // closed underneath us) stops the pump.
                        if (state.closed) {
                            stopBroadcastPoll(state);
                            return;
                        }
                    }
                    if (!state.closed && broadcastHasListener(state)) {
                        state.pollTimerId = broadcastSchedulePoll(poll, state);
                        if (state.hasRef === false) unrefTimerHandle(state.pollTimerId, state);
                    } else {
                        stopBroadcastPoll(state);
                    }
                };
                poll();
                return;
            }
            // Fallback: async next-chain with the captured then
            // intrinsic (used only when no timer intrinsic exists).
            function scheduleNext() {
                if (state.closed || !broadcastHasListener(state)) {
                    state.hostPumping = false;
                    return;
                }
                let nextPromise;
                try {
                    nextPromise = hostBroadcastNext(state.hostSubId);
                } catch (_err) {
                    state.hostPumping = false;
                    return;
                }
                if (hostUnrefOpPromise !== null) {
                    try { hostUnrefOpPromise(nextPromise); } catch (_err) {}
                }
                const onDelivery = (delivery) => {
                    if (state.closed || !broadcastHasListener(state)) {
                        state.hostPumping = false;
                        return;
                    }
                    if (hostBroadcastMode === "wire") {
                        if (delivery === null || delivery === undefined) {
                            state.hostPumping = false;
                            return;
                        }
                        try {
                            handleData(transport.decodeWorkerMessage(delivery));
                        } catch (_err) {}
                    } else if (delivery === true) {
                        try {
                            receiveOne();
                        } catch (_err) {}
                    } else {
                        state.hostPumping = false;
                        return;
                    }
                    scheduleNext();
                };
                const isPromise = nextPromise !== null
                    && (typeof nextPromise === "object" || typeof nextPromise === "function")
                    && typeof nextPromise.then === "function";
                if (!isPromise) {
                    onDelivery(nextPromise);
                    return;
                }
                reflectApplyIntrinsic(promiseThenIntrinsic, nextPromise, [
                    onDelivery,
                    (_err) => {
                        state.hostPumping = false;
                    },
                ]);
            }
            scheduleNext();
        }

        function workerQueuePush(state, data, measureWorkerValue, precomputedBytes) {
            // NWT-08: prefer the byte count returned by the clone itself.
            const bytes = precomputedBytes !== undefined
                ? precomputedBytes
                : measureWorkerValue(data, new NativeWeakSet());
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
                                if (state.owner) dispatchPortEvent(state.owner, "message", workerMessageEvent(payload), payload);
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
            // Construct only from the boot-captured `MessageEvent`
            // constructor handed over once by `installWebGlobals`
            // through the private holder sink in this factory closure —
            // never from the mutable global `MessageEvent`
            // binding, which guest code may have replaced. The event is trusted by
            // construction: no `event.data === data` post-check (which
            // would reject a legitimate `NaN` payload) and no prototype
            // getter reads on the freshly built event. A missing
            // constructor degrades to the legacy plain shape rather than
            // breaking port delivery.
            try {
                const holder = typeof vaelMessageEventHolder !== "undefined"
                    ? vaelMessageEventHolder
                    : null;
                const MessageEventCtor = holder !== null && holder !== undefined
                    ? holder.MessageEvent
                    : null;
                if (typeof MessageEventCtor === "function") {
                    return new MessageEventCtor("message", { __proto__: null, data: data });
                }
            } catch (_err) {
                // Fall through to the plain-object shape.
            }
            return { data: data, ports: [] };
        }
        // `payload` (4th argument, detected via `arguments.length` so an
        // explicit `undefined` payload still counts) is the raw queued
        // value for `message` events: emitter (`port.on("message")`)
        // listeners receive it directly instead of re-reading
        // `event.data` through a potentially tampered prototype getter.
        function dispatchPortEvent(port, type, event, payload) {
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
                if (type === "message") {
                    // Prefer the raw payload handed over by the delivery
                    // site; only legacy callers without one fall back to
                    // `event.data` (genuine `MessageEvent`s expose `data`
                    // through a prototype getter).
                    args = [arguments.length > 3
                        ? payload
                        : (event !== null && typeof event === "object" ? event.data : event)];
                }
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
                    state.creationRun(() => dispatchPortEvent(port, "message", workerMessageEvent(data), data));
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
                const entry = workerQueuePush(target, prepared.cloned, transport.measureWorkerValue, prepared.bytes);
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
                const state = objectCreate(null);
                state.name = name;
                state.nameBytes = nameBytes;
                state.closed = false;
                state.onmessageFn = null;
                state.onmessageerrorFn = null;
                state.listeners = [];
                state.hostSubId = null;
                state.hostPumping = false;
                state.pollTimerId = null;
                state.hasRef = true;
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
                // NWT-14: register with the cross-isolate broadcast
                // bridge when the engine provides one; on failure roll
                // back the local registration so limits stay consistent.
                if (hostBroadcastAvailable) {
                    let subResult;
                    try {
                        subResult = hostBroadcastSubscribe(state.name);
                    } catch (err) {
                        setDeleteIntrinsic(listeners, this);
                        broadcastTotalChannels -= 1;
                        if (setSizeGet(listeners) === 0) {
                            mapDeleteIntrinsic(broadcastChannels, state.name);
                            broadcastNameBytes -= state.nameBytes;
                        }
                        throw err;
                    }
                    if (typeof subResult === "number") {
                        state.hostSubId = subResult;
                    } else if (subResult !== null && typeof subResult === "object" && ownOpt(subResult, "error")) {
                        setDeleteIntrinsic(listeners, this);
                        broadcastTotalChannels -= 1;
                        if (setSizeGet(listeners) === 0) {
                            mapDeleteIntrinsic(broadcastChannels, state.name);
                            broadcastNameBytes -= state.nameBytes;
                        }
                        throwBroadcastHostError(ownOpt(subResult, "error"));
                    } else if (subResult !== null && typeof subResult === "object") {
                        state.hostSubId = ownOpt(subResult, "id");
                    }
                    // R2 M2: no pump at construction; polling starts only
                    // when a message listener is attached.
                }
            }
            get onmessage() {
                return broadcastStateOf(this).onmessageFn;
            }
            set onmessage(listener) {
                const state = broadcastStateOf(this);
                state.onmessageFn = typeof listener === "function" ? listener : null;
                if (state.onmessageFn !== null) maybeStartBroadcastPump(this, state);
                else maybeStopBroadcastPump(state);
            }
            get onmessageerror() {
                return broadcastStateOf(this).onmessageerrorFn;
            }
            set onmessageerror(listener) {
                broadcastStateOf(this).onmessageerrorFn = typeof listener === "function" ? listener : null;
            }
            postMessage(value) {
                const state = broadcastStateOf(this);
                if (state.closed) throw makeNodeError(makeError, "ERR_CLOSED_MESSAGE_PORT", "BroadcastChannel is closed");
                const transport = requireWtTransport();
                // R2 M1: gather local targets and validate the local
                // pending-task budget BEFORE publishing anywhere, and
                // serialize/prepare the payload exactly ONCE (getters
                // run once). Remote delivery goes through the native
                // bridge, which filters `owner != sender_owner` itself;
                // same-isolate delivery is the local path below.
                const targets = [];
                const group = mapGetIntrinsic(broadcastChannels, state.name);
                if (group) {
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
                }
                const wantsRemote = typeof state.hostSubId === "number"
                    && (hostBroadcastHasRemote === null || hostBroadcastHasRemote(state.name, state.hostSubId));
                const preparedBc = transport.prepareWorkerValue(value);
                const data = preparedBc.cloned;
                const rawBytes = preparedBc.bytes !== undefined
                    ? preparedBc.bytes
                    : transport.measureWorkerValue(data, new NativeWeakSet());
                const taskBytes = rawBytes > MIN_BROADCAST_TASK_BYTES ? rawBytes : MIN_BROADCAST_TASK_BYTES;
                let neededTasks = 0;
                let neededBytes = 0;
                if (targets.length > 0) {
                    neededTasks = targets.length;
                    neededBytes = neededTasks * taskBytes;
                    if (
                        broadcastPendingTasks + neededTasks > MAX_BROADCAST_PENDING_TASKS
                        || broadcastPendingBytes + neededBytes > MAX_BROADCAST_PENDING_BYTES
                    ) {
                        preparedBc.detach();
                        throw makeNodeError(
                            makeError,
                            "ERR_WORKER_MESSAGE_QUEUE_FULL",
                            "BroadcastChannel pending message limit exceeded",
                        );
                    }
                    broadcastPendingTasks += neededTasks;
                    broadcastPendingBytes += neededBytes;
                }
                try {
                    if (wantsRemote) {
                        if (hostBroadcastMode === "wire") {
                            const prepared = transport.encodeWorkerMessage(data);
                            hostBroadcastPost(state.name, state.hostSubId, prepared.json);
                            prepared.detach();
                        } else {
                            const result = hostBroadcastPost(state.name, state.hostSubId, data);
                            if (result !== null && typeof result === "object" && ownOpt(result, "error")) {
                                throwBroadcastHostError(ownOpt(result, "error"));
                            }
                        }
                    }
                } catch (err) {
                    if (neededTasks > 0) {
                        broadcastPendingTasks -= neededTasks;
                        broadcastPendingBytes -= neededBytes;
                    }
                    preparedBc.detach();
                    throw err;
                }
                preparedBc.detach();
                if (targets.length === 0) return;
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
                if (type === "message") {
                    arrayAppend(state.listeners, listener);
                    maybeStartBroadcastPump(this, state);
                }
            }
            removeEventListener(type, listener) {
                const state = broadcastStateOf(this);
                if (type === "message") {
                    state.listeners = filterArrayOut(state.listeners, listener);
                    maybeStopBroadcastPump(state);
                }
            }
            close() {
                const state = broadcastStateOf(this);
                if (state.closed) return;
                state.closed = true;
                // NWT-14: unsubscribe from the cross-isolate bridge; the
                // pending pump observes the closure and exits.
                if (typeof state.hostSubId === "number") {
                    try { hostBroadcastClose(state.name, state.hostSubId); } catch (_err) {}
                    state.hostSubId = null;
                }
                stopBroadcastPoll(state);
                const iter = setValuesIntrinsic(state.pendingTasks);
                for (;;) {
                    const step = setIterProtoNext(iter);
                    if (step.done) break;
                    releaseBroadcastBytes(step.value);
                }
                state.pendingTasks = new NativeSet();
                state.listeners = [];
                state.onmessageFn = null;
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
                const state = broadcastStateOf(this);
                state.hasRef = true;
                refTimerHandle(state.pollTimerId, state);
                maybeStartBroadcastPump(this, state);
                return this;
            }
            unref() {
                const state = broadcastStateOf(this);
                state.hasRef = false;
                // R2 M2: unref only unrefs the underlying timer handle;
                // delivery continues while other work keeps this
                // isolate alive.
                unrefTimerHandle(state.pollTimerId, state);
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
