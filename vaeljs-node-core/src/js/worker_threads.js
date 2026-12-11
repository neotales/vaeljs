    // -------------------------------------------------------------------------
    // node:worker_threads (Phase 1A in-isolate transport, Phase 1B live Worker)
    // -------------------------------------------------------------------------
    //
    // Phase 1A keeps `MessageChannel`, `MessagePort`, `BroadcastChannel`,
    // `receiveMessageOnPort`, the `markAs*` helpers, and environment data inside
    // one isolate. Phase 1B adds a real OS-thread `Worker` on top of optional
    // host callbacks. The JS is engine-neutral and identical for V8 and QuickJS.
    //
    // `MessagePort#on("message", listener)`/`once` receive the decoded value
    // (Node EventEmitter semantics), while `onmessage`/`addEventListener`
    // receive `{ data, ports }`. V8 additionally installs
    // `vaeljs-core/src/js/worker_threads_host.js`, which may replace `Worker`
    // and `parentPort` with native ops when the embedder enables
    // `RuntimeOptions::with_worker_host(true)`; this shared implementation is
    // the engine-neutral path that QuickJS wires through `host` callbacks.
    //
    // ## Shared wire protocol v1
    //
    // Cross-thread messages never carry live JS objects. `encodeWorkerMessage`
    // serializes a value into a bounded JSON `WorkerGraph` that mirrors
    // `vaeljs-node-core/src/worker_threads.rs` (`WorkerValue` / `WorkerGraph`):
    //
    //   { "v": 1, "root": <node index>, "nodes": [<node>, ...] }
    //
    // Every value is one node; containers store child node indices so cycles and
    // shared references round-trip. Nodes use these tags:
    //
    //   {"t":"u"} undefined                     {"t":"z"} null
    //   {"t":"b","v":boolean}                   {"t":"n","v":number}
    //   {"t":"s","v":string}                    {"t":"i","neg":bool,"w":[u32,...]}
    //   {"t":"d","v":epoch millis}              {"t":"r","s":source,"f":flags}
    //   {"t":"e","n":name,"m":message,"st":stack|null}
    //   {"t":"ab","b":base64}                   {"t":"ta","k":kind,"b":base64}
    //   {"t":"dv","b":base64}
    //   {"t":"a","v":[index,...]}               {"t":"o","v":[[key,index],...]}
    //   {"t":"m","v":[[index,index],...]}       {"t":"set","v":[index,...]}
    //   {"t":"p","v":port id}
    //
    // `number` uses the strings "NaN", "Infinity", "-Infinity", and "-0" for the
    // non-JSON values. Typed arrays encode exactly the bytes of the view, matching
    // `WorkerValue::TypedArray` (the IR has no offset/shared-backing concept).
    // `SharedArrayBuffer` is rejected with `DataCloneError` in Phase 1B.
    //
    // ## Host bridge contract (optional, per engine)
    //
    // The engine supplies these callbacks on the `host` object passed to the
    // node-compat factory. They are absent on the main thread and in runtimes
    // that do not support worker execution, in which case `new Worker(...)`
    // still fails closed with `ERR_NOT_IMPLEMENTED`.
    //
    // Parent/main thread:
    //   host.workerSpawn(options) -> { id, threadId, portId, threadName? }
    //     options: {
    //       entry: string, eval: boolean,
    //       workerData: string,            // wire v1 (root may be undefined)
    //       env: object,                  // bounded effective snapshot
    //       name: string, resourceLimits: object,
    //       argv: string[], execArgv: string[],
    //       stdin: boolean, stdout: boolean, stderr: boolean,
    //     }
    //     Synchronous. Throws on an invalid/forbidden entry, budget exhaustion,
    //     or thread failure. `portId` is the parent endpoint paired with the
    //     worker's `parentPort`. `SHARE_ENV` is rejected with
    //     `ERR_NOT_IMPLEMENTED`; a worker always receives a cloned env snapshot.
    //   host.workerNextEvent(id) -> Promise<event|null>   // lifecycle only
    //     event: { type: "online" }
    //          | { type: "error", name?, message?, stack?, code? }
    //          | { type: "exit", code: number }
    //     `null` closes the lifecycle stream. Messages travel on the port below,
    //     not through this stream.
    //   host.workerTerminate(id) -> Promise<number>       // exit code
    //   host.workerRef(id, boolean) -> void
    //   host.workerRelease(id) -> void                    // optional cleanup
    //
    // Isolate-local ports (any isolate):
    //   host.workerChannelCreate() -> { port1: id, port2: id } | [id, id]
    //   host.workerPortPost(portId, wire: string) -> void
    //   host.workerPortNext(portId) -> Promise<string|null>
    //   host.workerPortReceive(portId) -> string|null     // synchronous drain
    //   host.workerPortClose(portId) -> void
    //   host.workerPortRef(portId, boolean) -> void
    //
    // `workerPortPost` transfers any `{"t":"p"}` endpoint listed in the wire to
    // the peer isolate. The JS handle is detached only after the call succeeds.
    //
    // Worker isolate context (replaces `workerSpawn` inside a worker):
    //   host.workerContext = {
    //     threadId: number, threadName: string,
    //     workerDataJson: string,          // wire v1
    //     parentPortId: number,
    //     resourceLimits: object,
    //     environment?: Record<string, string>, // optional wire snapshot
    //   }
    //
    // Environment data (optional; falls back to an isolate-local map):
    //   host.workerEnvironmentSet(key: string, wire: string | undefined) -> void
    //   host.workerEnvironmentGet(key: string) -> string | undefined
    // -------------------------------------------------------------------------
    const SHARE_ENV = Symbol.for("nodejs.worker_threads.SHARE_ENV");
    const MAX_CLONE_NODES = 65536;
    const MAX_CLONE_EDGES = MAX_CLONE_NODES * 4;
    const MAX_CLONE_BYTES = 64 * 1024 * 1024;
    const MAX_CLONE_DEPTH = 128;
    // 2048 little-endian 32-bit limbs bound a 65 536-bit BigInt, matching the
    // native V8 bridge's 1024 64-bit word ceiling.
    const MAX_BIGINT_WIRE_WORDS = 2048;
    const MAX_QUEUED_MESSAGES = 1024;
    const MAX_QUEUED_BYTES = 16 * 1024 * 1024;
    const MAX_TRANSFER_LIST = 256;
    // Every hand-off between isolates must fit the destination port's byte
    // budget before the envelope is serialized or retained, so the JSON ceiling
    // is the same as the queued-byte ceiling.
    const MAX_WIRE_JSON_BYTES = MAX_QUEUED_BYTES;
    const MAX_WIRE_COMMAS = MAX_CLONE_EDGES * 2;
    const MAX_BROADCAST_SUBSCRIBERS = 256;
    const MAX_BROADCAST_PENDING_BYTES = 16 * 1024 * 1024;
    const MAX_BROADCAST_PENDING_TASKS = 1024;
    const MIN_BROADCAST_TASK_BYTES = 16;
    // Per-node and per-edge accounting makes the pre-serialization budget cover
    // the container indices that wire serialization emits, not only payloads.
    const WIRE_NODE_BYTES = 32;
    const WIRE_EDGE_BYTES = 8;
    const WIRE_VERSION = 1;
    const WIRE_ENVELOPE_MIN_BYTES = 27;
    // Boot-captured intrinsics. Private Worker/MessagePort handles live in these
    // WeakMaps, and every lookup uses the captured prototype methods so a
    // replaced global or prototype cannot forge a host handle or spoof brands.
    const _wtBp = typeof bootProtos === "object" && bootProtos !== null ? bootProtos : null;
    const _wtEeBp = typeof __vaelBootEeProtos === "object" && __vaelBootEeProtos !== null ? __vaelBootEeProtos : null;
    const reflectApplyIntrinsic = Reflect.apply;
    const weakMapGetIntrinsic = _wtBp ? _wtBp.weakMapGet : WeakMap.prototype.get;
    const weakMapSetIntrinsic = _wtBp ? _wtBp.weakMapSet : WeakMap.prototype.set;
    const weakMapHasIntrinsic = _wtBp ? _wtBp.weakMapHas : WeakMap.prototype.has;
    const weakMapDeleteIntrinsic = _wtBp ? _wtBp.weakMapDelete : WeakMap.prototype.delete;
    const weakSetAddIntrinsic = _wtBp ? _wtBp.weakSetAdd : WeakSet.prototype.add;
    const weakSetHasIntrinsic = _wtBp ? _wtBp.weakSetHas : WeakSet.prototype.has;
    const NativeArrayBuffer = _wtBp ? _wtBp.NativeArrayBuffer : ArrayBuffer;
    const NativeDataView = _wtBp ? _wtBp.NativeDataView : DataView;
    const NativeDate = _wtBp ? _wtBp.NativeDate : Date;
    const NativeRegExp = _wtBp ? _wtBp.NativeRegExp : RegExp;
    const NativeMap = _wtBp ? _wtBp.NativeMap : Map;
    const NativeSet = _wtBp ? _wtBp.NativeSet : Set;
    const NativePromise = _wtBp ? _wtBp.NativePromise : Promise;
    const NativeWeakMap = _wtBp ? _wtBp.NativeWeakMap : WeakMap;
    const NativeWeakSet = _wtBp ? _wtBp.NativeWeakSet : WeakSet;
    const NativeUint8Array = makeUint8Array;
    const uncloneableValues = new NativeWeakSet();
    const untransferableValues = new NativeWeakSet();
    const arrayCtor = _wtBp ? _wtBp.NativeArray : Array;
    const numberCtor = _wtBp ? _wtBp.NativeNumber : Number;
    const stringCtor = _wtBp ? _wtBp.NativeString : String;
    const mathCeil = Math.ceil;
    const mathFloor = Math.floor;
    const mathMin = Math.min;
    const numberIsNaN = bootNumberIsNaN;
    const numberIsSafeInteger = bootNumberIsSafeInteger;
    const objectIsIntrinsic = Object.is;
    const bigIntCtor = _wtBp ? _wtBp.NativeBigInt : BigInt;
    const jsonStringify = JSON.stringify;
    const jsonParse = JSON.parse;
    const arrayFromIntrinsic = bootArrayFrom;
    const arrayJoinIntrinsic = _wtBp ? _wtBp.arrayJoinIntrinsic : fnCallBind(Array.prototype.join);
    const arraySliceIntrinsic = _wtBp ? _wtBp.arraySliceIntrinsic : fnCallBind(Array.prototype.slice);
    const arrayFilterIntrinsic = _wtBp ? _wtBp.arrayFilterIntrinsic : fnCallBind(Array.prototype.filter);
    const arrayIndexOfIntrinsic = _wtBp ? _wtBp.arrayIndexOfIntrinsic : fnCallBind(Array.prototype.indexOf);
    const arrayShiftIntrinsic = _wtBp ? _wtBp.arrayShiftIntrinsic : fnCallBind(Array.prototype.shift);
    const mapIterProtoNext = _wtBp ? _wtBp.mapIterProtoNext : fnCallBind(getPrototypeOf(new NativeMap().entries()).next);
    const setIterProtoNext = _wtBp ? _wtBp.setIterProtoNext : fnCallBind(getPrototypeOf(new NativeSet().values()).next);
    const objectFreezeIntrinsic = Object.freeze;
    const promiseThenIntrinsic = fnCallBind(_wtBp ? _wtBp.promiseThen : NativePromise.prototype.then);
    const promiseResolveIntrinsic = _wtBp ? _wtBp.promiseResolveIntrinsic : NativePromise.resolve.bind(NativePromise);
    const eeEmitIntrinsic = _wtEeBp ? _wtEeBp.emit : fnCallBind(EventEmitter.prototype.emit);
    function arrayAppend(arr, value) {
        defineDataProp(arr, arr.length, value);
    }
    const abDetachedGet = _wtBp ? _wtBp.abDetachedGet : (() => {
        const desc = getOwnPropertyDescriptor(arrayBufferProto, "detached");
        return desc && typeof desc.get === "function" ? fnCallBind(desc.get) : null;
    })();
    const abTransferIntrinsic = _wtBp ? _wtBp.abTransferIntrinsic : (typeof arrayBufferProto.transfer === "function"
        ? fnCallBind(arrayBufferProto.transfer)
        : null);
    const abSliceIntrinsic = _wtBp ? _wtBp.abSliceIntrinsic : fnCallBind(arrayBufferProto.slice);
    const taLengthOf = _wtBp ? _wtBp.taLengthOf : fnCallBind(getOwnPropertyDescriptor(typedArrayProto, "length").get);
    const dateGetTimeIntrinsic = _wtBp ? _wtBp.dateGetTimeIntrinsic : fnCallBind(NativeDate.prototype.getTime);
    const regExpSourceGet = _wtBp ? _wtBp.regExpSourceGet : fnCallBind(getOwnPropertyDescriptor(NativeRegExp.prototype, "source").get);
    const regExpFlagsGet = _wtBp ? _wtBp.regExpFlagsGet : fnCallBind(getOwnPropertyDescriptor(NativeRegExp.prototype, "flags").get);
    const mapSizeGet = _wtBp ? _wtBp.mapSizeGet : fnCallBind(getOwnPropertyDescriptor(NativeMap.prototype, "size").get);
    const mapGetIntrinsic = _wtBp ? _wtBp.mapGetIntrinsic : fnCallBind(NativeMap.prototype.get);
    const mapSetIntrinsic = _wtBp ? _wtBp.mapSetIntrinsic : fnCallBind(NativeMap.prototype.set);
    const mapHasIntrinsic = _wtBp ? _wtBp.mapHasIntrinsic : fnCallBind(NativeMap.prototype.has);
    const mapDeleteIntrinsic = _wtBp ? _wtBp.mapDeleteIntrinsic : fnCallBind(NativeMap.prototype.delete);
    const mapValuesIntrinsic = _wtBp ? _wtBp.mapValuesIntrinsic : fnCallBind(NativeMap.prototype.values);
    const mapEntriesIntrinsic = _wtBp ? _wtBp.mapEntriesIntrinsic : fnCallBind(NativeMap.prototype.entries);
    const setSizeGet = _wtBp ? _wtBp.setSizeGet : fnCallBind(getOwnPropertyDescriptor(NativeSet.prototype, "size").get);
    const setAddIntrinsic = _wtBp ? _wtBp.setAddIntrinsic : fnCallBind(NativeSet.prototype.add);
    const setHasIntrinsic = _wtBp ? _wtBp.setHasIntrinsic : fnCallBind(NativeSet.prototype.has);
    const setDeleteIntrinsic = _wtBp ? _wtBp.setDeleteIntrinsic : fnCallBind(NativeSet.prototype.delete);
    const setValuesIntrinsic = _wtBp ? _wtBp.setValuesIntrinsic : fnCallBind(NativeSet.prototype.values);
    const stringCharCodeAt = fnCallBind(String.prototype.charCodeAt);
    const workerEnvironmentData = new NativeMap();

    // Capture QuickJS's native Error stack getter BEFORE user code or
    // prepareStackTrace shims install hooks so confined CJS/require(esm) checks
    // fail closed without trusting user-mutable Error accessors.
    const captureCallerStack = (() => {
        if (isV8) return () => null;
        const NativeError = _wtBp ? _wtBp.NativeError : makeError;
        const _esi = typeof bootErrorStackInfo === "object" && bootErrorStackInfo !== null ? bootErrorStackInfo : null;
        const stackGetter = _esi ? _esi.stackGetter : getOwnPropertyDescriptor(NativeError.prototype, "stack")?.get;
        const bootPrepare = _esi ? _esi.bootPrepare : getOwnPropertyDescriptor(NativeError, "prepareStackTrace");
        const bootLimit = _esi ? _esi.bootLimit : getOwnPropertyDescriptor(NativeError, "stackTraceLimit");
        const bootPrepareGet = _esi ? _esi.bootPrepareGet : (bootPrepare && bootPrepare.get);
        const bootLimitGet = _esi ? _esi.bootLimitGet : (bootLimit && bootLimit.get);
        const bootLimitSet = _esi ? _esi.bootLimitSet : (bootLimit && bootLimit.set);
        const POS_INF = 1 / 0;
        const NEG_INF = -1 / 0;
        const MIN_STACK_LIMIT = 16;
        const TARGET_STACK_LIMIT = 128;
        const MAX_PROTO_WALK = 16;
        function isFinitePositive(v) {
            return typeof v === "number" && v === v && v !== POS_INF && v !== NEG_INF && v > 0;
        }
        function isSafeLimit(v) {
            return isFinitePositive(v) && v >= MIN_STACK_LIMIT;
        }
        function readBoot(getter, target) {
            if (typeof getter !== "function") return undefined;
            return reflectApplyIntrinsic(getter, target, []);
        }
        let bootLimitRaised = _esi ? _esi.bootLimitRaised : false;
        if (!_esi && typeof bootLimitSet === "function") {
            try {
                reflectApplyIntrinsic(bootLimitSet, NativeError, [TARGET_STACK_LIMIT]);
                if (typeof bootLimitGet === "function") {
                    const current = readBoot(bootLimitGet, NativeError);
                    bootLimitRaised = isFinitePositive(current) && current >= TARGET_STACK_LIMIT;
                } else {
                    bootLimitRaised = true;
                }
            } catch (_err) {}
        } else if (!_esi && bootLimit && bootLimit.writable === true) {
            try {
                NativeError.stackTraceLimit = TARGET_STACK_LIMIT;
                const current = NativeError.stackTraceLimit;
                bootLimitRaised = isFinitePositive(current) && current >= TARGET_STACK_LIMIT;
            } catch (_err) {}
        } else if (!_esi && bootLimit && isFinitePositive(bootLimit.value) && bootLimit.value >= TARGET_STACK_LIMIT) {
            bootLimitRaised = true;
        }
        function dormantBootPrepare(target, descriptor) {
            if (typeof bootPrepareGet !== "function" || !descriptor || descriptor.get !== bootPrepareGet) return false;
            try {
                const hooked = readBoot(bootPrepareGet, target);
                return typeof hooked !== "function" && hooked == null;
            } catch (_err) {
                return false;
            }
        }
        function safeLimitDescriptor(target, descriptor) {
            if (!descriptor) return false;
            if (descriptor.get !== undefined || descriptor.set !== undefined) {
                if (typeof bootLimitGet !== "function" || descriptor.get !== bootLimitGet) return false;
                try { return isSafeLimit(readBoot(bootLimitGet, target)); } catch (_err) { return false; }
            }
            return isSafeLimit(descriptor.value);
        }
        function walkHasHook(start) {
            let cur = start;
            let steps = 0;
            while (cur !== null && cur !== undefined && steps < MAX_PROTO_WALK) {
                steps += 1;
                const prep = getOwnPropertyDescriptor(cur, "prepareStackTrace");
                if (prep !== undefined && !dormantBootPrepare(cur, prep)) return true;
                const limit = getOwnPropertyDescriptor(cur, "stackTraceLimit");
                if (limit !== undefined && !safeLimitDescriptor(cur, limit)) return true;
                let next;
                try { next = getPrototypeOf(cur); } catch (_err) { return true; }
                if (next === cur) return true;
                cur = next;
            }
            return steps >= MAX_PROTO_WALK;
        }
        function countNonEmptyLines(text) {
            let frames = 0;
            let hasContent = false;
            for (let i = 0; i < text.length; i += 1) {
                const ch = stringCharCodeAt(text, i);
                if (ch === 0x0a) {
                    if (hasContent) frames += 1;
                    hasContent = false;
                } else if (ch !== 0x0d && ch !== 0x20 && ch !== 0x09) {
                    hasContent = true;
                }
            }
            if (hasContent) frames += 1;
            return frames;
        }
        function makeCaptureResult(stack, truncated) {
            const result = objectCreate(null);
            result.stack = stack;
            result.truncated = truncated;
            return result;
        }
        return function captureCallerStack() {
            if (walkHasHook(NativeError)) return makeCaptureResult(null, true);
            let proto;
            try { proto = getPrototypeOf(NativeError.prototype); } catch (_err) { return makeCaptureResult(null, true); }
            if (walkHasHook(proto)) return makeCaptureResult(null, true);
            if (typeof bootPrepareGet === "function") {
                try {
                    const hooked = readBoot(bootPrepareGet, NativeError);
                    if (typeof hooked === "function" || hooked != null) return makeCaptureResult(null, true);
                } catch (_err) {
                    return makeCaptureResult(null, true);
                }
            }
            let activeLimit = TARGET_STACK_LIMIT;
            if (typeof bootLimitGet === "function") {
                try {
                    const current = readBoot(bootLimitGet, NativeError);
                    if (!isSafeLimit(current)) return makeCaptureResult(null, true);
                    activeLimit = current;
                } catch (_err) {
                    return makeCaptureResult(null, true);
                }
            } else {
                const ownLimit = getOwnPropertyDescriptor(NativeError, "stackTraceLimit");
                if (!ownLimit || !isSafeLimit(ownLimit.value)) return makeCaptureResult(null, true);
                activeLimit = ownLimit.value;
            }
            if (typeof stackGetter !== "function") return makeCaptureResult(null, true);
            let stack;
            try {
                const err = new NativeError();
                stack = reflectApplyIntrinsic(stackGetter, err, []);
            } catch (_err) {
                return makeCaptureResult(null, true);
            }
            if (typeof stack !== "string" || stack.length === 0) {
                return makeCaptureResult(null, true);
            }
            const effectiveLimit = activeLimit < TARGET_STACK_LIMIT
                ? mathFloor(activeLimit)
                : TARGET_STACK_LIMIT;
            const frameCount = countNonEmptyLines(stack);
            const truncated = !bootLimitRaised
                || activeLimit < TARGET_STACK_LIMIT
                || frameCount >= effectiveLimit
                || frameCount >= TARGET_STACK_LIMIT;
            return makeCaptureResult(stack, truncated);
        };
    })();

    function isArrayBufferBrand(value) {
        if (value === null || typeof value !== "object") return false;
        try {
            abByteLengthOf(value);
            return true;
        } catch (_err) {
            return false;
        }
    }
    function isSharedArrayBufferBrand(value) {
        if (!sabByteLengthOf || value === null || typeof value !== "object") return false;
        try {
            sabByteLengthOf(value);
            return true;
        } catch (_err) {
            return false;
        }
    }
    function isBufferDetached(buffer) {
        if (abDetachedGet) {
            try {
                return abDetachedGet(buffer) === true;
            } catch (_err) {
                return true;
            }
        }
        try {
            abByteLengthOf(buffer);
            return false;
        } catch (_err) {
            return true;
        }
    }
    function isTypedArrayBrand(value) {
        if (value === null || typeof value !== "object") return false;
        try {
            return typeof taTagOf(value) === "string";
        } catch (_err) {
            return false;
        }
    }
    function isDataViewBrand(value) {
        if (value === null || typeof value !== "object") return false;
        try {
            dvByteLengthOf(value);
            return true;
        } catch (_err) {
            return false;
        }
    }
    function isDateBrand(value) {
        if (value === null || typeof value !== "object") return false;
        try {
            dateGetTimeIntrinsic(value);
            return true;
        } catch (_err) {
            return false;
        }
    }
    function isRegExpBrand(value) {
        if (value === null || typeof value !== "object" || value === NativeRegExp.prototype) return false;
        try {
            regExpSourceGet(value);
            return true;
        } catch (_err) {
            return false;
        }
    }
    function isMapBrand(value) {
        if (value === null || typeof value !== "object") return false;
        try {
            mapSizeGet(value);
            return true;
        } catch (_err) {
            return false;
        }
    }
    function isSetBrand(value) {
        if (value === null || typeof value !== "object") return false;
        try {
            setSizeGet(value);
            return true;
        } catch (_err) {
            return false;
        }
    }
    function isErrorObject(value) {
        if (value === null || typeof value !== "object") return false;
        let cur = value;
        for (let i = 0; i < 16 && cur !== null; i += 1) {
            if (cur === makeError.prototype) return true;
            try {
                cur = getPrototypeOf(cur);
            } catch (_err) {
                return false;
            }
        }
        return false;
    }

    const hostPortPost = typeof host.workerPortPost === "function" ? host.workerPortPost : null;
    const hostPortNext = typeof host.workerPortNext === "function" ? host.workerPortNext : null;
    const hostPortReceive = typeof host.workerPortReceive === "function" ? host.workerPortReceive : null;
    const hostPortClose = typeof host.workerPortClose === "function" ? host.workerPortClose : null;
    const hostPortRef = typeof host.workerPortRef === "function" ? host.workerPortRef : null;
    const hostPortClaim = typeof host.workerPortClaim === "function" ? host.workerPortClaim : null;
    const hostPortDiscardGrants = typeof host.workerPortDiscardGrants === "function" ? host.workerPortDiscardGrants : null;
    const hostChannelCreate = typeof host.workerChannelCreate === "function" ? host.workerChannelCreate : null;
    const hostWorkerSpawn = typeof host.workerSpawn === "function" ? host.workerSpawn : null;
    const hostWorkerNextEvent = typeof host.workerNextEvent === "function" ? host.workerNextEvent : null;
    const hostWorkerTerminate = typeof host.workerTerminate === "function" ? host.workerTerminate : null;
    const hostWorkerRef = typeof host.workerRef === "function" ? host.workerRef : null;
    const hostWorkerRelease = typeof host.workerRelease === "function" ? host.workerRelease : null;
    const hostEnvironmentSet = typeof host.workerEnvironmentSet === "function" ? host.workerEnvironmentSet : null;
    const hostEnvironmentGet = typeof host.workerEnvironmentGet === "function" ? host.workerEnvironmentGet : null;
    const hostBufferEncode = typeof host.bufferEncode === "function" ? host.bufferEncode : null;
    const hostBufferDecode = typeof host.bufferDecode === "function" ? host.bufferDecode : null;

    const workerHandleStates = new NativeWeakMap();
    const portHandleStates = new NativeWeakMap();
    const detachedPortHandles = new NativeWeakSet();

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
    const WIRE_TYPED_ARRAY_NAMES = [
        "Int8Array",
        "Uint8Array",
        "Uint8ClampedArray",
        "Int16Array",
        "Uint16Array",
        "Int32Array",
        "Uint32Array",
        "Float16Array",
        "Float32Array",
        "Float64Array",
        "BigInt64Array",
        "BigUint64Array",
    ];
    // Resolve constructors statically instead of indexing the realm's global
    // object: the shared factory must not touch the global object.
    const WIRE_TYPED_ARRAY_CTORS = Object.freeze({
        Int8Array: typeof Int8Array === "function" ? Int8Array : null,
        Uint8Array: typeof Uint8Array === "function" ? Uint8Array : null,
        Uint8ClampedArray: typeof Uint8ClampedArray === "function" ? Uint8ClampedArray : null,
        Int16Array: typeof Int16Array === "function" ? Int16Array : null,
        Uint16Array: typeof Uint16Array === "function" ? Uint16Array : null,
        Int32Array: typeof Int32Array === "function" ? Int32Array : null,
        Uint32Array: typeof Uint32Array === "function" ? Uint32Array : null,
        Float16Array: typeof Float16Array === "function" ? Float16Array : null,
        Float32Array: typeof Float32Array === "function" ? Float32Array : null,
        Float64Array: typeof Float64Array === "function" ? Float64Array : null,
        BigInt64Array: typeof BigInt64Array === "function" ? BigInt64Array : null,
        BigUint64Array: typeof BigUint64Array === "function" ? BigUint64Array : null,
    });

    function makeDataCloneError(message) {
        const err = makeNodeError(makeError, "DataCloneError", message);
        defineDataProp(err, "name", "DataCloneError");
        return err;
    }

    function accountCloneBytes(ctx, amount) {
        ctx.bytes += amount;
        if (ctx.bytes > MAX_CLONE_BYTES) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
    }

    function accountCloneEdges(ctx, count) {
        if (count > MAX_CLONE_EDGES || ctx.edges + count > MAX_CLONE_EDGES) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
        ctx.edges += count;
        accountCloneBytes(ctx, count * WIRE_EDGE_BYTES);
    }

    // UTF-8 encoded length of a JS string, without allocating a buffer.
    function utf8Length(text) {
        let bytes = 0;
        for (let index = 0; index < text.length; index += 1) {
            const code = stringCharCodeAt(text, index);
            if (code < 0x80) bytes += 1;
            else if (code < 0x800) bytes += 2;
            else if (code >= 0xd800 && code <= 0xdbff && index + 1 < text.length) {
                const next = stringCharCodeAt(text, index + 1);
                if (next >= 0xdc00 && next <= 0xdfff) {
                    bytes += 4;
                    index += 1;
                } else {
                    bytes += 3;
                }
            } else bytes += 3;
        }
        return bytes;
    }

    function lookupPortState(port) {
        if (port === null || typeof port !== "object") return undefined;
        return weakMapLookup(portHandleStates, port);
    }
    function isMessagePortBrand(value) {
        if (value === null || typeof value !== "object") return false;
        return weakMapCheck(portHandleStates, value) || portHandleDetached(value);
    }

    // Account exact UTF-8 + JSON escape overhead and outer quotes without allocating.
    function wireJsonStringBytes(text) {
        let bytes = 2;
        for (let index = 0; index < text.length; index += 1) {
            const code = stringCharCodeAt(text, index);
            if (code === 0x22 || code === 0x5c) {
                bytes += 2;
            } else if (code < 0x20) {
                bytes += (code === 0x08 || code === 0x09 || code === 0x0a || code === 0x0c || code === 0x0d) ? 2 : 6;
            } else if (code < 0x80) {
                bytes += 1;
            } else if (code < 0x800) {
                bytes += 2;
            } else if (code >= 0xd800 && code <= 0xdbff) {
                if (index + 1 < text.length) {
                    const next = stringCharCodeAt(text, index + 1);
                    if (next >= 0xdc00 && next <= 0xdfff) {
                        bytes += 4;
                        index += 1;
                        continue;
                    }
                }
                bytes += 6;
            } else if (code >= 0xdc00 && code <= 0xdfff) {
                bytes += 6;
            } else {
                bytes += 3;
            }
        }
        return bytes;
    }

    function wireAccountEmitted(ctx, amount) {
        ctx.emittedBytes += amount;
        if (ctx.emittedBytes > MAX_WIRE_JSON_BYTES) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
    }

    function wireAccount(ctx, amount) {
        ctx.bytes += amount;
        if (ctx.bytes > MAX_QUEUED_BYTES) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
    }

    function wireAccountEdge(ctx) {
        ctx.edges += 1;
        if (ctx.edges > MAX_CLONE_EDGES) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
        wireAccount(ctx, WIRE_EDGE_BYTES);
    }

    function wireBase64Bytes(rawBytes) {
        return mathCeil(rawBytes / 3) * 4;
    }

    // Engine-neutral structured clone. QuickJS has no global `structuredClone`,
    // so both runtimes share this bounded implementation. Transferable
    // ArrayBuffers are copied first and only detached after a fully successful
    // clone, matching the all-or-nothing behavior of the platform algorithm.
    function cloneBuffer(buffer, ctx) {
        const mapped = mapGetIntrinsic(ctx.buffers, buffer);
        if (mapped !== undefined) return mapped;
        if (mapHasIntrinsic(ctx.transferBuffers, buffer)) {
            const copy = mapGetIntrinsic(ctx.transferBuffers, buffer);
            mapSetIntrinsic(ctx.buffers, buffer, copy);
            return copy;
        }
        accountCloneBytes(ctx, abByteLengthOf(buffer));
        const copy = abSliceIntrinsic(buffer, 0);
        mapSetIntrinsic(ctx.buffers, buffer, copy);
        return copy;
    }

    function readOwnErrorField(err, key, fallback) {
        const desc = getOwnPropertyDescriptor(err, key);
        if (desc && hasOwn(desc, "value") && typeof desc.value === "string") {
            return desc.value;
        }
        const protoVal = err[key];
        return typeof protoVal === "string" ? protoVal : fallback;
    }

    function cloneRec(value, ctx, depth) {
        ctx.nodes += 1;
        if (ctx.nodes > MAX_CLONE_NODES) throw makeDataCloneError("Structured clone value exceeds supported limits");
        if (depth > MAX_CLONE_DEPTH) throw makeDataCloneError("Structured clone value exceeds supported limits");
        if (value === null) return null;
        const kind = typeof value;
        if (kind === "undefined" || kind === "boolean" || kind === "number") {
            return value;
        }
        if (kind === "symbol" || kind === "function") {
            throw makeDataCloneError("Value could not be cloned");
        }
        if (kind === "string" || kind === "bigint") {
            accountCloneBytes(ctx, kind === "bigint" ? stringCtor(value).length : utf8Length(value));
            return value;
        }
        if (reflectApplyIntrinsic(weakSetHasIntrinsic, uncloneableValues, [value])) {
            throw makeDataCloneError("Value is marked as uncloneable");
        }
        if (isMessagePortBrand(value)) {
            const replacement = mapGetIntrinsic(ctx.ports, value);
            if (replacement === undefined) {
                throw makeDataCloneError("Object that needs transfer was found in message but not listed in transferList");
            }
            return replacement;
        }
        const existing = mapGetIntrinsic(ctx.seen, value);
        if (existing !== undefined) {
            accountCloneBytes(ctx, 8);
            return existing;
        }
        if (isSharedArrayBufferBrand(value)) {
            throw makeDataCloneError("SharedArrayBuffer is not supported in worker messages");
        }
        if (isArrayBufferBrand(value)) {
            if (isBufferDetached(value)) throw makeDataCloneError("ArrayBuffer is detached");
            const copy = cloneBuffer(value, ctx);
            mapSetIntrinsic(ctx.seen, value, copy);
            return copy;
        }
        if (isDataViewBrand(value)) {
            const rawBuffer = dvBufferOf(value);
            if (isSharedArrayBufferBrand(rawBuffer)) {
                throw makeDataCloneError("SharedArrayBuffer is not supported in worker messages");
            }
            if (isBufferDetached(rawBuffer)) throw makeDataCloneError("ArrayBuffer is detached");
            const offset = dvByteOffsetOf(value);
            const length = dvByteLengthOf(value);
            const buffer = cloneBuffer(rawBuffer, ctx);
            const copy = new NativeDataView(buffer, offset, length);
            mapSetIntrinsic(ctx.seen, value, copy);
            return copy;
        }
        if (isTypedArrayBrand(value)) {
            const rawBuffer = taBufferOf(value);
            if (isSharedArrayBufferBrand(rawBuffer)) {
                throw makeDataCloneError("SharedArrayBuffer is not supported in worker messages");
            }
            if (isBufferDetached(rawBuffer)) throw makeDataCloneError("ArrayBuffer is detached");
            const kindName = taTagOf(value);
            const ctor = wireTypedArrayCtor(kindName);
            if (ctor === null) throw makeDataCloneError("Value could not be cloned");
            const offset = taByteOffsetOf(value);
            const elemLen = taLengthOf(value);
            const buffer = cloneBuffer(rawBuffer, ctx);
            const copy = new ctor(buffer, offset, elemLen);
            mapSetIntrinsic(ctx.seen, value, copy);
            return copy;
        }
        if (isDateBrand(value)) {
            const copy = new NativeDate(dateGetTimeIntrinsic(value));
            mapSetIntrinsic(ctx.seen, value, copy);
            return copy;
        }
        if (isRegExpBrand(value)) {
            const src = regExpSourceGet(value);
            const fl = regExpFlagsGet(value);
            accountCloneBytes(ctx, utf8Length(src) + utf8Length(fl));
            const copy = new NativeRegExp(src, fl);
            mapSetIntrinsic(ctx.seen, value, copy);
            return copy;
        }
        if (isErrorObject(value)) {
            const errName = readOwnErrorField(value, "name", "Error");
            const errMsg = readOwnErrorField(value, "message", "");
            const stackVal = readOwnErrorField(value, "stack", null);
            accountCloneBytes(
                ctx,
                utf8Length(errName) + utf8Length(errMsg) + (stackVal !== null ? utf8Length(stackVal) : 0),
            );
            const copy = new makeError(errMsg);
            defineDataProp(copy, "name", errName || "Error");
            if (typeof stackVal === "string") defineDataProp(copy, "stack", stackVal);
            mapSetIntrinsic(ctx.seen, value, copy);
            return copy;
        }
        if (isMapBrand(value)) {
            accountCloneEdges(ctx, mapSizeGet(value) * 2);
            const copy = new NativeMap();
            mapSetIntrinsic(ctx.seen, value, copy);
            const iter = mapEntriesIntrinsic(value);
            for (;;) {
                const step = mapIterProtoNext(iter);
                if (step.done) break;
                const entry = step.value;
                mapSetIntrinsic(copy, cloneRec(entry[0], ctx, depth + 1), cloneRec(entry[1], ctx, depth + 1));
            }
            return copy;
        }
        if (isSetBrand(value)) {
            accountCloneEdges(ctx, setSizeGet(value));
            const copy = new NativeSet();
            mapSetIntrinsic(ctx.seen, value, copy);
            const iter = setValuesIntrinsic(value);
            for (;;) {
                const step = setIterProtoNext(iter);
                if (step.done) break;
                setAddIntrinsic(copy, cloneRec(step.value, ctx, depth + 1));
            }
            return copy;
        }
        if (arrayIsArray(value)) {
            const len = value.length;
            accountCloneEdges(ctx, len);
            const keys = objectKeys(value);
            if (keys.length > len) {
                accountCloneEdges(ctx, keys.length - len);
            }
            const copy = new arrayCtor(len);
            mapSetIntrinsic(ctx.seen, value, copy);
            for (let i = 0; i < keys.length; i += 1) {
                const key = keys[i];
                const idx = key >>> 0;
                if (stringCtor(idx) === key && idx < 0xffffffff && idx < len) {
                    defineDataProp(copy, idx, cloneRec(value[idx], ctx, depth + 1));
                }
            }
            return copy;
        }
        const copy = {};
        mapSetIntrinsic(ctx.seen, value, copy);
        const keys = objectKeys(value);
        accountCloneEdges(ctx, keys.length);
        for (let i = 0; i < keys.length; i += 1) {
            const key = keys[i];
            accountCloneBytes(ctx, utf8Length(key));
            defineDataProp(copy, key, cloneRec(value[key], ctx, depth + 1));
        }
        return copy;
    }

    function prepareWorkerValue(value, transferList) {
        const list = transferList === undefined ? [] : transferList;
        if (!arrayIsArray(list)) {
            throw new makeTypeError("transferList must be an array");
        }
        const len = list.length;
        if (len > MAX_TRANSFER_LIST) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "transferList exceeds maximum length");
        }
        const seenTransfers = new NativeSet();
        const ctx = {
            seen: new NativeMap(),
            buffers: new NativeMap(),
            transferBuffers: new NativeMap(),
            ports: new NativeMap(),
            detachBuffers: [],
            detachPorts: [],
            nodes: 0,
            bytes: 0,
            edges: 0,
        };
        for (let i = 0; i < len; i += 1) {
            const item = list[i];
            if (item === null || typeof item !== "object") {
                throw makeDataCloneError("Transfer list contains a value that is not transferable");
            }
            if (setHasIntrinsic(seenTransfers, item)) {
                throw makeDataCloneError("Transfer list contains duplicate entries");
            }
            setAddIntrinsic(seenTransfers, item);
            if (reflectApplyIntrinsic(weakSetHasIntrinsic, untransferableValues, [item])) {
                throw makeDataCloneError("Value is marked as untransferable");
            }
            if (isSharedArrayBufferBrand(item)) {
                throw makeDataCloneError("SharedArrayBuffer cannot be transferred");
            } else if (isMessagePortBrand(item)) {
                const state = lookupPortState(item);
                if (!state || state.closed) throw makeDataCloneError("MessagePort is detached");
                if (state.host === true) {
                    throw makeDataCloneError("MessagePort cannot be transferred without the host bridge");
                }
                const replacement = new MessagePort(portConstructionToken, state);
                mapSetIntrinsic(ctx.ports, item, replacement);
                arrayAppend(ctx.detachPorts, item);
            } else if (isArrayBufferBrand(item)) {
                if (isBufferDetached(item)) throw makeDataCloneError("ArrayBuffer is detached");
                if (!abTransferIntrinsic) {
                    throw makeDataCloneError("ArrayBuffer transfer is unsupported");
                }
                accountCloneBytes(ctx, abByteLengthOf(item));
                mapSetIntrinsic(ctx.transferBuffers, item, abSliceIntrinsic(item, 0));
                arrayAppend(ctx.detachBuffers, item);
            } else {
                throw makeDataCloneError("Transfer list contains a value that is not transferable");
            }
        }
        let cloned;
        try {
            cloned = cloneRec(value, ctx, 0);
        } catch (err) {
            throw err && err.code === "DataCloneError"
                ? err
                : makeDataCloneError("Value could not be cloned");
        }
        for (let i = 0; i < ctx.detachBuffers.length; i += 1) {
            const buf = ctx.detachBuffers[i];
            if (isBufferDetached(buf) || reflectApplyIntrinsic(weakSetHasIntrinsic, untransferableValues, [buf])) {
                throw makeDataCloneError("ArrayBuffer was detached during cloning");
            }
        }
        for (let i = 0; i < ctx.detachPorts.length; i += 1) {
            const port = ctx.detachPorts[i];
            const state = lookupPortState(port);
            if (!state || state.closed || reflectApplyIntrinsic(weakSetHasIntrinsic, untransferableValues, [port])) {
                throw makeDataCloneError("MessagePort was closed during cloning");
            }
        }
        return {
            cloned,
            detach() {
                for (let i = 0; i < ctx.detachBuffers.length; i += 1) {
                    abTransferIntrinsic(ctx.detachBuffers[i]);
                }
                for (let i = 0; i < ctx.detachPorts.length; i += 1) {
                    const port = ctx.detachPorts[i];
                    const state = lookupPortState(port);
                    const replacement = mapGetIntrinsic(ctx.ports, port);
                    if (state && replacement) {
                        state.owner = replacement;
                    }
                    weakMapRemove(portHandleStates, port);
                    markPortDetached(port);
                }
            },
        };
    }

    function cloneWorkerValue(value, transferList) {
        const prepared = prepareWorkerValue(value, transferList);
        prepared.detach();
        return prepared.cloned;
    }

    // -------------------------------------------------------------------------
    // Wire codec (Phase 1B)
    // -------------------------------------------------------------------------

    function wireTypedArrayCtor(name) {
        if (typeof name !== "string" || arrayIndexOfIntrinsic(WIRE_TYPED_ARRAY_NAMES, name) === -1) {
            return null;
        }
        const ctor = hasOwn(WIRE_TYPED_ARRAY_CTORS, name) ? WIRE_TYPED_ARRAY_CTORS[name] : null;
        return typeof ctor === "function" ? ctor : null;
    }

    function wireQuoteString(text) {
        if (typeof text !== "string") {
            throw makeDataCloneError("Value could not be cloned");
        }
        return jsonStringify(text);
    }

    function wireEncodeBytes(bytes) {
        if (!hostBufferEncode) {
            throw makeDataCloneError("Worker serialization is unavailable");
        }
        return hostBufferEncode(bytes, "base64");
    }

    function wireDecodeBytes(text, expectedMinBytes) {
        if (typeof text !== "string" || utf8Length(text) > MAX_WIRE_JSON_BYTES || !hostBufferDecode) {
            throw makeDataCloneError("Invalid worker message payload");
        }
        let decoded;
        try {
            decoded = hostBufferDecode(text, "base64");
        } catch (_err) {
            throw makeDataCloneError("Invalid worker message payload");
        }
        if (decoded === null || typeof decoded !== "object" || !isTypedArrayBrand(decoded)) {
            throw makeDataCloneError("Invalid worker message payload");
        }
        const len = taByteLengthOf(decoded);
        if (expectedMinBytes !== undefined && len > expectedMinBytes) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
        return decoded;
    }

    function wireDecodeArrayBuffer(text, ctx) {
        if (typeof text !== "string" || utf8Length(text) > MAX_WIRE_JSON_BYTES) {
            throw makeDataCloneError("Invalid worker message payload");
        }
        const estBytes = mathCeil((text.length * 3) / 4);
        if (ctx.bytes + estBytes > MAX_CLONE_BYTES) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
        const bytes = wireDecodeBytes(text, MAX_CLONE_BYTES - ctx.bytes);
        const rawLen = taByteLengthOf(bytes);
        accountCloneBytes(ctx, rawLen);
        const buffer = new NativeArrayBuffer(rawLen);
        typedArraySet(new makeUint8Array(buffer), bytes);
        return buffer;
    }

    function wireEncodeNumberJson(value) {
        if (numberIsNaN(value)) return '"NaN"';
        if (value === Infinity) return '"Infinity"';
        if (value === -Infinity) return '"-Infinity"';
        if (objectIsIntrinsic(value, -0)) return '"-0"';
        if (!numberIsFinite(value)) {
            throw makeDataCloneError("Value could not be cloned");
        }
        return stringCtor(value);
    }

    function wireDecodeNumber(value) {
        if (value === "NaN") return NaN;
        if (value === "Infinity") return Infinity;
        if (value === "-Infinity") return -Infinity;
        if (value === "-0") return -0;
        if (typeof value !== "number" || !numberIsFinite(value)) {
            throw makeDataCloneError("Invalid worker message payload");
        }
        return value;
    }

    function wireAccountEdges(ctx, count) {
        if (count > MAX_CLONE_EDGES || ctx.edges + count > MAX_CLONE_EDGES) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
        ctx.edges += count;
        wireAccount(ctx, count * WIRE_EDGE_BYTES);
    }

    function wireReserveNode(ctx) {
        const index = ctx.nodeCount;
        if (index >= MAX_CLONE_NODES) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
        ctx.nodeCount = index + 1;
        wireAccount(ctx, WIRE_NODE_BYTES);
        return index;
    }

    function wireStoreNodeJson(ctx, index, jsonText) {
        wireAccountEmitted(ctx, utf8Length(jsonText) + (index > 0 ? 1 : 0));
        defineDataProp(ctx.nodeJson, index, jsonText);
    }

    function wirePushNodeJson(ctx, jsonText) {
        const index = wireReserveNode(ctx);
        wireStoreNodeJson(ctx, index, jsonText);
        return index;
    }

    function wireUndefinedNode(ctx) {
        if (ctx.undefinedNode === -1) {
            ctx.undefinedNode = wirePushNodeJson(ctx, '{"t":"u"}');
        }
        return ctx.undefinedNode;
    }

    function wireEncode(value, ctx, depth) {
        if (depth > MAX_CLONE_DEPTH) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
        if (value === undefined) return wirePushNodeJson(ctx, '{"t":"u"}');
        if (value === null) return wirePushNodeJson(ctx, '{"t":"z"}');
        const kind = typeof value;
        if (kind === "boolean") {
            return wirePushNodeJson(ctx, value ? '{"t":"b","v":true}' : '{"t":"b","v":false}');
        }
        if (kind === "number") {
            return wirePushNodeJson(ctx, '{"t":"n","v":' + wireEncodeNumberJson(value) + "}");
        }
        if (kind === "string") {
            wireAccount(ctx, wireJsonStringBytes(value));
            return wirePushNodeJson(ctx, '{"t":"s","v":' + wireQuoteString(value) + "}");
        }
        if (kind === "bigint") {
            const negative = value < 0n;
            let magnitude = negative ? -value : value;
            const words = [];
            while (magnitude > 0n) {
                if (words.length >= MAX_BIGINT_WIRE_WORDS) {
                    throw makeDataCloneError("BigInt exceeds the worker clone limit");
                }
                arrayAppend(words, stringCtor(numberCtor(magnitude & 0xffffffffn)));
                magnitude >>= 32n;
            }
            wireAccount(ctx, words.length * 12);
            return wirePushNodeJson(
                ctx,
                '{"t":"i","neg":' + (negative ? "true" : "false") + ',"w":[' + arrayJoinIntrinsic(words, ",") + "]}",
            );
        }
        if (kind === "symbol" || kind === "function") {
            throw makeDataCloneError("Value could not be cloned");
        }
        if (reflectApplyIntrinsic(weakSetHasIntrinsic, uncloneableValues, [value])) {
            throw makeDataCloneError("Value is marked as uncloneable");
        }
        const existing = mapGetIntrinsic(ctx.seen, value);
        if (existing !== undefined) return existing;
        if (isMessagePortBrand(value)) {
            const state = lookupPortState(value);
            if (state === undefined || state.closed) {
                throw makeDataCloneError("MessagePort is detached");
            }
            const slotIndex = mapGetIntrinsic(ctx.transferPortSlots, value);
            if (slotIndex === undefined) {
                throw makeDataCloneError("Object that needs transfer was found in message but not listed in transferList");
            }
            const index = wirePushNodeJson(ctx, '{"t":"p","v":' + stringCtor(slotIndex) + "}");
            mapSetIntrinsic(ctx.seen, value, index);
            return index;
        }
        if (isSharedArrayBufferBrand(value)) {
            throw makeDataCloneError("SharedArrayBuffer is not supported in worker messages");
        }
        if (isArrayBufferBrand(value)) {
            if (isBufferDetached(value)) throw makeDataCloneError("ArrayBuffer is detached");
            const byteLen = abByteLengthOf(value);
            wireAccount(ctx, wireBase64Bytes(byteLen) + 16);
            const index = wireReserveNode(ctx);
            mapSetIntrinsic(ctx.seen, value, index);
            wireStoreNodeJson(
                ctx,
                index,
                '{"t":"ab","b":' + wireQuoteString(wireEncodeBytes(new makeUint8Array(value))) + "}",
            );
            return index;
        }
        if (isDataViewBrand(value)) {
            const rawBuffer = dvBufferOf(value);
            if (isSharedArrayBufferBrand(rawBuffer)) {
                throw makeDataCloneError("SharedArrayBuffer is not supported in worker messages");
            }
            if (isBufferDetached(rawBuffer)) throw makeDataCloneError("ArrayBuffer is detached");
            const offset = dvByteOffsetOf(value);
            const byteLen = dvByteLengthOf(value);
            wireAccount(ctx, wireBase64Bytes(byteLen) + 16);
            const index = wireReserveNode(ctx);
            mapSetIntrinsic(ctx.seen, value, index);
            wireStoreNodeJson(
                ctx,
                index,
                '{"t":"dv","b":' + wireQuoteString(wireEncodeBytes(new makeUint8Array(rawBuffer, offset, byteLen))) + "}",
            );
            return index;
        }
        if (isTypedArrayBrand(value)) {
            const rawBuffer = taBufferOf(value);
            if (isSharedArrayBufferBrand(rawBuffer)) {
                throw makeDataCloneError("SharedArrayBuffer is not supported in worker messages");
            }
            if (isBufferDetached(rawBuffer)) throw makeDataCloneError("ArrayBuffer is detached");
            const kindName = taTagOf(value);
            if (wireTypedArrayCtor(kindName) === null) {
                throw makeDataCloneError("Value could not be cloned");
            }
            const offset = taByteOffsetOf(value);
            const byteLen = taByteLengthOf(value);
            wireAccount(ctx, wireBase64Bytes(byteLen) + utf8Length(kindName) + 16);
            const index = wireReserveNode(ctx);
            mapSetIntrinsic(ctx.seen, value, index);
            wireStoreNodeJson(
                ctx,
                index,
                '{"t":"ta","k":'
                    + wireQuoteString(kindName)
                    + ',"b":'
                    + wireQuoteString(wireEncodeBytes(new makeUint8Array(rawBuffer, offset, byteLen)))
                    + "}",
            );
            return index;
        }
        if (isDateBrand(value)) {
            const index = wireReserveNode(ctx);
            mapSetIntrinsic(ctx.seen, value, index);
            wireStoreNodeJson(
                ctx,
                index,
                '{"t":"d","v":' + wireEncodeNumberJson(dateGetTimeIntrinsic(value)) + "}",
            );
            return index;
        }
        if (isRegExpBrand(value)) {
            const src = regExpSourceGet(value);
            const fl = regExpFlagsGet(value);
            wireAccount(ctx, wireJsonStringBytes(src) + wireJsonStringBytes(fl));
            const index = wireReserveNode(ctx);
            mapSetIntrinsic(ctx.seen, value, index);
            wireStoreNodeJson(
                ctx,
                index,
                '{"t":"r","s":' + wireQuoteString(src) + ',"f":' + wireQuoteString(fl) + "}",
            );
            return index;
        }
        if (isErrorObject(value)) {
            const errName = readOwnErrorField(value, "name", "Error");
            const errMsg = readOwnErrorField(value, "message", "");
            const stackVal = readOwnErrorField(value, "stack", null);
            wireAccount(
                ctx,
                wireJsonStringBytes(errName)
                    + wireJsonStringBytes(errMsg)
                    + (stackVal === null ? 4 : wireJsonStringBytes(stackVal)),
            );
            const index = wireReserveNode(ctx);
            mapSetIntrinsic(ctx.seen, value, index);
            wireStoreNodeJson(
                ctx,
                index,
                '{"t":"e","n":'
                    + wireQuoteString(errName || "Error")
                    + ',"m":'
                    + wireQuoteString(errMsg)
                    + ',"st":'
                    + (stackVal === null ? "null" : wireQuoteString(stackVal))
                    + "}",
            );
            return index;
        }
        if (isMapBrand(value)) {
            wireAccountEdges(ctx, mapSizeGet(value) * 2);
            const index = wireReserveNode(ctx);
            mapSetIntrinsic(ctx.seen, value, index);
            wireAccountEmitted(ctx, 16 + (index > 0 ? 1 : 0));
            const entries = [];
            const iter = mapEntriesIntrinsic(value);
            for (;;) {
                const step = mapIterProtoNext(iter);
                if (step.done) break;
                const pair = step.value;
                const kIdx = wireEncode(pair[0], ctx, depth + 1);
                const vIdx = wireEncode(pair[1], ctx, depth + 1);
                const entry = "[" + stringCtor(kIdx) + "," + stringCtor(vIdx) + "]";
                wireAccountEmitted(ctx, entry.length + (entries.length > 0 ? 1 : 0));
                arrayAppend(entries, entry);
            }
            defineDataProp(ctx.nodeJson, index, '{"t":"m","v":[' + arrayJoinIntrinsic(entries, ",") + "]}");
            return index;
        }
        if (isSetBrand(value)) {
            wireAccountEdges(ctx, setSizeGet(value));
            const index = wireReserveNode(ctx);
            mapSetIntrinsic(ctx.seen, value, index);
            wireAccountEmitted(ctx, 18 + (index > 0 ? 1 : 0));
            const items = [];
            const iter = setValuesIntrinsic(value);
            for (;;) {
                const step = setIterProtoNext(iter);
                if (step.done) break;
                const item = stringCtor(wireEncode(step.value, ctx, depth + 1));
                wireAccountEmitted(ctx, item.length + (items.length > 0 ? 1 : 0));
                arrayAppend(items, item);
            }
            defineDataProp(ctx.nodeJson, index, '{"t":"set","v":[' + arrayJoinIntrinsic(items, ",") + "]}");
            return index;
        }
        if (arrayIsArray(value)) {
            const len = value.length;
            wireAccountEdges(ctx, len);
            const index = wireReserveNode(ctx);
            mapSetIntrinsic(ctx.seen, value, index);
            wireAccountEmitted(ctx, 16 + (index > 0 ? 1 : 0));
            const items = new arrayCtor(len);
            let uStr = null;
            for (let i = 0; i < len; i += 1) {
                let item;
                if (hasOwn(value, i)) {
                    item = stringCtor(wireEncode(value[i], ctx, depth + 1));
                } else {
                    if (uStr === null) uStr = stringCtor(wireUndefinedNode(ctx));
                    item = uStr;
                }
                wireAccountEmitted(ctx, item.length + (i > 0 ? 1 : 0));
                defineDataProp(items, i, item);
            }
            defineDataProp(ctx.nodeJson, index, '{"t":"a","v":[' + arrayJoinIntrinsic(items, ",") + "]}");
            return index;
        }
        const index = wireReserveNode(ctx);
        mapSetIntrinsic(ctx.seen, value, index);
        const keys = objectKeys(value);
        wireAccountEdges(ctx, keys.length);
        wireAccountEmitted(ctx, 16 + (index > 0 ? 1 : 0));
        const entries = [];
        for (let i = 0; i < keys.length; i += 1) {
            const key = keys[i];
            wireAccount(ctx, wireJsonStringBytes(key));
            const quotedKey = wireQuoteString(key);
            const childIndex = wireEncode(value[key], ctx, depth + 1);
            const entry = "[" + quotedKey + "," + stringCtor(childIndex) + "]";
            wireAccountEmitted(ctx, utf8Length(entry) + (entries.length > 0 ? 1 : 0));
            arrayAppend(entries, entry);
        }
        defineDataProp(ctx.nodeJson, index, '{"t":"o","v":[' + arrayJoinIntrinsic(entries, ",") + "]}");
        return index;
    }

    function collectWireTransfers(transferList, ctx) {
        const list = transferList === undefined ? [] : transferList;
        if (!arrayIsArray(list)) {
            throw new makeTypeError("transferList must be an array");
        }
        const len = list.length;
        if (len > MAX_TRANSFER_LIST) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "transferList exceeds maximum length");
        }
        wireAccount(ctx, len * 24);
        const seen = new NativeSet();
        const seenHostIds = new NativeSet();
        for (let i = 0; i < len; i += 1) {
            const item = list[i];
            if (item === null || typeof item !== "object") {
                throw makeDataCloneError("Transfer list contains a value that is not transferable");
            }
            if (setHasIntrinsic(seen, item)) {
                throw makeDataCloneError("Transfer list contains duplicate entries");
            }
            setAddIntrinsic(seen, item);
            if (reflectApplyIntrinsic(weakSetHasIntrinsic, untransferableValues, [item])) {
                throw makeDataCloneError("Value is marked as untransferable");
            }
            if (isSharedArrayBufferBrand(item)) {
                throw makeDataCloneError("SharedArrayBuffer cannot be transferred");
            } else if (isMessagePortBrand(item)) {
                const state = lookupPortState(item);
                if (!state) throw makeDataCloneError("MessagePort is detached");
                if (state.host !== true || !numberIsInteger(state.hostId)) {
                    throw makeDataCloneError("MessagePort is not backed by the worker bridge");
                }
                if (state.closed) throw makeDataCloneError("MessagePort is closed");
                if (setHasIntrinsic(seenHostIds, state.hostId)) {
                    throw makeDataCloneError("Transfer list contains duplicate MessagePort");
                }
                setAddIntrinsic(seenHostIds, state.hostId);
                const slotIndex = ctx.transferIds.length;
                arrayAppend(ctx.transferIds, state.hostId);
                mapSetIntrinsic(ctx.transferPortSlots, item, slotIndex);
                arrayAppend(ctx.detachPorts, item);
            } else if (isArrayBufferBrand(item)) {
                if (isBufferDetached(item)) throw makeDataCloneError("ArrayBuffer is detached");
                if (!abTransferIntrinsic) {
                    throw makeDataCloneError("ArrayBuffer transfer is unsupported");
                }
                setAddIntrinsic(ctx.transferBuffers, item);
                arrayAppend(ctx.detachBuffers, item);
            } else {
                throw makeDataCloneError("Transfer list contains a value that is not transferable");
            }
        }
    }

    function encodeWorkerMessage(value, transferList) {
        const ctx = {
            nodeJson: [],
            nodeCount: 0,
            undefinedNode: -1,
            seen: new NativeMap(),
            transferPortSlots: new NativeMap(),
            transferIds: [],
            transferBuffers: new NativeSet(),
            detachBuffers: [],
            detachPorts: [],
            bytes: 0,
            edges: 0,
            emittedBytes: WIRE_ENVELOPE_MIN_BYTES,
        };
        collectWireTransfers(transferList, ctx);
        const root = wireEncode(value, ctx, 0);
        for (let i = 0; i < ctx.detachBuffers.length; i += 1) {
            const buf = ctx.detachBuffers[i];
            if (isBufferDetached(buf) || reflectApplyIntrinsic(weakSetHasIntrinsic, untransferableValues, [buf])) {
                throw makeDataCloneError("ArrayBuffer was detached during serialization");
            }
        }
        for (let i = 0; i < ctx.detachPorts.length; i += 1) {
            const port = ctx.detachPorts[i];
            const state = lookupPortState(port);
            if (
                !state
                || state.closed
                || state.host !== true
                || reflectApplyIntrinsic(weakSetHasIntrinsic, untransferableValues, [port])
            ) {
                throw makeDataCloneError("MessagePort was closed during serialization");
            }
        }
        const rootStr = stringCtor(root);
        if (ctx.emittedBytes - 1 + rootStr.length > MAX_WIRE_JSON_BYTES) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
        const json = '{"v":'
            + stringCtor(WIRE_VERSION)
            + ',"root":'
            + rootStr
            + ',"nodes":['
            + arrayJoinIntrinsic(ctx.nodeJson, ",")
            + "]}";
        if (utf8Length(json) > MAX_WIRE_JSON_BYTES) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
        return {
            json,
            transferIds: ctx.transferIds,
            detach() {
                for (let i = 0; i < ctx.detachBuffers.length; i += 1) {
                    abTransferIntrinsic(ctx.detachBuffers[i]);
                }
                for (let i = 0; i < ctx.detachPorts.length; i += 1) {
                    const port = ctx.detachPorts[i];
                    const state = lookupPortState(port);
                    if (state) state.closed = true;
                    weakMapRemove(portHandleStates, port);
                    markPortDetached(port);
                }
            },
        };
    }

    function accountDecodeEdges(ctx, count) {
        if (count > MAX_CLONE_EDGES || ctx.edges + count > MAX_CLONE_EDGES) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
        ctx.edges += count;
        accountCloneBytes(ctx, count * WIRE_EDGE_BYTES);
    }

    function prevalidateWireJson(json) {
        if (typeof json !== "string" || utf8Length(json) > MAX_WIRE_JSON_BYTES) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
        let depth = 0;
        let braces = 0;
        let brackets = 0;
        let commas = 0;
        let topCommas = 0;
        let nodeCommas = 0;
        let edgeCommas = 0;
        let pairCommas = 0;
        let inString = false;
        let escaped = false;
        for (let i = 0; i < json.length; i += 1) {
            const code = stringCharCodeAt(json, i);
            if (inString) {
                if (escaped) {
                    escaped = false;
                } else if (code === 0x5c) {
                    escaped = true;
                } else if (code === 0x22) {
                    inString = false;
                }
                continue;
            }
            if (code === 0x22) {
                inString = true;
            } else if (code === 0x7b) {
                depth += 1;
                braces += 1;
                if (depth > 8 || braces > MAX_CLONE_NODES + 2) {
                    throw makeDataCloneError("Structured clone value exceeds supported limits");
                }
            } else if (code === 0x5b) {
                depth += 1;
                brackets += 1;
                if (depth > 8 || brackets > MAX_CLONE_NODES + MAX_CLONE_EDGES + 2) {
                    throw makeDataCloneError("Structured clone value exceeds supported limits");
                }
            } else if (code === 0x7d || code === 0x5d) {
                depth -= 1;
                if (depth < 0) {
                    throw makeDataCloneError("Invalid worker message payload");
                }
            } else if (code === 0x2c) {
                commas += 1;
                if (commas > MAX_WIRE_COMMAS) {
                    throw makeDataCloneError("Structured clone value exceeds supported limits");
                }
                if (depth <= 2) {
                    topCommas += 1;
                    if (topCommas > MAX_CLONE_NODES + 2) {
                        throw makeDataCloneError("Structured clone value exceeds supported limits");
                    }
                } else if (depth === 3) {
                    nodeCommas += 1;
                    if (nodeCommas > MAX_CLONE_NODES * 3) {
                        throw makeDataCloneError("Structured clone value exceeds supported limits");
                    }
                } else if (depth === 4) {
                    edgeCommas += 1;
                    if (edgeCommas > MAX_CLONE_EDGES) {
                        throw makeDataCloneError("Structured clone value exceeds supported limits");
                    }
                } else {
                    pairCommas += 1;
                    if (pairCommas > MAX_CLONE_EDGES) {
                        throw makeDataCloneError("Structured clone value exceeds supported limits");
                    }
                }
            }
        }
        if (inString || depth !== 0) {
            throw makeDataCloneError("Invalid worker message payload");
        }
    }

    function wireDecodeNode(index, ctx, depth) {
        if (depth > MAX_CLONE_DEPTH) {
            throw makeDataCloneError("Structured clone value exceeds supported limits");
        }
        if (!numberIsInteger(index) || index < 0 || index >= ctx.nodes.length) {
            throw makeDataCloneError("Invalid worker message payload");
        }
        if (ctx.filled[index] === 1) return mapGetIntrinsic(ctx.cache, index);
        const node = ctx.nodes[index];
        if (node === null || typeof node !== "object") {
            throw makeDataCloneError("Invalid worker message payload");
        }
        const tag = ownOpt(node, "t");
        switch (tag) {
            case "u":
                mapSetIntrinsic(ctx.cache, index, undefined);
                ctx.filled[index] = 1;
                return undefined;
            case "z":
                mapSetIntrinsic(ctx.cache, index, null);
                ctx.filled[index] = 1;
                return null;
            case "b": {
                const boolVal = ownOpt(node, "v");
                if (typeof boolVal !== "boolean") throw makeDataCloneError("Invalid worker message payload");
                mapSetIntrinsic(ctx.cache, index, boolVal);
                ctx.filled[index] = 1;
                return boolVal;
            }
            case "n": {
                const number = wireDecodeNumber(ownOpt(node, "v"));
                mapSetIntrinsic(ctx.cache, index, number);
                ctx.filled[index] = 1;
                return number;
            }
            case "s": {
                const strVal = ownOpt(node, "v");
                if (typeof strVal !== "string") throw makeDataCloneError("Invalid worker message payload");
                accountCloneBytes(ctx, utf8Length(strVal));
                mapSetIntrinsic(ctx.cache, index, strVal);
                ctx.filled[index] = 1;
                return strVal;
            }
            case "i": {
                const words = ownOpt(node, "w");
                if (!arrayIsArray(words) || words.length > MAX_BIGINT_WIRE_WORDS) {
                    throw makeDataCloneError("Invalid worker message payload");
                }
                let magnitude = 0n;
                for (let idx = words.length - 1; idx >= 0; idx -= 1) {
                    const word = words[idx];
                    if (!numberIsInteger(word) || word < 0 || word > 0xffffffff) {
                        throw makeDataCloneError("Invalid worker message payload");
                    }
                    magnitude = (magnitude << 32n) | bigIntCtor(word);
                }
                const bigint = ownOpt(node, "neg") === true ? -magnitude : magnitude;
                accountCloneBytes(ctx, words.length * 4);
                mapSetIntrinsic(ctx.cache, index, bigint);
                ctx.filled[index] = 1;
                return bigint;
            }
            case "d": {
                const millis = wireDecodeNumber(ownOpt(node, "v"));
                const date = new NativeDate(millis);
                mapSetIntrinsic(ctx.cache, index, date);
                ctx.filled[index] = 1;
                return date;
            }
            case "r": {
                const src = ownOpt(node, "s");
                const fl = ownOpt(node, "f");
                if (typeof src !== "string" || typeof fl !== "string") {
                    throw makeDataCloneError("Invalid worker message payload");
                }
                accountCloneBytes(ctx, utf8Length(src) + utf8Length(fl));
                let regexp;
                try {
                    regexp = new NativeRegExp(src, fl);
                } catch (_err) {
                    throw makeDataCloneError("Invalid worker message payload");
                }
                mapSetIntrinsic(ctx.cache, index, regexp);
                ctx.filled[index] = 1;
                return regexp;
            }
            case "e": {
                const msg = ownOpt(node, "m");
                const errName = ownOpt(node, "n");
                const st = ownOpt(node, "st");
                if (typeof msg !== "string") throw makeDataCloneError("Invalid worker message payload");
                const nameBytes = typeof errName === "string" ? utf8Length(errName) : 5;
                accountCloneBytes(ctx, nameBytes + utf8Length(msg) + (typeof st === "string" ? utf8Length(st) : 0));
                const error = new makeError(msg);
                if (typeof errName === "string") defineDataProp(error, "name", errName);
                if (typeof st === "string") defineDataProp(error, "stack", st);
                mapSetIntrinsic(ctx.cache, index, error);
                ctx.filled[index] = 1;
                return error;
            }
            case "ab": {
                const buffer = wireDecodeArrayBuffer(ownOpt(node, "b"), ctx);
                mapSetIntrinsic(ctx.cache, index, buffer);
                ctx.filled[index] = 1;
                return buffer;
            }
            case "ta": {
                const ctor = wireTypedArrayCtor(ownOpt(node, "k"));
                const rawB64 = ownOpt(node, "b");
                if (ctor === null || typeof rawB64 !== "string") {
                    throw makeDataCloneError("Invalid worker message payload");
                }
                const estBytes = mathCeil((rawB64.length * 3) / 4);
                if (ctx.bytes + estBytes > MAX_CLONE_BYTES) {
                    throw makeDataCloneError("Structured clone value exceeds supported limits");
                }
                const bytes = wireDecodeBytes(rawB64, MAX_CLONE_BYTES - ctx.bytes);
                const rawLen = taByteLengthOf(bytes);
                if (rawLen % ctor.BYTES_PER_ELEMENT !== 0) {
                    throw makeDataCloneError("Invalid worker message payload");
                }
                accountCloneBytes(ctx, rawLen);
                const buffer = new NativeArrayBuffer(rawLen);
                typedArraySet(new makeUint8Array(buffer), bytes);
                const typed = new ctor(buffer, 0, rawLen / ctor.BYTES_PER_ELEMENT);
                mapSetIntrinsic(ctx.cache, index, typed);
                ctx.filled[index] = 1;
                return typed;
            }
            case "dv": {
                const rawB64 = ownOpt(node, "b");
                if (typeof rawB64 !== "string") throw makeDataCloneError("Invalid worker message payload");
                const estBytes = mathCeil((rawB64.length * 3) / 4);
                if (ctx.bytes + estBytes > MAX_CLONE_BYTES) {
                    throw makeDataCloneError("Structured clone value exceeds supported limits");
                }
                const bytes = wireDecodeBytes(rawB64, MAX_CLONE_BYTES - ctx.bytes);
                const rawLen = taByteLengthOf(bytes);
                accountCloneBytes(ctx, rawLen);
                const buffer = new NativeArrayBuffer(rawLen);
                typedArraySet(new makeUint8Array(buffer), bytes);
                const view = new NativeDataView(buffer, 0, rawLen);
                mapSetIntrinsic(ctx.cache, index, view);
                ctx.filled[index] = 1;
                return view;
            }
            case "a": {
                const items = ownOpt(node, "v");
                if (!arrayIsArray(items)) throw makeDataCloneError("Invalid worker message payload");
                accountDecodeEdges(ctx, items.length);
                const array = new arrayCtor(items.length);
                mapSetIntrinsic(ctx.cache, index, array);
                ctx.filled[index] = 1;
                for (let i = 0; i < items.length; i += 1) {
                    defineDataProp(array, i, wireDecodeNode(items[i], ctx, depth + 1));
                }
                return array;
            }
            case "o": {
                const entries = ownOpt(node, "v");
                if (!arrayIsArray(entries)) throw makeDataCloneError("Invalid worker message payload");
                accountDecodeEdges(ctx, entries.length);
                const object = {};
                mapSetIntrinsic(ctx.cache, index, object);
                ctx.filled[index] = 1;
                for (let i = 0; i < entries.length; i += 1) {
                    const entry = entries[i];
                    if (!arrayIsArray(entry) || entry.length !== 2 || typeof entry[0] !== "string") {
                        throw makeDataCloneError("Invalid worker message payload");
                    }
                    accountCloneBytes(ctx, utf8Length(entry[0]));
                    defineDataProp(object, entry[0], wireDecodeNode(entry[1], ctx, depth + 1));
                }
                return object;
            }
            case "m": {
                const entries = ownOpt(node, "v");
                if (!arrayIsArray(entries)) throw makeDataCloneError("Invalid worker message payload");
                accountDecodeEdges(ctx, entries.length * 2);
                const map = new NativeMap();
                mapSetIntrinsic(ctx.cache, index, map);
                ctx.filled[index] = 1;
                for (let i = 0; i < entries.length; i += 1) {
                    const entry = entries[i];
                    if (!arrayIsArray(entry) || entry.length !== 2) {
                        throw makeDataCloneError("Invalid worker message payload");
                    }
                    mapSetIntrinsic(
                        map,
                        wireDecodeNode(entry[0], ctx, depth + 1),
                        wireDecodeNode(entry[1], ctx, depth + 1),
                    );
                }
                return map;
            }
            case "set": {
                const items = ownOpt(node, "v");
                if (!arrayIsArray(items)) throw makeDataCloneError("Invalid worker message payload");
                accountDecodeEdges(ctx, items.length);
                const set = new NativeSet();
                mapSetIntrinsic(ctx.cache, index, set);
                ctx.filled[index] = 1;
                for (let i = 0; i < items.length; i += 1) {
                    setAddIntrinsic(set, wireDecodeNode(items[i], ctx, depth + 1));
                }
                return set;
            }
            case "p": {
                const slot = ownOpt(node, "v");
                const grantToken = arrayIsArray(ctx.grants) && numberIsInteger(slot) && slot >= 0 && slot < ctx.grantCount
                    ? ownOpt(ctx.grants, slot)
                    : undefined;
                if (
                    !workerPortBridge
                    || !hostPortClaim
                    || !ctx.claimed
                    || typeof grantToken !== "string"
                    || slot >= ctx.grantCount
                    || ctx.claimed[slot] === 1
                ) {
                    throw makeDataCloneError("Invalid worker message payload");
                }
                ctx.claimed[slot] = 1;
                let claimedPortId;
                try {
                    claimedPortId = hostPortClaim(grantToken);
                } catch (_err) {
                    throw makeDataCloneError("Invalid or expired MessagePort transfer grant");
                }
                if (!numberIsInteger(claimedPortId) || claimedPortId <= 0) {
                    throw makeDataCloneError("Invalid MessagePort transfer grant");
                }
                const port = new MessagePort(portConstructionToken, makeHostPortState(claimedPortId));
                mapSetIntrinsic(ctx.cache, index, port);
                ctx.filled[index] = 1;
                return port;
            }
            default:
                throw makeDataCloneError("Invalid worker message payload");
        }
    }

    function decodeWorkerMessage(input) {
        let json;
        let grants = null;
        if (typeof input === "string") {
            json = input;
        } else if (input !== null && typeof input === "object") {
            const rawWire = ownOpt(input, "wire");
            const rawGrants = ownOpt(input, "grants");
            if (typeof rawWire !== "string") {
                throw makeDataCloneError("Invalid worker message payload");
            }
            json = rawWire;
            grants = arrayIsArray(rawGrants) ? rawGrants : null;
        } else {
            throw makeDataCloneError("Invalid worker message payload");
        }
        const claimed = grants ? new NativeUint8Array(mathMin(grants.length, MAX_TRANSFER_LIST)) : null;
        const grantCount = claimed ? taLengthOf(claimed) : 0;
        try {
            if (grants && grants.length > MAX_TRANSFER_LIST) {
                throw makeDataCloneError("Invalid worker message payload");
            }
            prevalidateWireJson(json);
            let parsed;
            try {
                parsed = jsonParse(json);
            } catch (_err) {
                throw makeDataCloneError("Invalid worker message payload");
            }
            if (parsed === null || typeof parsed !== "object" || ownOpt(parsed, "v") !== WIRE_VERSION) {
                throw makeDataCloneError("Invalid worker message payload");
            }
            const parsedNodes = ownOpt(parsed, "nodes");
            const parsedRoot = ownOpt(parsed, "root");
            if (!arrayIsArray(parsedNodes) || parsedNodes.length === 0 || parsedNodes.length > MAX_CLONE_NODES) {
                throw makeDataCloneError("Invalid worker message payload");
            }
            if (!numberIsInteger(parsedRoot) || parsedRoot < 0 || parsedRoot >= parsedNodes.length) {
                throw makeDataCloneError("Invalid worker message payload");
            }
            const ctx = {
                nodes: parsedNodes,
                cache: new NativeMap(),
                filled: new NativeUint8Array(parsedNodes.length),
                bytes: 0,
                edges: 0,
                grants,
                grantCount,
                claimed,
            };
            const decoded = wireDecodeNode(parsedRoot, ctx, 0);
            for (let i = 0; i < parsedNodes.length; i += 1) {
                if (ctx.filled[i] !== 1) {
                    throw makeDataCloneError("Invalid worker message payload");
                }
            }
            return decoded;
        } finally {
            if (grants && hostPortDiscardGrants) {
                const unclaimed = [];
                const limit = mathMin(grants.length, MAX_TRANSFER_LIST);
                for (let i = 0; i < limit; i += 1) {
                    const token = ownOpt(grants, i);
                    if ((!claimed || claimed[i] !== 1) && typeof token === "string") {
                        arrayAppend(unclaimed, token);
                    }
                }
                if (unclaimed.length > 0) {
                    try {
                        hostPortDiscardGrants(unclaimed);
                    } catch (_err) {}
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Host bridge detection and worker context
    // -------------------------------------------------------------------------

    const workerPortBridge = (
        hostPortPost !== null
        && hostPortNext !== null
        && hostPortReceive !== null
        && hostPortClose !== null
    );

    const workerBridge = (
        workerPortBridge
        && hostWorkerSpawn !== null
        && hostWorkerNextEvent !== null
        && hostWorkerTerminate !== null
    );

    const hostWorkerContext = (
        host.workerContext !== null
        && typeof host.workerContext === "object"
    ) ? host.workerContext : null;

    let workerIsMainThread = true;
    let workerIsInternalThread = false;
    let workerThreadId = 0;
    let workerThreadName = "";
    let workerParentPort = null;
    let workerDataValue = null;
    let workerResourceLimits = objectFreezeIntrinsic({});

    function makePortState(host, hostId, peer) {
        const state = objectCreate(null);
        state.host = host;
        state.hostId = hostId;
        state.peer = peer;
        state.queue = [];
        state.queueBytes = 0;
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
    // spawned it was unref'd. An explicit `port.unref()`, the last listener
    // removal, or `close()` releases it again.
    function syncHostPortRef(state) {
        if (state.host !== true || !hostPortRef) return;
        hostPortRef(state.hostId, state.hasRef !== false && portHasMessageListener(state));
    }

    function copyNumberMap(input) {
        const out = {};
        if (input !== null && typeof input === "object") {
            const keys = objectKeys(input);
            for (let i = 0; i < keys.length; i += 1) {
                const key = keys[i];
                if (typeof input[key] === "number") defineDataProp(out, key, input[key]);
            }
        }
        return out;
    }

    function validateWorkerResourceLimits(input) {
        if (input === undefined || input === null) return {};
        if (typeof input !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"options.resourceLimits\" argument must be an object");
        }
        const knownKeys = ["codeRangeSizeMb", "stackSizeMb", "maxYoungGenerationSizeMb", "maxOldGenerationSizeMb"];
        const out = {};
        for (let i = 0; i < knownKeys.length; i += 1) {
            const key = knownKeys[i];
            const mb = ownOpt(input, key);
            if (mb === undefined) continue;
            const bytes = typeof mb === "number" ? mathFloor(mb * 1024 * 1024) : NaN;
            if (typeof mb !== "number" || !numberIsFinite(mb) || mb <= 0
                || !numberIsSafeInteger(bytes) || bytes < 1) {
                throw makeNodeError(makeError, "ERR_INVALID_ARG_VALUE", `options.resourceLimits.${key} must be a positive, representable number of megabytes`);
            }
            if (key !== "maxOldGenerationSizeMb") {
                throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", `options.resourceLimits.${key} is not supported`);
            }
            defineDataProp(out, key, mb);
        }
        const inputKeys = objectKeys(input);
        for (let i = 0; i < inputKeys.length; i += 1) {
            if (arrayIndexOfIntrinsic(knownKeys, inputKeys[i]) === -1) {
                throw makeNodeError(makeError, "ERR_INVALID_ARG_VALUE", "Unknown resourceLimits option");
            }
        }
        return out;
    }

    function measureWorkerValueRec(value, seen, depth) {
        if (depth > MAX_CLONE_DEPTH) return MAX_QUEUED_BYTES + 1;
        if (value === null) return 8;
        const kind = typeof value;
        if (kind === "undefined" || kind === "boolean" || kind === "number") return 8;
        if (kind === "string") return utf8Length(value);
        if (kind === "bigint") return stringCtor(value).length;
        if (kind !== "object") return 8;
        if (reflectApplyIntrinsic(weakSetHasIntrinsic, seen, [value])) return 8;
        reflectApplyIntrinsic(weakSetAddIntrinsic, seen, [value]);
        if (isSharedArrayBufferBrand(value)) return sabByteLengthOf(value);
        if (isArrayBufferBrand(value)) return abByteLengthOf(value);
        if (isDataViewBrand(value)) return 16 + measureWorkerValueRec(dvBufferOf(value), seen, depth + 1);
        if (isTypedArrayBrand(value)) return 16 + measureWorkerValueRec(taBufferOf(value), seen, depth + 1);
        if (isDateBrand(value)) return 16;
        if (isRegExpBrand(value)) {
            return 16 + utf8Length(regExpSourceGet(value)) + utf8Length(regExpFlagsGet(value));
        }
        if (isErrorObject(value)) {
            const nameLen = utf8Length(readOwnErrorField(value, "name", "Error"));
            const msgLen = utf8Length(readOwnErrorField(value, "message", ""));
            const stackVal = readOwnErrorField(value, "stack", null);
            return nameLen + msgLen + (typeof stackVal === "string" ? utf8Length(stackVal) : 0) + 16;
        }
        let total = 8;
        if (isMapBrand(value)) {
            const iter = mapEntriesIntrinsic(value);
            for (;;) {
                const step = mapIterProtoNext(iter);
                if (step.done) break;
                const pair = step.value;
                total += WIRE_EDGE_BYTES * 2
                    + measureWorkerValueRec(pair[0], seen, depth + 1)
                    + measureWorkerValueRec(pair[1], seen, depth + 1);
                if (total > MAX_QUEUED_BYTES) return MAX_QUEUED_BYTES + 1;
            }
            return total;
        }
        if (isSetBrand(value)) {
            const iter = setValuesIntrinsic(value);
            for (;;) {
                const step = setIterProtoNext(iter);
                if (step.done) break;
                total += WIRE_EDGE_BYTES + measureWorkerValueRec(step.value, seen, depth + 1);
                if (total > MAX_QUEUED_BYTES) return MAX_QUEUED_BYTES + 1;
            }
            return total;
        }
        if (arrayIsArray(value)) {
            const len = value.length;
            if (len > MAX_CLONE_EDGES) return MAX_QUEUED_BYTES + 1;
            total += len * WIRE_EDGE_BYTES;
            if (total > MAX_QUEUED_BYTES) return MAX_QUEUED_BYTES + 1;
            const keys = objectKeys(value);
            for (let i = 0; i < keys.length; i += 1) {
                const key = keys[i];
                const idx = key >>> 0;
                if (stringCtor(idx) === key && idx < 0xffffffff && idx < len) {
                    total += measureWorkerValueRec(value[idx], seen, depth + 1);
                    if (total > MAX_QUEUED_BYTES) return MAX_QUEUED_BYTES + 1;
                }
            }
            return total;
        }
        const keys = objectKeys(value);
        for (let i = 0; i < keys.length; i += 1) {
            const key = keys[i];
            total += utf8Length(key) + WIRE_EDGE_BYTES + measureWorkerValueRec(value[key], seen, depth + 1);
            if (total > MAX_QUEUED_BYTES) return MAX_QUEUED_BYTES + 1;
        }
        return total;
    }

    function measureWorkerValue(value, seen) {
        return measureWorkerValueRec(value, seen, 0);
    }

    function workerQueuePush(state, data) {
        const bytes = measureWorkerValue(data, new NativeWeakSet());
        if (state.queue.length >= MAX_QUEUED_MESSAGES) {
            throw makeNodeError(makeError, "ERR_WORKER_MESSAGE_QUEUE_FULL", "MessagePort queue is full");
        }
        if (state.queueBytes + bytes > MAX_QUEUED_BYTES) {
            throw makeNodeError(makeError, "ERR_WORKER_MESSAGE_QUEUE_FULL", "MessagePort queue byte limit exceeded");
        }
        state.queueBytes += bytes;
        arrayAppend(state.queue, { data, bytes });
    }

    function workerQueueShift(state) {
        const entry = arrayShiftIntrinsic(state.queue);
        if (entry === undefined) return undefined;
        state.queueBytes -= entry.bytes;
        return entry.data;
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
            const listenersCopy = arraySliceIntrinsic(rawListeners, 0);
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
            const copy = arraySliceIntrinsic(emitterListeners, 0);
            for (let i = 0; i < copy.length; i += 1) {
                reflectApplyIntrinsic(copy[i], port, args);
            }
        }
    }

    function startHostPortPump(port, state) {
        if (state.host !== true || state.pumping || state.closed) return;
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
                        dispatchPortEvent(port, "messageerror", { data: err, error: err });
                    }
                    return;
                }
                if (delivery === null || delivery === undefined) {
                    state.pumping = false;
                    state.started = false;
                    if (!state.closed) {
                        state.closed = true;
                        dispatchPortEvent(port, "close", {});
                    }
                    return;
                }
                let data;
                try {
                    data = decodeWorkerMessage(delivery);
                } catch (err) {
                    dispatchPortEvent(port, "messageerror", { data: err, error: err });
                    continue;
                }
                dispatchPortEvent(port, "message", workerMessageEvent(data));
            }
        };
        promiseThenIntrinsic(pump(), undefined, (error) => {
            state.pumping = false;
            state.started = false;
            scheduleMicrotask(() => { throw error; });
        });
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
            mapSetIntrinsic(state.listeners, type, arrayFilterIntrinsic(list, (item) => item !== listener));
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
            mapSetIntrinsic(state.emitterListeners, type, arrayFilterIntrinsic(list, (item) => item !== listener));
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
            const copy = arraySliceIntrinsic(list, 0);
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
            if (state.host === true) {
                const prepared = encodeWorkerMessage(value, transferList);
                hostPortPost(state.hostId, prepared.json, prepared.transferIds);
                prepared.detach();
                return;
            }
            if (!state.peer || state.peer.closed) {
                throw makeNodeError(makeError, "ERR_CLOSED_MESSAGE_PORT", "MessagePort is closed");
            }
            const prepared = prepareWorkerValue(value, transferList);
            const target = state.peer;
            workerQueuePush(target, prepared.cloned);
            prepared.detach();
            if (target.started) scheduleMicrotask(() => {
                if (!target.queue.length) return;
                const next = workerQueueShift(target);
                if (target.owner) dispatchPortEvent(target.owner, "message", workerMessageEvent(next));
            });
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
            while (state.queue.length) {
                const data = workerQueueShift(state);
                scheduleMicrotask(() => dispatchPortEvent(this, "message", workerMessageEvent(data)));
            }
        }
        close() {
            const state = portStateOf(this);
            if (state.closed) return;
            state.closed = true;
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
            defineDataProp(this, "name", name);
            defineDataProp(this, "onmessage", null);
            defineDataProp(this, "onmessageerror", null);
            const state = objectCreate(null);
            state.name = name;
            state.closed = false;
            state.listeners = [];
            state.pendingTasks = new NativeSet();
            let listeners = mapGetIntrinsic(broadcastChannels, name);
            if (listeners && setSizeGet(listeners) >= MAX_BROADCAST_SUBSCRIBERS) {
                throw makeNodeError(
                    makeError,
                    "ERR_WORKER_MESSAGE_QUEUE_FULL",
                    "BroadcastChannel subscriber limit exceeded",
                );
            }
            weakMapStore(broadcastStates, this, state);
            if (!listeners) {
                listeners = new NativeSet();
                mapSetIntrinsic(broadcastChannels, name, listeners);
            }
            setAddIntrinsic(listeners, this);
        }
        postMessage(value) {
            const state = broadcastStateOf(this);
            if (state.closed) throw makeNodeError(makeError, "ERR_CLOSED_MESSAGE_PORT", "BroadcastChannel is closed");
            const data = cloneWorkerValue(value);
            const rawBytes = measureWorkerValue(data, new NativeWeakSet());
            const taskBytes = rawBytes > MIN_BROADCAST_TASK_BYTES ? rawBytes : MIN_BROADCAST_TASK_BYTES;
            const group = mapGetIntrinsic(broadcastChannels, state.name);
            if (!group) return;
            const targets = [];
            const iter = setValuesIntrinsic(group);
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
            const clonedPayloads = new arrayCtor(targets.length);
            for (let i = 0; i < targets.length; i += 1) {
                // Snapshot the sender once, then give each channel its own
                // graph so one recipient cannot mutate another's message.
                defineDataProp(clonedPayloads, i, cloneWorkerValue(data));
            }
            for (let i = 0; i < targets.length; i += 1) {
                const { target, targetState } = targets[i];
                const task = objectCreate(null);
                task.data = clonedPayloads[i];
                task.bytes = taskBytes;
                task.cancelled = false;
                defineDataProp(clonedPayloads, i, null);
                setAddIntrinsic(targetState.pendingTasks, task);
                broadcastPendingBytes += taskBytes;
                broadcastPendingTasks += 1;
                scheduleMicrotask(() => {
                    broadcastPendingTasks -= 1;
                    if (task.cancelled) return;
                    const payload = task.data;
                    task.data = null;
                    task.cancelled = true;
                    setDeleteIntrinsic(targetState.pendingTasks, task);
                    broadcastPendingBytes -= task.bytes;
                    if (targetState.closed) return;
                    const event = workerMessageEvent(payload);
                    try {
                        if (typeof target.onmessage === "function") target.onmessage(event);
                    } finally {
                        const copy = arraySliceIntrinsic(targetState.listeners, 0);
                        for (let j = 0; j < copy.length; j += 1) {
                            reflectApplyIntrinsic(copy[j], target, [event]);
                        }
                    }
                });
            }
        }
        addEventListener(type, listener) {
            const state = broadcastStateOf(this);
            if (type === "message") arrayAppend(state.listeners, listener);
        }
        removeEventListener(type, listener) {
            const state = broadcastStateOf(this);
            if (type === "message") {
                state.listeners = arrayFilterIntrinsic(state.listeners, (item) => item !== listener);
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
                const task = step.value;
                if (!task.cancelled) {
                    task.data = null;
                    task.cancelled = true;
                    broadcastPendingBytes -= task.bytes;
                }
            }
            state.pendingTasks = new NativeSet();
            state.listeners = [];
            const group = mapGetIntrinsic(broadcastChannels, state.name);
            if (group) {
                setDeleteIntrinsic(group, this);
                if (setSizeGet(group) === 0) {
                    mapDeleteIntrinsic(broadcastChannels, state.name);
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

    function workerErrorFromEvent(event) {
        const rawMsg = ownOpt(event, "message");
        const rawName = ownOpt(event, "name");
        const rawStack = ownOpt(event, "stack");
        const rawCode = ownOpt(event, "code");
        const err = new makeError(typeof rawMsg === "string" ? rawMsg : "Worker error");
        if (typeof rawName === "string") defineDataProp(err, "name", rawName);
        if (typeof rawStack === "string") defineDataProp(err, "stack", rawStack);
        if (typeof rawCode === "string") defineDataProp(err, "code", rawCode);
        return err;
    }

    function workerUrlHref(filename) {
        if (filename === null || typeof filename !== "object") return null;
        if (typeof filename.href === "string" && typeof filename.protocol === "string") {
            return filename.href;
        }
        return null;
    }

    function normalizeWorkerEntry(filename) {
        if (typeof filename === "string") return filename;
        const href = workerUrlHref(filename);
        if (href !== null) return href;
        throw makeNodeError(
            makeTypeError,
            "ERR_INVALID_ARG_TYPE",
            "The \"filename\" argument must be of type string or an instance of URL",
        );
    }

    function copyWorkerEnv(input) {
        const out = objectCreate(null);
        if (input === null || typeof input !== "object") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                "The \"options.env\" argument must be an object",
            );
        }
        let count = 0;
        let bytes = 0;
        const keys = objectKeys(input);
        for (let i = 0; i < keys.length; i += 1) {
            const key = keys[i];
            const value = input[key];
            if (value === undefined) continue;
            const text = stringCtor(value);
            // Three bytes per UTF-16 code unit is a conservative UTF-8 bound.
            bytes += (key.length + text.length) * 3;
            if (++count > MAX_CLONE_NODES || bytes > MAX_CLONE_BYTES) {
                throw makeNodeError(makeError, "ERR_OUT_OF_RANGE", "Worker environment exceeds supported limits");
            }
            defineDataProp(out, key, text);
        }
        return out;
    }

    function normalizeStringArray(value, name) {
        if (value === undefined) return [];
        if (!arrayIsArray(value)) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "options.${name}" argument must be an array`,
            );
        }
        const out = [];
        for (let i = 0; i < value.length; i += 1) {
            arrayAppend(out, stringCtor(value[i]));
        }
        return out;
    }

    function workerStateOf(worker) {
        const state = weakMapLookup(workerHandleStates, worker);
        if (state === undefined) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                "Illegal invocation: object is not a Worker",
            );
        }
        return state;
    }

    function releaseWorkerNative(state) {
        if (state.nativeReleased) return;
        state.nativeReleased = true;
        if (hostWorkerRelease) {
            try {
                hostWorkerRelease(state.id);
            } catch (_err) {}
        }
    }

    function closeWorkerPortNative(state) {
        try {
            state.portState.closed = true;
            if (hostPortClose) {
                try { hostPortClose(state.portId); } catch (_err) {}
            }
            state.port.close();
        } catch (_err) {}
    }

    function finalizeWorker(worker, state, code) {
        if (state.exited) {
            releaseWorkerNative(state);
            return;
        }
        state.exited = true;
        state.exitCode = code;
        try {
            try {
                closeWorkerPortNative(state);
            } finally {
                releaseWorkerNative(state);
            }
        } finally {
            eeEmitIntrinsic(worker, "exit", code);
        }
    }

    async function pumpWorkerLifecycle(worker, state) {
        let pendingThrow = null;
        try {
            for (;;) {
                let event;
                try {
                    event = await hostWorkerNextEvent(state.id);
                } catch (err) {
                    if (pendingThrow === null) pendingThrow = err;
                    state.exitCode = state.exitCode === null ? 1 : state.exitCode;
                    break;
                }
                if (event === null || event === undefined) {
                    if (state.exitCode === null) state.exitCode = 0;
                    break;
                }
                try {
                    const eventType = ownOpt(event, "type");
                    if (eventType === "online") {
                        if (!state.online) {
                            state.online = true;
                            eeEmitIntrinsic(worker, "online");
                        }
                    } else if (eventType === "error") {
                        eeEmitIntrinsic(worker, "error", workerErrorFromEvent(event));
                    } else if (eventType === "exit") {
                        const rawCode = ownOpt(event, "code");
                        state.exitCode = typeof rawCode === "number" ? rawCode : 0;
                        break;
                    }
                } catch (listenerErr) {
                    if (pendingThrow === null) pendingThrow = listenerErr;
                }
            }
        } finally {
            const finalCode = state.exitCode === null ? 0 : state.exitCode;
            try {
                finalizeWorker(worker, state, finalCode);
            } catch (exitErr) {
                if (pendingThrow === null) pendingThrow = exitErr;
            }
        }
        if (pendingThrow !== null) throw pendingThrow;
    }

    function startWorkerPortForwarding(worker, state) {
        if (state.portForwarding) return;
        state.portForwarding = true;
        state.port.on("message", (value) => {
            eeEmitIntrinsic(worker, "message", value);
        });
        state.port.on("messageerror", (error) => {
            eeEmitIntrinsic(worker, "messageerror", error);
        });
    }

    class Worker extends EventEmitter {
        constructor(filename, options) {
            super();
            const entry = normalizeWorkerEntry(filename);
            const opts = options === undefined ? {} : options;
            if (opts === null || typeof opts !== "object") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"options\" argument must be of type object",
                );
            }
            const evalSource = opts.eval === true;
            if (evalSource && typeof filename !== "string") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"filename\" argument must be a string when eval is true",
                );
            }
            const rawEnv = opts.env;
            let envSnapshot;
            if (rawEnv === SHARE_ENV) {
                throw makeNodeError(
                    makeError,
                    "ERR_NOT_IMPLEMENTED",
                    "SHARE_ENV is not supported; workers inherit a cloned environment snapshot",
                );
            } else if (rawEnv !== undefined) {
                const proto = rawEnv !== null && typeof rawEnv === "object"
                    ? getPrototypeOf(rawEnv) : undefined;
                if (proto !== Object.prototype && proto !== null) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"options.env\" argument must be a plain object");
                }
                envSnapshot = copyWorkerEnv(rawEnv);
            } else {
                envSnapshot = copyWorkerEnv(processMod.env);
            }
            const resourceLimits = validateWorkerResourceLimits(opts.resourceLimits);
            const rawName = opts.name;
            const rawArgv = opts.argv;
            const rawExecArgv = opts.execArgv;
            const rawStdin = opts.stdin;
            const rawStdout = opts.stdout;
            const rawStderr = opts.stderr;
            const rawWorkerData = opts.workerData;
            const rawTransferList = opts.transferList;
            if (!workerBridge) {
                throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "Worker threads are not implemented");
            }
            const name = rawName === undefined ? "" : stringCtor(rawName);
            const argv = normalizeStringArray(rawArgv, "argv");
            const execArgv = normalizeStringArray(rawExecArgv, "execArgv");
            const stdin = rawStdin === true;
            const stdout = rawStdout === true;
            const stderr = rawStderr === true;
            const callerProvenance = captureCallerStack();
            const preparedData = encodeWorkerMessage(rawWorkerData, rawTransferList);
            let spawned;
            spawned = hostWorkerSpawn({
                entry,
                eval: evalSource,
                workerData: preparedData.json,
                env: envSnapshot,
                name,
                resourceLimits,
                argv,
                execArgv,
                stdin,
                stdout,
                stderr,
                transferPorts: preparedData.transferIds,
                callerStack: callerProvenance ? callerProvenance.stack : null,
                callerStackTruncated: callerProvenance ? callerProvenance.truncated : true,
            });
            let state;
            try {
                const spawnedId = spawned !== null && typeof spawned === "object" ? ownOpt(spawned, "id") : undefined;
                const spawnedThreadId = spawned !== null && typeof spawned === "object" ? ownOpt(spawned, "threadId") : undefined;
                const spawnedPortId = spawned !== null && typeof spawned === "object" ? ownOpt(spawned, "portId") : undefined;
                const spawnedThreadName = spawned !== null && typeof spawned === "object" ? ownOpt(spawned, "threadName") : undefined;
                const spawnedResourceLimits = spawned !== null && typeof spawned === "object" ? ownOpt(spawned, "resourceLimits") : undefined;
                if (
                    !numberIsInteger(spawnedId)
                    || !numberIsInteger(spawnedThreadId)
                    || !numberIsInteger(spawnedPortId)
                ) {
                    throw makeNodeError(makeError, "ERR_WORKER_SPAWN", "Worker host returned an invalid handle");
                }
                preparedData.detach();
                const portState = makeHostPortState(spawnedPortId);
                const port = new MessagePort(portConstructionToken, portState);
                state = objectCreate(null);
                state.id = spawnedId;
                state.portId = spawnedPortId;
                state.threadId = spawnedThreadId;
                state.threadName = typeof spawnedThreadName === "string" ? spawnedThreadName : name;
                state.resourceLimits = objectFreezeIntrinsic(copyNumberMap(spawnedResourceLimits));
                state.port = port;
                state.portState = portState;
                state.exited = false;
                state.nativeReleased = false;
                state.exitCode = null;
                state.online = false;
                state.ref = true;
                state.terminatePromise = null;
                state.portForwarding = false;
                weakMapStore(workerHandleStates, this, state);
            } catch (err) {
                const spawnedId = spawned !== null && typeof spawned === "object" ? ownOpt(spawned, "id") : undefined;
                if (numberIsInteger(spawnedId)) {
                    if (hostWorkerTerminate) {
                        try {
                            promiseThenIntrinsic(
                                hostWorkerTerminate(spawnedId),
                                () => {
                                    if (hostWorkerRelease) {
                                        try { hostWorkerRelease(spawnedId); } catch (_e) {}
                                    }
                                },
                            );
                        } catch (_e) {}
                    }
                }
                throw err;
            }
            promiseThenIntrinsic(pumpWorkerLifecycle(this, state), undefined, (err) => {
                scheduleMicrotask(() => { throw err; });
            });
        }

        on(type, listener) {
            super.on(type, listener);
            if (type === "message" || type === "messageerror") {
                startWorkerPortForwarding(this, workerStateOf(this));
            }
            return this;
        }

        addListener(type, listener) {
            return this.on(type, listener);
        }

        prependListener(type, listener) {
            super.prependListener(type, listener);
            if (type === "message" || type === "messageerror") {
                startWorkerPortForwarding(this, workerStateOf(this));
            }
            return this;
        }

        get threadId() {
            return workerStateOf(this).threadId;
        }

        get threadName() {
            return workerStateOf(this).threadName;
        }

        get resourceLimits() {
            return workerStateOf(this).resourceLimits;
        }

        postMessage(value, transferList) {
            const state = workerStateOf(this);
            if (state.exited) {
                throw makeNodeError(makeError, "ERR_WORKER_NOT_RUNNING", "Worker is not running");
            }
            state.port.postMessage(value, transferList);
        }

        terminate() {
            const state = workerStateOf(this);
            if (state.exited) return promiseResolveIntrinsic(state.exitCode === null ? 0 : state.exitCode);
            if (state.terminatePromise !== null) return state.terminatePromise;
            state.terminatePromise = (async () => {
                const code = await hostWorkerTerminate(state.id);
                if (!state.exited) finalizeWorker(this, state, typeof code === "number" ? code : 0);
                return typeof code === "number" ? code : 0;
            })();
            return state.terminatePromise;
        }

        ref() {
            const state = workerStateOf(this);
            state.ref = true;
            state.portState.hasRef = true;
            if (workerBridge && hostWorkerRef) hostWorkerRef(state.id, true);
            return this;
        }

        unref() {
            const state = workerStateOf(this);
            state.ref = false;
            state.portState.hasRef = false;
            if (workerBridge && hostWorkerRef) hostWorkerRef(state.id, false);
            return this;
        }

        hasRef() {
            return workerStateOf(this).ref;
        }
    }

    function receiveMessageOnPort(port) {
        if (!isMessagePortBrand(port)) throw new makeTypeError("port must be a MessagePort");
        const state = lookupPortState(port);
        if (!state) return undefined;
        if (state.host === true) {
            if (state.closed || !hostPortReceive) return undefined;
            let delivery;
            try {
                delivery = hostPortReceive(state.hostId);
            } catch (_err) {
                return undefined;
            }
            if (delivery === null || delivery === undefined) return undefined;
            return { message: decodeWorkerMessage(delivery) };
        }
        if (state.queue.length === 0) return undefined;
        return { message: workerQueueShift(state) };
    }
    function markAsUncloneable(value) {
        if (value === null || typeof value !== "object") throw new makeTypeError("value must be an object");
        reflectApplyIntrinsic(weakSetAddIntrinsic, uncloneableValues, [value]);
    }
    function markAsUntransferable(value) {
        if (value === null || typeof value !== "object") throw new makeTypeError("value must be an object");
        reflectApplyIntrinsic(weakSetAddIntrinsic, untransferableValues, [value]);
    }
    function isMarkedAsUntransferable(value) {
        return value !== null && typeof value === "object"
            && reflectApplyIntrinsic(weakSetHasIntrinsic, untransferableValues, [value]);
    }
    function setEnvironmentData(key, value) {
        if (hostEnvironmentSet) {
            const envKey = stringCtor(key);
            if (value === undefined) {
                hostEnvironmentSet(envKey, undefined);
                return;
            }
            const prepared = encodeWorkerMessage(value);
            hostEnvironmentSet(envKey, prepared.json);
            prepared.detach();
            return;
        }
        if (value === undefined) mapDeleteIntrinsic(workerEnvironmentData, key);
        else mapSetIntrinsic(workerEnvironmentData, key, cloneWorkerValue(value));
    }
    function getEnvironmentData(key) {
        if (hostEnvironmentGet) {
            const json = hostEnvironmentGet(stringCtor(key));
            if (json === undefined || json === null) return undefined;
            return typeof json === "string" ? decodeWorkerMessage(json) : json;
        }
        if (!mapHasIntrinsic(workerEnvironmentData, key)) return undefined;
        return cloneWorkerValue(mapGetIntrinsic(workerEnvironmentData, key));
    }

    function initWorkerContext() {
        if (hostWorkerContext === null) return;
        workerIsMainThread = false;
        workerIsInternalThread = ownOpt(hostWorkerContext, "isInternalThread") === true;
        const ctxThreadId = ownOpt(hostWorkerContext, "threadId");
        workerThreadId = numberIsInteger(ctxThreadId) ? ctxThreadId : 0;
        const ctxThreadName = ownOpt(hostWorkerContext, "threadName");
        workerThreadName = typeof ctxThreadName === "string" ? ctxThreadName : "";
        const ctxWorkerDataJson = ownOpt(hostWorkerContext, "workerDataJson");
        if (typeof ctxWorkerDataJson === "string") {
            workerDataValue = decodeWorkerMessage({
                wire: ctxWorkerDataJson,
                grants: ownOpt(hostWorkerContext, "workerDataGrants"),
            });
        } else if (hasOwn(hostWorkerContext, "workerData")) {
            workerDataValue = ownOpt(hostWorkerContext, "workerData");
        }
        workerResourceLimits = objectFreezeIntrinsic(copyNumberMap(ownOpt(hostWorkerContext, "resourceLimits")));
        const ctxParentPortId = ownOpt(hostWorkerContext, "parentPortId");
        if (workerPortBridge && numberIsInteger(ctxParentPortId)) {
            workerParentPort = new MessagePort(portConstructionToken, makeHostPortState(ctxParentPortId));
        }
        const ctxEnv = ownOpt(hostWorkerContext, "environment");
        if (
            !hostEnvironmentGet
            && ctxEnv !== null
            && typeof ctxEnv === "object"
        ) {
            const keys = objectKeys(ctxEnv);
            for (let i = 0; i < keys.length; i += 1) {
                const key = keys[i];
                const json = ctxEnv[key];
                if (typeof json === "string") mapSetIntrinsic(workerEnvironmentData, key, decodeWorkerMessage(json));
            }
        }
    }

    const locks = Object.freeze({
        request() {
            throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "locks.request is not implemented");
        },
    });

    initWorkerContext();

    const workerThreadsMod = {
        BroadcastChannel, MessageChannel, MessagePort, SHARE_ENV, Worker,
        getEnvironmentData, isInternalThread: workerIsInternalThread, isMainThread: workerIsMainThread,
        isMarkedAsUntransferable, locks,
        markAsUncloneable, markAsUntransferable,
        moveMessagePortToContext() { throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "moveMessagePortToContext is not implemented"); },
        parentPort: workerParentPort,
        postMessageToThread() { throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "postMessageToThread is not implemented"); },
        receiveMessageOnPort, resourceLimits: workerResourceLimits, setEnvironmentData,
        threadId: workerThreadId, threadName: workerThreadName, workerData: workerDataValue,
    };
    // The native V8 host owns a separate clone/transfer implementation, so it
    // needs the shared marking sets. Expose them through a non-enumerable
    // symbol rather than adding public exports.
    Object.defineProperty(workerThreadsMod, Symbol.for("vaeljs.worker_threads.internal"), {
        value: Object.freeze({
            isUncloneable(value) {
                return value !== null && typeof value === "object"
                    && reflectApplyIntrinsic(weakSetHasIntrinsic, uncloneableValues, [value]);
            },
            isUntransferable(value) {
                return value !== null && typeof value === "object"
                    && reflectApplyIntrinsic(weakSetHasIntrinsic, untransferableValues, [value]);
            },
        }),
        enumerable: false,
        configurable: false,
        writable: false,
    });
