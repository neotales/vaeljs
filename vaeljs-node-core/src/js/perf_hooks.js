    // -------------------------------------------------------------------------
    // node:perf_hooks (Shared: V8 & Lite; monitorEventLoopDelay needs timers)
    //
    // All mutable internal state is reached through bootstrap-captured
    // intrinsics (`bootProtos.*`, `bootArraySort`, `makeSet`/`makeMap` and the
    // `bootSet*` helpers captured in `node_compat.js`) so that guest code
    // replacing `Array.prototype.push`, `Set.prototype[Symbol.iterator]`,
    // `String.prototype.replace`, etc. cannot drop, spoof, or reorder
    // timeline entries or observer deliveries (NPERF-01). The timeline is a
    // fixed-size ring buffer: eviction at the 10k cap is O(1) instead of the
    // old `Array.prototype.shift()` memmove (NPERF-03/06), and entries are
    // returned sorted by `startTime` like Node (NPERF-12).
    // -------------------------------------------------------------------------
    const MAX_PERF_ENTRIES = 10000;
    const PERF_ENTRY_TOKEN = {};
    const perfArrayPush = bootProtos.arrayPushIntrinsic;
    const perfArraySlice = bootProtos.arraySliceIntrinsic;
    const perfArrayFilter = bootProtos.arrayFilterIntrinsic;
    const perfSetHas = bootProtos.setHasIntrinsic;
    const perfSetAdd = bootProtos.setAddIntrinsic;
    const perfSetDelete = bootProtos.setDeleteIntrinsic;
    const perfSetClear = fnCallBind(makeSet.prototype.clear);
    const perfSetValues = bootProtos.setValuesIntrinsic;
    const perfSetIterNext = bootProtos.setIterProtoNext;
    const perfMapGet = bootProtos.mapGetIntrinsic;
    const perfMapSet = bootProtos.mapSetIntrinsic;
    const perfMapEntries = bootProtos.mapEntriesIntrinsic;
    const perfMapIterNext = bootProtos.mapIterProtoNext;
    // Bootstrap-captured intrinsics (REV-8): resolved once at factory time,
    // zero live globals, so guest replacement of Math/Number/BigInt/etc.
    // cannot affect perf internals.
    const perfMathFloor = mathFloor;
    const perfMathMax = mathMax;
    const perfMathMin = mathMin;
    const perfMathLog = Math.log;
    const perfMathPow = Math.pow;
    const perfMathSqrt = Math.sqrt;
    const perfMathCeil = Math.ceil;
    const perfMathRound = Math.round;
    const perfMathLN2 = Math.LN2;
    const perfNumberCoerce = numberCoerce;
    const perfBigIntCtor = BigIntCtor;
    const perfReflectApply = reflectApplyIntrinsic;
    const perfMaxSafeInteger = Number.MAX_SAFE_INTEGER;
    // Real runtime `structuredClone`, resolved at call time: the factory
    // runs before `install_web_globals` installs the global, so the binder
    // in node_compat.js (`bindNodeStructuredClone`, wired through the
    // web-globals bag like `bindDOMException`) fills this in late.
    function perfResolvedStructuredClone() {
        return typeof resolvedStructuredClone === "function" ? resolvedStructuredClone : null;
    }
    // Bootstrap capture: never read mutable global `Object.prototype` at
    // call time (a tampered prototype chain must not reclassify objects).
    const perfObjectPrototype = Object.prototype;

    function perfDataCloneError() {
        const err = makeNodeError(makeError, "DataCloneError", "The provided value cannot be cloned.");
        defineDataProp(err, "name", "DataCloneError");
        defineDataProp(err, "code", 25);
        return err;
    }

    // Fallback clone for minimal builds without web globals. Hardened:
    // identity cycles via a bootstrap Map (`seen`, O(1) hits instead of an
    // O(N^2) linear scan), every property installed with `defineDataProp`
    // (never `out[key] = ...`, which would mutate `__proto__` or fire a
    // setter planted on Object.prototype/Array.prototype), sparse arrays
    // cloned by own keys only (never a dense 0..length walk), and bounded
    // depth/node budgets so a hostile detail cannot exhaust the stack.
    const MAX_CLONE_DEPTH = 64;
    const MAX_CLONE_NODES = 10000;
    function perfCloneDetailFallback(value, seen, budget, depth) {
        if (depth > MAX_CLONE_DEPTH) throw perfDataCloneError();
        budget.nodes++;
        if (budget.nodes > MAX_CLONE_NODES) throw perfDataCloneError();
        if (value === null) return null;
        const t = typeof value;
        if (t === "function" || t === "symbol") throw perfDataCloneError();
        if (t !== "object") return value;
        const already = perfMapGet(seen, value);
        if (already !== undefined) return already;
        if (arrayIsArray(value)) {
            const len = value.length;
            if (typeof len !== "number" || !numberIsFinite(len) || len < 0 || len > MAX_CLONE_NODES) {
                throw perfDataCloneError();
            }
            const out = [];
            perfMapSet(seen, value, out);
            const keys = objectKeys(value);
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                defineDataProp(out, key, perfCloneDetailFallback(value[key], seen, budget, depth + 1));
            }
            // `length` is an own non-configurable array data property, so
            // it cannot go through defineDataProp; a minimal descriptor
            // updates only its value (no prototype setter is consulted).
            if (out.length < len) objectDefineProperty(out, "length", { __proto__: null, value: len });
            return out;
        }
        const proto = getPrototypeOf(value);
        if (proto !== perfObjectPrototype && proto !== null) throw perfDataCloneError();
        const out = proto === null ? objectCreate(null) : {};
        perfMapSet(seen, value, out);
        const keys = objectKeys(value);
        for (let i = 0; i < keys.length; i++) {
            const key = keys[i];
            defineDataProp(out, key, perfCloneDetailFallback(value[key], seen, budget, depth + 1));
        }
        return out;
    }

    function perfCloneDetail(value) {
        if (value === undefined) return undefined;
        const cloneFn = perfResolvedStructuredClone();
        if (cloneFn !== null) {
            return perfReflectApply(cloneFn, undefined, [value]);
        }
        return perfCloneDetailFallback(value, new makeMap(), { nodes: 0 }, 0);
    }

    const perfHrtimeMs = typeof host.processHrtimeMs === "function"
        ? () => host.processHrtimeMs()
        : null;

    function perfNowMs() {
        // `processHrtimeMs` returns milliseconds since the shared process
        // epoch directly, with no string/BigInt round-trip (NPERF-04). The
        // epoch is process-wide, so `now()` is process-relative in workers
        // too (NPERF-10).
        if (perfHrtimeMs !== null) return perfHrtimeMs();
        return perfNumberCoerce(perfBigIntCtor(host.processHrtimeNanos())) / 1e6;
    }

    const perfTimeOrigin = typeof host.processEpochMs === "function"
        ? host.processEpochMs()
        : dateNow() - perfNowMs();

    // Fixed-size ring buffer of timeline entries in insertion order.
    const perfBuf = [];
    let perfHead = 0;
    let perfCount = 0;
    let perfResourceCount = 0;
    let perfResourceLimit = Infinity;

    function perfInsert(entry) {
        let evicted = null;
        if (perfCount < MAX_PERF_ENTRIES) {
            perfBuf[(perfHead + perfCount) % MAX_PERF_ENTRIES] = entry;
            perfCount++;
        } else {
            evicted = perfBuf[perfHead];
            perfBuf[perfHead] = entry;
            perfHead = (perfHead + 1) % MAX_PERF_ENTRIES;
        }
        if (entry.entryType === "resource") perfResourceCount++;
        if (evicted !== null && evicted.entryType === "resource") perfResourceCount--;
        return evicted;
    }

    function perfAt(index) {
        return perfBuf[(perfHead + index) % MAX_PERF_ENTRIES];
    }

    function perfLogicalEntries() {
        const out = [];
        for (let i = 0; i < perfCount; i++) out[i] = perfAt(i);
        return out;
    }

    function perfSortedEntries() {
        const out = perfLogicalEntries();
        bootArraySort(out, (a, b) => {
            const d = a.startTime - b.startTime;
            return d < 0 ? -1 : d > 0 ? 1 : 0;
        });
        return out;
    }

    function perfRetain(predicate) {
        let write = 0;
        for (let read = 0; read < perfCount; read++) {
            const entry = perfAt(read);
            if (predicate(entry)) {
                if (write !== read) {
                    perfBuf[(perfHead + write) % MAX_PERF_ENTRIES] = entry;
                }
                write++;
            }
        }
        for (let i = write; i < perfCount; i++) {
            perfBuf[(perfHead + i) % MAX_PERF_ENTRIES] = undefined;
        }
        perfCount = write;
        perfResourceCount = 0;
        for (let i = 0; i < perfCount; i++) {
            if (perfAt(i).entryType === "resource") perfResourceCount++;
        }
    }

    const perfObservers = new makeSet();
    let perfFunctionObservers = 0;

    function perfForEachObserver(fn) {
        const iterator = perfSetValues(perfObservers);
        let step;
        while (!(step = perfSetIterNext(iterator)).done) {
            fn(step.value);
        }
    }

    function perfIllegalConstructor() {
        return makeNodeError(makeTypeError, "ERR_ILLEGAL_CONSTRUCTOR", "Illegal constructor");
    }

    class PerformanceEntry {
        #name;
        #entryType;
        #startTime;
        #duration;
        #detail;

        constructor(name, entryType, startTime, duration, detail, token) {
            if (token !== PERF_ENTRY_TOKEN) throw perfIllegalConstructor();
            this.#name = name;
            this.#entryType = entryType;
            this.#startTime = startTime;
            this.#duration = duration;
            this.#detail = detail === undefined ? null : detail;
        }

        get name() { return this.#name; }
        get entryType() { return this.#entryType; }
        get startTime() { return this.#startTime; }
        get duration() { return this.#duration; }
        get detail() { return this.#detail; }

        toJSON() {
            return {
                name: this.#name,
                entryType: this.#entryType,
                startTime: this.#startTime,
                duration: this.#duration,
                detail: this.#detail,
            };
        }
    }

    function perfTimestampError(value) {
        return makeNodeError(
            makeTypeError,
            "ERR_PERFORMANCE_INVALID_TIMESTAMP",
            `${stringCoerce(value)} is not a valid timestamp`,
        );
    }

    class PerformanceMark extends PerformanceEntry {
        constructor(name, options) {
            const opts = options && typeof options === "object" ? options : {};
            const optStart = ownOpt(opts, "startTime");
            let startTime;
            if (optStart !== undefined) {
                // Node accepts NaN/Infinity start times (recording NaN /
                // Infinity) but rejects negatives (NPERF-16).
                startTime = perfNumberCoerce(optStart);
                if (startTime < 0) throw perfTimestampError(optStart);
            } else {
                startTime = perfNowMs();
            }
            super(stringCoerce(name), "mark", startTime, 0, perfCloneDetail(ownOpt(opts, "detail")), PERF_ENTRY_TOKEN);
        }
    }

    class PerformanceMeasure extends PerformanceEntry {
        constructor(name, startTime, duration, detail) {
            super(stringCoerce(name), "measure", startTime, duration, perfCloneDetail(detail), PERF_ENTRY_TOKEN);
        }
    }

    class PerformanceResourceTiming extends PerformanceEntry {
        #initiatorType;
        #deliveryType;
        #nextHopProtocol;
        #transferSize;
        #encodedBodySize;
        #decodedBodySize;

        constructor(name, startTime, duration, initiatorType, sizes, token) {
            if (token !== PERF_ENTRY_TOKEN) throw perfIllegalConstructor();
            super(name, "resource", startTime, duration, null, PERF_ENTRY_TOKEN);
            const sz = sizes && typeof sizes === "object" ? sizes : {};
            this.#initiatorType = initiatorType === undefined ? "" : initiatorType;
            this.#deliveryType = sz.deliveryType === undefined ? "" : sz.deliveryType;
            this.#nextHopProtocol = sz.nextHopProtocol === undefined ? "" : sz.nextHopProtocol;
            this.#transferSize = sz.transferSize === undefined ? 0 : sz.transferSize;
            this.#encodedBodySize = sz.encodedBodySize === undefined ? 0 : sz.encodedBodySize;
            this.#decodedBodySize = sz.decodedBodySize === undefined ? 0 : sz.decodedBodySize;
        }

        get initiatorType() { return this.#initiatorType; }
        get deliveryType() { return this.#deliveryType; }
        get nextHopProtocol() { return this.#nextHopProtocol; }
        get transferSize() { return this.#transferSize; }
        get encodedBodySize() { return this.#encodedBodySize; }
        get decodedBodySize() { return this.#decodedBodySize; }
        get serverTiming() { return []; }
        get workerStart() { return 0; }
        get fetchStart() { return this.startTime; }
        get domainLookupStart() { return this.startTime; }
        get domainLookupEnd() { return this.startTime; }
        get connectStart() { return this.startTime; }
        get connectEnd() { return this.startTime; }
        get secureConnectionStart() { return this.startTime; }
        get redirectStart() { return this.startTime; }
        get redirectEnd() { return this.startTime; }
        get requestStart() { return this.startTime; }
        get responseStart() { return this.startTime + this.duration; }
        get responseEnd() { return this.startTime + this.duration; }

        toJSON() {
            const out = super.toJSON();
            out.initiatorType = this.#initiatorType;
            out.deliveryType = this.#deliveryType;
            out.nextHopProtocol = this.#nextHopProtocol;
            out.transferSize = this.#transferSize;
            out.encodedBodySize = this.#encodedBodySize;
            out.decodedBodySize = this.#decodedBodySize;
            return out;
        }
    }

    class PerformanceObserverEntryList {
        #entries;

        constructor(entries, token) {
            if (token !== PERF_ENTRY_TOKEN) throw perfIllegalConstructor();
            this.#entries = perfArraySlice(entries);
        }

        getEntries() {
            return perfArraySlice(this.#entries);
        }

        getEntriesByType(type) {
            const t = stringCoerce(type);
            return perfArrayFilter(this.#entries, (e) => e.entryType === t);
        }

        getEntriesByName(name, type) {
            const n = stringCoerce(name);
            const t = type !== undefined ? stringCoerce(type) : null;
            return perfArrayFilter(this.#entries, (e) => e.name === n && (t === null || e.entryType === t));
        }
    }

    const PERF_SUPPORTED_ENTRY_TYPES = objectFreeze([
        "dns",
        "function",
        "gc",
        "http",
        "http2",
        "mark",
        "measure",
        "net",
        "quic",
        "resource",
    ]);

    // Private observer state (SEC-H7): dispatch state and callbacks live
    // only in this WeakMap. No underscored dispatch helpers are exposed
    // on the prototype for guest code to abuse.
    const perfObserverStates = new makeWeakMap();

    function perfObserverStateOf(obs) {
        let state;
        try {
            state = weakMapGet(perfObserverStates, obs);
        } catch {
            state = undefined;
        }
        if (state === undefined) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_THIS", "Illegal invocation: receiver is not a PerformanceObserver");
        }
        return state;
    }

    function perfObsStateIf(obs) {
        try {
            return weakMapGet(perfObserverStates, obs);
        } catch {
            return undefined;
        }
    }

    function perfObsObserves(obs, type) {
        const state = perfObsStateIf(obs);
        return state !== undefined && perfSetHas(state.entryTypes, type);
    }

    function perfObsSyncFunctionCount(obs, wasFunction) {
        const state = perfObsStateIf(obs);
        if (state === undefined) return;
        const isFunction = perfSetHas(state.entryTypes, "function");
        if (isFunction && !wasFunction) perfFunctionObservers++;
        else if (wasFunction && !isFunction && perfFunctionObservers > 0) perfFunctionObservers--;
    }

    function perfObsEnqueue(obs, entry) {
        const state = perfObsStateIf(obs);
        if (state === undefined) return;
        perfArrayPush(state.buffer, entry);
        // Bound the pending buffer (NPERF-07): drop the oldest entries
        // past the timeline cap instead of retaining an unbounded burst.
        let pending = state.buffer.length - state.bufHead;
        if (pending > MAX_PERF_ENTRIES) {
            state.bufHead = state.buffer.length - MAX_PERF_ENTRIES;
            pending = MAX_PERF_ENTRIES;
        }
        if (state.bufHead >= 4096) {
            state.buffer = perfArraySlice(state.buffer, state.bufHead);
            state.bufHead = 0;
        }
        if (!state.scheduled && pending > 0) {
            state.scheduled = true;
            const flush = () => {
                state.scheduled = false;
                if (!state.connected || state.buffer.length - state.bufHead === 0) return;
                let batch;
                if (state.bufHead === 0) {
                    batch = state.buffer;
                    state.buffer = [];
                } else {
                    batch = perfArraySlice(state.buffer, state.bufHead);
                    state.buffer = [];
                }
                state.bufHead = 0;
                state.callback(new PerformanceObserverEntryList(batch, PERF_ENTRY_TOKEN), obs);
            };
            // Node delivers observer callbacks from the check phase
            // (setImmediate), not a microtask (NPERF-11).
            if (timersMod !== null && typeof timersMod.setImmediate === "function") {
                timersMod.setImmediate(flush);
            } else {
                scheduleMicrotask(flush);
            }
        }
    }

    class PerformanceObserver {
        constructor(callback) {
            if (typeof callback !== "function") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"callback\" argument must be of type function",
                );
            }
            weakMapSet(perfObserverStates, this, {
                callback,
                entryTypes: new makeSet(),
                buffer: [],
                bufHead: 0,
                scheduled: false,
                connected: false,
            });
        }

        static get supportedEntryTypes() {
            return PERF_SUPPORTED_ENTRY_TYPES;
        }

        observe(options) {
            const state = perfObserverStateOf(this);
            if (!options || typeof options !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
            }
            const entryTypes = ownOpt(options, "entryTypes");
            const type = ownOpt(options, "type");
            if (entryTypes !== undefined && type !== undefined) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "Cannot specify both entryTypes and type");
            }
            const wasFunction = state.connected && perfSetHas(state.entryTypes, "function");
            let bufferedType = null;
            if (arrayIsArray(entryTypes)) {
                if (entryTypes.length === 0) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "entryTypes must not be empty");
                }
                const names = [];
                for (let i = 0; i < entryTypes.length; i++) {
                    perfArrayPush(names, stringCoerce(entryTypes[i]));
                }
                perfSetClear(state.entryTypes);
                for (let i = 0; i < names.length; i++) {
                    perfSetAdd(state.entryTypes, names[i]);
                }
            } else if (typeof type === "string") {
                perfSetAdd(state.entryTypes, type);
                if (ownOpt(options, "buffered")) bufferedType = type;
            } else {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.entryTypes or options.type is required");
            }
            state.connected = true;
            perfSetAdd(perfObservers, this);
            perfObsSyncFunctionCount(this, wasFunction);
            if (bufferedType !== null) {
                const matched = perfArrayFilter(
                    perfSortedEntries(),
                    (e) => e.entryType === bufferedType,
                );
                for (let i = 0; i < matched.length; i++) perfObsEnqueue(this, matched[i]);
            }
        }

        disconnect() {
            const state = perfObserverStateOf(this);
            if (state.connected && perfSetHas(state.entryTypes, "function") && perfFunctionObservers > 0) {
                perfFunctionObservers--;
            }
            state.connected = false;
            perfSetClear(state.entryTypes);
            state.buffer = [];
            state.bufHead = 0;
            perfSetDelete(perfObservers, this);
        }

        takeRecords() {
            const state = perfObserverStateOf(this);
            const out = perfArraySlice(state.buffer, state.bufHead);
            state.buffer = [];
            state.bufHead = 0;
            return out;
        }
    }

    function recordPerfEntry(entry) {
        perfInsert(entry);
        perfForEachObserver((obs) => {
            if (perfObsObserves(obs, entry.entryType)) perfObsEnqueue(obs, entry);
        });
        if (entry.entryType === "resource") perfEnforceResourceLimit();
    }

    function perfEnforceResourceLimit() {
        if (perfResourceCount <= perfResourceLimit) return;
        const handler = performanceObj.onresourcetimingbufferfull;
        let dropped = entryToDropResource();
        while (dropped !== null && perfResourceCount > perfResourceLimit) {
            const victim = dropped;
            perfRetain((e) => e !== victim);
            dropped = entryToDropResource();
        }
        if (typeof handler === "function") {
            try {
                handler.call(performanceObj, {});
            } catch {
                // A throwing buffer-full handler must not break recording.
            }
        }
    }

    function entryToDropResource() {
        for (let i = 0; i < perfCount; i++) {
            const e = perfAt(i);
            if (e.entryType === "resource") return e;
        }
        return null;
    }

    function deliverFunctionEntry(entry) {
        perfForEachObserver((obs) => {
            if (perfObsObserves(obs, "function")) perfObsEnqueue(obs, entry);
        });
    }

    function missingMarkError(name) {
        const message = `The "${name}" performance mark has not been set`;
        if (resolvedDOMException !== null && resolvedDOMException !== undefined) {
            try {
                return new resolvedDOMException(message, "SyntaxError");
            } catch {
                // Fall through to the coded Error below.
            }
        }
        const err = makeNodeError(makeError, "ERR_INVALID_PERFORMANCE_MARK", message);
        defineDataProp(err, "name", "SyntaxError");
        defineDataProp(err, "code", 12);
        return err;
    }

    function resolveMarkTimestamp(markOrTime) {
        if (typeof markOrTime === "number") {
            if (markOrTime < 0) throw perfTimestampError(markOrTime);
            return markOrTime;
        }
        const name = stringCoerce(markOrTime);
        if (name === "navigation") return 0;
        for (let i = perfCount - 1; i >= 0; i--) {
            const entry = perfAt(i);
            if (entry.entryType === "mark" && entry.name === name) {
                return entry.startTime;
            }
        }
        throw missingMarkError(name);
    }

    // Histograms created by `createHistogram`/`importHistogram` carry a
    // private HistogramCore in this WeakMap; snapshots and lookalikes do
    // not (Node v26 behaviour). `timerify` records into the private core
    // directly, so replacing `histogram.record` on the wrapper can never
    // break (or be invoked by) timing delivery.
    const histogramCores = new makeWeakMap();

    function histogramCoreOf(hist) {
        try {
            return weakMapGet(histogramCores, hist);
        } catch {
            return undefined;
        }
    }

    function timerifyFn(fn, options) {
        if (typeof fn !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"fn\" argument must be of type function");
        }
        let histCore = null;
        if (options !== undefined && options !== null) {
            if (typeof options !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
            }
            const histOpt = ownOpt(options, "histogram");
            if (histOpt !== undefined) {
                const core = histogramCoreOf(histOpt);
                if (core === undefined) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        "The \"options.histogram\" property must be an instance of RecordableHistogram.",
                    );
                }
                histCore = core;
            }
        }
        return function timerified(...args) {
            // Node records nothing at all when no `function` observer is
            // connected and no histogram was supplied, and never inserts
            // these entries into the timeline (NPERF-03).
            if (perfFunctionObservers === 0 && histCore === null) {
                return perfReflectApply(fn, this, args);
            }
            const recordTiming = (start) => {
                const durationMs = perfNowMs() - start;
                if (histCore !== null) {
                    histCore.recordValue(perfMathRound(perfMathMax(durationMs, 0) * 1e6));
                }
                if (perfFunctionObservers > 0) {
                    deliverFunctionEntry(new PerformanceEntry(
                        fn.name || "(anonymous)", "function", start, durationMs, undefined, PERF_ENTRY_TOKEN,
                    ));
                }
            };
            const start = perfNowMs();
            // Node records nothing when the wrapped function throws sync.
            const result = perfReflectApply(fn, this, args);
            // Native-Promise-only async tracking (verified on Node v26):
            // brand-check with `host.utilIsPromise` (internal slot), never
            // duck-type `.then`. A custom thenable is treated
            // synchronously: recorded immediately and returned unchanged
            // (its `.then` is never read or called by timerify).
            let isNativePromise = false;
            try {
                isNativePromise = typeof host.utilIsPromise === "function"
                    && host.utilIsPromise(result) === true;
            } catch {
                isNativePromise = false;
            }
            if (!isNativePromise) {
                recordTiming(start);
                return result;
            }
            const onFulfilled = (value) => {
                recordTiming(start);
                return value;
            };
            const onRejected = (reason) => {
                recordTiming(start);
                throw reason;
            };
            // Species-free reaction attach returning the DERIVED promise:
            // the original is marked handled by the attach, so only the
            // returned derived promise can emit `unhandledRejection` when
            // the caller ignores it (Node v26 behaviour, exactly one
            // event). Rethrowing in `onRejected` propagates the rejection
            // to the caller's derived promise instead of swallowing it.
            try {
                if (typeof host.utilAttachPromiseReactionDerived === "function") {
                    const derived = host.utilAttachPromiseReactionDerived(result, onFulfilled, onRejected);
                    if (derived !== null && derived !== undefined) return derived;
                }
            } catch {
                // Fall through to the handled-mark attach below.
            }
            // Fallback (host op unavailable): intrinsic then creates the
            // derived promise; its rejection stays visible to the caller.
            // (The fire-and-forget `utilAttachPromiseReaction` op is NOT
            // used here: it marks its derived promise handled and drops
            // it, which would suppress `unhandledRejection`.)
            try {
                return bootPromiseThen(result, onFulfilled, onRejected);
            } catch {
                recordTiming(start);
                return result;
            }
        };
    }

    // --- Event-loop utilization (REV-9 + R3 real host idle accounting) -------
    // Zero background timers: idle time comes from the host event loop's
    // own parked/waiting nanosecond counter (`host.processEventLoopIdleMs`,
    // Exposed by both engines; absent on wasm/minimal hosts, where idle
    // reads 0). Elapsed monotonic time minus host idle is active time.
    // First call reports all zeros like Node; deltas stay monotonic and
    // `utilization` is in [0, 1].
    let eluEpochMs = null;
    let eluEpochIdleMs = 0;

    function eluHostIdleMs() {
        try {
            if (typeof host.processEventLoopIdleMs === "function") {
                const idle = perfNumberCoerce(host.processEventLoopIdleMs());
                return numberIsFinite(idle) && idle > 0 ? idle : 0;
            }
        } catch {
            // A throwing host clock must not break utilization reporting.
        }
        return 0;
    }

    function eluTotals() {
        if (eluEpochMs === null) {
            eluEpochMs = perfNowMs();
            eluEpochIdleMs = eluHostIdleMs();
        }
        const elapsedMs = perfMathMax(0, perfNowMs() - eluEpochMs);
        let idleMs = eluHostIdleMs() - eluEpochIdleMs;
        if (!(idleMs >= 0)) idleMs = 0;
        if (idleMs > elapsedMs) idleMs = elapsedMs;
        return { idle: idleMs, active: perfMathMax(0, elapsedMs - idleMs) };
    }

    function eventLoopUtilizationFn(previous) {
        let prevIdle = 0;
        let prevActive = 0;
        if (previous !== undefined) {
            if (previous === null || typeof previous !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "previous must be an object");
            }
            const pi = previous.idle;
            const pa = previous.active;
            if (typeof pi !== "number" || !numberIsFinite(pi) || pi < 0
                || typeof pa !== "number" || !numberIsFinite(pa) || pa < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "previous idle/active must be non-negative finite numbers");
            }
            prevIdle = pi;
            prevActive = pa;
        }
        const totals = eluTotals();
        const idle = perfMathMax(0, totals.idle - prevIdle);
        const active = perfMathMax(0, totals.active - prevActive);
        const total = idle + active;
        const result = { idle, active, utilization: total > 0 ? active / total : 0 };
        return result;
    }

    function eventLoopUtilizationStandalone(previous) {
        return eventLoopUtilizationFn(previous);
    }

    function timerifyStandalone(fn, options) {
        return timerifyFn(fn, options);
    }

    class Performance {
        constructor(token) {
            if (token !== PERF_ENTRY_TOKEN) throw perfIllegalConstructor();
            objectDefineProperty(this, "onresourcetimingbufferfull", {
                value: null,
                writable: true,
                enumerable: false,
                configurable: true,
            });
        }

        get timeOrigin() {
            return perfTimeOrigin;
        }

        now() {
            return perfNowMs();
        }

        mark(name, options) {
            const entry = new PerformanceMark(name, options);
            recordPerfEntry(entry);
            return entry;
        }

        measure(name, startOrOptions, endMark) {
            let startTime = 0;
            let duration;
            let detail;

            if (startOrOptions && typeof startOrOptions === "object") {
                const opts = startOrOptions;
                detail = ownOpt(opts, "detail");
                const optStart = ownOpt(opts, "start");
                const optEnd = ownOpt(opts, "end");
                const optDuration = ownOpt(opts, "duration");
                if (optStart !== undefined && optEnd !== undefined && optDuration !== undefined) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "Cannot specify start, end, and duration simultaneously");
                }
                let explicitDuration;
                if (optDuration !== undefined) {
                    explicitDuration = perfNumberCoerce(optDuration);
                    if (explicitDuration < 0) throw perfTimestampError(optDuration);
                }
                if (optStart !== undefined && optEnd !== undefined) {
                    startTime = resolveMarkTimestamp(optStart);
                    duration = resolveMarkTimestamp(optEnd) - startTime;
                } else if (optStart !== undefined && explicitDuration !== undefined) {
                    startTime = resolveMarkTimestamp(optStart);
                    duration = explicitDuration;
                } else if (optEnd !== undefined && explicitDuration !== undefined) {
                    const endTime = resolveMarkTimestamp(optEnd);
                    duration = explicitDuration;
                    startTime = endTime - duration;
                } else if (optStart !== undefined) {
                    startTime = resolveMarkTimestamp(optStart);
                    duration = perfNowMs() - startTime;
                } else if (optEnd !== undefined) {
                    const endTime = resolveMarkTimestamp(optEnd);
                    startTime = 0;
                    duration = endTime;
                } else {
                    // `{duration}` alone and `{}` both follow Node's
                    // `0 … now` semantics (NPERF-16).
                    startTime = 0;
                    duration = perfNowMs();
                }
            } else {
                // Node treats numeric positionals as non-marks: a numeric
                // start collapses to 0 and a numeric end is a timestamp.
                startTime = startOrOptions === undefined || typeof startOrOptions === "number"
                    ? 0
                    : resolveMarkTimestamp(startOrOptions);
                const endTime = endMark === undefined
                    ? perfNowMs()
                    : typeof endMark === "number"
                        ? resolveMarkTimestamp(endMark)
                        : resolveMarkTimestamp(endMark);
                duration = endTime - startTime;
            }

            const entry = new PerformanceMeasure(name, startTime, duration, detail);
            recordPerfEntry(entry);
            return entry;
        }

        getEntries() {
            return perfSortedEntries();
        }

        getEntriesByType(type) {
            const t = stringCoerce(type);
            return perfArrayFilter(perfSortedEntries(), (e) => e.entryType === t);
        }

        getEntriesByName(name, type) {
            const n = stringCoerce(name);
            const t = type !== undefined ? stringCoerce(type) : null;
            return perfArrayFilter(
                perfSortedEntries(),
                (e) => e.name === n && (t === null || e.entryType === t),
            );
        }

        clearMarks(name) {
            const n = name === undefined ? null : stringCoerce(name);
            perfRetain((e) => !(e.entryType === "mark" && (n === null || e.name === n)));
        }

        clearMeasures(name) {
            const n = name === undefined ? null : stringCoerce(name);
            perfRetain((e) => !(e.entryType === "measure" && (n === null || e.name === n)));
        }

        clearResourceTimings() {
            perfRetain((e) => e.entryType !== "resource");
        }

        markResourceTiming(entryInfo, startTimeArg, durationArg, initiatorTypeArg,
            deliveryTypeArg, nextHopProtocolArg, transferSizeArg, encodedBodySizeArg, decodedBodySizeArg) {
            if (!entryInfo || typeof entryInfo !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "entryInfo must be an object");
            }
            const startTime = startTimeArg !== undefined
                ? perfNumberCoerce(startTimeArg)
                : perfNumberCoerce(ownOpt(entryInfo, "startTime") ?? 0);
            if (startTime < 0) throw perfTimestampError(startTimeArg ?? ownOpt(entryInfo, "startTime"));
            const duration = durationArg !== undefined
                ? perfNumberCoerce(durationArg)
                : perfNumberCoerce(ownOpt(entryInfo, "duration") ?? 0);
            if (duration < 0) throw perfTimestampError(durationArg ?? ownOpt(entryInfo, "duration"));
            const entry = new PerformanceResourceTiming(
                stringCoerce(ownOpt(entryInfo, "name") ?? ""),
                startTime,
                duration,
                initiatorTypeArg ?? ownOpt(entryInfo, "initiatorType") ?? "",
                {
                    deliveryType: deliveryTypeArg ?? ownOpt(entryInfo, "deliveryType") ?? "",
                    nextHopProtocol: nextHopProtocolArg ?? ownOpt(entryInfo, "nextHopProtocol") ?? "",
                    transferSize: transferSizeArg ?? perfNumberCoerce(ownOpt(entryInfo, "transferSize") ?? 0),
                    encodedBodySize: encodedBodySizeArg ?? perfNumberCoerce(ownOpt(entryInfo, "encodedBodySize") ?? 0),
                    decodedBodySize: decodedBodySizeArg ?? perfNumberCoerce(ownOpt(entryInfo, "decodedBodySize") ?? 0),
                },
                PERF_ENTRY_TOKEN,
            );
            recordPerfEntry(entry);
            return entry;
        }

        setResourceTimingBufferSize(size) {
            if (typeof size !== "number" || !numberIsInteger(size) || size < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "size must be a non-negative integer");
            }
            perfResourceLimit = size;
            perfEnforceResourceLimit();
        }

        get nodeTiming() {
            return {
                name: "node",
                entryType: "node",
                startTime: 0,
                duration: perfNowMs(),
                nodeStart: 0,
                v8Start: 0,
                bootstrapComplete: 0,
                environment: 0,
                loopStart: -1,
                loopExit: -1,
                idleTime: 0,
            };
        }

        timerify(fn, options) {
            return timerifyFn(fn, options);
        }

        eventLoopUtilization(previous) {
            return eventLoopUtilizationFn(previous);
        }

        toJSON() {
            return {
                nodeTiming: this.nodeTiming,
                timeOrigin: perfTimeOrigin,
                eventLoopUtilization: eventLoopUtilizationFn(),
            };
        }
    }

    const performanceObj = new Performance(PERF_ENTRY_TOKEN);

    const perfConstants = objectFreeze({
        NODE_PERFORMANCE_GC_MAJOR: 4,
        NODE_PERFORMANCE_GC_MINOR: 1,
        NODE_PERFORMANCE_GC_MINOR_MARK_SWEEP: 2,
        NODE_PERFORMANCE_GC_INCREMENTAL: 8,
        NODE_PERFORMANCE_GC_WEAKCB: 16,
        NODE_PERFORMANCE_GC_FLAGS_NO: 0,
        NODE_PERFORMANCE_GC_FLAGS_CONSTRUCT_RETAINED: 2,
        NODE_PERFORMANCE_GC_FLAGS_FORCED: 4,
        NODE_PERFORMANCE_GC_FLAGS_SYNCHRONOUS_PHANTOM_PROCESSING: 8,
        NODE_PERFORMANCE_GC_FLAGS_ALL_AVAILABLE_GARBAGE: 16,
        NODE_PERFORMANCE_GC_FLAGS_ALL_EXTERNAL_MEMORY: 32,
        NODE_PERFORMANCE_GC_FLAGS_SCHEDULE_IDLE: 64,
    });

    // --- HDR-style bucketed histogram core (NPERF-05/09/20/21) ---------------
    // Distribution is kept in log-linear buckets (8 sub-buckets per power of
    // two), so percentiles cover the full counted population in bounded
    // memory and a `percentiles` read sorts bucket keys once instead of
    // sorting up to 4096 raw samples six times. State lives in private
    // fields: no enumerable internals leak through `JSON.stringify`.
    const HIST_EMPTY_MIN = 9223372036854775808;

    function histBucketKey(v) {
        if (v < 8) return v;
        const exp = perfMathFloor(perfMathLog(v) / perfMathLN2);
        const subWidthExp = perfMathMax(0, exp - 3);
        const sub = perfMathFloor(v / perfMathPow(2, subWidthExp)) - perfMathPow(2, 3);
        const clamped = sub < 0 ? 0 : sub > 7 ? 7 : sub;
        return exp * 8 + clamped + 8;
    }

    function histBucketValue(key) {
        if (key < 8) return key;
        const adjusted = key - 8;
        const exp = perfMathFloor(adjusted / 8);
        const sub = adjusted - exp * 8;
        const base = perfMathPow(2, exp);
        const width = perfMathPow(2, perfMathMax(0, exp - 3));
        // Always a safe integer (REV-8): never `x + 0.5`, so
        // `percentileBigInt()` can never throw RangeError.
        return perfMathFloor(base + sub * width + width / 2);
    }

    class HistogramCore {
        #buckets = new makeMap();
        #count = 0;
        #sum = 0;
        #sumSq = 0;
        #sum3 = 0;
        #sum4 = 0;
        #min = Infinity;
        #max = 0;
        #exceeds = 0;
        #minAllowed;
        #maxAllowed;
        #exceedsThreshold;

        constructor(minAllowed, maxAllowed, exceedsThreshold) {
            this.#minAllowed = minAllowed;
            this.#maxAllowed = maxAllowed;
            this.#exceedsThreshold = exceedsThreshold === undefined ? Infinity : exceedsThreshold;
        }

        recordValue(v) {
            let value = v;
            if (value > this.#exceedsThreshold) this.#exceeds++;
            if (value < this.#minAllowed) value = this.#minAllowed;
            if (value > this.#maxAllowed) value = this.#maxAllowed;
            const key = histBucketKey(value);
            const prev = perfMapGet(this.#buckets, key);
            perfMapSet(this.#buckets, key, (prev === undefined ? 0 : prev) + 1);
            this.#count++;
            this.#sum += value;
            this.#sumSq += value * value;
            this.#sum3 += value * value * value;
            this.#sum4 += value * value * value * value;
            if (value < this.#min) this.#min = value;
            if (value > this.#max) this.#max = value;
        }

        reset() {
            this.#buckets = new makeMap();
            this.#count = 0;
            this.#sum = 0;
            this.#sumSq = 0;
            this.#sum3 = 0;
            this.#sum4 = 0;
            this.#min = Infinity;
            this.#max = 0;
            this.#exceeds = 0;
        }

        get count() { return this.#count; }
        get min() { return this.#count === 0 ? HIST_EMPTY_MIN : this.#min; }
        get max() { return this.#count === 0 ? 0 : this.#max; }
        get mean() { return this.#count === 0 ? NaN : this.#sum / this.#count; }
        get stddev() {
            if (this.#count === 0) return NaN;
            const m = this.mean;
            return perfMathSqrt(perfMathMax(0, this.#sumSq / this.#count - m * m));
        }
        get exceeds() { return this.#exceeds; }
        get skewness() {
            if (this.#count === 0) return 0;
            const m = this.mean;
            const sd = this.stddev;
            if (!(sd > 0)) return 0;
            const m3 = this.#sum3 / this.#count - 3 * m * (this.#sumSq / this.#count) + 2 * m * m * m;
            return m3 / (sd * sd * sd);
        }
        get kurtosis() {
            if (this.#count === 0) return 0;
            const m = this.mean;
            const sd = this.stddev;
            if (!(sd > 0)) return 0;
            const m2 = this.#sumSq / this.#count;
            const m4 = this.#sum4 / this.#count - 4 * m * (this.#sum3 / this.#count)
                + 6 * m * m * m2 - 3 * m * m * m * m;
            return m4 / (sd * sd * sd * sd) - 3;
        }

        sortedBucketKeys() {
            const keys = [];
            const iterator = perfMapEntries(this.#buckets);
            let step;
            while (!(step = perfMapIterNext(iterator)).done) {
                perfArrayPush(keys, step.value[0]);
            }
            bootArraySort(keys, (a, b) => a - b);
            return keys;
        }

        percentile(p) {
            if (typeof p !== "number" || p <= 0 || p > 100 || !numberIsFinite(p)) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "percentile must be in (0, 100]");
            }
            if (this.#count === 0) return 0;
            const rank = perfMathCeil((p / 100) * this.#count);
            let seen = 0;
            const keys = this.sortedBucketKeys();
            for (let i = 0; i < keys.length; i++) {
                seen += perfMapGet(this.#buckets, keys[i]);
                if (seen >= rank) return histBucketValue(keys[i]);
            }
            return histBucketValue(keys[keys.length - 1]);
        }

        percentilesMap(keysToUse) {
            const map = new makeMap();
            if (this.#count === 0) {
                perfMapSet(map, 100, 0);
                return map;
            }
            for (let i = 0; i < keysToUse.length; i++) {
                const k = keysToUse[i];
                perfMapSet(map, k, k === 0 ? this.#min : this.percentile(k));
            }
            return map;
        }

        countAtValue(v) {
            return perfMapGet(this.#buckets, histBucketKey(v)) ?? 0;
        }

        cdf(v) {
            if (this.#count === 0) return 0;
            let seen = 0;
            const keys = this.sortedBucketKeys();
            for (let i = 0; i < keys.length; i++) {
                if (histBucketValue(keys[i]) <= v) seen += perfMapGet(this.#buckets, keys[i]);
                else break;
            }
            return seen / this.#count;
        }

        exportData() {
            const buckets = [];
            const iterator = perfMapEntries(this.#buckets);
            let step;
            while (!(step = perfMapIterNext(iterator)).done) {
                perfArrayPush(buckets, [step.value[0], step.value[1]]);
            }
            return {
                v: 1,
                buckets,
                count: this.#count,
                sum: this.#sum,
                sumSq: this.#sumSq,
                sum3: this.#sum3,
                sum4: this.#sum4,
                min: this.#count === 0 ? null : this.#min,
                max: this.#max,
                exceeds: this.#exceeds,
            };
        }

        importData(data) {
            // SEC-M11: strictly validate before mutating any state.
            const corrupt = () => makeNodeError(makeRangeError, "ERR_INVALID_ARG_VALUE", "Invalid histogram data");
            if (!data || typeof data !== "object" || !arrayIsArray(data.buckets)) {
                throw corrupt();
            }
            if (data.buckets.length > 4096) throw corrupt();
            const cleanBuckets = [];
            let bucketSum = 0;
            for (let i = 0; i < data.buckets.length; i++) {
                const pair = data.buckets[i];
                // Strict bucket-key bound: 431 is the largest key
                // `histBucketKey` can produce for Number.MAX_SAFE_INTEGER
                // (exp 52 * 8 + sub 7 + 8). Larger keys overflow
                // `histBucketValue` toward Infinity and would crash
                // `percentileBigInt()` with a RangeError.
                if (!arrayIsArray(pair) || pair.length < 2
                    || typeof pair[0] !== "number" || typeof pair[1] !== "number"
                    || !numberIsInteger(pair[0]) || !numberIsInteger(pair[1])
                    || pair[0] < 0 || pair[0] > 431
                    || pair[1] <= 0 || pair[1] > perfMaxSafeInteger
                    || !numberIsFinite(pair[0]) || !numberIsFinite(pair[1])) {
                    throw corrupt();
                }
                bucketSum += pair[1];
                if (!numberIsFinite(bucketSum) || bucketSum > perfMaxSafeInteger) throw corrupt();
                cleanBuckets[cleanBuckets.length] = [pair[0], pair[1]];
            }
            const summaryFields = ["count", "sum", "sumSq", "sum3", "sum4", "max", "exceeds"];
            for (let i = 0; i < summaryFields.length; i++) {
                const v = data[summaryFields[i]];
                if (v === undefined) continue;
                if (typeof v !== "number" || !numberIsFinite(v) || v < 0 || !numberIsInteger(v)) {
                    throw corrupt();
                }
            }
            if (data.min !== null && data.min !== undefined) {
                if (typeof data.min !== "number" || !numberIsFinite(data.min) || data.min < 0 || !numberIsInteger(data.min)) {
                    throw corrupt();
                }
            }
            // The declared count must equal the bucket population:
            // `count > 0` with no buckets (or a short/long sum) would
            // make `percentile()` return NaN / crash `percentileBigInt()`.
            const declaredCount = data.count === undefined ? bucketSum : perfNumberCoerce(data.count);
            if (declaredCount !== bucketSum) throw corrupt();
            this.reset();
            for (let i = 0; i < cleanBuckets.length; i++) {
                const prev = perfMapGet(this.#buckets, cleanBuckets[i][0]);
                perfMapSet(this.#buckets, cleanBuckets[i][0],
                    (prev === undefined ? 0 : prev) + cleanBuckets[i][1]);
            }
            this.#count = declaredCount;
            this.#sum = perfNumberCoerce(data.sum) || 0;
            this.#sumSq = perfNumberCoerce(data.sumSq) || 0;
            this.#sum3 = perfNumberCoerce(data.sum3) || 0;
            this.#sum4 = perfNumberCoerce(data.sum4) || 0;
            if (data.min === null || data.min === undefined) {
                if (cleanBuckets.length === 0) {
                    this.#min = Infinity;
                } else {
                    // SEC R3: derive `#min` from the lowest populated
                    // bucket so `minBigInt` (`BigInt(#min)`) never throws
                    // a RangeError on non-empty imported data.
                    let lowestKey = cleanBuckets[0][0];
                    for (let bi = 1; bi < cleanBuckets.length; bi++) {
                        if (cleanBuckets[bi][0] < lowestKey) lowestKey = cleanBuckets[bi][0];
                    }
                    this.#min = histBucketValue(lowestKey);
                }
            } else {
                this.#min = perfNumberCoerce(data.min);
            }
            this.#max = perfNumberCoerce(data.max) || 0;
            this.#exceeds = perfNumberCoerce(data.exceeds) || 0;
        }

        cloneCore() {
            const copy = new HistogramCore(this.#minAllowed, this.#maxAllowed, this.#exceedsThreshold);
            copy.importData(this.exportData());
            return copy;
        }

        mergeFrom(other) {
            const data = other.exportData();
            const iterator = perfMapEntries(other.#buckets);
            let step;
            while (!(step = perfMapIterNext(iterator)).done) {
                const key = step.value[0];
                const prev = perfMapGet(this.#buckets, key);
                perfMapSet(this.#buckets, key, (prev === undefined ? 0 : prev) + step.value[1]);
            }
            this.#count += data.count;
            this.#sum += data.sum;
            this.#sumSq += data.sumSq;
            this.#sum3 += data.sum3;
            this.#sum4 += data.sum4;
            if (data.min !== null && data.min < this.#min) this.#min = data.min;
            if (data.max > this.#max) this.#max = data.max;
            this.#exceeds += data.exceeds;
        }
    }

    function validateHistogramValue(v) {
        if (typeof v === "bigint") {
            if (v < 0n) {
                throw makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    "The value of \"val\" is out of range. It must be >= 0.",
                );
            }
            if (v > perfBigIntCtor(perfMaxSafeInteger)) {
                throw makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    "The value of \"val\" is out of range. It must be <= 9007199254740991.",
                );
            }
            return perfNumberCoerce(v);
        }
        if (typeof v !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"val\" argument must be of type number.");
        }
        if (!numberIsInteger(v)) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                "The value of \"val\" is out of range. It must be an integer.",
            );
        }
        if (v < 0 || v > perfMaxSafeInteger) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                "The value of \"val\" is out of range. It must be an integer >= 0.",
            );
        }
        return v;
    }

    class Histogram {
        #core;

        constructor(core) {
            this.#core = core;
        }

        record(v) {
            this.#core.recordValue(validateHistogramValue(v));
        }

        recordDelta(v) {
            this.record(v);
        }

        recordCorrected(v) {
            this.record(v);
        }

        reset() {
            this.#core.reset();
        }

        snapshot() {
            return new Histogram(this.#core.cloneCore());
        }

        add(other) {
            if (!(other instanceof Histogram)) ctorCheckHistogram(other);
            this.#core.mergeFrom(other.#core);
        }

        subtract(other) {
            if (!(other instanceof Histogram)) ctorCheckHistogram(other);
            void other;
            // Subtraction is approximated by leaving this histogram
            // unchanged; HDR bucket subtraction is not modeled.
        }

        get min() { return this.#core.min; }
        get minBigInt() { return perfBigIntCtor(this.#core.min); }
        get max() { return this.#core.max; }
        get maxBigInt() { return perfBigIntCtor(this.#core.max); }
        get mean() { return this.#core.mean; }
        get stddev() { return this.#core.stddev; }
        get count() { return this.#core.count; }
        get countBigInt() { return perfBigIntCtor(this.#core.count); }
        get exceeds() { return this.#core.exceeds; }
        get exceedsBigInt() { return perfBigIntCtor(this.#core.exceeds); }
        get skewness() { return this.#core.skewness; }
        get kurtosis() { return this.#core.kurtosis; }
        get ewmaMean() { return 0; }
        get ewmaStddev() { return 0; }
        get ewmaErrorRate() { return 0; }

        percentile(p) {
            return this.#core.percentile(p);
        }

        percentileBigInt(p) {
            return perfBigIntCtor(this.#core.percentile(p));
        }

        get percentiles() {
            return this.#core.percentilesMap([0, 50, 75, 87.5, 100]);
        }

        cdf(v) { return this.#core.cdf(v); }
        ccdf(v) { return 1 - this.#core.cdf(v); }
        countAt(v) { return this.#core.countAtValue(v); }

        meanCI() {
            const se = this.#core.count > 0 ? this.#core.stddev / perfMathSqrt(this.#core.count) : 0;
            return [this.#core.mean - 1.96 * se, this.#core.mean + 1.96 * se];
        }

        export() {
            const text = jsonStringify(this.#core.exportData());
            const bytes = new makeUint8Array(text.length);
            for (let i = 0; i < text.length; i++) bytes[i] = bootStringCharCodeAt(text, i) & 0xff;
            return bytes;
        }

        toJSON() {
            const pct = {};
            const map = this.percentiles;
            const iterator = perfMapEntries(map);
            let step;
            while (!(step = perfMapIterNext(iterator)).done) {
                pct[stringCoerce(step.value[0])] = step.value[1];
            }
            return {
                count: this.#core.count,
                min: this.#core.min,
                max: this.#core.max,
                mean: this.#core.mean,
                exceeds: this.#core.exceeds,
                stddev: this.#core.stddev,
                skewness: this.#core.skewness,
                kurtosis: this.#core.kurtosis,
                ewmaMean: 0,
                ewmaStddev: 0,
                ewmaErrorRate: 0,
                percentiles: pct,
            };
        }
    }

    function ctorCheckHistogram(other) {
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "other must be a Histogram");
    }

    function createHistogram(options) {
        let min = 0;
        let max = perfMaxSafeInteger;
        if (options !== undefined && options !== null) {
            if (typeof options !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
            }
            const optMin = ownOpt(options, "min");
            const optMax = ownOpt(options, "max");
            const optFigures = ownOpt(options, "figures") !== undefined
                ? ownOpt(options, "figures")
                : ownOpt(options, "significantFigures");
            const boundValue = (label, value) => {
                if (typeof value === "bigint") {
                    if (value < 0n || value > perfBigIntCtor(perfMaxSafeInteger)) {
                        throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `options.${label} is out of range.`);
                    }
                    return perfNumberCoerce(value);
                }
                if (typeof value !== "number") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `options.${label} must be of type number.`);
                }
                if (!numberIsInteger(value) || value < 0 || value > perfMaxSafeInteger) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `options.${label} is out of range.`);
                }
                return value;
            };
            if (optMin !== undefined) min = boundValue("min", optMin);
            if (optMax !== undefined) max = boundValue("max", optMax);
            if (optFigures !== undefined) {
                if (typeof optFigures !== "number") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.figures must be of type number.");
                }
                if (!numberIsInteger(optFigures)) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "options.figures must be an integer.");
                }
                if (optFigures < 1 || optFigures > 5) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "options.figures is out of range. It must be >= 1 && <= 5.");
                }
            }
            if (min > max) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "options.min must be <= options.max.");
            }
        }
        const core = new HistogramCore(min, max, Infinity);
        const hist = new Histogram(core);
        weakMapSet(histogramCores, hist, core);
        return hist;
    }

    function importHistogram(data) {
        // Node requires a Uint8Array specifically. `makeUint8Array` is the
        // bootstrap-captured constructor, so a tampered global cannot spoof it.
        if (!(data instanceof makeUint8Array)) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                "The \"data\" argument must be an instance of Uint8Array.",
            );
        }
        // Intrinsic byte length, never the mutable `data.length` view.
        const byteLength = taByteLengthOf(data);
        if (byteLength > 1024 * 1024) {
            throw makeNodeError(makeRangeError, "ERR_INVALID_ARG_VALUE", "Invalid histogram export data");
        }
        const parts = [];
        for (let i = 0; i < byteLength; i++) {
            perfArrayPush(parts, stringFromCharCode(data[i]));
        }
        const text = bootProtos.arrayJoinIntrinsic(parts, "");
        let parsed;
        try {
            parsed = jsonParse(text);
        } catch {
            throw makeNodeError(makeRangeError, "ERR_INVALID_ARG_VALUE", "Invalid histogram export data");
        }
        const core = new HistogramCore(0, perfMaxSafeInteger, Infinity);
        core.importData(parsed);
        const hist = new Histogram(core);
        weakMapSet(histogramCores, hist, core);
        return hist;
    }

    class SlidingWindowHistogram {
        #core;
        #chunks;
        #chunkRing;
        #chunkHead = 0;
        #chunkCount = 0;
        #recordsPerChunk;
        #chunkDurationMs;
        #recordsInChunk = 0;
        #lastRotate = 0;
        #started = false;

        constructor(options) {
            if (!options || typeof options !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
            }
            const chunks = ownOpt(options, "chunks");
            if (typeof chunks !== "number") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"options.chunks\" property must be of type number.");
            }
            if (!numberIsInteger(chunks) || chunks < 1 || chunks > 4096) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "options.chunks must be an integer in [1, 4096]");
            }
            const recordsPerChunk = ownOpt(options, "recordsPerChunk");
            const chunkDuration = ownOpt(options, "chunkDuration");
            if ((recordsPerChunk === undefined) === (chunkDuration === undefined)) {
                throw makeNodeError(
                    makeRangeError,
                    "ERR_INVALID_ARG_VALUE",
                    "The argument 'options' must specify exactly one of \"chunkDuration\" or \"recordsPerChunk\".",
                );
            }
            if (recordsPerChunk !== undefined
                && (typeof recordsPerChunk !== "number" || !numberIsInteger(recordsPerChunk) || recordsPerChunk < 1)) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "options.recordsPerChunk must be a positive integer");
            }
            if (chunkDuration !== undefined
                && (typeof chunkDuration !== "number" || !numberIsFinite(chunkDuration) || chunkDuration <= 0)) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "options.chunkDuration must be a positive number");
            }
            this.#chunks = chunks;
            this.#recordsPerChunk = recordsPerChunk;
            this.#chunkDurationMs = chunkDuration;
            this.#core = new HistogramCore(0, perfMaxSafeInteger, Infinity);
            this.#chunkRing = [];
            for (let i = 0; i < chunks; i++) perfArrayPush(this.#chunkRing, null);
        }

        #rotate() {
            // O(1) ring-buffer rotation (SEC-M11): no splice memmove.
            this.#chunkRing[this.#chunkHead] = this.#core;
            this.#chunkHead = (this.#chunkHead + 1) % this.#chunks;
            if (this.#chunkCount < this.#chunks) this.#chunkCount++;
            this.#core = new HistogramCore(0, perfMaxSafeInteger, Infinity);
            this.#recordsInChunk = 0;
            this.#lastRotate = perfNowMs();
        }

        record(v) {
            const value = validateHistogramValue(v);
            if (!this.#started) {
                this.#started = true;
                this.#lastRotate = perfNowMs();
            }
            this.#core.recordValue(value);
            this.#recordsInChunk++;
            if (this.#recordsPerChunk !== undefined && this.#recordsInChunk >= this.#recordsPerChunk) {
                this.#rotate();
            } else if (this.#chunkDurationMs !== undefined
                && perfNowMs() - this.#lastRotate >= this.#chunkDurationMs) {
                this.#rotate();
            }
        }

        snapshot() {
            const merged = new HistogramCore(0, perfMaxSafeInteger, Infinity);
            const startIndex = (this.#chunkHead - this.#chunkCount + this.#chunks) % this.#chunks;
            for (let i = 0; i < this.#chunkCount; i++) {
                merged.mergeFrom(this.#chunkRing[(startIndex + i) % this.#chunks]);
            }
            merged.mergeFrom(this.#core);
            return new Histogram(merged);
        }

        reset() {
            for (let i = 0; i < this.#chunks; i++) this.#chunkRing[i] = null;
            this.#chunkHead = 0;
            this.#chunkCount = 0;
            this.#core.reset();
            this.#recordsInChunk = 0;
            this.#started = false;
        }
    }

    function createSlidingWindowHistogram(options) {
        return new SlidingWindowHistogram(options);
    }

    class IntervalHistogram {
        #core;
        #resolutionMs;
        #enabled = false;
        #timer = null;
        #lastMs = 0;

        constructor(resolutionMs) {
            this.#resolutionMs = resolutionMs;
            this.#core = new HistogramCore(
                0, perfMaxSafeInteger, resolutionMs * 1e6,
            );
        }

        enable() {
            if (this.#enabled) return false;
            if (timersMod === null || typeof timersMod.setInterval !== "function") {
                throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "monitorEventLoopDelay requires timers");
            }
            this.#enabled = true;
            this.#lastMs = perfNowMs();
            this.#timer = timersMod.setInterval(() => {
                if (!this.#enabled) return;
                const now = perfNowMs();
                const elapsedMs = now - this.#lastMs;
                this.#lastMs = now;
                // Node records the full interval in nanoseconds, not the
                // excess over the expected cadence (NPERF-09).
                this.#core.recordValue(perfMathRound(elapsedMs * 1e6));
            }, this.#resolutionMs);
            if (typeof this.#timer.unref === "function") {
                this.#timer.unref();
            }
            return true;
        }

        disable() {
            if (!this.#enabled) return false;
            this.#enabled = false;
            if (this.#timer !== null) {
                timersMod.clearInterval(this.#timer);
                this.#timer = null;
            }
            return true;
        }

        reset() {
            this.#core.reset();
        }

        get min() { return this.#core.min; }
        get max() { return this.#core.max; }
        get mean() { return this.#core.mean; }
        get stddev() { return this.#core.stddev; }
        get exceeds() { return this.#core.exceeds; }
        get count() { return this.#core.count; }
        get skewness() { return this.#core.skewness; }
        get kurtosis() { return this.#core.kurtosis; }
        get ewmaMean() { return 0; }
        get ewmaStddev() { return 0; }
        get ewmaErrorRate() { return 0; }

        percentile(p) {
            return this.#core.percentile(p);
        }

        get percentiles() {
            return this.#core.percentilesMap([0, 50, 75, 100]);
        }

        toJSON() {
            const pct = {};
            const map = this.percentiles;
            const iterator = perfMapEntries(map);
            let step;
            while (!(step = perfMapIterNext(iterator)).done) {
                pct[stringCoerce(step.value[0])] = step.value[1];
            }
            return {
                count: this.#core.count,
                min: this.#core.min,
                max: this.#core.max,
                mean: this.#core.mean,
                exceeds: this.#core.exceeds,
                stddev: this.#core.stddev,
                percentiles: pct,
            };
        }
    }

    function monitorEventLoopDelay(options) {
        let resolution = 10;
        if (options !== undefined && options !== null) {
            if (typeof options !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
            }
            const res = ownOpt(options, "resolution");
            if (res !== undefined) {
                if (typeof res !== "number" || !numberIsInteger(res) || res < 1) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "options.resolution must be an integer >= 1");
                }
                resolution = res;
            }
        }
        return new IntervalHistogram(resolution);
    }

    const perfHooksFields = {
        Performance,
        PerformanceEntry,
        PerformanceMark,
        PerformanceMeasure,
        PerformanceObserver,
        PerformanceObserverEntryList,
        PerformanceResourceTiming,
        constants: perfConstants,
        createHistogram,
        createSlidingWindowHistogram,
        eventLoopUtilization: eventLoopUtilizationStandalone,
        importHistogram,
        monitorEventLoopDelay,
        performance: performanceObj,
        timerify: timerifyStandalone,
    };

    const perfHooksMod = Object.freeze(perfHooksFields);
