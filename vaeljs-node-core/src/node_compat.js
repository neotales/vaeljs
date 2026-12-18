    "use strict";

    const isV8 = !!host.isV8;
    const hasTimers = host.hasTimers !== undefined ? !!host.hasTimers : isV8;
    const hasFsPromises = host.hasFsPromises !== undefined ? !!host.hasFsPromises : isV8;
    const hasAsyncZlib = host.hasAsyncZlib !== undefined ? !!host.hasAsyncZlib : isV8;
    const hasAsyncCrypto = host.hasAsyncCrypto !== undefined ? !!host.hasAsyncCrypto : isV8;
    const hasAsyncChildProcess = host.hasAsyncChildProcess !== undefined ? !!host.hasAsyncChildProcess : isV8;
    const { toArrayBufferCopy, getSearchParamsEntries } = web;
    let wrapAsyncCallback = null;
    // Factory-private lexical bindings (SEC-H1/SEC-H4): the N-API hook
    // dispatchers and the creation-context capturer are shared with
    // `events.js`/`channels.js` through these bindings only, never through a
    // public property on the `node:async_hooks` module object.
    let vaelNapiHooks = null;
    let captureCreationContextRunFn = null;
    function captureCreationContextRun() {
        if (captureCreationContextRunFn !== null) return captureCreationContextRunFn();
        return bindAsyncContinuation((fn) => fn());
    }

    const MAX_CHILD_ARGS = 4096;
    const MAX_CHILD_ENV = 4096;
    const MAX_MAX_BUFFER = 64 * 1024 * 1024;

    const objectCreate = Object.create;
    const objectKeys = Object.keys;
    const objectFreeze = Object.freeze;
    const jsonParse = JSON.parse;
    const jsonStringify = JSON.stringify;
    const objectDefineProperty = Object.defineProperty;
    const getPrototypeOf = Object.getPrototypeOf;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const arrayIsArray = Array.isArray;
    const arrayPrototype = Array.prototype;
    const symbolIterator = Symbol.iterator;
    const makeWeakMap = WeakMap;
    const makeMap = Map;
    const makeSet = Set;
    const numberIsInteger = Number.isInteger;
    const numberIsFinite = Number.isFinite;
    const numberIsNaN = Number.isNaN;
    const numberCoerce = Number;
    const mathTrunc = Math.trunc;
    const mathMin = Math.min;
    const mathMax = Math.max;
    const mathFloor = Math.floor;
    const dateNow = Date.now;
    const makeError = Error;
    const makeTypeError = TypeError;
    const makeRangeError = RangeError;
    const makeArrayBuffer = ArrayBuffer;
    const makeUint8Array = Uint8Array;
    const typedArrayProto = getPrototypeOf(makeUint8Array.prototype);
    const dataViewProto = DataView.prototype;
    const arrayBufferProto = ArrayBuffer.prototype;
    const reflectApplyIntrinsic = Reflect.apply;
    const fnCall = Function.prototype.call;
    const fnBind = Function.prototype.bind;
    const fnCallBind = (fn) => reflectApplyIntrinsic(fnBind, fnCall, [fn]);
    // Captured before user code. Lazy `node:console` must not look up `.bind`.
    const bootFnBind = Function.prototype.call.bind(Function.prototype.bind);
    const bootPromiseThen = fnCallBind(Promise.prototype.then);
    const bootArraySort = fnCallBind(Array.prototype.sort);
    const hasOwn = fnCallBind(Object.prototype.hasOwnProperty);
    const weakMapGet = fnCallBind(WeakMap.prototype.get);
    const weakMapSet = fnCallBind(WeakMap.prototype.set);

    // Embedder-blocked builtins. Captured before any user code runs so later
    // mutation of `Set.prototype.has` cannot bypass the policy. `node:sys` is
    // the legacy alias of `node:util`, so blocking one blocks both.
    const blockedBuiltinSet = new makeSet();
    const bootSetAdd = fnCallBind(makeSet.prototype.add);
    const bootSetHas = fnCallBind(makeSet.prototype.has);
    const bootSetForEach = fnCallBind(makeSet.prototype.forEach);
    function blockedAlias(specifier) {
        const prefixed = stringStartsWith(specifier, "node:");
        const prefix = prefixed ? "node:" : "";
        const rest = prefixed ? stringSlice(specifier, 5) : specifier;
        if (rest === "sys") return prefix + "util";
        if (stringStartsWith(rest, "sys/")) return prefix + "util" + stringSlice(rest, 3);
        if (rest === "util") return prefix + "sys";
        if (stringStartsWith(rest, "util/")) return prefix + "sys" + stringSlice(rest, 4);
        return undefined;
    }
    function blockedExact(key) {
        if (bootSetHas(blockedBuiltinSet, key)) return true;
        const alias = blockedAlias(key);
        if (alias !== undefined && bootSetHas(blockedBuiltinSet, alias)) return true;
        if (stringStartsWith(key, "node:")) {
            const bare = stringSlice(key, 5);
            if (bootSetHas(blockedBuiltinSet, bare)) return true;
            const bareAlias = blockedAlias(bare);
            if (bareAlias !== undefined && bootSetHas(blockedBuiltinSet, bareAlias)) return true;
        }
        return false;
    }
    function isBlockedBuiltin(key) {
        if (typeof key !== "string" || key.length === 0) return false;
        let candidate = key;
        while (candidate.length > 0) {
            if (blockedExact(candidate)) return true;
            if (!stringStartsWith(candidate, "node:") && stringIndexOf(candidate, ":") === -1) {
                if (blockedExact("node:" + candidate)) return true;
            }
            const slash = stringLastIndexOf(candidate, "/");
            if (slash <= 0) break;
            candidate = stringSlice(candidate, 0, slash);
        }
        return false;
    }
    // Alias for call sites that spell the policy check with the longer name.
    const isBlockedNodeBuiltin = isBlockedBuiltin;
    function isBuiltinBlocked(specifier) {
        if (typeof specifier !== "string") return false;
        const prefixedInput = stringStartsWith(specifier, "node:");
        const prefixed = prefixedInput ? specifier : "node:" + specifier;
        const bare = prefixedInput ? stringSlice(specifier, 5) : specifier;
        return isBlockedNodeBuiltin(prefixed) || isBlockedNodeBuiltin(bare);
    }
    const vmIdentifier = /^[$_\p{ID_Start}][$\u200c\u200d\p{ID_Continue}]*$/u;
    const vmRegexExec = fnCallBind(RegExp.prototype.exec);
    const vmSimpleIdentifier = (name) => {
        const match = vmRegexExec(vmIdentifier, name);
        return match !== null && match[0].length === name.length;
    };

    function ownOpt(obj, key) {
        return hasOwn(obj, key) ? obj[key] : undefined;
    }

    const taBufferOf = fnCallBind(getOwnPropertyDescriptor(typedArrayProto, "buffer").get);
    const taByteOffsetOf = fnCallBind(getOwnPropertyDescriptor(typedArrayProto, "byteOffset").get);
    const taByteLengthOf = fnCallBind(getOwnPropertyDescriptor(typedArrayProto, "byteLength").get);
    const taTagOf = fnCallBind(getOwnPropertyDescriptor(typedArrayProto, Symbol.toStringTag).get);
    const typedArraySet = fnCallBind(typedArrayProto.set);
    // Read-only OOB probe for `isDetachedOrOobView`: calling the
    // captured `%TypedArray%.prototype.values` performs
    // `ValidateTypedArray` -> `MakeTypedArrayWithBufferWitnessRecord`
    // -> `IsTypedArrayOutOfBounds`, so it throws `TypeError` on
    // detached AND shrunk-resizable out-of-bounds views of every
    // TypedArray kind (including BigInt kinds), while remaining
    // 100% read-only — valid views over immutable buffers pass too
    // (unlike a `.set` probe, which rejects immutable views).
    const typedArrayValues = fnCallBind(typedArrayProto.values);
    const typedArrayFill = fnCallBind(typedArrayProto.fill);
    const typedArraySubarray = fnCallBind(typedArrayProto.subarray);
    // Species-free Uint8Array slice: constructs a fresh `%Uint8Array%`
    // view over the same buffer with TypedArray-subarray index
    // normalization, performing ZERO `constructor[Symbol.species]`
    // lookups (which guest code could tamper with). Used throughout the
    // Buffer/StringDecoder surface instead of `typedArraySubarray`.
    function uint8ViewSlice(buf, start, end) {
        // Coerce BOTH indices first: a guest `valueOf` may shrink a
        // resizable backing ArrayBuffer, so geometry must be validated
        // AFTER all coercions using live slot getters.
        let s = start === undefined ? undefined : Number(start);
        let e = end === undefined ? undefined : Number(end);
        // Shrunk fixed views over a resizable buffer are rejected
        // (detached buffers keep the legacy empty-slice degradation).
        throwIfOutOfBoundsView(buf);
        const len = taByteLengthOf(buf);
        const bufOffset = taByteOffsetOf(buf);
        if (s === undefined || numberIsNaN(s)) s = 0;
        else {
            s = mathTrunc(s);
            if (s < 0) { s += len; if (s < 0) s = 0; }
            else if (s > len) s = len;
        }
        if (s < 0) s = 0;
        else if (s > len) s = len;
        if (e === undefined) e = len;
        else if (numberIsNaN(e)) e = 0;
        else {
            e = mathTrunc(e);
            if (e < 0) { e += len; if (e < 0) e = 0; }
            else if (e > len) e = len;
        }
        if (e < s) e = s;
        try {
            return new makeUint8Array(taBufferOf(buf), bufOffset + s, e - s);
        } catch {
            // Only reachable for a zero-length slice over a detached
            // buffer (indices above are clamped to the live length).
            return new makeUint8Array(0);
        }
    }
    const typedArrayIndexOf = fnCallBind(typedArrayProto.indexOf);
    const typedArrayLastIndexOf = fnCallBind(typedArrayProto.lastIndexOf);

    const dvBufferOf = fnCallBind(getOwnPropertyDescriptor(dataViewProto, "buffer").get);
    const dvByteOffsetOf = fnCallBind(getOwnPropertyDescriptor(dataViewProto, "byteOffset").get);
    const dvByteLengthOf = fnCallBind(getOwnPropertyDescriptor(dataViewProto, "byteLength").get);

    const abByteLengthOf = fnCallBind(getOwnPropertyDescriptor(arrayBufferProto, "byteLength").get);
    const sabByteLengthOf = typeof SharedArrayBuffer === "function"
        ? fnCallBind(getOwnPropertyDescriptor(SharedArrayBuffer.prototype, "byteLength").get)
        : null;
    const stringIndexOf = fnCallBind(String.prototype.indexOf);
    const stringLastIndexOf = fnCallBind(String.prototype.lastIndexOf);
    const stringSlice = fnCallBind(String.prototype.slice);
    const stringStartsWith = fnCallBind(String.prototype.startsWith);
    const stringEndsWith = fnCallBind(String.prototype.endsWith);
    const stringTrim = fnCallBind(String.prototype.trim);
    const bootStringCharCodeAt = fnCallBind(String.prototype.charCodeAt);
    const bootStringValueOf = fnCallBind(String.prototype.valueOf);
    const stringReplaceAll = typeof String.prototype.replaceAll === "function"
        ? fnCallBind(String.prototype.replaceAll)
        : null;
    const stringToUpperCase = fnCallBind(String.prototype.toUpperCase);
    const stringToLowerCase = fnCallBind(String.prototype.toLowerCase);
    const stringReplace = fnCallBind(String.prototype.replace);
    const stringFromCharCode = String.fromCharCode;
    const stringFromCodePoint = typeof String.fromCodePoint === "function" ? String.fromCodePoint : null;
    const stringCoerce = String;
    // May be null at boot on V8 (its fallback DOMException is installed
    // after this factory runs); `bindNodeDomException` (wired through the
    // web-globals bag in helpers.rs) fills it in when that happens.
    let resolvedDOMException = typeof DOMException === "function" ? DOMException : null;
    function bindNodeDomException(ctor) {
        if (typeof ctor === "function") resolvedDOMException = ctor;
    }
    // Same late-binding pattern for `structuredClone`: the factory runs
    // before `install_web_globals` installs the runtime `structuredClone`,
    // so the initial capture is often null (Lite) and `bindNodeStructuredClone`
    // (wired through the web-globals bag in helpers.rs) fills in the real
    // runtime function when the web installer runs. `node:perf_hooks` reads
    // this binding at call time, never a factory-time snapshot.
    let resolvedStructuredClone = typeof structuredClone === "function" ? structuredClone : null;
    function bindNodeStructuredClone(fn) {
        if (typeof fn === "function") resolvedStructuredClone = fn;
    }
    const NativeDataView = DataView;
    const arrayPushIntrinsic = fnCallBind(arrayPrototype.push);
    function normalizeBlockedBuiltin(specifier) {
        let normalized = "";
        for (let i = 0; i < specifier.length; i++) {
            const code = bootStringCharCodeAt(specifier, i);
            normalized += code >= 65 && code <= 90
                ? stringFromCharCode(code + 32)
                : stringSlice(specifier, i, i + 1);
        }
        while (normalized.length > 0 && stringEndsWith(normalized, "/")) {
            normalized = stringSlice(normalized, 0, normalized.length - 1);
        }
        return normalized;
    }
    {
        const blocked = host.blockedBuiltins;
        if (arrayIsArray(blocked)) {
            for (let i = 0; i < blocked.length; i++) {
                const specifier = blocked[i];
                if (typeof specifier === "string") {
                    const normalized = normalizeBlockedBuiltin(specifier);
                    if (normalized.length > 0) bootSetAdd(blockedBuiltinSet, normalized);
                }
            }
        } else if (blocked instanceof makeSet) {
            bootSetForEach(blocked, (specifier) => {
                if (typeof specifier === "string") {
                    const normalized = normalizeBlockedBuiltin(specifier);
                    if (normalized.length > 0) bootSetAdd(blockedBuiltinSet, normalized);
                }
            });
        }
    }
    const reflectOwnKeys = Reflect.ownKeys;
    const reflectConstruct = Reflect.construct;
    const bootDecodeURIComponent = decodeURIComponent;
    const bootEncodeURIComponent = encodeURIComponent;
    const bootURIError = URIError;
    const NativeWeakRef = typeof WeakRef === "function" ? WeakRef : undefined;
    // Private holder wired through __vaelWebGlobals so node:events can read
    // EventTarget listeners without any Symbol.for escape hatch. The web
    // globals installer fills in getEventTargetListeners at boot.
    const vaelEventTargetListenersHolder = objectCreate(null);
    vaelEventTargetListenersHolder.getEventTargetListeners = null;
    const weakRefDeref = NativeWeakRef ? fnCallBind(NativeWeakRef.prototype.deref) : null;
    const NativeFinalizationRegistry = typeof FinalizationRegistry === "function" ? FinalizationRegistry : undefined;
    const finalizationRegister = NativeFinalizationRegistry
        ? fnCallBind(NativeFinalizationRegistry.prototype.register)
        : null;
    const finalizationUnregister = NativeFinalizationRegistry
        ? fnCallBind(NativeFinalizationRegistry.prototype.unregister)
        : null;
    const bootPromiseResolve = Promise.resolve.bind(Promise);
    const bootPromiseReject = Promise.reject.bind(Promise);
    const bootArrayFrom = Array.from;
    const bootArrayBufferIsView = ArrayBuffer.isView;
    const BigIntCtor = BigInt;
    const bootNumberIsNaN = Number.isNaN;
    const bootNumberIsSafeInteger = Number.isSafeInteger;
    const bootNumberParseInt = Number.parseInt;
    const bootNumberParseFloat = typeof Number.parseFloat === "function" ? Number.parseFloat : null;
    const bootAbortSignalCtor = typeof AbortSignal === "function" ? AbortSignal : null;
    const bootAbortControllerCtor = typeof AbortController === "function" ? AbortController : null;
    // One-shot `node:sys` deprecation (DEP0025, NSYS-07). `processMod` is
    // resolved at call time; this helper only runs after the factory has
    // finished constructing every module, so the TDZ is never observed.
    let sysDeprecationWarned = false;
    function warnNodeSysDeprecated() {
        if (sysDeprecationWarned) return;
        sysDeprecationWarned = true;
        try {
            if (typeof processMod !== "undefined" && processMod !== null
                && typeof processMod.emitWarning === "function") {
                processMod.emitWarning("sys is deprecated. Use `node:util` instead.", {
                    type: "DeprecationWarning",
                    code: "DEP0025",
                });
            }
        } catch {
            // Deprecation delivery must never break module resolution.
        }
    }
    const bootErrorCaptureStackTrace = typeof Error.captureStackTrace === "function"
        ? Error.captureStackTrace.bind(Error)
        : null;
    const bootQueueMicrotask = typeof queueMicrotask === "function" ? queueMicrotask : null;
    function nodeBuiltinNeedsPrefix(bare) {
        return bare === "sea" || bare === "sqlite" || bare === "quic" || bare === "test" ||
            bare === "test/reporters" || bare === "ffi";
    }
    const bootProtos = (() => {
        const NativeWeakMapCtor = WeakMap;
        const NativeWeakSetCtor = WeakSet;
        const NativeMapCtor = Map;
        const NativeSetCtor = Set;
        const NativePromiseCtor = Promise;
        const NativeSymbolCtor = Symbol;
        const NativeDateCtor = Date;
        const NativeRegExpCtor = RegExp;
        const abDetachedDesc = getOwnPropertyDescriptor(arrayBufferProto, "detached");
        const typedArrayCtors = objectFreeze({
            __proto__: null,
            Int8Array: typeof Int8Array === "function" ? Int8Array : null,
            Uint8Array: makeUint8Array,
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
        const regExpFlagGetters = [];
        const flagNames = ["hasIndices", "global", "ignoreCase", "multiline", "dotAll", "unicode", "unicodeSets", "sticky"];
        for (let i = 0; i < flagNames.length; i += 1) {
            const desc = getOwnPropertyDescriptor(NativeRegExpCtor.prototype, flagNames[i]);
            regExpFlagGetters[i] = desc && typeof desc.get === "function" ? fnCallBind(desc.get) : null;
        }
        objectFreeze(regExpFlagGetters);
        return objectFreeze({
            weakMapGet: WeakMap.prototype.get,
            weakMapSet: WeakMap.prototype.set,
            weakMapHas: WeakMap.prototype.has,
            weakMapDelete: WeakMap.prototype.delete,
            weakSetAdd: WeakSet.prototype.add,
            weakSetHas: WeakSet.prototype.has,
            promiseThen: NativePromiseCtor.prototype.then,
            boundPromiseThen: bootPromiseThen,
            promiseResolveIntrinsic: bootPromiseResolve,
            promiseRaceIntrinsic: NativePromiseCtor.race,
            promiseAllIntrinsic: NativePromiseCtor.all,
            NativeProxy: Proxy,
            arrayJoinIntrinsic: fnCallBind(arrayPrototype.join),
            arraySliceIntrinsic: fnCallBind(arrayPrototype.slice),
            arrayFilterIntrinsic: fnCallBind(arrayPrototype.filter),
            arrayPushIntrinsic: fnCallBind(arrayPrototype.push),
            stringSplitIntrinsic: fnCallBind(String.prototype.split),
            stringRepeatIntrinsic: fnCallBind(String.prototype.repeat),
            stringConcatIntrinsic: fnCallBind(String.prototype.concat),
            stringFromCodePointIntrinsic: typeof String.fromCodePoint === "function" ? String.fromCodePoint : null,
            arrayIndexOfIntrinsic: fnCallBind(arrayPrototype.indexOf),
            arrayFindIndex: fnCallBind(arrayPrototype.findIndex),
            arrayShiftIntrinsic: fnCallBind(arrayPrototype.shift),
            arraySpliceIntrinsic: fnCallBind(arrayPrototype.splice),
            mapIterProtoNext: fnCallBind(getPrototypeOf(new NativeMapCtor().entries()).next),
            setIterProtoNext: fnCallBind(getPrototypeOf(new NativeSetCtor().values()).next),
            abDetachedGet: abDetachedDesc && typeof abDetachedDesc.get === "function" ? fnCallBind(abDetachedDesc.get) : null,
            abTransferIntrinsic: typeof arrayBufferProto.transfer === "function" ? fnCallBind(arrayBufferProto.transfer) : null,
            taLengthOf: fnCallBind(getOwnPropertyDescriptor(typedArrayProto, "length").get),
            dateGetTimeIntrinsic: fnCallBind(NativeDateCtor.prototype.getTime),
            regExpSourceGet: fnCallBind(getOwnPropertyDescriptor(NativeRegExpCtor.prototype, "source").get),
            regExpFlagGetters,
            mapSizeGet: fnCallBind(getOwnPropertyDescriptor(NativeMapCtor.prototype, "size").get),
            mapGetIntrinsic: fnCallBind(NativeMapCtor.prototype.get),
            mapSetIntrinsic: fnCallBind(NativeMapCtor.prototype.set),
            mapHasIntrinsic: fnCallBind(NativeMapCtor.prototype.has),
            mapDeleteIntrinsic: fnCallBind(NativeMapCtor.prototype.delete),
            mapValuesIntrinsic: fnCallBind(NativeMapCtor.prototype.values),
            mapEntriesIntrinsic: fnCallBind(NativeMapCtor.prototype.entries),
            stringLastIndexOfIntrinsic: fnCallBind(String.prototype.lastIndexOf),
            setAdd: NativeSetCtor.prototype.add,
            setHas: NativeSetCtor.prototype.has,
            setDelete: NativeSetCtor.prototype.delete,
            setValues: NativeSetCtor.prototype.values,
            regExpTest: fnCallBind(RegExp.prototype.test),
            setSizeGet: fnCallBind(getOwnPropertyDescriptor(NativeSetCtor.prototype, "size").get),
            setAddIntrinsic: fnCallBind(NativeSetCtor.prototype.add),
            setHasIntrinsic: fnCallBind(NativeSetCtor.prototype.has),
            setDeleteIntrinsic: fnCallBind(NativeSetCtor.prototype.delete),
            setValuesIntrinsic: fnCallBind(NativeSetCtor.prototype.values),
            arrayUnshift: fnCallBind(arrayPrototype.unshift),
            arrayPop: fnCallBind(arrayPrototype.pop),
            dateNow: fnCallBind(NativeDateCtor.now),
            objectToString: fnCallBind(Object.prototype.toString),
            numberValueOfIntrinsic: fnCallBind(Number.prototype.valueOf),
            numberToFixedIntrinsic: fnCallBind(Number.prototype.toFixed),
            stringValueOfIntrinsic: fnCallBind(String.prototype.valueOf),
            booleanValueOfIntrinsic: fnCallBind(Boolean.prototype.valueOf),
            bigintValueOfIntrinsic: fnCallBind(BigInt.prototype.valueOf),
            symbolValueOfIntrinsic: fnCallBind(NativeSymbolCtor.prototype.valueOf),
            mapForEach: fnCallBind(NativeMapCtor.prototype.forEach),
            weakSetAddBound: fnCallBind(NativeWeakSetCtor.prototype.add),
            weakSetHasBound: fnCallBind(NativeWeakSetCtor.prototype.has),
            weakSetDeleteBound: fnCallBind(NativeWeakSetCtor.prototype.delete),
            stringCharCodeAt: bootStringCharCodeAt,
            typedArrayCtors,
            cloneErrorCtors: objectFreeze({
                __proto__: null, Error, EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError,
            }),
            NativeArrayBuffer: makeArrayBuffer,
            NativeDataView: DataView,
            NativeDate: NativeDateCtor,
            NativeRegExp: NativeRegExpCtor,
            NativeMap: NativeMapCtor,
            NativeSet: NativeSetCtor,
            NativePromise: NativePromiseCtor,
            NativeWeakMap: NativeWeakMapCtor,
            NativeWeakSet: NativeWeakSetCtor,
            NativeArray: Array,
            globalObject: Function("return this")(),
            NativeNumber: numberCoerce,
            NativeString: stringCoerce,
            NativeError: makeError,
            NativeBigInt: BigIntCtor,
            NativeSymbol: NativeSymbolCtor,
        });
    })();
    const bootErrorStackInfo = (() => {
        if (isV8) return null;
        const NativeError = makeError;
        const stackGetter = getOwnPropertyDescriptor(NativeError.prototype, "stack")?.get;
        const bootPrepare = getOwnPropertyDescriptor(NativeError, "prepareStackTrace");
        const bootLimit = getOwnPropertyDescriptor(NativeError, "stackTraceLimit");
        const bootPrepareGet = bootPrepare && bootPrepare.get;
        const bootLimitGet = bootLimit && bootLimit.get;
        const bootLimitSet = bootLimit && bootLimit.set;
        // quickjs.c caps backtraces at countof(csd), with CallSiteData csd[64].
        const QUICKJS_MAX_BACKTRACE_FRAMES = 64;
        let bootLimitRaised = false;
        if (typeof bootLimitSet === "function") {
            try {
                Reflect.apply(bootLimitSet, NativeError, [QUICKJS_MAX_BACKTRACE_FRAMES]);
                if (typeof bootLimitGet === "function") {
                    const current = Reflect.apply(bootLimitGet, NativeError, []);
                    bootLimitRaised = typeof current === "number" && Number.isFinite(current) && current >= QUICKJS_MAX_BACKTRACE_FRAMES;
                } else {
                    bootLimitRaised = true;
                }
            } catch (_err) {}
        } else if (bootLimit && bootLimit.writable === true) {
            try {
                NativeError.stackTraceLimit = QUICKJS_MAX_BACKTRACE_FRAMES;
                const current = NativeError.stackTraceLimit;
                bootLimitRaised = typeof current === "number" && Number.isFinite(current) && current >= QUICKJS_MAX_BACKTRACE_FRAMES;
            } catch (_err) {}
        } else if (bootLimit && typeof bootLimit.value === "number" && Number.isFinite(bootLimit.value) && bootLimit.value >= QUICKJS_MAX_BACKTRACE_FRAMES) {
            bootLimitRaised = true;
        }
        return objectFreeze({ stackGetter, bootPrepare, bootLimit, bootPrepareGet, bootLimitGet, bootLimitSet, bootLimitRaised });
    })();

    function defineDataProp(obj, name, value) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = true;
        desc.enumerable = true;
        desc.configurable = true;
        objectDefineProperty(obj, name, desc);
    }

    function makeNodeError(Ctor, code, message) {
        const err = new Ctor(message);
        defineDataProp(err, "code", code);
        return err;
    }

    function formatArgTypeReceived(val) {
        if (val === undefined) return " Received undefined";
        if (val === null) return " Received null";
        if (typeof val === "string") return ` Received type string ('${val}')`;
        if (typeof val === "function") return ` Received function ${val.name || ""}`;
        if (typeof val === "bigint") return ` Received type bigint (${stringCoerce(val)}n)`;
        if (typeof val === "object") {
            const ctorName = val.constructor && val.constructor.name;
            return ctorName ? ` Received an instance of ${ctorName}` : " Received an instance of Object";
        }
        return ` Received type ${typeof val} (${stringCoerce(val)})`;
    }

    function scheduleMicrotask(fn) {
        const wrapped = wrapAsyncCallback ? wrapAsyncCallback(fn) : fn;
        if (typeof queueMicrotask === "function") {
            queueMicrotask(wrapped);
        } else {
            Promise.resolve().then(wrapped);
        }
    }

    function socketReadableEof(socket) {
        socket.push(null);
        // Empty EOF on an unpaused socket should end the readable side even
        // when nobody started flowing. Give listeners attached in this turn
        // a chance to see `end` and honor explicit pause or buffered bytes.
        if (socket.readableFlowing === null && socket.readableLength === 0) {
            scheduleMicrotask(() => {
                if (!socket.destroyed && socket.readableFlowing === null && socket.readableLength === 0) {
                    socket.read();
                }
            });
        }
    }

    function bindAsyncContinuation(fn) {
        if (typeof fn !== "function") return fn;
        return wrapAsyncCallback ? wrapAsyncCallback(fn) : fn;
    }

    function installLegacyCallable(name, Impl, initCall) {
        function callable(...args) {
            if (new.target) {
                const target = new.target === callable ? Impl : new.target;
                return Reflect.construct(Impl, args, target);
            }
            const self = this !== undefined && this !== null && (typeof this === "object" || typeof this === "function")
                ? this
                : objectCreate(callable.prototype);
            initCall(self, args);
            return self;
        }
        objectDefineProperty(callable, "name", {
            value: name,
            configurable: true,
        });
        Object.setPrototypeOf(callable, Impl);
        callable.prototype = Impl.prototype;
        objectDefineProperty(Impl.prototype, "constructor", {
            value: callable,
            writable: true,
            configurable: true,
            enumerable: false,
        });
        return callable;
    }

    function isRealArrayBuffer(val) {
        if (val === null || typeof val !== "object") return false;
        try {
            abByteLengthOf(val);
            return true;
        } catch {
            if (sabByteLengthOf !== null) {
                try {
                    sabByteLengthOf(val);
                    return true;
                } catch {
                    return false;
                }
            }
            return false;
        }
    }

    function indexedByteLength(value) {
        if (value === null || typeof value !== "object" || arrayIsArray(value)) return -1;
        const len = value.length;
        if (typeof len !== "number" || !Number.isFinite(len) || len < 0) return -1;
        return mathTrunc(len);
    }

    function copyIndexedBytes(value, len) {
        const out = new makeUint8Array(len);
        for (let i = 0; i < len; i++) {
            const n = Number(value[i]);
            out[i] = n & 0xff;
        }
        return out;
    }

    function isDetachedBuffer(buf) {
        try {
            const getter = bootProtos.abDetachedGet;
            return getter !== null && getter(buf) === true;
        } catch {
            return false;
        }
    }

    // Returns a Uint8Array view over `value`'s bytes, or `null` when `value`
    // is not an ArrayBufferView. Detached views yield an empty view rather
    // than `null`, matching Node.js (a transferred view reads as length 0).
    function readViewSlice(value) {
        if (value === null || typeof value !== "object") return null;
        let isView = false;
        try {
            isView = taTagOf(value) !== undefined;
        } catch {
            isView = false;
        }
        if (isView) {
            // Shrunk-resizable OOB typed arrays are rejected cleanly
            // (never silently read as empty); detached ones degrade.
            throwIfOutOfBoundsView(value);
            try {
                return new makeUint8Array(taBufferOf(value), taByteOffsetOf(value), taByteLengthOf(value));
            } catch {
                try {
                    if (isDetachedBuffer(taBufferOf(value))) return new makeUint8Array(0);
                } catch {
                    // Fall through.
                }
                return null;
            }
        }
        try {
            const buf = dvBufferOf(value);
            try {
                return new makeUint8Array(buf, dvByteOffsetOf(value), dvByteLengthOf(value));
            } catch {
                if (isDetachedBuffer(buf)) return new makeUint8Array(0);
                // Genuine DataView whose range is now out of bounds.
                throw new makeTypeError("Cannot perform get DataView.prototype.byteLength on a detached or out-of-bounds ArrayBuffer");
            }
        } catch (e) {
            // Re-throw our OOB TypeError above; other failures (not a
            // DataView at all) keep the `null` not-a-view signal.
            if (e instanceof makeTypeError && isDetachedOrOobView(value)) throw e;
            return null;
        }
    }

    function isDataView(value) {
        if (value === null || typeof value !== "object") return false;
        try {
            dvBufferOf(value);
            return true;
        } catch {
            return false;
        }
    }

    // True when `value` is a genuine TypedArray/DataView (proven via the
    // captured internal-slot getters, never a forged `length`/`buffer`)
    // whose backing buffer is detached or whose fixed range is now out of
    // bounds (e.g. after a resizable ArrayBuffer shrank). This distinguishes
    // such views from non-views so callers never fall through to treating
    // them as strings (`String(dv)` === "[object DataView]").
    function isDetachedOrOobView(value) {
        if (value === null || typeof value !== "object") return false;
        let tag;
        try {
            tag = taTagOf(value);
        } catch {
            tag = undefined;
        }
        if (tag !== undefined) {
            // Geometric check first (some engines report the stored
            // fixed length for shrunk views): range past the live
            // backing length is out of bounds.
            try {
                const off = taByteOffsetOf(value);
                const len = taByteLengthOf(value);
                if (off + len > arrayBufferByteLen(taBufferOf(value))) return true;
            } catch {
                return true;
            }
            // TypedArray (including Uint8Array and BigInt kinds):
            // invoke the boot-captured read-only
            // `%TypedArray%.prototype.values` intrinsic. Creating the
            // iterator performs MakeTypedArrayWithBufferWitnessRecord +
            // IsTypedArrayOutOfBounds: it throws TypeError for detached
            // AND for shrunk-resizable fixed views (which otherwise
            // report byteOffset/byteLength 0), and succeeds cleanly on
            // valid views — including valid zero-length views and
            // immutable-backed views — without mutating anything.
            try {
                typedArrayValues(value);
                return false;
            } catch {
                return true;
            }
        }
        try {
            dvBufferOf(value);
        } catch {
            return false;
        }
        // DataView: the captured byteLength getter throws on detached
        // and on out-of-bounds (shrunk resizable) views.
        try {
            dvByteLengthOf(value);
            return false;
        } catch {
            return true;
        }
    }

    // Throws a clean TypeError for genuine out-of-bounds views whose
    // buffer is NOT detached (shrunk resizable ArrayBuffers). Detached
    // views keep their legacy empty degradation at call sites that
    // historically treat transfer as length 0.
    function throwIfOutOfBoundsView(value) {
        if (!isDetachedOrOobView(value)) return;
        let buf;
        let tag;
        try {
            tag = taTagOf(value);
        } catch {
            tag = undefined;
        }
        try {
            buf = tag !== undefined ? taBufferOf(value) : dvBufferOf(value);
        } catch {
            return;
        }
        if (!isDetachedBuffer(buf)) {
            throw new makeTypeError("Cannot perform get TypedArray.prototype.byteLength on a detached or out-of-bounds ArrayBuffer");
        }
    }

    // Copies `view` when it is SharedArrayBuffer-backed so host ops (which
    // borrow non-shared memory) can read it. Node.js supports SAB-backed
    // buffers everywhere; the copy is the uniform cross-engine mechanism.
    function nonSharedView(view) {
        try {
            const buf = taBufferOf(view);
            if (isSharedArrayBuffer(buf)) {
                const copy = new makeUint8Array(taByteLengthOf(view));
                typedArraySet(copy, view);
                return copy;
            }
        } catch {
            // Not a typed array view: return as-is for the caller to reject.
        }
        return view;
    }

    function assertString(value, name) {
        if (typeof value !== "string") {
            throw new makeTypeError(`${name} must be a string`);
        }
        return value;
    }

    // Node-shaped string validation for `node:path` (NPATH-10/16): type
    // errors carry `ERR_INVALID_ARG_TYPE`. The length bound is checked
    // BEFORE any code-unit scan. Lone UTF-16 surrogates are preserved
    // losslessly across the Rust boundary (NPATH-10): the shared path
    // core operates on UTF-8 strings, so a lone surrogate is encoded as
    // an escaped sentinel sequence (U+E000 + "0" + 4 hex digits) before
    // the host call and decoded back to the exact UTF-16 code units on
    // return — V8, Lite, and Node.js then agree on lone-surrogate paths
    // instead of replacing or rejecting them. Literal U+E000 characters
    // double-escape, so the encoding is unambiguous; the fast path (no
    // lone surrogate and no U+E000 present) returns the input unchanged
    // with zero overhead. The sentinel characters are never separators,
    // dots, or colons, so Rust-side segment, extension, suffix, and
    // reserved-name logic sees them as ordinary filename characters.
    const PATH_LONE_SENTINEL = "\uE000";
    const MAX_PATH_UTF16_LENGTH = 4 * 1024 * 1024;

    function pathHexValue(code) {
        if (code >= 48 && code <= 57) return code - 48;
        if (code >= 65 && code <= 70) return code - 55;
        if (code >= 97 && code <= 102) return code - 87;
        return -1;
    }

    function pathHex4(code) {
        const hex = "0123456789ABCDEF";
        let out = "";
        for (let shift = 12; shift >= 0; shift -= 4) out += hex[(code >> shift) & 0x0f];
        return out;
    }

    function assertPathString(value, name) {
        if (typeof value !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "${name}" argument must be of type string.${formatArgTypeReceived(value)}`,
            );
        }
        if (value.length > MAX_PATH_UTF16_LENGTH) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `The "${name}" argument must be <= ${MAX_PATH_UTF16_LENGTH} characters`,
            );
        }
        // The encoded UTF-8 byte ceiling is enforced incrementally, in
        // both scans, so a lone-surrogate-heavy input (each sentinel is
        // 8 UTF-8 bytes) is rejected before the encoded string itself
        // can grow past the budget.
        const pathRangeError = () => makeNodeError(
            makeRangeError,
            "ERR_OUT_OF_RANGE",
            `The "${name}" argument must be <= ${MAX_PATH_UTF16_LENGTH} characters`,
        );
        let needsEncode = false;
        let utf8Bytes = 0;
        for (let i = 0; i < value.length; i += 1) {
            const code = bootStringCharCodeAt(value, i);
            if (code === 0xe000) {
                needsEncode = true;
                break;
            }
            if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < value.length ? bootStringCharCodeAt(value, i + 1) : 0;
                if (next < 0xdc00 || next > 0xdfff) {
                    needsEncode = true;
                    break;
                }
                utf8Bytes += 4;
                i += 1;
            } else if (code >= 0xdc00 && code <= 0xdfff) {
                needsEncode = true;
                break;
            } else if (code < 0x80) {
                utf8Bytes += 1;
            } else if (code < 0x800) {
                utf8Bytes += 2;
            } else {
                utf8Bytes += 3;
            }
            if (utf8Bytes > MAX_PATH_UTF16_LENGTH) throw pathRangeError();
        }
        if (!needsEncode) return value;
        let out = "";
        let encodedBytes = 0;
        for (let i = 0; i < value.length; i += 1) {
            const code = bootStringCharCodeAt(value, i);
            if (code === 0xe000) {
                encodedBytes += 6;
                if (encodedBytes > MAX_PATH_UTF16_LENGTH) throw pathRangeError();
                out += "\uE000\uE000";
            } else if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < value.length ? bootStringCharCodeAt(value, i + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    encodedBytes += 4;
                    if (encodedBytes > MAX_PATH_UTF16_LENGTH) throw pathRangeError();
                    out += stringSlice(value, i, i + 2);
                    i += 1;
                } else {
                    encodedBytes += 8;
                    if (encodedBytes > MAX_PATH_UTF16_LENGTH) throw pathRangeError();
                    out += `\uE0000${pathHex4(code)}`;
                }
            } else if (code >= 0xdc00 && code <= 0xdfff) {
                encodedBytes += 8;
                if (encodedBytes > MAX_PATH_UTF16_LENGTH) throw pathRangeError();
                out += `\uE0000${pathHex4(code)}`;
            } else {
                encodedBytes += code < 0x80 ? 1 : code < 0x800 ? 2 : 3;
                if (encodedBytes > MAX_PATH_UTF16_LENGTH) throw pathRangeError();
                out += stringSlice(value, i, i + 1);
            }
        }
        return out;
    }

    function decodePathString(value) {
        if (typeof value !== "string") return value;
        if (stringIndexOf(value, PATH_LONE_SENTINEL) === -1) return value;
        let out = "";
        let i = 0;
        while (i < value.length) {
            const code = bootStringCharCodeAt(value, i);
            if (code !== 0xe000) {
                out += stringSlice(value, i, i + 1);
                i += 1;
                continue;
            }
            if (i + 1 >= value.length) {
                out += PATH_LONE_SENTINEL;
                i += 1;
                continue;
            }
            const next = bootStringCharCodeAt(value, i + 1);
            if (next === 0xe000) {
                out += PATH_LONE_SENTINEL;
                i += 2;
                continue;
            }
            if (next === 0x30 && i + 5 < value.length) {
                let cp = 0;
                let ok = true;
                for (let k = 0; k < 4; k += 1) {
                    const hv = pathHexValue(bootStringCharCodeAt(value, i + 2 + k));
                    if (hv < 0) {
                        ok = false;
                        break;
                    }
                    cp = cp * 16 + hv;
                }
                if (ok && cp >= 0xd800 && cp <= 0xdfff) {
                    out += stringFromCharCode(cp);
                    i += 6;
                    continue;
                }
            }
            out += PATH_LONE_SENTINEL;
            i += 1;
        }
        return out;
    }

    // `pathToFileURL` input validation: like Node, lone surrogates become
    // U+FFFD (the WHATWG URL serializer's behavior) rather than the
    // reversible sentinel encoding used for `node:path` results.
    function assertFilePathString(value, name) {
        if (typeof value !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "${name}" argument must be of type string.${formatArgTypeReceived(value)}`,
            );
        }
        if (value.length > MAX_PATH_UTF16_LENGTH) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `The "${name}" argument must be <= ${MAX_PATH_UTF16_LENGTH} characters`,
            );
        }
        let out = null;
        let chunkStart = 0;
        for (let i = 0; i < value.length; i += 1) {
            const code = bootStringCharCodeAt(value, i);
            let lone = false;
            if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < value.length ? bootStringCharCodeAt(value, i + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) i += 1;
                else lone = true;
            } else if (code >= 0xdc00 && code <= 0xdfff) {
                lone = true;
            }
            if (lone) {
                if (out === null) out = "";
                out += stringSlice(value, chunkStart, i) + "\uFFFD";
                chunkStart = i + 1;
            }
        }
        return out === null ? value : out + stringSlice(value, chunkStart);
    }

    // Validated `process.cwd()` for host path calls: type/length/surrogate
    // handling identical to path arguments (Split B L-2).
    function validatedEncodedCwd() {
        return assertPathString(processMod.cwd(), "cwd");
    }

    // Win32 per-drive cwd entries (`=C:`) read through the runtime/worker
    // environment overlay (`process.env` writes), probing both letter
    // cases without scanning the whole environment snapshot.
    function processEnvOverlayGet(key) {
        if (envOverrides.has(key)) return envOverrides.get(key);
        if (envDeleted.has(key)) return undefined;
        return processEnvGet(key);
    }

    function win32EnvEntries() {
        const out = [];
        const letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        for (let i = 0; i < letters.length; i += 1) {
            const key = `=${stringSlice(letters, i, i + 1)}:`;
            const value = processEnvOverlayGet(key);
            if (value !== undefined) {
                const pair = [];
                defineDataProp(pair, 0, key);
                defineDataProp(pair, 1, assertPathString(stringCoerce(value), "env"));
                defineDataProp(out, out.length, pair);
            }
        }
        return out;
    }

    function normalizeEncoding(enc, fallback = "utf8") {
        if (enc === undefined || enc === null) {
            return fallback;
        }
        if (typeof enc !== "string") {
            throw new makeTypeError("encoding must be a string");
        }
        const lower = stringToLowerCase(enc);
        switch (lower) {
            case "utf8":
            case "utf-8":
                return "utf8";
            case "utf16le":
            case "utf-16le":
            case "ucs2":
            case "ucs-2":
                return "utf16le";
            case "hex":
                return "hex";
            case "base64":
                return "base64";
            case "base64url":
                return "base64url";
            case "latin1":
            case "binary":
                return "latin1";
            case "ascii":
                return "ascii";
            default:
                throw makeNodeError(makeTypeError, "ERR_UNKNOWN_ENCODING", `Unknown encoding: ${enc}`);
        }
    }

    function isKnownEncoding(enc) {
        if (typeof enc !== "string") return false;
        switch (stringToLowerCase(enc)) {
            case "utf8":
            case "utf-8":
            case "utf16le":
            case "utf-16le":
            case "ucs2":
            case "ucs-2":
            case "hex":
            case "base64":
            case "base64url":
            case "latin1":
            case "binary":
            case "ascii":
                return true;
            default:
                return false;
        }
    }

    const MAX_TO_BYTES = 64 * 1024 * 1024;
    // Stream-consumer collection bound (node:stream/consumers blob()):
    // collecting an unbounded stream into memory stays capped at 64 MiB
    // as a hardening policy, independent of Blob constructor sizes.
    const MAX_BLOB_BYTES = MAX_TO_BYTES;
    // Blob/File constructor sizes follow Node.js (up to MAX_LENGTH).
    const MAX_BLOB_LENGTH = 9007199254740991;

    // --- Code-unit-accurate string/byte conversion helpers -----------------
    // Rust `String` values cannot hold lone UTF-16 surrogates, and the Lite
    // host conversion rejects them. These helpers keep Node.js semantics at
    // the JS boundary: UTF-16LE moves raw code units, latin1/ascii writes
    // truncate per code *unit*, and UTF-8 replaces lone surrogates with
    // U+FFFD before the owning string crosses into Rust.

    function containsSurrogate(str) {
        for (let i = 0; i < str.length; i++) {
            const code = bootStringCharCodeAt(str, i);
            if (code >= 0xd800 && code <= 0xdfff) return true;
        }
        return false;
    }

    function hasLoneSurrogate(str) {
        for (let i = 0; i < str.length; i++) {
            const code = bootStringCharCodeAt(str, i);
            if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < str.length ? bootStringCharCodeAt(str, i + 1) : 0;
                if (next < 0xdc00 || next > 0xdfff) return true;
                i++;
            } else if (code >= 0xdc00 && code <= 0xdfff) {
                return true;
            }
        }
        return false;
    }

    function replaceLoneSurrogates(str) {
        if (!hasLoneSurrogate(str)) return str;
        let out = "";
        let segmentStart = 0;
        for (let i = 0; i < str.length; i++) {
            const code = bootStringCharCodeAt(str, i);
            let lone = false;
            if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < str.length ? bootStringCharCodeAt(str, i + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    i++;
                    continue;
                }
                lone = true;
            } else if (code >= 0xdc00 && code <= 0xdfff) {
                lone = true;
            }
            if (lone) {
                out += stringSlice(str, segmentStart, i) + "\ufffd";
                segmentStart = i + 1;
            }
        }
        out += stringSlice(str, segmentStart);
        return out;
    }

    function encodeStringToBytes(str, enc) {
        if (enc === "utf16le") {
            const bytes = new makeUint8Array(str.length * 2);
            for (let i = 0; i < str.length; i++) {
                const code = bootStringCharCodeAt(str, i);
                bytes[i * 2] = code & 0xff;
                bytes[i * 2 + 1] = code >> 8;
            }
            return bytes;
        }
        if (enc === "latin1" || enc === "ascii") {
            if (!containsSurrogate(str)) {
                return host.bufferDecode(str, enc);
            }
            const bytes = new makeUint8Array(str.length);
            for (let i = 0; i < str.length; i++) {
                bytes[i] = bootStringCharCodeAt(str, i) & 0xff;
            }
            return bytes;
        }
        if (enc === "utf8" || enc === "base64" || enc === "base64url") {
            return host.bufferDecode(replaceLoneSurrogates(str), enc);
        }
        // hex: host conversion is lossy on both engines; the strict policy
        // rejects any resulting non-hex input.
        return host.bufferDecode(str, enc);
    }

    // Bounds the string slice handed to the encoder so `buf.write(str, off,
    // len)` never encodes (or copies) more than roughly `maxBytes` of
    // output, matching Node.js prefix-write semantics.
    function encodeStringBounded(str, enc, maxBytes) {
        if (enc === "base64" || enc === "base64url") {
            // Preferred path: bounded-output native decode streams the
            // string natively and stops as soon as `maxBytes` decoded
            // bytes (or the first `=`) are reached — no JS-side scan or
            // collected-string allocation. When the host lacks the
            // bounded op, fall back to the JS skip-scan below: bound by
            // DECODED bytes, not raw input characters, scanning while
            // skipping ignored/non-alphabet characters and stopping at
            // the first `=` or once enough valid base64 characters for
            // `maxBytes` decoded bytes are collected (4 valid chars per
            // 3 bytes, plus a final partial quantum of 2 chars for 1
            // leftover byte or 3 for 2). The scan is O(input length)
            // only over the prefix needed for output — junk after those
            // symbols is never examined — and never slices the raw input
            // by character count: leading junk must not starve the write
            // (e.g. 20 `!`s before "YQ" still writes 0x61).
            if (typeof host.bufferDecodeBase64Bounded === "function") {
                return host.bufferDecodeBase64Bounded(str, maxBytes);
            }
            const fullQuanta = mathTrunc(maxBytes / 3);
            const remBytes = maxBytes - fullQuanta * 3;
            let needed = fullQuanta * 4 + (remBytes === 0 ? 0 : remBytes === 1 ? 2 : 3);
            if (needed < 0) needed = 0;
            let collected = "";
            for (let i = 0; i < str.length && collected.length < needed; i++) {
                const code = bootStringCharCodeAt(str, i);
                if (code === 61) break; // '=' padding terminates the quantum stream
                const valid = (code >= 65 && code <= 90)
                    || (code >= 97 && code <= 122)
                    || (code >= 48 && code <= 57)
                    || code === 43 || code === 47 // + /
                    || code === 45 || code === 95; // - _
                if (valid) collected += stringSlice(str, i, i + 1);
            }
            return encodeStringToBytes(collected, enc);
        }
        let unitLimit;
        if (enc === "hex") {
            unitLimit = maxBytes * 2;
        } else {
            // utf8/latin1/ascii/utf16le: one code unit produces at most
            // 4 bytes transiently before the caller's truncation step.
            unitLimit = maxBytes;
        }
        if (unitLimit < 1) unitLimit = 1;
        const sliced = str.length > unitLimit ? stringSlice(str, 0, unitLimit) : str;
        return encodeStringToBytes(sliced, enc);
    }

    function byteLengthOfString(str, enc) {
        if (enc === "utf16le") return str.length * 2;
        if (enc === "latin1" || enc === "ascii") return str.length;
        if (enc === "hex") return mathTrunc(str.length / 2);
        if (enc === "utf8") {
            if (!containsSurrogate(str)) return host.bufferByteLength(str, enc);
            let total = 0;
            for (let i = 0; i < str.length; i++) {
                const code = bootStringCharCodeAt(str, i);
                if (code >= 0xd800 && code <= 0xdbff) {
                    const next = i + 1 < str.length ? bootStringCharCodeAt(str, i + 1) : 0;
                    if (next >= 0xdc00 && next <= 0xdfff) {
                        total += 4;
                        i++;
                    } else {
                        total += 3;
                    }
                } else if (code >= 0xdc00 && code <= 0xdfff) {
                    total += 3;
                } else if (code < 0x80) {
                    total += 1;
                } else if (code < 0x800) {
                    total += 2;
                } else {
                    total += 3;
                }
            }
            return total;
        }
        return host.bufferByteLength(replaceLoneSurrogates(str), enc);
    }

    // Builds a JS string from UTF-16LE bytes preserving lone surrogates.
    // Uses the native host op when present (bulk conversion); scans first
    // only on the fallback path.
    function decodeUtf16LeToString(view) {
        const bytes = nonSharedView(view);
        if (typeof host.bufferEncodeUtf16 === "function") {
            return host.bufferEncodeUtf16(bytes);
        }
        let out = "";
        const evenLen = bytes.length - (bytes.length % 2);
        for (let i = 0; i < evenLen; i += 2) {
            out += stringFromCharCode(bytes[i] | (bytes[i + 1] << 8));
        }
        return out;
    }

    function decodeBytesToString(view, enc) {
        if (enc === "utf16le") {
            const len = taByteLengthOf(view);
            return decodeUtf16LeToString(uint8ViewSlice(view, 0, len - (len % 2)));
        }
        if (enc === "latin1" || enc === "ascii") {
            const mask = enc === "ascii" ? 0x7f : 0xff;
            let out = "";
            const Uint16Ctor = bootProtos.typedArrayCtors.Uint16Array;
            const chunk = new Uint16Ctor(8192);
            // Live slot getter (never the guest-hookable `.length`).
            const viewLen = taByteLengthOf(view);
            for (let base = 0; base < viewLen; base += 8192) {
                const end = base + 8192 < viewLen ? base + 8192 : viewLen;
                const count = end - base;
                // Species-free direct-constructor view of the first
                // `count` elements (never `%TypedArray%.prototype.subarray`).
                const codes = count === 8192
                    ? chunk
                    : new Uint16Ctor(taBufferOf(chunk), taByteOffsetOf(chunk), count);
                for (let i = 0; i < count; i++) {
                    codes[i] = view[base + i] & mask;
                }
                out += reflectApplyIntrinsic(stringFromCharCode, null, codes);
            }
            return out;
        }
        return host.bufferEncode(nonSharedView(view), enc);
    }

    // Source decoding for `transcode()`, deliberately separate from the
    // display masking in `decodeBytesToString`: bytes above 0x7F are
    // invalid ASCII source and become U+FFFD (NOT `& 0x7F` masking into
    // a valid ASCII character), so re-encoding yields `?`/EF BF BD/FD FF
    // per target. Latin1 source bytes map identity to U+0000..=U+00FF;
    // UTF-8/UTF-16LE source decoding is the shared lossy path (invalid
    // sequences and lone surrogates become U+FFFD on re-encode to utf8,
    // odd trailing UTF-16LE bytes are dropped).
    function decodeBytesForTranscode(view, enc) {
        if (enc !== "ascii") return decodeBytesToString(view, enc);
        let out = "";
        const Uint16Ctor = bootProtos.typedArrayCtors.Uint16Array;
        const chunk = new Uint16Ctor(8192);
        const viewLen = taByteLengthOf(view);
        for (let base = 0; base < viewLen; base += 8192) {
            const end = base + 8192 < viewLen ? base + 8192 : viewLen;
            const count = end - base;
            const codes = count === 8192
                ? chunk
                : new Uint16Ctor(taBufferOf(chunk), taByteOffsetOf(chunk), count);
            for (let i = 0; i < count; i++) {
                const b = view[base + i];
                codes[i] = b <= 0x7f ? b : 0xfffd;
            }
            out += reflectApplyIntrinsic(stringFromCharCode, null, codes);
        }
        return out;
    }

    function toBytes(input, encoding) {
        let bytes;
        if (typeof input === "string") {
            bytes = encodeStringToBytes(input, normalizeEncoding(encoding, "utf8"));
        } else {
            const view = readViewSlice(input);
            if (view !== null) {
                bytes = view;
            } else if (isRealArrayBuffer(input)) {
                bytes = new makeUint8Array(input);
            } else {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "data must be a string, TypedArray, DataView, or ArrayBuffer",
                );
            }
        }
        if (taByteLengthOf(bytes) > MAX_TO_BYTES) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                "data exceeds maximum length of 67108864 bytes",
            );
        }
        return bytes;
    }

    function arrayBufferByteLen(ab) {
        try {
            return abByteLengthOf(ab);
        } catch {
            return sabByteLengthOf !== null ? sabByteLengthOf(ab) : 0;
        }
    }

    function copyArrayBufferBytes(ab, limit = MAX_TO_BYTES) {
        const len = arrayBufferByteLen(ab);
        if (len > limit) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `data exceeds maximum length of ${limit} bytes`,
            );
        }
        const view = new makeUint8Array(ab, 0, len);
        const out = new makeUint8Array(len);
        typedArraySet(out, view);
        return out;
    }

    function copyUint8ArrayExact(u8) {
        const len = taByteLengthOf(u8);
        const out = new makeUint8Array(len);
        typedArraySet(out, u8);
        return out;
    }

    // -------------------------------------------------------------------------
    // node:buffer
    // -------------------------------------------------------------------------
    const BUFFER_CONSTANTS = Object.freeze({
        MAX_LENGTH: 9007199254740991,
        MAX_STRING_LENGTH: 536870888,
    });

    // Practical allocation ceiling kept separate from the reported
    // MAX_LENGTH (Node.js parity): sizes above the engine TypedArray limit
    // surface the engine's own RangeError.
    function bufferSizeOutOfRange(size) {
        return makeNodeError(
            makeRangeError,
            "ERR_OUT_OF_RANGE",
            `The value of "size" is out of range. It must be >= 0 && <= ${BUFFER_CONSTANTS.MAX_LENGTH}. Received ${size}`,
        );
    }

    // Node.js `Buffer.alloc(size)` validation: non-number is a TypeError,
    // fractional sizes truncate toward zero, NaN/negative/overflow are
    // ERR_OUT_OF_RANGE.
    function validateBufferSize(size) {
        if (typeof size !== "number") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "size" argument must be of type number.${formatArgTypeReceived(size)}`,
            );
        }
        if (numberIsNaN(size) || size < 0 || size > BUFFER_CONSTANTS.MAX_LENGTH) {
            throw bufferSizeOutOfRange(size);
        }
        return mathTrunc(size);
    }

    // Receiver brand check for read*/write* methods: derives the length from
    // the TypedArray internal slot once, so a forged receiver with shadowed
    // `length`/`buffer` properties cannot redirect the access (Node.js
    // throws ERR_INVALID_ARG_TYPE for non-Buffer receivers).
    function receiverByteLength(buf) {
        let tag;
        try {
            tag = taTagOf(buf);
        } catch {
            tag = undefined;
        }
        // Strict genuine-Uint8Array brand via the captured
        // `%TypedArray%.prototype[Symbol.toStringTag]` internal-slot
        // getter: Int32Array/Uint16Array/etc. receivers are rejected even
        // though they are TypedArrays, because byte indexing them would
        // read/write elements, not bytes.
        if (tag !== "Uint8Array") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "buf" argument must be an instance of Buffer or Uint8Array.${formatArgTypeReceived(buf)}`,
            );
        }
        try {
            return taByteLengthOf(buf);
        } catch {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                "The \"buf\" argument must be an instance of Buffer or Uint8Array",
            );
        }
    }

    function checkBufferOffset(buf, offset, byteLen) {
        const len = receiverByteLength(buf);
        if (typeof offset !== "number") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "offset" argument must be of type number.${formatArgTypeReceived(offset)}`,
            );
        }
        if (!numberIsInteger(offset)) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `The value of "offset" is out of range. It must be an integer. Received ${offset}`,
            );
        }
        if (offset < 0 || offset + byteLen > len) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `The value of "offset" is out of range. It must be >= 0 and <= ${len - byteLen}. Received ${offset}`,
            );
        }
        return offset;
    }

    // Node.js integer validator used by copy/fill/compare/copyBytesFrom:
    // non-number -> ERR_INVALID_ARG_TYPE, non-integer or out of [min,max]
    // -> ERR_OUT_OF_RANGE.
    function validateIntegerInRange(value, name, min, max) {
        if (typeof value !== "number") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "${name}" argument must be of type number.${formatArgTypeReceived(value)}`,
            );
        }
        if (!numberIsInteger(value)) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `The value of "${name}" is out of range. It must be an integer. Received ${value}`,
            );
        }
        if (value < min || value > max) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `The value of "${name}" is out of range. It must be >= ${min} && <= ${max}. Received ${value}`,
            );
        }
        return value;
    }

    // Node.js `checkInt`: coerces with Number(), only range-checks
    // (fractional values truncate on store, NaN stores as 0).
    function checkIntRange(value, min, max) {
        const coerced = numberCoerce(value);
        if (coerced < min || coerced > max) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `The value of "value" is out of range. It must be >= ${min} and <= ${max}. Received ${value}`,
            );
        }
        return coerced;
    }

    function checkBigIntRange(value, min, max) {
        if (typeof value !== "bigint") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"value\" argument must be of type bigint");
        }
        if (value < min || value > max) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `The value of "value" is out of range. It must be >= ${min} and <= ${max}. Received ${value}`,
            );
        }
        return value;
    }

    function bufferSliceIndex(idx, len, defaultVal) {
        if (idx === undefined) return defaultVal;
        let n = Number(idx);
        if (numberIsNaN(n)) return 0;
        n = mathTrunc(n);
        if (n < 0) n += len;
        if (n < 0) return 0;
        if (n > len) return len;
        return n;
    }

    function compareByteSlices(a, aStart, aEnd, b, bStart, bEnd) {
        const aLen = aEnd - aStart;
        const bLen = bEnd - bStart;
        if (typeof host.bufferCompare === "function") {
            const aView = nonSharedView(uint8ViewSlice(a, aStart, aEnd));
            const bView = nonSharedView(uint8ViewSlice(b, bStart, bEnd));
            return host.bufferCompare(aView, bView);
        }
        const minLen = aLen < bLen ? aLen : bLen;
        for (let i = 0; i < minLen; i++) {
            const av = a[aStart + i];
            const bv = b[bStart + i];
            if (av < bv) return -1;
            if (av > bv) return 1;
        }
        if (aLen < bLen) return -1;
        if (aLen > bLen) return 1;
        return 0;
    }

    function isUint8View(value) {
        try {
            return taTagOf(value) === "Uint8Array";
        } catch {
            return false;
        }
    }

    function isDetachedReceiver(value) {
        try {
            if (taTagOf(value) !== undefined) return isDetachedBuffer(taBufferOf(value));
        } catch {
            return false;
        }
        try {
            return isDetachedBuffer(dvBufferOf(value));
        } catch {
            return false;
        }
    }

    function typedArrayBytesPerElement(tag) {
        switch (tag) {
            case "Int8Array":
            case "Uint8Array":
            case "Uint8ClampedArray":
                return 1;
            case "Int16Array":
            case "Uint16Array":
            case "Float16Array":
                return 2;
            case "Int32Array":
            case "Uint32Array":
            case "Float32Array":
                return 4;
            case "Float64Array":
            case "BigInt64Array":
            case "BigUint64Array":
                return 8;
            default:
                return 1;
        }
    }

    // KMP prefix function for `needle`. The table lives in a pristine
    // `%Uint32Array%` (immune to `Array.prototype` index getters/setters
    // and faster than a plain JS array).
    function buildNeedlePrefix(needle) {
        const nLen = taByteLengthOf(needle);
        const Uint32Ctor = bootProtos.typedArrayCtors.Uint32Array;
        const pi = new Uint32Ctor(nLen);
        let len = 0;
        for (let i = 1; i < nLen; i++) {
            while (len > 0 && needle[i] !== needle[len]) len = pi[len - 1];
            if (needle[i] === needle[len]) len++;
            pi[i] = len;
        }
        return pi;
    }

    // Linear-time (O(n + m)) KMP scan. With `limitStart === Infinity`
    // returns the first match starting at or after `fromByte`; otherwise
    // returns the last match starting at or before `limitStart` (scanning
    // forward, so `lastIndexOf` is linear too — never quadratic on
    // repeated prefixes). Matches are byte-aligned unless `step` is 2
    // (utf16le/ucs2), where only even start positions count.
    function kmpSearchBytes(haystack, needle, pi, fromByte, step, limitStart) {
        const hLen = taByteLengthOf(haystack);
        const nLen = taByteLengthOf(needle);
        let matched = 0;
        let last = -1;
        for (let i = fromByte; i < hLen; i++) {
            while (matched > 0 && haystack[i] !== needle[matched]) matched = pi[matched - 1];
            if (haystack[i] === needle[matched]) matched++;
            if (matched === nLen) {
                const matchStart = i - nLen + 1;
                if (matchStart > limitStart) return last;
                if (step === 1 || (matchStart % step) === 0) {
                    if (limitStart === Infinity) return matchStart;
                    last = matchStart;
                }
                matched = pi[matched - 1];
            }
        }
        return last;
    }

    function searchBufferBytes(haystack, needle, byteOffset, dir, isUcs2) {
        // Coerce `byteOffset` FIRST (a guest `valueOf` may shrink a
        // resizable haystack), then read LIVE lengths via captured slot
        // getters for both haystack and needle.
        const coercedOffset = byteOffset === undefined ? undefined : Number(byteOffset);
        const hLen = taByteLengthOf(haystack);
        const nLen = taByteLengthOf(needle);
        if (nLen === 0) {
            // Omitted and NaN offsets take the EXACT same path
            // (Node.js parity, aligned with the non-empty arms):
            // 0 forward, hLen back — including the isUcs2
            // even-boundary rounding below, so an omitted backward
            // search on an odd-length buffer rounds down just like
            // an explicit NaN offset does.
            let pos = coercedOffset === undefined
                ? (dir > 0 ? 0 : hLen)
                : mathTrunc(coercedOffset);
            if (numberIsNaN(pos)) pos = dir > 0 ? 0 : hLen;
            if (pos < 0) pos = hLen + pos;
            if (pos < 0) return 0;
            if (pos > hLen) pos = hLen;
            return isUcs2 ? pos - (pos % 2) : pos;
        }
        if (nLen > hLen) return -1;
        const step = isUcs2 ? 2 : 1;
        if (dir > 0) {
            let start = coercedOffset === undefined ? 0 : mathTrunc(coercedOffset);
            if (numberIsNaN(start)) start = 0;
            if (start < 0) start = hLen + start;
            if (start < 0) start = 0;
            if (isUcs2 && (start % 2) !== 0) start += 1;
            const limit = hLen - nLen;
            if (!isUcs2 && nLen === 1) {
                return start > limit ? -1 : typedArrayIndexOf(haystack, needle[0], start);
            }
            return kmpSearchBytes(haystack, needle, buildNeedlePrefix(needle), start, step, Infinity);
        }
        let start = coercedOffset === undefined ? hLen - nLen : mathTrunc(coercedOffset);
        if (numberIsNaN(start)) start = hLen - nLen;
        if (start < 0) start = hLen + start;
        if (start > hLen - nLen) start = hLen - nLen;
        if (isUcs2 && (start % 2) !== 0) start -= 1;
        if (start < 0) return -1;
        if (!isUcs2 && nLen === 1) {
            return typedArrayLastIndexOf(haystack, needle[0], start);
        }
        return kmpSearchBytes(haystack, needle, buildNeedlePrefix(needle), 0, step, start);
    }

    // Shared scratch for Float access: one module-private DataView reused
    // for every conversion instead of allocating a DataView per access.
    // All 16/32-bit integer access below uses direct byte arithmetic.
    const floatScratchBytes = new makeUint8Array(8);
    const floatScratchView = new NativeDataView(floatScratchBytes.buffer);
    const dvGetFloat32 = fnCallBind(NativeDataView.prototype.getFloat32);
    const dvGetFloat64 = fnCallBind(NativeDataView.prototype.getFloat64);
    const dvSetFloat32 = fnCallBind(NativeDataView.prototype.setFloat32);
    const dvSetFloat64 = fnCallBind(NativeDataView.prototype.setFloat64);

    function allocCheckedBuffer(size) {
        return new BufferImpl(validateBufferSize(size));
    }

    // Slab allocator for `allocUnsafe` ONLY (the standard Node.js
    // `Buffer.allocUnsafe` pooling contract: `poolSize` default 65536,
    // slab reservations of `poolSize + 64` bytes, 8-byte alignment,
    // sizes >= poolSize/2 unpooled). Safe public allocation paths
    // (`Buffer.from`, `Buffer.concat`, `Buffer.alloc`,
    // `Buffer.copyBytesFrom`) never use the slab — they get independent
    // exact-sized ArrayBuffers, so `.buffer` never exposes neighboring
    // allocations. Each newly reserved slab region is explicitly
    // zero-filled before it is returned (the documented safety
    // deviation from Node.js): a previously returned pooled Buffer
    // exposes the slab via `.buffer`, so guest writes through that
    // ArrayBuffer must never leak into a later allocation.
    let bufferPoolState = null;
    function pooledBuffer(size) {
        let poolSize = 65536;
        try {
            const candidate = Buffer.poolSize;
            if (typeof candidate === "number" && numberIsInteger(candidate) && candidate > 0 && candidate <= 16777216) {
                poolSize = candidate;
            }
        } catch {
            // Keep the default.
        }
        if (size === 0 || size * 2 >= poolSize) return null;
        const aligned = (size + 7) & ~7;
        if (
            bufferPoolState === null
            || bufferPoolState.poolSize !== poolSize
            || bufferPoolState.offset + aligned > arrayBufferByteLen(bufferPoolState.buffer)
        ) {
            bufferPoolState = {
                buffer: new makeArrayBuffer(poolSize + 64),
                offset: 0,
                poolSize,
            };
        }
        const offset = bufferPoolState.offset;
        bufferPoolState.offset += aligned;
        const view = new Buffer(bufferPoolState.buffer, offset, size);
        typedArrayFill(view, 0);
        return view;
    }

    // Exact-sized independent copy for safe public constructors:
    // `.buffer.byteLength === .byteLength` and `byteOffset === 0`, so no
    // pool slab (or source view's neighboring bytes) is ever exposed.
    function exactCopyOf(bytes) {
        const len = taByteLengthOf(bytes);
        const copy = new makeUint8Array(len);
        typedArraySet(copy, bytes);
        return new Buffer(taBufferOf(copy), 0, len);
    }

    class BufferImpl extends Uint8Array {
        constructor(arg, encodingOrOffset, length) {
            // Reject shrunk-resizable OOB views up front (detached
            // views keep the legacy empty degradation below).
            throwIfOutOfBoundsView(arg);
            if (typeof arg === "number") {
                // Deprecated `new Buffer(size)` truncates fractional sizes
                // like the Uint8Array constructor; validate range first so
                // failures carry Node.js error shapes.
                if (!numberIsNaN(arg) && arg >= 0 && arg <= BUFFER_CONSTANTS.MAX_LENGTH) {
                    super(mathTrunc(arg));
                } else {
                    super(validateBufferSize(arg));
                }
                return;
            }
            if (typeof arg === "string") {
                const enc = normalizeEncoding(encodingOrOffset === undefined ? "utf8" : encodingOrOffset, "utf8");
                // Fresh encoded bytes already own an exact-sized buffer.
                const bytes = encodeStringToBytes(arg, enc);
                super(taBufferOf(bytes), taByteOffsetOf(bytes), taByteLengthOf(bytes));
                return;
            }
            if (isRealArrayBuffer(arg)) {
                if (length === undefined) {
                    if (encodingOrOffset === undefined) super(arg);
                    else super(arg, encodingOrOffset);
                } else {
                    super(arg, encodingOrOffset, length);
                }
                return;
            }
            if (isDataView(arg)) {
                // Node.js treats a DataView as an empty array-like here.
                super(new makeArrayBuffer(0));
                return;
            }
            const view = readViewSlice(arg);
            if (view !== null) {
                const copy = new makeUint8Array(taByteLengthOf(view));
                typedArraySet(copy, view);
                super(taBufferOf(copy));
                return;
            }
            if (arrayIsArray(arg)) {
                const arr = makeUint8Array.from(arg);
                super(taBufferOf(arr));
                return;
            }
            const indexedLen = indexedByteLength(arg);
            if (indexedLen >= 0) {
                const bytes = copyIndexedBytes(arg, indexedLen);
                super(taBufferOf(bytes));
                return;
            }
            if (arg !== null && typeof arg === "object" && typeof arg[symbolIterator] === "function") {
                const arr = makeUint8Array.from(arg);
                super(taBufferOf(arr));
                return;
            }
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The first argument must be of type string or an instance of Buffer, ArrayBuffer, or Array or an Array-like Object.${formatArgTypeReceived(arg)}`,
            );
        }

        static from(value, encodingOrOffset, length) {
            throwIfOutOfBoundsView(value);
            if (typeof value === "string") {
                const enc = normalizeEncoding(encodingOrOffset, "utf8");
                return exactCopyOf(encodeStringToBytes(value, enc));
            }
            if (isRealArrayBuffer(value)) {
                const offset = encodingOrOffset ?? 0;
                if (length === undefined) {
                    return new Buffer(value, offset);
                }
                return new Buffer(value, offset, length);
            }
            if (isDataView(value)) {
                // Node.js: Buffer.from(DataView) is an empty buffer.
                return new Buffer(0);
            }
            const view = readViewSlice(value);
            if (view !== null) {
                return exactCopyOf(view);
            }
            if (arrayIsArray(value) || (value !== null && typeof value === "object" && typeof value[symbolIterator] === "function")) {
                const arr = makeUint8Array.from(value);
                return exactCopyOf(arr);
            }
            const indexedLen = indexedByteLength(value);
            if (indexedLen >= 0) {
                return exactCopyOf(copyIndexedBytes(value, indexedLen));
            }
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The first argument must be of type string or an instance of Buffer, ArrayBuffer, or Array or an Array-like Object.${formatArgTypeReceived(value)}`,
            );
        }

        static alloc(size, fill, encoding) {
            // Throw before construction: `allocCheckedBuffer` is the allocator.
            const validated = validateBufferSize(size);
            const buf = allocCheckedBuffer(validated);
            if (fill !== undefined && validated > 0) {
                buf.fill(fill, 0, validated, encoding);
            }
            return buf;
        }

        static allocUnsafe(size) {
            const validated = validateBufferSize(size);
            const pooled = pooledBuffer(validated);
            // Pooled segments come from fresh zero-filled slabs and are
            // never recycled, preserving the documented zero-fill safety
            // deviation from Node.js.
            return pooled !== null ? pooled : allocCheckedBuffer(validated);
        }

        static allocUnsafeSlow(size) {
            return allocCheckedBuffer(size);
        }

        static concat(list, totalLength) {
            if (!arrayIsArray(list)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "list" argument must be an instance of Array.${formatArgTypeReceived(list)}`,
                );
            }
            let total = 0;
            for (let i = 0; i < list.length; i++) {
                const item = list[i];
                let isU8 = false;
                try {
                    isU8 = taTagOf(item) === "Uint8Array";
                } catch {
                    isU8 = false;
                }
                if (!isU8) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_TYPE",
                        `The "list[${i}]" argument must be an instance of Buffer or Uint8Array.${formatArgTypeReceived(item)}`,
                    );
                }
                total += taByteLengthOf(item);
            }
            if (totalLength !== undefined) {
                total = validateIntegerInRange(totalLength, "length", 0, BUFFER_CONSTANTS.MAX_LENGTH);
            }
            if (list.length === 0) {
                return new Buffer(0);
            }
            // Independent exact-sized backing store (never the pool slab).
            const out = new Buffer(total);
            let offset = 0;
            for (let i = 0; i < list.length && offset < total; i++) {
                const item = list[i];
                const itemLen = taByteLengthOf(item);
                const remaining = total - offset;
                if (itemLen <= remaining) {
                    typedArraySet(out, item, offset);
                    offset += itemLen;
                } else {
                    typedArraySet(out, uint8ViewSlice(item, 0, remaining), offset);
                    offset = total;
                }
            }
            // Explicitly zero-fill any trailing padding (when the
            // caller-requested total exceeds the summed item lengths).
            if (offset < total) typedArrayFill(out, 0, offset, total);
            return out;
        }

        static isBuffer(val) {
            return val instanceof Buffer;
        }

        static isEncoding(encoding) {
            return isKnownEncoding(encoding);
        }

        static byteLength(input, encoding) {
            throwIfOutOfBoundsView(input);
            if (typeof input === "string") {
                return byteLengthOfString(input, normalizeEncoding(encoding, "utf8"));
            }
            try {
                if (taTagOf(input) !== undefined) return taByteLengthOf(input);
            } catch {
                if (isDetachedReceiver(input)) return 0;
            }
            try {
                return dvByteLengthOf(input);
            } catch {
                if (isDetachedReceiver(input)) return 0;
            }
            if (isRealArrayBuffer(input)) {
                return arrayBufferByteLen(input);
            }
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "string" argument must be of type string or an instance of Buffer or ArrayBuffer.${formatArgTypeReceived(input)}`,
            );
        }

        static compare(buf1, buf2) {
            if (!isUint8View(buf1)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "buf1" argument must be an instance of Buffer or Uint8Array.${formatArgTypeReceived(buf1)}`,
                );
            }
            if (!isUint8View(buf2)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "buf2" argument must be an instance of Buffer or Uint8Array.${formatArgTypeReceived(buf2)}`,
                );
            }
            return compareByteSlices(buf1, 0, taByteLengthOf(buf1), buf2, 0, taByteLengthOf(buf2));
        }

        static copyBytesFrom(view, offset = 0, length) {
            let tag;
            try {
                tag = taTagOf(view);
            } catch {
                tag = undefined;
            }
            if (tag === undefined) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "view" argument must be an instance of TypedArray.${formatArgTypeReceived(view)}`,
                );
            }
            // Fail closed BEFORE any geometry reads: a detached or
            // shrunk-resizable out-of-bounds view is rejected even
            // when it would report a zero length.
            if (isDetachedOrOobView(view)) {
                throw new makeTypeError("Cannot perform get TypedArray.prototype.byteLength on a detached or out-of-bounds ArrayBuffer");
            }
            const bpe = typedArrayBytesPerElement(tag);
            const byteLength = taByteLengthOf(view);
            const totalUnits = mathTrunc(byteLength / bpe);
            const startUnit = validateIntegerInRange(offset, "offset", 0, BUFFER_CONSTANTS.MAX_LENGTH);
            let countUnits;
            if (length === undefined) {
                countUnits = totalUnits - (startUnit < totalUnits ? startUnit : totalUnits);
            } else {
                countUnits = validateIntegerInRange(length, "length", 0, BUFFER_CONSTANTS.MAX_LENGTH);
                const available = startUnit < totalUnits ? totalUnits - startUnit : 0;
                if (countUnits > available) countUnits = available;
            }
            const byteStart = taByteOffsetOf(view) + startUnit * bpe;
            const byteLen = countUnits * bpe;
            if (byteLen === 0) return new Buffer(0);
            const copy = new makeUint8Array(taBufferOf(view), byteStart, byteLen);
            const out = new Buffer(byteLen);
            typedArraySet(out, copy);
            return out;
        }

        toString(encoding = "utf8", start = 0, end = undefined) {
            const len = receiverByteLength(this);
            const s = bufferSliceIndex(start, len, 0);
            const e = bufferSliceIndex(end, len, len);
            const enc = normalizeEncoding(encoding, "utf8");
            if (s >= e) return "";
            const view = s === 0 && e === len ? this : uint8ViewSlice(this, s, e);
            return decodeBytesToString(view, enc);
        }

        toJSON() {
            return { type: "Buffer", data: Array.from(this) };
        }

        equals(other) {
            if (!isUint8View(other)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "otherBuffer" argument must be an instance of Buffer or Uint8Array.${formatArgTypeReceived(other)}`,
                );
            }
            const len = receiverByteLength(this);
            throwIfOutOfBoundsView(this);
            throwIfOutOfBoundsView(other);
            if (len !== taByteLengthOf(other)) return false;
            if (typeof host.bufferCompare === "function") {
                return host.bufferCompare(nonSharedView(this), nonSharedView(other)) === 0;
            }
            for (let i = 0; i < len; i++) {
                if (this[i] !== other[i]) return false;
            }
            return true;
        }

        write(str, offsetOrEnc, lengthOrEnc, encoding) {
            if (typeof str !== "string") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"string\" argument must be of type string");
            }
            let offset = 0;
            let length = this.length;
            let enc = "utf8";
            if (offsetOrEnc === undefined) {
                // defaults
            } else if (typeof offsetOrEnc === "string") {
                enc = offsetOrEnc;
            } else if (typeof lengthOrEnc === "string" || lengthOrEnc === undefined) {
                offset = mathTrunc(Number(offsetOrEnc));
                if (encoding !== undefined) {
                    enc = encoding;
                } else if (typeof lengthOrEnc === "string") {
                    enc = lengthOrEnc;
                }
            } else {
                offset = mathTrunc(Number(offsetOrEnc));
                length = mathTrunc(Number(lengthOrEnc));
                if (encoding !== undefined) enc = encoding;
            }
            const selfLen = receiverByteLength(this);
            if (!numberIsInteger(offset) || offset < 0 || offset > selfLen) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "offset" is out of range`);
            }
            if (!numberIsInteger(length) || length < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "length" is out of range`);
            }
            const normalizedEnc = normalizeEncoding(enc, "utf8");
            const remaining = selfLen - offset;
            const maxBytes = length < remaining ? length : remaining;
            if (maxBytes <= 0 || str.length === 0) return 0;
            const encoded = encodeStringBounded(str, normalizedEnc, maxBytes);
            const encodedLen = taByteLengthOf(encoded);
            if (encodedLen <= maxBytes) {
                typedArraySet(this, encoded, offset);
                return encodedLen;
            }
            let writeLen = maxBytes;
            if (normalizedEnc === "utf8") {
                while (writeLen > 0 && (encoded[writeLen] & 0xc0) === 0x80) {
                    writeLen -= 1;
                }
            } else if (normalizedEnc === "utf16le") {
                writeLen -= writeLen % 2;
            }
            if (writeLen <= 0) return 0;
            typedArraySet(this, uint8ViewSlice(encoded, 0, writeLen), offset);
            return writeLen;
        }

        copy(target, targetStart = 0, sourceStart = 0, sourceEnd = undefined) {
            receiverByteLength(this);
            if (!isUint8View(target)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"target\" argument must be an instance of Buffer or Uint8Array");
            }
            const copyOffset = (value, name) => {
                const coerced = numberCoerce(value);
                let v = numberIsNaN(coerced) ? 0 : mathTrunc(coerced);
                if (v === 0 && coerced < 0) v = -1;
                if (v < 0) {
                    throw makeNodeError(
                        makeRangeError,
                        "ERR_OUT_OF_RANGE",
                        `The value of "${name}" is out of range. It must be >= 0. Received ${v}`,
                    );
                }
                return v;
            };
            const tStart = targetStart === undefined ? 0 : copyOffset(targetStart, "targetStart");
            const sStart = sourceStart === undefined ? 0 : copyOffset(sourceStart, "sourceStart");
            // An omitted `sourceEnd` resolves from the LIVE
            // post-coercion length (a `valueOf` above may have grown
            // a resizable backing store), never the pre-coercion one.
            let sEnd = sourceEnd === undefined ? receiverByteLength(this) : copyOffset(sourceEnd, "sourceEnd");
            // Re-check LIVE byte lengths after the argument coercions
            // above: a `valueOf` on any offset argument runs guest code
            // that may have shrunk a resizable backing store (source or
            // target), making the pre-coercion lengths stale.
            const liveSelfLen = receiverByteLength(this);
            const liveTargetLen = taByteLengthOf(target);
            if (sStart > liveSelfLen) {
                throw makeNodeError(
                    makeRangeError,
                    "ERR_OUT_OF_RANGE",
                    `The value of "sourceStart" is out of range. It must be >= 0 && <= ${liveSelfLen}. Received ${sStart}`,
                );
            }
            if (sEnd > liveSelfLen) sEnd = liveSelfLen;
            if (tStart >= liveTargetLen || sStart >= sEnd) return 0;
            const count = mathMin(sEnd - sStart, liveTargetLen - tStart);
            typedArraySet(target, uint8ViewSlice(this, sStart, sStart + count), tStart);
            return count;
        }

        compare(target, targetStart = 0, targetEnd, sourceStart = 0, sourceEnd) {
            if (!isUint8View(target)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "target" argument must be an instance of Buffer or Uint8Array.${formatArgTypeReceived(target)}`,
                );
            }
            const tLen = taByteLengthOf(target);
            const sLen = receiverByteLength(this);
            const tStart = targetStart === undefined
                ? 0
                : validateIntegerInRange(targetStart, "targetStart", 0, BUFFER_CONSTANTS.MAX_LENGTH);
            const tEnd = targetEnd === undefined ? tLen : validateIntegerInRange(targetEnd, "targetEnd", 0, tLen);
            const sStart = sourceStart === undefined
                ? 0
                : validateIntegerInRange(sourceStart, "sourceStart", 0, BUFFER_CONSTANTS.MAX_LENGTH);
            const sEnd = sourceEnd === undefined ? sLen : validateIntegerInRange(sourceEnd, "sourceEnd", 0, sLen);
            const tS = tStart < tLen ? tStart : tLen;
            const sS = sStart < sLen ? sStart : sLen;
            const tE = tEnd >= tS ? tEnd : tS;
            const sE = sEnd >= sS ? sEnd : sS;
            return compareByteSlices(this, sS, sE, target, tS, tE);
        }

        includes(value, byteOffset, encoding) {
            return this.indexOf(value, byteOffset, encoding) !== -1;
        }

        subarray(begin, end) {
            const view = uint8ViewSlice(this, begin, end);
            return new Buffer(taBufferOf(view), taByteOffsetOf(view), taByteLengthOf(view));
        }

        slice(start, end) {
            return this.subarray(start, end);
        }

        fill(value, offset = 0, end = undefined, encoding = "utf8") {
            const selfLen = receiverByteLength(this);
            throwIfOutOfBoundsView(this);
            let startIdx = offset;
            let endIdx = end;
            let enc = encoding;
            const isPattern = typeof value === "string" || isUint8View(value);
            if (isPattern) {
                if (typeof offset === "string") {
                    enc = offset;
                    startIdx = 0;
                    endIdx = selfLen;
                } else if (typeof end === "string") {
                    enc = end;
                    endIdx = selfLen;
                }
            }
            const s = startIdx === undefined
                ? 0
                : validateIntegerInRange(startIdx, "offset", 0, BUFFER_CONSTANTS.MAX_LENGTH);
            const e = endIdx === undefined ? selfLen : validateIntegerInRange(endIdx, "end", 0, selfLen);
            if (s >= e) return this;
            if (typeof value === "number") {
                typedArrayFill(this, value & 0xff, s, e);
                return this;
            }
            if (typeof value === "boolean") {
                typedArrayFill(this, value ? 1 : 0, s, e);
                return this;
            }
            let pattern;
            if (typeof value === "string") {
                pattern = encodeStringToBytes(value, normalizeEncoding(enc, "utf8"));
            } else if (isUint8View(value)) {
                pattern = nonSharedView(value);
                // Snapshot an overlapping same-buffer pattern FIRST: the
                // loop below writes into `this` repeatedly, and earlier
                // writes must not mutate the pattern seen by later
                // iterations (per-call TA.set snapshotting is not enough
                // across the whole fill).
                try {
                    if (taBufferOf(pattern) === taBufferOf(this)) {
                        const snapshot = new makeUint8Array(taByteLengthOf(pattern));
                        typedArraySet(snapshot, pattern);
                        pattern = snapshot;
                    }
                } catch {
                    // Not a genuine view pair; the calls below will throw
                    // the appropriate validation error.
                }
            } else {
                pattern = encodeStringToBytes(stringCoerce(value), normalizeEncoding(enc, "utf8"));
            }
            // Value coercion above (`valueOf`/`toString` on a non-string
            // fill value) may have shrunk a resizable backing store:
            // re-read the LIVE receiver length and re-clamp [s, e) now.
            throwIfOutOfBoundsView(this);
            const liveLen = receiverByteLength(this);
            const liveS = mathMin(s, liveLen);
            const liveE = mathMin(e, liveLen);
            if (liveS >= liveE) return this;
            const patternLen = taByteLengthOf(pattern);
            if (patternLen === 0) {
                typedArrayFill(this, 0, liveS, liveE);
                return this;
            }
            if (patternLen === 1) {
                typedArrayFill(this, pattern[0], liveS, liveE);
                return this;
            }
            for (let pos = liveS; pos < liveE; pos += patternLen) {
                const rem = liveE - pos;
                typedArraySet(this, rem >= patternLen ? pattern : uint8ViewSlice(pattern, 0, rem), pos);
            }
            return this;
        }

        readUInt8(offset = 0) {
            const o = checkBufferOffset(this, offset, 1);
            return this[o];
        }
        readInt8(offset = 0) {
            const o = checkBufferOffset(this, offset, 1);
            return (this[o] << 24) >> 24;
        }
        readUInt16BE(offset = 0) {
            const o = checkBufferOffset(this, offset, 2);
            return (this[o] << 8) | this[o + 1];
        }
        readUInt16LE(offset = 0) {
            const o = checkBufferOffset(this, offset, 2);
            return this[o] | (this[o + 1] << 8);
        }
        readInt16BE(offset = 0) {
            const o = checkBufferOffset(this, offset, 2);
            return (((this[o] << 8) | this[o + 1]) << 16) >> 16;
        }
        readInt16LE(offset = 0) {
            const o = checkBufferOffset(this, offset, 2);
            return ((this[o] | (this[o + 1] << 8)) << 16) >> 16;
        }
        readUInt32BE(offset = 0) {
            const o = checkBufferOffset(this, offset, 4);
            return ((this[o] << 24) | (this[o + 1] << 16) | (this[o + 2] << 8) | this[o + 3]) >>> 0;
        }
        readUInt32LE(offset = 0) {
            const o = checkBufferOffset(this, offset, 4);
            return (this[o] | (this[o + 1] << 8) | (this[o + 2] << 16) | (this[o + 3] << 24)) >>> 0;
        }
        readInt32BE(offset = 0) {
            const o = checkBufferOffset(this, offset, 4);
            return (this[o] << 24) | (this[o + 1] << 16) | (this[o + 2] << 8) | this[o + 3];
        }
        readInt32LE(offset = 0) {
            const o = checkBufferOffset(this, offset, 4);
            return this[o] | (this[o + 1] << 8) | (this[o + 2] << 16) | (this[o + 3] << 24);
        }
        readBigUInt64BE(offset = 0) {
            const o = checkBufferOffset(this, offset, 8);
            let v = 0n;
            for (let i = 0; i < 8; i++) v = (v << 8n) | BigIntCtor(this[o + i]);
            return v;
        }
        readBigUInt64LE(offset = 0) {
            const o = checkBufferOffset(this, offset, 8);
            let v = 0n;
            for (let i = 7; i >= 0; i--) v = (v << 8n) | BigIntCtor(this[o + i]);
            return v;
        }
        readBigInt64BE(offset = 0) {
            const o = checkBufferOffset(this, offset, 8);
            let v = 0n;
            for (let i = 0; i < 8; i++) v = (v << 8n) | BigIntCtor(this[o + i]);
            return v >= 9223372036854775808n ? v - 18446744073709551616n : v;
        }
        readBigInt64LE(offset = 0) {
            const o = checkBufferOffset(this, offset, 8);
            let v = 0n;
            for (let i = 7; i >= 0; i--) v = (v << 8n) | BigIntCtor(this[o + i]);
            return v >= 9223372036854775808n ? v - 18446744073709551616n : v;
        }
        readFloatBE(offset = 0) {
            const o = checkBufferOffset(this, offset, 4);
            for (let i = 0; i < 4; i++) floatScratchBytes[i] = this[o + i];
            return dvGetFloat32(floatScratchView, 0, false);
        }
        readFloatLE(offset = 0) {
            const o = checkBufferOffset(this, offset, 4);
            for (let i = 0; i < 4; i++) floatScratchBytes[i] = this[o + i];
            return dvGetFloat32(floatScratchView, 0, true);
        }
        readDoubleBE(offset = 0) {
            const o = checkBufferOffset(this, offset, 8);
            for (let i = 0; i < 8; i++) floatScratchBytes[i] = this[o + i];
            return dvGetFloat64(floatScratchView, 0, false);
        }
        readDoubleLE(offset = 0) {
            const o = checkBufferOffset(this, offset, 8);
            for (let i = 0; i < 8; i++) floatScratchBytes[i] = this[o + i];
            return dvGetFloat64(floatScratchView, 0, true);
        }
        readUIntLE(offset, byteLength) {
            const bl = validateIntegerInRange(byteLength, "byteLength", 1, 6);
            const o = checkBufferOffset(this, offset, bl);
            let v = 0;
            for (let i = bl - 1; i >= 0; i--) v = v * 256 + this[o + i];
            return v;
        }
        readUIntBE(offset, byteLength) {
            const bl = validateIntegerInRange(byteLength, "byteLength", 1, 6);
            const o = checkBufferOffset(this, offset, bl);
            let v = 0;
            for (let i = 0; i < bl; i++) v = v * 256 + this[o + i];
            return v;
        }
        readIntLE(offset, byteLength) {
            const bl = validateIntegerInRange(byteLength, "byteLength", 1, 6);
            const o = checkBufferOffset(this, offset, bl);
            let v = 0;
            for (let i = bl - 1; i >= 0; i--) v = v * 256 + this[o + i];
            const limit = 2 ** (bl * 8);
            return v >= limit / 2 ? v - limit : v;
        }
        readIntBE(offset, byteLength) {
            const bl = validateIntegerInRange(byteLength, "byteLength", 1, 6);
            const o = checkBufferOffset(this, offset, bl);
            let v = 0;
            for (let i = 0; i < bl; i++) v = v * 256 + this[o + i];
            const limit = 2 ** (bl * 8);
            return v >= limit / 2 ? v - limit : v;
        }

        writeUInt8(value, offset = 0) {
            const v = checkIntRange(value, 0, 255);
            const o = checkBufferOffset(this, offset, 1);
            this[o] = v;
            return o + 1;
        }
        writeInt8(value, offset = 0) {
            const v = checkIntRange(value, -128, 127);
            const o = checkBufferOffset(this, offset, 1);
            this[o] = v & 0xff;
            return o + 1;
        }
        writeUInt16BE(value, offset = 0) {
            const v = checkIntRange(value, 0, 65535);
            const o = checkBufferOffset(this, offset, 2);
            this[o] = (v >> 8) & 0xff;
            this[o + 1] = v & 0xff;
            return o + 2;
        }
        writeUInt16LE(value, offset = 0) {
            const v = checkIntRange(value, 0, 65535);
            const o = checkBufferOffset(this, offset, 2);
            this[o] = v & 0xff;
            this[o + 1] = (v >> 8) & 0xff;
            return o + 2;
        }
        writeInt16BE(value, offset = 0) {
            const v = checkIntRange(value, -32768, 32767);
            const o = checkBufferOffset(this, offset, 2);
            this[o] = (v >> 8) & 0xff;
            this[o + 1] = v & 0xff;
            return o + 2;
        }
        writeInt16LE(value, offset = 0) {
            const v = checkIntRange(value, -32768, 32767);
            const o = checkBufferOffset(this, offset, 2);
            this[o] = v & 0xff;
            this[o + 1] = (v >> 8) & 0xff;
            return o + 2;
        }
        writeUInt32BE(value, offset = 0) {
            const v = checkIntRange(value, 0, 4294967295);
            const o = checkBufferOffset(this, offset, 4);
            this[o] = (v >>> 24) & 0xff;
            this[o + 1] = (v >>> 16) & 0xff;
            this[o + 2] = (v >>> 8) & 0xff;
            this[o + 3] = v & 0xff;
            return o + 4;
        }
        writeUInt32LE(value, offset = 0) {
            const v = checkIntRange(value, 0, 4294967295);
            const o = checkBufferOffset(this, offset, 4);
            this[o] = v & 0xff;
            this[o + 1] = (v >>> 8) & 0xff;
            this[o + 2] = (v >>> 16) & 0xff;
            this[o + 3] = (v >>> 24) & 0xff;
            return o + 4;
        }
        writeInt32BE(value, offset = 0) {
            const v = checkIntRange(value, -2147483648, 2147483647);
            const o = checkBufferOffset(this, offset, 4);
            this[o] = (v >> 24) & 0xff;
            this[o + 1] = (v >> 16) & 0xff;
            this[o + 2] = (v >> 8) & 0xff;
            this[o + 3] = v & 0xff;
            return o + 4;
        }
        writeInt32LE(value, offset = 0) {
            const v = checkIntRange(value, -2147483648, 2147483647);
            const o = checkBufferOffset(this, offset, 4);
            this[o] = v & 0xff;
            this[o + 1] = (v >> 8) & 0xff;
            this[o + 2] = (v >> 16) & 0xff;
            this[o + 3] = (v >> 24) & 0xff;
            return o + 4;
        }
        writeBigUInt64BE(value, offset = 0) {
            let v = checkBigIntRange(value, 0n, 18446744073709551615n);
            const o = checkBufferOffset(this, offset, 8);
            for (let i = 7; i >= 0; i--) {
                this[o + i] = numberCoerce(v & 0xffn);
                v >>= 8n;
            }
            return o + 8;
        }
        writeBigUInt64LE(value, offset = 0) {
            let v = checkBigIntRange(value, 0n, 18446744073709551615n);
            const o = checkBufferOffset(this, offset, 8);
            for (let i = 0; i < 8; i++) {
                this[o + i] = numberCoerce(v & 0xffn);
                v >>= 8n;
            }
            return o + 8;
        }
        writeBigInt64BE(value, offset = 0) {
            let v = checkBigIntRange(value, -9223372036854775808n, 9223372036854775807n);
            const o = checkBufferOffset(this, offset, 8);
            if (v < 0n) v += 18446744073709551616n;
            for (let i = 7; i >= 0; i--) {
                this[o + i] = numberCoerce(v & 0xffn);
                v >>= 8n;
            }
            return o + 8;
        }
        writeBigInt64LE(value, offset = 0) {
            let v = checkBigIntRange(value, -9223372036854775808n, 9223372036854775807n);
            const o = checkBufferOffset(this, offset, 8);
            if (v < 0n) v += 18446744073709551616n;
            for (let i = 0; i < 8; i++) {
                this[o + i] = numberCoerce(v & 0xffn);
                v >>= 8n;
            }
            return o + 8;
        }
        writeFloatBE(value, offset = 0) {
            const o = checkBufferOffset(this, offset, 4);
            dvSetFloat32(floatScratchView, 0, numberCoerce(value), false);
            // `numberCoerce(value)` may have run guest code that shrank a
            // resizable backing store: re-check the live length before writing.
            checkBufferOffset(this, offset, 4);
            for (let i = 0; i < 4; i++) this[o + i] = floatScratchBytes[i];
            return o + 4;
        }
        writeFloatLE(value, offset = 0) {
            const o = checkBufferOffset(this, offset, 4);
            dvSetFloat32(floatScratchView, 0, numberCoerce(value), true);
            checkBufferOffset(this, offset, 4);
            for (let i = 0; i < 4; i++) this[o + i] = floatScratchBytes[i];
            return o + 4;
        }
        writeDoubleBE(value, offset = 0) {
            const o = checkBufferOffset(this, offset, 8);
            dvSetFloat64(floatScratchView, 0, numberCoerce(value), false);
            checkBufferOffset(this, offset, 8);
            for (let i = 0; i < 8; i++) this[o + i] = floatScratchBytes[i];
            return o + 8;
        }
        writeDoubleLE(value, offset = 0) {
            const o = checkBufferOffset(this, offset, 8);
            dvSetFloat64(floatScratchView, 0, numberCoerce(value), true);
            checkBufferOffset(this, offset, 8);
            for (let i = 0; i < 8; i++) this[o + i] = floatScratchBytes[i];
            return o + 8;
        }
        writeUIntLE(value, offset, byteLength) {
            const bl = validateIntegerInRange(byteLength, "byteLength", 1, 6);
            let v = mathTrunc(checkIntRange(value, 0, 2 ** (bl * 8) - 1));
            const o = checkBufferOffset(this, offset, bl);
            for (let i = 0; i < bl; i++) {
                this[o + i] = v % 256;
                v = mathTrunc(v / 256);
            }
            return o + bl;
        }
        writeUIntBE(value, offset, byteLength) {
            const bl = validateIntegerInRange(byteLength, "byteLength", 1, 6);
            let v = mathTrunc(checkIntRange(value, 0, 2 ** (bl * 8) - 1));
            const o = checkBufferOffset(this, offset, bl);
            for (let i = bl - 1; i >= 0; i--) {
                this[o + i] = v % 256;
                v = mathTrunc(v / 256);
            }
            return o + bl;
        }
        writeIntLE(value, offset, byteLength) {
            const bl = validateIntegerInRange(byteLength, "byteLength", 1, 6);
            const max = 2 ** (bl * 8 - 1);
            let v = mathTrunc(checkIntRange(value, -max, max - 1));
            const o = checkBufferOffset(this, offset, bl);
            if (v < 0) v += 2 ** (bl * 8);
            for (let i = 0; i < bl; i++) {
                this[o + i] = v % 256;
                v = mathTrunc(v / 256);
            }
            return o + bl;
        }
        writeIntBE(value, offset, byteLength) {
            const bl = validateIntegerInRange(byteLength, "byteLength", 1, 6);
            const max = 2 ** (bl * 8 - 1);
            let v = mathTrunc(checkIntRange(value, -max, max - 1));
            const o = checkBufferOffset(this, offset, bl);
            if (v < 0) v += 2 ** (bl * 8);
            for (let i = bl - 1; i >= 0; i--) {
                this[o + i] = v % 256;
                v = mathTrunc(v / 256);
            }
            return o + bl;
        }

        swap16() {
            const len = receiverByteLength(this);
            if ((len % 2) !== 0) {
                throw makeNodeError(makeRangeError, "ERR_INVALID_BUFFER_SIZE", "Buffer size must be a multiple of 16-bits");
            }
            for (let i = 0; i < len; i += 2) {
                const a = this[i];
                this[i] = this[i + 1];
                this[i + 1] = a;
            }
            return this;
        }

        swap32() {
            const len = receiverByteLength(this);
            if ((len % 4) !== 0) {
                throw makeNodeError(makeRangeError, "ERR_INVALID_BUFFER_SIZE", "Buffer size must be a multiple of 32-bits");
            }
            for (let i = 0; i < len; i += 4) {
                const b0 = this[i];
                const b1 = this[i + 1];
                this[i] = this[i + 3];
                this[i + 1] = this[i + 2];
                this[i + 2] = b1;
                this[i + 3] = b0;
            }
            return this;
        }

        swap64() {
            const len = receiverByteLength(this);
            if ((len % 8) !== 0) {
                throw makeNodeError(makeRangeError, "ERR_INVALID_BUFFER_SIZE", "Buffer size must be a multiple of 64-bits");
            }
            for (let i = 0; i < len; i += 8) {
                for (let j = 0; j < 4; j++) {
                    const tmp = this[i + j];
                    this[i + j] = this[i + 7 - j];
                    this[i + 7 - j] = tmp;
                }
            }
            return this;
        }
    }

    function bufferSearch(self, value, byteOffset, encoding, dir) {
        let enc = "utf8";
        let rawOffset = byteOffset;
        if (typeof byteOffset === "string") {
            enc = byteOffset;
            rawOffset = dir > 0 ? 0 : undefined;
        } else if (encoding !== undefined) {
            enc = encoding;
        }
        // Coerce the offset FIRST (before reading haystack/needle live
        // geometry): a guest `valueOf` may shrink a resizable buffer.
        const offset = rawOffset === undefined ? undefined : Number(rawOffset);
        const haystack = readViewSlice(self);
        if (haystack === null) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "buffer" argument must be an instance of Buffer, TypedArray, or DataView.${formatArgTypeReceived(self)}`,
            );
        }
        if (typeof value === "number") {
            const needle = new makeUint8Array(1);
            needle[0] = value & 0xff;
            return searchBufferBytes(haystack, needle, offset, dir, false);
        }
        if (typeof value === "string") {
            const normEnc = normalizeEncoding(enc, "utf8");
            const needle = encodeStringToBytes(value, normEnc);
            return searchBufferBytes(haystack, needle, offset, dir, normEnc === "utf16le");
        }
        if (isUint8View(value)) {
            const normEnc = normalizeEncoding(enc, "utf8");
            return searchBufferBytes(haystack, value, offset, dir, normEnc === "utf16le");
        }
        throw makeNodeError(
            makeTypeError,
            "ERR_INVALID_ARG_TYPE",
            `The "value" argument must be one of type number or string or an instance of Buffer or Uint8Array.${formatArgTypeReceived(value)}`,
        );
    }

    BufferImpl.prototype.indexOf = function indexOf(value, byteOffset, encoding) {
        return bufferSearch(this, value, byteOffset, encoding, 1);
    };

    BufferImpl.prototype.lastIndexOf = function lastIndexOf(value, byteOffset, encoding) {
        return bufferSearch(this, value, byteOffset, encoding, -1);
    };

    // Lowercase Uint aliases on Buffer.prototype for Node 22 parity.
    BufferImpl.prototype.readUint8 = BufferImpl.prototype.readUInt8;
    BufferImpl.prototype.readUint16BE = BufferImpl.prototype.readUInt16BE;
    BufferImpl.prototype.readUint16LE = BufferImpl.prototype.readUInt16LE;
    BufferImpl.prototype.readUint32BE = BufferImpl.prototype.readUInt32BE;
    BufferImpl.prototype.readUint32LE = BufferImpl.prototype.readUInt32LE;
    BufferImpl.prototype.readBigUint64BE = BufferImpl.prototype.readBigUInt64BE;
    BufferImpl.prototype.readBigUint64LE = BufferImpl.prototype.readBigUInt64LE;
    BufferImpl.prototype.writeUint8 = BufferImpl.prototype.writeUInt8;
    BufferImpl.prototype.writeUint16BE = BufferImpl.prototype.writeUInt16BE;
    BufferImpl.prototype.writeUint16LE = BufferImpl.prototype.writeUInt16LE;
    BufferImpl.prototype.writeUint32BE = BufferImpl.prototype.writeUInt32BE;
    BufferImpl.prototype.writeUint32LE = BufferImpl.prototype.writeUInt32LE;
    BufferImpl.prototype.writeBigUint64BE = BufferImpl.prototype.writeBigUInt64BE;
    BufferImpl.prototype.writeBigUint64LE = BufferImpl.prototype.writeBigUInt64LE;
    BufferImpl.prototype.readUintLE = BufferImpl.prototype.readUIntLE;
    BufferImpl.prototype.readUintBE = BufferImpl.prototype.readUIntBE;
    BufferImpl.prototype.writeUintLE = BufferImpl.prototype.writeUIntLE;
    BufferImpl.prototype.writeUintBE = BufferImpl.prototype.writeUIntBE;

    function Buffer(arg, encodingOrOffset, length) {
        // Dense literal construction (never `arrayPushIntrinsic` on
        // this plain array: `push` performs [[Set]] on the index,
        // which an inherited `Array.prototype` numeric setter could
        // intercept). Argument positions match the old append order.
        const args = encodingOrOffset !== undefined
            ? (length !== undefined ? [arg, encodingOrOffset, length] : [arg, encodingOrOffset])
            : (length !== undefined ? [arg, length] : [arg]);
        if (new.target) {
            const target = new.target === Buffer ? BufferImpl : new.target;
            return reflectConstruct(BufferImpl, args, target);
        }
        return reflectConstruct(BufferImpl, args, BufferImpl);
    }
    Object.setPrototypeOf(Buffer, BufferImpl);
    Buffer.prototype = BufferImpl.prototype;
    objectDefineProperty(BufferImpl.prototype, "constructor", {
        value: Buffer,
        writable: true,
        configurable: true,
        enumerable: false,
    });

    // Class statics are non-enumerable. Node assigns these, so safer-buffer's
    // `for...in` + `hasOwnProperty` copy (iconv-lite) can see them. Own data
    // properties on the callable, not inherited class statics.
    function defineEnumerableData(target, key, value) {
        objectDefineProperty(target, key, {
            value,
            writable: true,
            enumerable: true,
            configurable: true,
        });
    }
    defineEnumerableData(Buffer, "poolSize", 65536);
    defineEnumerableData(Buffer, "from", BufferImpl.from);
    defineEnumerableData(Buffer, "alloc", BufferImpl.alloc);
    defineEnumerableData(Buffer, "allocUnsafe", BufferImpl.allocUnsafe);
    defineEnumerableData(Buffer, "allocUnsafeSlow", BufferImpl.allocUnsafeSlow);
    defineEnumerableData(Buffer, "concat", BufferImpl.concat);
    defineEnumerableData(Buffer, "isBuffer", BufferImpl.isBuffer);
    defineEnumerableData(Buffer, "isEncoding", BufferImpl.isEncoding);
    defineEnumerableData(Buffer, "byteLength", BufferImpl.byteLength);
    defineEnumerableData(Buffer, "compare", BufferImpl.compare);
    defineEnumerableData(Buffer, "copyBytesFrom", BufferImpl.copyBytesFrom);

    function SlowBuffer(length) {
        const coerced = +length;
        const size = coerced !== coerced ? 0 : coerced;
        return allocCheckedBuffer(size);
    }
    Object.setPrototypeOf(SlowBuffer, BufferImpl);
    SlowBuffer.prototype = Buffer.prototype;
    const bootBufferToString = fnCallBind(BufferImpl.prototype.toString);
    const bootBufferFrom = BufferImpl.from;

    function toBuffer(u8) {
        if (u8 instanceof Buffer) return u8;
        return new Buffer(u8.buffer, u8.byteOffset, u8.byteLength);
    }

    const blobState = new makeWeakMap();

    // Table-free empty part table for empty `Blob.slice()` results:
    // an empty slice must not retain a reference to its parent's
    // (potentially huge) part table.
    const EMPTY_PARTS = objectFreeze([]);
    const EMPTY_OFFSETS = new bootProtos.typedArrayCtors.Float64Array(0);

    function getBlobStateRaw(blob) {
        return blob && typeof blob === "object" ? weakMapGet(blobState, blob) : undefined;
    }

    // Materializing accessor for cross-module consumers (structured clone,
    // fetch/FormData) that read `state.bytes` directly: flattening happens
    // here, on first external read, rather than at Blob construction.
    function getBlobState(blob) {
        const state = getBlobStateRaw(blob);
        if (state !== undefined && state.bytes === null) getBlobBytes(state);
        return state;
    }

    function normalizeBlobType(rawTypeVal) {
        const rawType = rawTypeVal === undefined ? "" : stringToLowerCase(stringCoerce(rawTypeVal));
        // Manual character-code scan (no regex dispatch): a valid type
        // is all printable ASCII 0x20..=0x7E.
        for (let i = 0; i < rawType.length; i++) {
            const code = bootStringCharCodeAt(rawType, i);
            if (code < 0x20 || code > 0x7e) return "";
        }
        return rawType;
    }

    // Manual `"native"` endings conversion: CRLF and CR become LF,
    // with no guest-hookable regex `[Symbol.replace]` dispatch.
    function normalizeBlobEndings(text) {
        let out = "";
        for (let i = 0; i < text.length; i++) {
            const code = bootStringCharCodeAt(text, i);
            if (code === 13) {
                out += "\n";
                if (i + 1 < text.length && bootStringCharCodeAt(text, i + 1) === 10) i++;
            } else {
                out += stringSlice(text, i, i + 1);
            }
        }
        return out;
    }

    // Binary search over Float64 prefix-sum offsets: largest part index
    // `i` (0 <= i <= partsLength) with `offsets[i] <= offset`.
    function blobPartIndexAt(offsets, partsLength, offset) {
        let lo = 0;
        let hi = partsLength;
        while (lo < hi) {
            // Upper mid, computed without overflow-prone sums.
            const upperMid = lo + mathTrunc((hi - lo + 1) / 2);
            if (offsets[upperMid] <= offset) lo = upperMid;
            else hi = upperMid - 1;
        }
        return lo;
    }

    function getBlobBytes(state) {
        if (state.bytes !== null) return state.bytes;
        const merged = new makeUint8Array(state.size);
        let outOffset = 0;
        let partIdx = blobPartIndexAt(state.offsets, state.parts.length, state.start);
        while (partIdx < state.parts.length && outOffset < state.size) {
            const p = state.parts[partIdx];
            const partStart = state.offsets[partIdx];
            const partEnd = state.offsets[partIdx + 1];
            const copyStart = mathMax(state.start, partStart);
            const copyEnd = mathMin(state.end, partEnd);
            if (copyEnd > copyStart) {
                const view = copyStart === partStart && copyEnd === partEnd
                    ? p
                    : new makeUint8Array(
                        taBufferOf(p),
                        taByteOffsetOf(p) + (copyStart - partStart),
                        copyEnd - copyStart,
                    );
                typedArraySet(merged, view, outOffset);
                outOffset += copyEnd - copyStart;
            }
            partIdx++;
        }
        state.bytes = merged;
        state.parts = null;
        state.offsets = null;
        state.start = 0;
        state.end = state.size;
        return merged;
    }

    class Blob {
        constructor(sources = [], options = {}) {
            if (sources !== undefined && sources !== null && typeof sources[symbolIterator] !== "function") {
                throw new makeTypeError("Blob sources must be iterable");
            }
            const opts = options && typeof options === "object" ? options : {};
            const type = normalizeBlobType(ownOpt(opts, "type"));
            const endings = ownOpt(opts, "endings");
            // Parts are retained as-is (each already a private copy) and
            // flattened lazily on first read, avoiding the previous
            // copy-per-part plus copy-on-merge double allocation.
            const parts = [];
            let total = 0;
            const addPart = (bytes) => {
                const bLen = taByteLengthOf(bytes);
                // Empty parts are dropped at construction: the indexed
                // part table only ever holds contributing parts.
                if (bLen === 0) return;
                if (bLen > MAX_BLOB_LENGTH - total) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "Blob exceeds maximum size");
                }
                objectDefineProperty(parts, parts.length, {
                    value: bytes,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
                total += bLen;
            };
            const pushPart = (part) => {
                const partState = getBlobStateRaw(part);
                if (partState !== undefined) {
                    if (partState.bytes !== null) {
                        addPart(partState.bytes);
                    } else {
                        // Share the nested blob's immutable table/range:
                        // add only the overlapping sub-views (binary
                        // search to the first contributing part).
                        let partIdx = blobPartIndexAt(
                            partState.offsets,
                            partState.parts.length,
                            partState.start,
                        );
                        for (; partIdx < partState.parts.length; partIdx++) {
                            const p = partState.parts[partIdx];
                            const partStart = partState.offsets[partIdx];
                            // Stop at the nested Blob's own `end`: parts
                            // past it belong to a wider parent range
                            // this Blob does not include and must not
                            // be scanned or copied.
                            if (partStart >= partState.end) break;
                            const partEnd = partState.offsets[partIdx + 1];
                            const copyStart = mathMax(partState.start, partStart);
                            const copyEnd = mathMin(partState.end, partEnd);
                            if (copyEnd <= copyStart) continue;
                            addPart(copyStart === partStart && copyEnd === partEnd
                                ? p
                                : new makeUint8Array(
                                    taBufferOf(p),
                                    taByteOffsetOf(p) + (copyStart - partStart),
                                    copyEnd - copyStart,
                                ));
                        }
                    }
                    return;
                }
                if (typeof part === "string") {
                    const text = endings === "native"
                        ? normalizeBlobEndings(part)
                        : part;
                    addPart(encodeStringToBytes(text, "utf8"));
                    return;
                }
                // A genuine DataView/TypedArray on a detached or
                // out-of-bounds (shrunk resizable) buffer is rejected like
                // Node.js — it must never fall through to the string
                // coercion below (`String(dv)` === "[object DataView]").
                if (isDetachedOrOobView(part)) {
                    throw new makeTypeError("Cannot perform get DataView.prototype.byteOffset on a detached or out-of-bounds ArrayBuffer");
                }
                const view = readViewSlice(part);
                if (view !== null) {
                    const vLen = taByteLengthOf(view);
                    const bytes = new makeUint8Array(vLen);
                    typedArraySet(bytes, view);
                    addPart(bytes);
                } else if (isRealArrayBuffer(part)) {
                    addPart(copyArrayBufferBytes(part, MAX_BLOB_LENGTH - total));
                } else {
                    addPart(host.bufferDecode(stringCoerce(part), "utf8"));
                }
            };
            if (sources) {
                for (const part of sources) {
                    pushPart(part);
                }
            }
            // Immutable indexed part table: Float64 prefix-sum offsets
            // make slice/stream range lookup O(log P) with no per-slice
            // metadata copying (slices share this table + a byte range).
            const Float64Ctor = bootProtos.typedArrayCtors.Float64Array;
            const offsets = new Float64Ctor(parts.length + 1);
            let acc = 0;
            for (let i = 0; i < parts.length; i++) {
                offsets[i] = acc;
                acc += taByteLengthOf(parts[i]);
            }
            offsets[parts.length] = acc;
            weakMapSet(blobState, this, {
                bytes: null,
                parts,
                offsets,
                start: 0,
                end: total,
                size: total,
                type,
            });
        }

        get size() {
            const state = getBlobStateRaw(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return state.size;
        }

        get [Symbol.toStringTag]() {
            return "Blob";
        }

        get type() {
            const state = getBlobStateRaw(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return state.type;
        }

        async arrayBuffer() {
            const state = getBlobState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return toArrayBufferCopy(getBlobBytes(state));
        }

        async bytes() {
            const state = getBlobState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return copyUint8ArrayExact(getBlobBytes(state));
        }

        async text() {
            const state = getBlobState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return host.bufferEncode(getBlobBytes(state), "utf8");
        }

        slice(start = 0, end = undefined, contentType = "") {
            // O(1) slicing on the RAW state: never materialize the whole
            // Blob and never copy per-slice metadata — the result shares
            // the parent's immutable part table with a narrower
            // (startOffset, endOffset) range.
            const state = getBlobStateRaw(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            const len = state.size;
            let s = start === undefined ? 0 : numberCoerce(start);
            s = numberIsNaN(s) ? 0 : mathTrunc(s);
            let e = end === undefined ? len : numberCoerce(end);
            e = numberIsNaN(e) ? 0 : mathTrunc(e);
            if (s < 0) s = len + s < 0 ? 0 : len + s;
            else if (s > len) s = len;
            if (e < 0) e = len + e < 0 ? 0 : len + e;
            else if (e > len) e = len;
            const sliceLen = s < e ? (e - s) : 0;
            if (sliceLen === 0) {
                // Table-free empty result: never retain the parent's
                // part table (or its materialized bytes) for a
                // zero-length slice.
                return createBlobFromRange(EMPTY_PARTS, EMPTY_OFFSETS, 0, 0, contentType);
            }
            if (state.bytes !== null) {
                if (sliceLen === 0) return createBlobFromPrivateBytes(new makeUint8Array(0), contentType);
                // Already materialized: a single direct-constructor view
                // of just the needed sub-range (never `.subarray`, which
                // would invoke Uint8Array[Symbol.species]).
                return createBlobFromPrivateBytes(new makeUint8Array(
                    taBufferOf(state.bytes),
                    taByteOffsetOf(state.bytes) + s,
                    sliceLen,
                ), contentType);
            }
            return createBlobFromRange(
                state.parts,
                state.offsets,
                state.start + s,
                state.start + s + sliceLen,
                contentType,
            );
        }

        stream() {
            // Incremental streaming on the RAW indexed part table: never
            // flatten the whole Blob up front. A `(partIdx, inPartOffset)`
            // byte cursor enqueues at most 65536 bytes (64 KiB) per pull,
            // so a single large part streams in bounded chunks instead
            // of being copied all at once on the first pull (chunks are
            // copied at pull time so a mutating reader cannot corrupt
            // the Blob).
            const state = getBlobStateRaw(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            const MAX_CHUNK = 65536;
            const isBytes = state.bytes !== null;
            const partsTable = isBytes ? null : state.parts;
            const offsetsTable = isBytes ? null : state.offsets;
            let remaining = state.size;
            let partIdx = 0;
            let inPart = 0;
            if (!isBytes && remaining > 0) {
                partIdx = blobPartIndexAt(offsetsTable, partsTable.length, state.start);
                inPart = state.start - offsetsTable[partIdx];
            }
            return new ReadableStream({
                pull(controller) {
                    if (remaining <= 0) {
                        controller.close();
                        return;
                    }
                    const part = isBytes ? state.bytes : partsTable[partIdx];
                    const partLen = taByteLengthOf(part);
                    const available = (isBytes ? partLen - inPart : (offsetsTable[partIdx + 1] - offsetsTable[partIdx]) - inPart);
                    let chunkLen = mathMin(MAX_CHUNK, available);
                    chunkLen = mathMin(chunkLen, remaining);
                    if (chunkLen <= 0) {
                        controller.close();
                        return;
                    }
                    const view = inPart === 0 && chunkLen === partLen
                        ? part
                        : new makeUint8Array(
                            taBufferOf(part),
                            taByteOffsetOf(part) + inPart,
                            chunkLen,
                        );
                    controller.enqueue(copyUint8ArrayExact(view));
                    inPart += chunkLen;
                    remaining -= chunkLen;
                    if (inPart >= (isBytes ? partLen : offsetsTable[partIdx + 1] - offsetsTable[partIdx])) {
                        partIdx++;
                        inPart = 0;
                    }
                },
            });
        }
    }

    const blobPrototype = Blob.prototype;

    // Range view over a shared immutable part table (O(1) slice cost).
    function createBlobFromRange(parts, offsets, start, end, type = "") {
        const size = end - start;
        if (size > MAX_BLOB_LENGTH) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "Blob exceeds maximum size");
        }
        const obj = objectCreate(blobPrototype);
        weakMapSet(blobState, obj, {
            bytes: null,
            parts,
            offsets,
            start,
            end,
            size,
            type: normalizeBlobType(type),
        });
        return obj;
    }

    function createBlobFromPrivateBytes(bytes, type = "") {
        const size = taByteLengthOf(bytes);
        if (size > MAX_BLOB_LENGTH) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "Blob exceeds maximum size");
        }
        const obj = objectCreate(blobPrototype);
        weakMapSet(blobState, obj, {
            bytes,
            parts: null,
            offsets: null,
            start: 0,
            end: size,
            size,
            type: normalizeBlobType(type),
        });
        return obj;
    }

    const kFileState = new makeWeakMap();

    function getFileState(file) {
        return file && typeof file === "object" ? weakMapGet(kFileState, file) : undefined;
    }

    class File extends Blob {
        constructor(fileBits, fileName, options = undefined) {
            if (arguments.length < 2) {
                throw new makeTypeError("File constructor requires at least 2 arguments");
            }
            const opts = options === undefined || options === null ? {} : options;
            if (typeof opts !== "object") {
                throw new makeTypeError("File options must be an object");
            }
            super(fileBits, opts);
            const nameStr = stringCoerce(fileName);
            const lmOpt = ownOpt(opts, "lastModified");
            let lastModified;
            if (lmOpt === undefined) {
                lastModified = dateNow();
            } else {
                const n = numberCoerce(lmOpt);
                lastModified = numberIsFinite(n) ? mathTrunc(n) : 0;
            }
            weakMapSet(kFileState, this, {
                name: nameStr,
                lastModified,
            });
        }

        get name() {
            const meta = getFileState(this);
            if (!meta) throw new makeTypeError("Illegal invocation");
            return meta.name;
        }

        get lastModified() {
            const meta = getFileState(this);
            if (!meta) throw new makeTypeError("Illegal invocation");
            return meta.lastModified;
        }

        get [Symbol.toStringTag]() {
            return "File";
        }
    }

    const filePrototype = File.prototype;

    function createFileFromPrivateBytes(bytes, name, type = "", lastModified = undefined) {
        const size = taByteLengthOf(bytes);
        if (size > MAX_BLOB_LENGTH) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "Blob exceeds maximum size");
        }
        const obj = objectCreate(filePrototype);
        weakMapSet(blobState, obj, {
            bytes,
            parts: null,
            offsets: null,
            start: 0,
            end: size,
            size,
            type: normalizeBlobType(type),
        });
        const lm = lastModified === undefined ? dateNow() : numberCoerce(lastModified);
        weakMapSet(kFileState, obj, {
            name: name === undefined ? "" : stringCoerce(name),
            lastModified: lastModified === undefined
                ? lm
                : (numberIsFinite(lm) ? mathTrunc(lm) : 0),
        });
        return obj;
    }

    function makeInvalidCharacterError(message) {
        if (resolvedDOMException !== null) {
            try {
                const err = new resolvedDOMException(message, "InvalidCharacterError");
                try {
                    objectDefineProperty(err, "code", {
                        value: 5,
                        writable: true,
                        configurable: true,
                        enumerable: false,
                    });
                } catch {
                    // DOMException `code` may be a prototype getter; the
                    // instance `name` already carries the Node.js shape.
                }
                return err;
            } catch {
                // Fall through to the plain-Error shape.
            }
        }
        const err = new makeError(message);
        objectDefineProperty(err, "name", {
            value: "InvalidCharacterError",
            writable: true,
            configurable: true,
            enumerable: false,
        });
        defineDataProp(err, "code", 5);
        return err;
    }

    function atobFn(data) {
        // Manual whitespace strip ([\t\n\f\r ]) — no regex dispatch.
        const raw = stringCoerce(data);
        let str = "";
        for (let i = 0; i < raw.length; i++) {
            const code = bootStringCharCodeAt(raw, i);
            if (code !== 9 && code !== 10 && code !== 12 && code !== 13 && code !== 32) {
                str += stringSlice(raw, i, i + 1);
            }
        }
        const invalid = (message) => {
            throw makeInvalidCharacterError(message);
        };
        if ((str.length % 4) === 1) {
            invalid("The string to be decoded is not correctly encoded.");
        }
        let pad = 0;
        while (pad < str.length && bootStringCharCodeAt(str, str.length - 1 - pad) === 61) pad++;
        if (pad > 2 || (pad > 0 && (str.length % 4) !== 0)) {
            invalid("Invalid character");
        }
        const coreLen = str.length - pad;
        for (let i = 0; i < coreLen; i++) {
            const code = bootStringCharCodeAt(str, i);
            const ok = (code >= 65 && code <= 90)
                || (code >= 97 && code <= 122)
                || (code >= 48 && code <= 57)
                || code === 43
                || code === 47;
            if (!ok) invalid("Invalid character");
        }
        const bytes = host.bufferDecode(str, "base64");
        return decodeBytesToString(bytes, "latin1");
    }

    function btoaFn(data) {
        const str = stringCoerce(data);
        for (let i = 0; i < str.length; i++) {
            if (bootStringCharCodeAt(str, i) > 0xff) {
                throw makeInvalidCharacterError("Invalid character");
            }
        }
        const bytes = encodeStringToBytes(str, "latin1");
        return host.bufferEncode(bytes, "base64");
    }

    function isUtf8(input) {
        throwIfOutOfBoundsView(input);
        const view = readViewSlice(input);
        if (view !== null) return host.bufferIsUtf8(nonSharedView(view));
        if (isRealArrayBuffer(input)) return host.bufferIsUtf8(nonSharedView(new makeUint8Array(input)));
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"input\" argument must be an instance of ArrayBuffer or ArrayBufferView");
    }

    function isAscii(input) {
        throwIfOutOfBoundsView(input);
        const view = readViewSlice(input);
        if (view !== null) return host.bufferIsAscii(nonSharedView(view));
        if (isRealArrayBuffer(input)) return host.bufferIsAscii(nonSharedView(new makeUint8Array(input)));
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"input\" argument must be an instance of ArrayBuffer or ArrayBufferView");
    }

    function isLatin1(input) {
        if (typeof input !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "input" argument must be of type string.${formatArgTypeReceived(input)}`,
            );
        }
        for (let i = 0; i < input.length; i++) {
            if (bootStringCharCodeAt(input, i) > 0xff) return false;
        }
        return true;
    }

    function transcode(source, fromEnc, toEnc) {
        if (!isUint8View(source)) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "source" argument must be an instance of Buffer or Uint8Array.${formatArgTypeReceived(source)}`,
            );
        }
        let from;
        let to;
        try {
            from = normalizeEncoding(fromEnc, "utf8");
            to = normalizeEncoding(toEnc, "utf8");
        } catch {
            throw makeNodeError(makeError, "U_ILLEGAL_ARGUMENT_ERROR", "Unable to transcode Buffer [U_ILLEGAL_ARGUMENT_ERROR]");
        }
        const supported = (enc) => enc === "utf8" || enc === "utf16le" || enc === "latin1" || enc === "ascii";
        if (!supported(from) || !supported(to)) {
            throw makeNodeError(makeError, "U_ILLEGAL_ARGUMENT_ERROR", "Unable to transcode Buffer [U_ILLEGAL_ARGUMENT_ERROR]");
        }
        const view = readViewSlice(source);
        // Always decode + re-encode, even when from === to: Node.js runs
        // the conversion (invalid UTF-8 [0xff] transcoded utf8->utf8
        // yields the replacement character [0xef, 0xbf, 0xbd], not a copy).
        // Source decoding is transcode-specific: invalid ASCII source
        // bytes (> 0x7F) become U+FFFD, never display-masked `& 0x7F`.
        const str = decodeBytesForTranscode(view, from);
        let encoded;
        if (to === "latin1" || to === "ascii") {
            // Node.js substitution semantics for single-byte targets:
            // code points above the target range become `?` (0x3F), never
            // `& 0xFF` truncation. Iteration is per code POINT (a
            // surrogate pair is one `?`); lone surrogates also become `?`.
            const limit = to === "latin1" ? 0xff : 0x7f;
            let count = 0;
            for (let i = 0; i < str.length; i++) {
                const first = bootStringCharCodeAt(str, i);
                if (first >= 0xd800 && first <= 0xdbff && i + 1 < str.length) {
                    const second = bootStringCharCodeAt(str, i + 1);
                    if (second >= 0xdc00 && second <= 0xdfff) i++;
                }
                count++;
            }
            encoded = new makeUint8Array(count);
            let outIndex = 0;
            for (let i = 0; i < str.length; i++) {
                let cp = bootStringCharCodeAt(str, i);
                if (cp >= 0xd800 && cp <= 0xdbff && i + 1 < str.length) {
                    const second = bootStringCharCodeAt(str, i + 1);
                    if (second >= 0xdc00 && second <= 0xdfff) {
                        cp = (cp - 0xd800) * 0x400 + second - 0xdc00 + 0x10000;
                        i++;
                    }
                }
                encoded[outIndex++] = cp <= limit ? cp : 0x3f;
            }
        } else {
            encoded = encodeStringToBytes(str, to);
        }
        return new Buffer(taBufferOf(encoded), taByteOffsetOf(encoded), taByteLengthOf(encoded));
    }

    // Wire the private Blob brand (WeakMap state, never the mutable
    // global `Blob`) and the trusted host UUID generator into the URL
    // factory's object-URL registry, and resolve `node:buffer`'s
    // `resolveObjectURL` directly against that same registry so
    // `URL.createObjectURL(blob)` → `buffer.resolveObjectURL(url)` →
    // `URL.revokeObjectURL(url)` agree end-to-end (71950da hook).
    if (typeof web.bindObjectUrlHooks === "function") {
        web.bindObjectUrlHooks({
            __proto__: null,
            isBlob: (obj) => getBlobStateRaw(obj) !== undefined,
            makeId: () => host.cryptoRandomUUID(),
            blobSize: (obj) => {
                const state = getBlobStateRaw(obj);
                return state ? state.size : 0;
            },
        });
    }
    const webResolveObjectURL = typeof web.resolveObjectURL === "function" ? web.resolveObjectURL : null;

    function resolveObjectURL(url) {
        return webResolveObjectURL !== null ? webResolveObjectURL(url) : undefined;
    }

    const bufferMod = Object.freeze({
        Buffer,
        SlowBuffer,
        Blob,
        File,
        atob: atobFn,
        btoa: btoaFn,
        isUtf8,
        isAscii,
        isLatin1,
        constants: BUFFER_CONSTANTS,
        kMaxLength: BUFFER_CONSTANTS.MAX_LENGTH,
        kStringMaxLength: BUFFER_CONSTANTS.MAX_STRING_LENGTH,
        INSPECT_MAX_BYTES: 50,
        transcode,
        resolveObjectURL,
    });

    // -------------------------------------------------------------------------
    // node:url
    // -------------------------------------------------------------------------
    const { URL, URLSearchParams } = web.url;

    // Read `{ windows }` exactly once, own properties only: absent or
    // explicitly `undefined` yields `undefined` (host-native default),
    // never coerced to `false`.
    function readWindowsOption(options) {
        if (options === undefined || options === null) return undefined;
        const win = ownOpt(options, "windows");
        return win === undefined ? undefined : !!win;
    }

    function fileUrlStringArg(url) {
        if (url instanceof URL) {
            return url.href;
        }
        if (typeof url === "string") {
            return url;
        }
        throw makeNodeError(
            makeTypeError,
            "ERR_INVALID_ARG_TYPE",
            `The "path" argument must be of type string or an instance of URL.${formatArgTypeReceived(url)}`,
        );
    }

    function fileURLToPath(url, options) {
        return host.urlFileToPath(fileUrlStringArg(url), readWindowsOption(options));
    }

    function fileURLToPathBuffer(url, options) {
        const str = fileUrlStringArg(url);
        const forceWindows = readWindowsOption(options);
        if (typeof host.urlFileToPathBuffer === "function") {
            // Raw byte-oriented percent-decoding in Rust: non-UTF-8 POSIX
            // filenames (`%FF`) survive as raw bytes.
            return toBuffer(host.urlFileToPathBuffer(str, forceWindows));
        }
        return bootBufferFrom(host.urlFileToPath(str, forceWindows), "utf8");
    }

    function pathToFileURL(p, options) {
        const urlStr = host.urlPathToFile(
            assertFilePathString(p, "path"),
            readWindowsOption(options),
        );
        return new URL(urlStr);
    }

    const urlMod = {
        fileURLToPath,
        fileURLToPathBuffer,
        pathToFileURL,
        URL,
        URLSearchParams,
    };

    // -------------------------------------------------------------------------
    // node:path, node:path/posix, node:path/win32
    // -------------------------------------------------------------------------
    // Node's `format` reads fields (including inherited ones) in a fixed
    // order with short-circuiting, and rejects arrays (NPATH-14). It is
    // implemented here in JS so getter order and coercion match Node.
    function pathFormat(sep, pathObject) {
        if (pathObject === null || typeof pathObject !== "object" || arrayIsArray(pathObject)) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "pathObject" argument must be of type object.${formatArgTypeReceived(pathObject)}`,
            );
        }
        const root = pathObject.root;
        const dir = pathObject.dir || root;
        let base = pathObject.base;
        if (!base) {
            const name = pathObject.name || "";
            const ext = pathObject.ext;
            base = `${name}${ext ? (ext[0] === "." ? ext : `.${ext}`) : ""}`;
        }
        if (!dir) {
            return base;
        }
        return dir === root ? `${dir}${base}` : `${dir}${sep}${base}`;
    }

    const pathInfo = host.pathInfo();

    function makePathDialect(isWin) {
        const sep = isWin ? "\\" : "/";
        const delimiter = isWin ? ";" : ":";

        function encodePathArgs(paths) {
            const out = [];
            for (let i = 0; i < paths.length; i++) {
                defineDataProp(out, out.length, assertPathString(paths[i], "path"));
            }
            return out;
        }

        // Node's `basename` suffix walk ported on the original UTF-16
        // string: the Rust core sees the sentinel encoding, where a
        // suffix such as `"D800"` would match the hex tail of an encoded
        // lone surrogate (`\uE0000D800`) instead of disagreeing with the
        // single `\uD800` code unit. Validating `suffix` first (Node's
        // order), then `path`, through `assertPathString` preserves the
        // `ERR_INVALID_ARG_TYPE` / length contract; the walk itself then
        // compares exact code units and slices the decoded string.
        function basenameImpl(p, suffix) {
            if (suffix !== undefined) assertPathString(suffix, "suffix");
            assertPathString(p, "path");
            const isSepCode = (code) => isWin
                ? code === 47 || code === 92
                : code === 47;
            let start = 0;
            let end = -1;
            let matchedSlash = true;
            if (isWin && p.length >= 2) {
                const first = bootStringCharCodeAt(p, 0);
                const isDriveLetter = (first >= 65 && first <= 90) || (first >= 97 && first <= 122);
                if (isDriveLetter && bootStringCharCodeAt(p, 1) === 58) start = 2;
            }
            if (suffix !== undefined && suffix.length > 0 && suffix.length <= p.length) {
                if (suffix === p) return "";
                let extIdx = suffix.length - 1;
                let firstNonSlashEnd = -1;
                for (let i = p.length - 1; i >= start; --i) {
                    const code = bootStringCharCodeAt(p, i);
                    if (isSepCode(code)) {
                        if (!matchedSlash) {
                            start = i + 1;
                            break;
                        }
                    } else {
                        if (firstNonSlashEnd === -1) {
                            matchedSlash = false;
                            firstNonSlashEnd = i + 1;
                        }
                        if (extIdx >= 0) {
                            if (code === bootStringCharCodeAt(suffix, extIdx)) {
                                if (--extIdx === -1) end = i;
                            } else {
                                extIdx = -1;
                                end = firstNonSlashEnd;
                            }
                        }
                    }
                }
                if (start === end) end = firstNonSlashEnd;
                else if (end === -1) end = p.length;
                return stringSlice(p, start, end);
            }
            for (let i = p.length - 1; i >= start; --i) {
                if (isSepCode(bootStringCharCodeAt(p, i))) {
                    if (!matchedSlash) {
                        start = i + 1;
                        break;
                    }
                } else if (end === -1) {
                    matchedSlash = false;
                    end = i + 1;
                }
            }
            if (end === -1) return "";
            return stringSlice(p, start, end);
        }

        const dialect = {
            sep,
            delimiter,
            join(...paths) {
                return decodePathString(host.pathJoin(isWin, encodePathArgs(paths)));
            },
            resolve(...paths) {
                return decodePathString(
                    host.pathResolve(
                        isWin,
                        encodePathArgs(paths),
                        validatedEncodedCwd(),
                        isWin ? win32EnvEntries() : [],
                    ),
                );
            },
            normalize(p) {
                return decodePathString(host.pathNormalize(isWin, assertPathString(p, "path")));
            },
            relative(from, to) {
                return decodePathString(
                    host.pathRelative(
                        isWin,
                        assertPathString(from, "from"),
                        assertPathString(to, "to"),
                        validatedEncodedCwd(),
                        isWin ? win32EnvEntries() : [],
                    ),
                );
            },
            dirname(p) {
                return decodePathString(host.pathDirname(isWin, assertPathString(p, "path")));
            },
            basename(p, suffix) {
                return basenameImpl(p, suffix);
            },
            extname(p) {
                return decodePathString(host.pathExtname(isWin, assertPathString(p, "path")));
            },
            parse(p) {
                const parsed = host.pathParse(isWin, assertPathString(p, "path"));
                parsed.root = decodePathString(parsed.root);
                parsed.dir = decodePathString(parsed.dir);
                parsed.base = decodePathString(parsed.base);
                parsed.ext = decodePathString(parsed.ext);
                parsed.name = decodePathString(parsed.name);
                return parsed;
            },
            format(obj) {
                return pathFormat(sep, obj);
            },
            isAbsolute(p) {
                return host.pathIsAbsolute(isWin, assertPathString(p, "path"));
            },
            matchesGlob(p, pattern) {
                return host.pathMatchesGlob(isWin, assertPathString(p, "path"), assertPathString(pattern, "pattern"));
            },
            toNamespacedPath(p) {
                // Node passes non-strings and empty strings through unchanged.
                if (typeof p !== "string" || p.length === 0) return p;
                return decodePathString(
                    host.pathToNamespacedPath(
                        isWin,
                        assertPathString(p, "path"),
                        isWin ? validatedEncodedCwd() : "",
                        isWin ? win32EnvEntries() : [],
                    ),
                );
            },
        };
        dialect._makeLong = dialect.toNamespacedPath;
        return dialect;
    }

    const pathPosix = makePathDialect(false);
    const pathWin32 = makePathDialect(true);
    pathPosix.posix = pathPosix;
    pathPosix.win32 = pathWin32;
    pathWin32.posix = pathPosix;
    pathWin32.win32 = pathWin32;
    // Node's path objects are mutable; do not freeze (NPATH-18).
    const pathMod = pathInfo.isWindows ? pathWin32 : pathPosix;

    // -------------------------------------------------------------------------
    // node:os
    // -------------------------------------------------------------------------
    const osMeta = host.osInfo();
    const osConstants = Object.freeze({
        UV_UDP_REUSEADDR: 4,
        signals: Object.freeze({
            SIGHUP: 1,
            SIGINT: 2,
            SIGQUIT: 3,
            SIGILL: 4,
            SIGTRAP: 5,
            SIGABRT: 6,
            SIGBUS: 7,
            SIGFPE: 8,
            SIGKILL: 9,
            SIGUSR1: 10,
            SIGSEGV: 11,
            SIGUSR2: 12,
            SIGPIPE: 13,
            SIGALRM: 14,
            SIGTERM: 15,
            SIGCHLD: 17,
            SIGCONT: 18,
            SIGSTOP: 19,
            SIGTSTP: 20,
        }),
        errno: Object.freeze({
            EPERM: 1,
            ENOENT: 2,
            ESRCH: 3,
            EINTR: 4,
            EIO: 5,
            ENXIO: 6,
            E2BIG: 7,
            ENOEXEC: 8,
            EBADF: 9,
            ECHILD: 10,
            EAGAIN: 11,
            ENOMEM: 12,
            EACCES: 13,
            EFAULT: 14,
            EBUSY: 16,
            EEXIST: 17,
            EXDEV: 18,
            ENODEV: 19,
            ENOTDIR: 20,
            EISDIR: 21,
            EINVAL: 22,
            ENFILE: 23,
            EMFILE: 24,
            ENOTTY: 25,
            EFBIG: 27,
            ENOSPC: 28,
            ESPIPE: 29,
            EROFS: 30,
            EPIPE: 32,
            ERANGE: 34,
            ENOSYS: 38,
            ENOTEMPTY: 39,
            ELOOP: 40,
            ETIMEDOUT: 110,
            ECONNREFUSED: 111,
        }),
        priority: Object.freeze({
            PRIORITY_LOW: 19,
            PRIORITY_BELOW_NORMAL: 10,
            PRIORITY_NORMAL: 0,
            PRIORITY_ABOVE_NORMAL: -7,
            PRIORITY_HIGH: -14,
            PRIORITY_HIGHEST: -20,
        }),
        dlopen: Object.freeze({
            RTLD_LAZY: 1,
            RTLD_NOW: 2,
            RTLD_GLOBAL: 256,
            RTLD_LOCAL: 0,
        }),
    });

    function unsupportedOs(name) {
        throw makeNodeError(makeError, "ERR_UNSUPPORTED", `os.${name} is not supported on this platform`);
    }

    function readOsUserInfo(options) {
        if (options !== undefined && (options === null || typeof options !== "object")) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "options" argument must be of type object.${formatArgTypeReceived(options)}`,
            );
        }
        let encoding = "utf8";
        if (options) {
            const requested = ownOpt(options, "encoding");
            if (requested !== undefined) encoding = requested;
        }
        if (encoding !== "utf8" && encoding !== "buffer") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_VALUE",
                'The "encoding" argument must be one of: utf8, buffer',
            );
        }
        if (typeof host.osUserInfo !== "function") unsupportedOs("userInfo");
        let info;
        try {
            info = host.osUserInfo();
        } catch (err) {
            const code = err && ownOpt(err, "code");
            if (code === "ERR_UNAVAILABLE" || code === "ERR_UNSUPPORTED") unsupportedOs("userInfo");
            throw err;
        }
        if (!info || typeof info !== "object") unsupportedOs("userInfo");
        const username = stringCoerce(info.username);
        const homedirValue = stringCoerce(info.homedir);
        const shell = info.shell === undefined || info.shell === null ? null : stringCoerce(info.shell);
        if (encoding === "buffer") {
            return {
                uid: Number(info.uid),
                gid: Number(info.gid),
                username: Buffer.from(username),
                homedir: Buffer.from(homedirValue),
                shell: shell === null ? null : Buffer.from(shell),
            };
        }
        return {
            uid: Number(info.uid),
            gid: Number(info.gid),
            username,
            homedir: homedirValue,
            shell,
        };
    }

    function readNetworkInterfaces() {
        if (typeof host.osNetworkInterfaces !== "function") unsupportedOs("networkInterfaces");
        let rows;
        try {
            rows = host.osNetworkInterfaces();
        } catch (err) {
            const code = err && ownOpt(err, "code");
            if (code === "ERR_UNAVAILABLE" || code === "ERR_UNSUPPORTED") unsupportedOs("networkInterfaces");
            throw err;
        }
        if (!arrayIsArray(rows)) unsupportedOs("networkInterfaces");
        const out = objectCreate(null);
        for (let i = 0; i < rows.length; i++) {
            const row = rows[i];
            if (!row || typeof row !== "object") continue;
            const name = stringCoerce(row.name);
            if (!out[name]) out[name] = [];
            const entry = {
                address: stringCoerce(row.address),
                netmask: stringCoerce(row.netmask),
                family: stringCoerce(row.family),
                mac: stringCoerce(row.mac),
                internal: !!row.internal,
                cidr: row.cidr === undefined || row.cidr === null ? null : stringCoerce(row.cidr),
            };
            if (row.scopeId !== undefined && row.scopeId !== null) {
                entry.scopeid = Number(row.scopeId);
            }
            out[name].push(entry);
        }
        return out;
    }

    const osMod = Object.freeze({
        platform: () => osMeta.platform,
        arch: () => osMeta.arch,
        EOL: osMeta.EOL,
        homedir: () => host.osHomedir(),
        tmpdir: () => host.osTmpdir(),
        hostname: () => host.osHostname(),
        cpus: () => Array.from({ length: osMeta.cpusCount }, () => ({
            model: "unknown",
            speed: 0,
            times: { user: 0, nice: 0, sys: 0, idle: 0, irq: 0 },
        })),
        endianness: () => osMeta.endianness,
        type: () => osMeta.type,
        machine: () => osMeta.machine,
        availableParallelism: () => host.osAvailableParallelism(),
        release: () => host.osRelease(),
        devNull: host.osDevNull(),
        constants: osConstants,
        userInfo: readOsUserInfo,
        networkInterfaces: readNetworkInterfaces,
    });

    function isSharedArrayBuffer(value) {
        if (sabByteLengthOf === null || value === null || typeof value !== "object") return false;
        try {
            sabByteLengthOf(value);
            return true;
        } catch {
            return false;
        }
    }

    function validateNonNegInt(value, name) {
        if (typeof value !== "number" || !numberIsInteger(value) || value < 0) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `${name} must be a non-negative integer`);
        }
        return value;
    }

    // -------------------------------------------------------------------------
    // node:crypto
    // -------------------------------------------------------------------------
    class Hash {
        constructor(handle) {
            this._handle = handle;
            this._digested = false;
        }
        update(data, inputEncoding) {
            if (this._digested) {
                throw new makeError("Digest already called");
            }
            host.cryptoHashUpdate(this._handle, toBytes(data, inputEncoding));
            return this;
        }
        digest(encoding) {
            if (this._digested) {
                throw new makeError("Digest already called");
            }
            this._digested = true;
            const bytes = host.cryptoHashDigest(this._handle);
            if (encoding === undefined || encoding === null || encoding === "buffer") {
                return toBuffer(bytes);
            }
            return host.bufferEncode(bytes, normalizeEncoding(encoding));
        }
    }

    class CipherBase {
        constructor(isEncrypt, algorithm, key, iv, options) {
            const alg = assertString(algorithm, "algorithm");
            const keyBytes = toBytes(key, "utf8");
            const ivBytes = iv === null ? new makeUint8Array(0) : toBytes(iv, "utf8");
            if (options !== undefined && options !== null) {
                if (typeof options !== "object") {
                    throw new makeTypeError("options must be an object");
                }
                const authTagLength = ownOpt(options, "authTagLength");
                if (authTagLength !== undefined && authTagLength !== 16) {
                    throw makeNodeError(makeRangeError, "ERR_CRYPTO_INVALID_AUTH_TAG", "Invalid authentication tag length");
                }
            }
            this._isEncrypt = isEncrypt;
            this._finalized = false;
            this._authTag = null;
            this._handle = host.cryptoCipherCreate(isEncrypt, alg, keyBytes, ivBytes, true);
        }
        update(data, inputEncoding, outputEncoding) {
            if (this._finalized) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "Cipher already finalized");
            }
            const out = host.cryptoCipherUpdate(this._handle, toBytes(data, inputEncoding));
            const bytes = out ? out : new makeUint8Array(0);
            if (outputEncoding !== undefined && outputEncoding !== null && outputEncoding !== "buffer") {
                return host.bufferEncode(bytes, normalizeEncoding(outputEncoding));
            }
            return toBuffer(bytes);
        }
        final(outputEncoding) {
            if (this._finalized) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "Cipher already finalized");
            }
            let res;
            try {
                res = host.cryptoCipherFinal(this._handle);
            } finally {
                this._finalized = true;
            }
            const bytes = res && res.data !== undefined ? res.data : res;
            this._authTag = res && res.authTag ? res.authTag : null;
            if (outputEncoding !== undefined && outputEncoding !== null && outputEncoding !== "buffer") {
                return host.bufferEncode(bytes, normalizeEncoding(outputEncoding));
            }
            return toBuffer(bytes);
        }
        setAutoPadding(autoPadding = true) {
            host.cryptoCipherSetPadding(this._handle, !!autoPadding);
            return this;
        }
        setAAD(buffer) {
            host.cryptoCipherSetAad(this._handle, toBytes(buffer, "utf8"));
            return this;
        }
    }

    class Cipher extends CipherBase {
        constructor(algorithm, key, iv, options) {
            super(true, algorithm, key, iv, options);
        }
        getAuthTag() {
            if (!this._finalized || this._authTag === null) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "Unable to get auth tag");
            }
            return toBuffer(this._authTag.slice());
        }
    }

    class Decipher extends CipherBase {
        constructor(algorithm, key, iv, options) {
            super(false, algorithm, key, iv, options);
        }
        setAuthTag(buffer) {
            host.cryptoCipherSetTag(this._handle, toBytes(buffer, "utf8"));
            return this;
        }
    }

    function parseScryptParams(password, salt, keylen, options) {
        if (!numberIsInteger(keylen) || keylen < 0) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "keylen must be a non-negative integer");
        }
        let nVal = 16384;
        let rVal = 8;
        let pVal = 1;
        let maxmem;
        if (options !== undefined && options !== null) {
            if (typeof options !== "object") throw new makeTypeError("options must be an object");
            const optN = ownOpt(options, "N") ?? ownOpt(options, "cost");
            if (optN !== undefined) nVal = optN;
            const optR = ownOpt(options, "r") ?? ownOpt(options, "blockSize");
            if (optR !== undefined) rVal = optR;
            const optP = ownOpt(options, "p") ?? ownOpt(options, "parallelization");
            if (optP !== undefined) pVal = optP;
            const optMaxmem = ownOpt(options, "maxmem");
            if (optMaxmem !== undefined) {
                validateNonNegInt(optMaxmem, "maxmem");
                maxmem = optMaxmem;
            }
        }
        if (!numberIsInteger(nVal) || nVal <= 1 || (nVal & (nVal - 1)) !== 0) {
            throw makeNodeError(makeRangeError, "ERR_CRYPTO_INVALID_SCRYPT_PARAMS", "N must be a power of 2 greater than 1");
        }
        const logN = Math.round(Math.log2(nVal));
        if (!numberIsInteger(rVal) || rVal <= 0 || !numberIsInteger(pVal) || pVal <= 0) {
            throw makeNodeError(makeRangeError, "ERR_CRYPTO_INVALID_SCRYPT_PARAMS", "r and p must be positive integers");
        }
        return {
            pwBytes: toBytes(password, "utf8"),
            saltBytes: toBytes(salt, "utf8"),
            keylen,
            logN,
            r: rVal,
            p: pVal,
            maxmem,
        };
    }

    function parseRandomFillRange(buffer, offset, size) {
        const view = readViewSlice(buffer);
        if (view === null) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "buffer must be an ArrayBufferView");
        }
        const bpe = typeof buffer.BYTES_PER_ELEMENT === "number" ? buffer.BYTES_PER_ELEMENT : 1;
        const totalUnits = mathFloor(taByteLengthOf(view) / bpe);
        const offUnits = offset === undefined || offset === null ? 0 : validateNonNegInt(offset, "offset");
        if (offUnits > totalUnits) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "offset is out of range");
        }
        const sizeUnits = size === undefined || size === null
            ? totalUnits - offUnits
            : validateNonNegInt(size, "size");
        if (offUnits + sizeUnits > totalUnits) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "size extends beyond buffer");
        }
        return {
            slice: uint8ViewSlice(view, offUnits * bpe, (offUnits + sizeUnits) * bpe),
            byteLength: sizeUnits * bpe,
        };
    }

    function parseRandomIntRange(minOrMax, maybeMax) {
        let min = 0;
        let max;
        if (maybeMax === undefined) {
            max = minOrMax;
        } else {
            min = minOrMax;
            max = maybeMax;
        }
        if (typeof min !== "number" || !Number.isSafeInteger(min)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "min must be a safe integer");
        }
        if (typeof max !== "number" || !Number.isSafeInteger(max)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "max must be a safe integer");
        }
        if (max <= min) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "max must be greater than min");
        }
        if (max - min > 281474976710655) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "range exceeds 2^48 - 1");
        }
        return { min, max };
    }

    const cryptoConstants = Object.freeze({
        OPENSSL_VERSION_NUMBER: 0x30000000,
        SSL_OP_ALL: 0x80000bff,
        SSL_OP_NO_SSLv2: 0x00000000,
        SSL_OP_NO_SSLv3: 0x02000000,
        SSL_OP_NO_TLSv1: 0x04000000,
        SSL_OP_NO_TLSv1_1: 0x10000000,
        SSL_OP_NO_TLSv1_2: 0x08000000,
        SSL_OP_NO_TLSv1_3: 0x20000000,
        RSA_PKCS1_PADDING: 1,
        RSA_PKCS1_OAEP_PADDING: 4,
        RSA_PKCS1_PSS_PADDING: 6,
        RSA_PSS_SALTLEN_DIGEST: -1,
        RSA_PSS_SALTLEN_MAX_SIGN: -2,
        RSA_PSS_SALTLEN_AUTO: -2,
        POINT_CONVERSION_COMPRESSED: 2,
        POINT_CONVERSION_UNCOMPRESSED: 4,
        defaultCoreCipherList: "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256",
        defaultCipherList: "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256",
    });

    const SUPPORTED_HASHES = Object.freeze(["sha256", "sha384", "sha512"]);

    function randomBytesFn(size, callback) {
        if (!numberIsInteger(size) || size < 0) {
            throw new makeRangeError("The value of \"size\" is out of range");
        }
        const buf = toBuffer(host.cryptoRandomBytes(size));
        if (typeof callback === "function") {
            scheduleMicrotask(() => callback(null, buf));
            return undefined;
        }
        return buf;
    }

    function randomUUIDFn() {
        return host.cryptoRandomUUID();
    }

    function createHashFn(algorithm) {
        return new Hash(host.cryptoHashCreate(assertString(algorithm, "algorithm")));
    }

    const KEY_OBJECT_BRAND = Symbol("keyObject");
    const keyObjectMaterial = new makeWeakMap();
    const keyObjectMeta = new makeWeakMap();
    const parseCryptoJson = JSON.parse;
    const stringifyCryptoJson = JSON.stringify;
    const emptyCryptoBytes = new makeUint8Array(0);
    const maxEncodedCryptoKey = 16 * 1024;

    function copyKeyBytes(bytes) {
        const out = new makeUint8Array(taByteLengthOf(bytes));
        typedArraySet(out, bytes);
        return out;
    }

    function asymmetricOptions(options) {
        const clean = objectCreate(null);
        if (options) {
            const fields = objectKeys(options);
            for (let i = 0; i < fields.length; i++) clean[fields[i]] = options[fields[i]];
        }
        return stringifyCryptoJson(clean);
    }

    function asymmetricOp(operation, options, key = emptyCryptoBytes, data = emptyCryptoBytes, extra = emptyCryptoBytes) {
        return host.cryptoAsymmetric(operation, asymmetricOptions(options), key, data, extra);
    }

    function asymmetricOpAsync(operation, options, key = emptyCryptoBytes, data = emptyCryptoBytes, extra = emptyCryptoBytes) {
        // Native adapters resolve the same null-prototype envelope as the
        // synchronous fallback, so Promise resolution never sees the byte view.
        if (typeof host.cryptoAsymmetricAsync !== "function") {
            return { __proto__: null, bytes: asymmetricOp(operation, options, key, data, extra) };
        }
        return host.cryptoAsymmetricAsync(operation, asymmetricOptions(options), key, data, extra);
    }

    function asymmetricJson(bytes) {
        return parseCryptoJson(host.bufferEncode(bytes, "utf8"));
    }

    function inspectAsymmetric(bytes) {
        return asymmetricJson(asymmetricOp("inspect", null, bytes));
    }

    function asymmetricKeyObject(bytes, info = inspectAsymmetric(bytes)) {
        const kind = info.kind;
        const asymmetricKeyType = isEcCurve(kind) ? "ec" : stringToLowerCase(kind);
        return new KeyObject(KEY_OBJECT_BRAND, info.type, bytes, { asymmetricKeyType, info });
    }

    function keyInputBytes(input) {
        if (typeof input === "string" && input.length > maxEncodedCryptoKey) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "encoded key is too large");
        }
        const bytes = toBytes(input, "utf8");
        if (taByteLengthOf(bytes) > maxEncodedCryptoKey) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "encoded key is too large");
        }
        return bytes;
    }

    function encodedJwk(input) {
        if (!input || typeof input !== "object") throw new makeTypeError("JWK must be an object");
        const clean = objectCreate(null);
        const fields = ["kty", "crv", "x", "y", "d", "n", "e", "p", "q", "dp", "dq", "qi", "k"];
        let size = 0;
        for (let i = 0; i < fields.length; i++) {
            const name = fields[i];
            const value = ownOpt(input, name);
            if (value === undefined) continue;
            if (typeof value !== "string" || (size += value.length) > maxEncodedCryptoKey / 2) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "invalid JWK field");
            }
            clean[name] = value;
        }
        if (ownOpt(input, "oth") !== undefined) throw new makeTypeError("multi-prime JWK is not supported");
        return keyInputBytes(stringifyCryptoJson(clean));
    }

    function isEcCurve(name) {
        return name === "P-256" || name === "P-384" || name === "P-521";
    }

    function keyOptions(key) {
        if (key && typeof key === "object" && hasOwn(key, "key")) return key;
        return { key };
    }

    class KeyObject {
        constructor(brand, type, bytes, meta) {
            if (brand !== KEY_OBJECT_BRAND) {
                throw makeNodeError(makeError, "ERR_INVALID_ARG_TYPE", "The KeyObject constructor is not public");
            }
            if (type !== "secret" && type !== "private" && type !== "public") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "type must be secret, private, or public");
            }
            const stored = copyKeyBytes(bytes);
            weakMapSet(keyObjectMaterial, this, stored);
            weakMapSet(keyObjectMeta, this, {
                type,
                asymmetricKeyType: meta?.asymmetricKeyType,
                info: meta?.info,
                webCryptoSource: meta && ownOpt(meta, "webCryptoSource"),
                symmetricKeySize: type === "secret" ? taByteLengthOf(stored) : undefined,
            });
        }

        get type() {
            return weakMapGet(keyObjectMeta, this)?.type;
        }

        get asymmetricKeyType() {
            return weakMapGet(keyObjectMeta, this)?.asymmetricKeyType;
        }

        get asymmetricKeyDetails() {
            const info = weakMapGet(keyObjectMeta, this)?.info;
            if (!info) return undefined;
            const result = { ...info.details };
            if (hasOwn(result, "publicExponent")) result.publicExponent = BigInt(result.publicExponent);
            return result;
        }

        get symmetricKeySize() {
            return weakMapGet(keyObjectMeta, this)?.symmetricKeySize;
        }

        export(options) {
            const stored = weakMapGet(keyObjectMaterial, this);
            const meta = weakMapGet(keyObjectMeta, this);
            if (!stored || !meta) throw invalidKeyObject();
            options ??= objectCreate(null);
            const encoding = ownOpt(options, "encoding");
            const format = ownOpt(options, "format");
            if (meta.type === "secret") {
                if (format === "jwk") return { kty: "oct", k: host.bufferEncode(stored, "base64url") };
                if (format !== undefined && format !== "buffer") throw invalidKeyObject();
                if (encoding === undefined || encoding === null || encoding === "buffer") {
                    return toBuffer(copyKeyBytes(stored));
                }
                return host.bufferEncode(stored, normalizeEncoding(encoding));
            }
            if (ownOpt(options, "cipher") !== undefined || ownOpt(options, "passphrase") !== undefined) {
                throw makeNodeError(makeError, "ERR_CRYPTO_UNSUPPORTED_OPERATION", "encrypted PEM and DER are not supported");
            }
            if (format === "jwk") return asymmetricJson(asymmetricOp("export", { format }, stored));
            if (format !== undefined && format !== "pem" && format !== "der") throw invalidKeyObject();
            const type = ownOpt(options, "type") ?? (meta.type === "private" ? "pkcs8" : "spki");
            const pem = format !== "der";
            const encoded = asymmetricOp("export", { format: type, pem }, stored);
            if (!pem || encoding === "buffer") return toBuffer(encoded);
            return host.bufferEncode(encoded, normalizeEncoding(encoding, "utf8"));
        }

        static from(key) {
            const slot = webCrypto?.getCryptoKeySlot(key);
            if (!slot) throw invalidKeyObject();
            // Node's key operations use raw material and cannot enforce WebCrypto's
            // extractability policy. Reject before copying a non-extractable key.
            if (!slot.extractable) {
                throw makeNodeError(makeTypeError, "ERR_CRYPTO_INVALID_KEY_OBJECT", "Cannot convert a non-extractable CryptoKey");
            }
            const bytes = webCrypto?.getCryptoKeyRawBytes(key);
            if (!bytes) throw invalidKeyObject();
            return slot.type === "secret"
                ? new KeyObject(KEY_OBJECT_BRAND, "secret", bytes, { __proto__: null, webCryptoSource: slot })
                : asymmetricKeyObject(bytes);
        }

        toCryptoKey(algorithm, extractable, keyUsages) {
            if (!webCrypto) {
                throw makeNodeError(makeError, "ERR_CRYPTO_UNSUPPORTED_OPERATION", "WebCrypto is unavailable");
            }
            const bytes = weakMapGet(keyObjectMaterial, this);
            const meta = weakMapGet(keyObjectMeta, this);
            if (!meta || !bytes) throw invalidKeyObject();
            const name = webCrypto.normalizeWebAlgName(algorithm);
            const target = webCrypto.normalizeWebKeyTarget(name, algorithm);
            if (meta.type === "secret") {
                const usages = webCrypto.normalizeKeyUsages(name, keyUsages, !!extractable, false);
                return webCrypto.cryptoKeyFromSecretMaterial(bytes, name, target, !!extractable, usages, meta.webCryptoSource);
            }
            return webCrypto.makeAsymmetricCryptoKey(bytes, meta.info, name, !!extractable, keyUsages, target);
        }

        equals(other) {
            if (!(other instanceof KeyObject)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"otherKey\" argument must be an instance of KeyObject",
                );
            }
            if (weakMapGet(keyObjectMeta, other)?.type !== weakMapGet(keyObjectMeta, this)?.type) return false;
            const a = weakMapGet(keyObjectMaterial, this);
            const b = weakMapGet(keyObjectMaterial, other);
            if (!a || !b || taByteLengthOf(a) !== taByteLengthOf(b)) return false;
            return host.cryptoTimingSafeEqual(a, b);
        }
    }

    function keyMaterialBytes(key, encoding) {
        if (key instanceof KeyObject) {
            const stored = weakMapGet(keyObjectMaterial, key);
            if (!stored) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_KEY_OBJECT", "Invalid key object");
            }
            return copyKeyBytes(stored);
        }
        if (typeof key === "string") {
            return toBytes(key, encoding === undefined ? "utf8" : encoding);
        }
        return toBytes(key, "utf8");
    }

    function createSecretKeyFn(key, encoding) {
        if (key instanceof KeyObject) {
            if (key.type !== "secret") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "createSecretKey expected a secret key");
            }
            return key;
        }
        if (typeof key === "string" && (encoding === undefined || encoding === null)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "encoding is required when the key is a string");
        }
        const bytes = typeof key === "string" ? toBytes(key, encoding) : toBytes(key, "utf8");
        if (bytes.length === 0) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "secret key must not be empty");
        }
        return new KeyObject(KEY_OBJECT_BRAND, "secret", bytes);
    }

    function createAsymmetricKey(key, expectedType, rejectPublicHandle = false) {
        const options = keyOptions(key);
        let material = ownOpt(options, "key");
        if (webCrypto?.getCryptoKeySlot(material)) material = KeyObject.from(material);
        let meta = weakMapGet(keyObjectMeta, material);
        if (rejectPublicHandle && meta?.type === "public") {
            throw makeNodeError(makeTypeError, "ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE", "Expected a private KeyObject");
        }
        if (!meta) {
            const format = ownOpt(options, "format") ?? "pem";
            const type = ownOpt(options, "type");
            if (ownOpt(options, "passphrase") !== undefined) {
                throw makeNodeError(makeError, "ERR_CRYPTO_UNSUPPORTED_OPERATION", "encrypted PEM and DER are not supported");
            }
            if (format !== "pem" && format !== "jwk" && format !== "der") throw invalidKeyObject();
            if (format === "der" && type !== "pkcs8" && type !== "spki" && type !== "pkcs1" && type !== "sec1") {
                throw invalidKeyObject();
            }
            const input = format === "jwk" ? encodedJwk(material) : keyInputBytes(material);
            material = asymmetricKeyObject(asymmetricOp("import", { format: format === "der" ? type : format }, input));
            meta = weakMapGet(keyObjectMeta, material);
        }
        if (meta.type === expectedType) return material;
        if (meta.type === "private" && expectedType === "public") {
            return asymmetricKeyObject(asymmetricOp("public", null, weakMapGet(keyObjectMaterial, material)));
        }
        throw invalidKeyObject();
    }

    function createPrivateKeyFn(key) {
        return createAsymmetricKey(key, "private");
    }

    function createPublicKeyFn(key) {
        return createAsymmetricKey(key, "public", true);
    }

    function invalidKeyObject() {
        return makeNodeError(makeTypeError, "ERR_CRYPTO_INVALID_KEY_OBJECT", "Invalid key object or key format");
    }

    function nodeAsymmetricHash(value) {
        const name = stringReplace(stringToLowerCase(assertString(value, "algorithm")), /^rsa-/, "");
        const hash = stringReplace(name, "-", "");
        if (hash === "sha1" || hash === "sha256" || hash === "sha384" || hash === "sha512") return hash;
        throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_DIGEST", "Invalid asymmetric digest");
    }

    function nodeSignature(algorithm, data, inputKey, signature, verify, asynchronous = false) {
        const source = keyOptions(inputKey);
        const key = createAsymmetricKey(source, verify ? "public" : "private");
        const meta = weakMapGet(keyObjectMeta, key);
        const padding = ownOpt(source, "padding") ?? (meta.asymmetricKeyType === "rsa-pss" ? 6 : 1);
        const saltLength = ownOpt(source, "saltLength") ?? (meta.info.details.saltLength ?? -2);
        const encoding = ownOpt(source, "dsaEncoding") ?? "der";
        if ((padding !== 1 && padding !== 6) || (encoding !== "der" && encoding !== "ieee-p1363")
            || !numberIsInteger(saltLength) || saltLength < -2 || saltLength > 0x7fffffff) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "invalid signature options");
        }
        const hash = algorithm == null && meta.asymmetricKeyType === "ed25519" ? null : nodeAsymmetricHash(algorithm);
        const params = { hash, padding: padding === 6 ? "pss" : "pkcs1", saltLength, der: encoding === "der" };
        const bytes = weakMapGet(keyObjectMaterial, key);
        const op = verify ? "verify" : "sign";
        const convert = (result) => verify ? result[0] === 1 : toBuffer(result);
        if (asynchronous) return nodeSignatureAsync(op, params, bytes, data, signature, convert);
        return convert(asymmetricOp(op, params, bytes, data, signature));
    }

    async function nodeSignatureAsync(op, params, key, data, signature, convert) {
        return convert((await asymmetricOpAsync(op, params, key, data, signature)).bytes);
    }

    function cryptoCallback(callback, compute, deliver) {
        if (callback === undefined) return compute();
        assertCryptoCallback(callback);
        let promise;
        try { promise = compute(); }
        catch (error) { scheduleMicrotask(() => callback(error)); return; }
        bootPromiseThen(promise, bindAsyncContinuation((result) => deliver(callback, result)),
            bindAsyncContinuation((error) => callback(error)));
    }

    function assertCryptoCallback(callback) {
        if (typeof callback !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
        }
    }

    function nodeSignFn(algorithm, data, key, callback) {
        const bytes = toBytes(data, "utf8");
        return cryptoCallback(callback, () => nodeSignature(algorithm, bytes, key, undefined, false, callback !== undefined),
            (cb, signature) => cb(null, signature));
    }

    function nodeVerifyFn(algorithm, data, key, signature, callback) {
        const bytes = toBytes(data, "utf8");
        const sig = toBytes(signature, "utf8");
        return cryptoCallback(callback, () => nodeSignature(algorithm, bytes, key, sig, true, callback !== undefined),
            (cb, valid) => cb(null, valid));
    }

    function signatureBuilder(algorithm, verify) {
        nodeAsymmetricHash(algorithm);
        const chunks = [];
        let length = 0;
        let count = 0;
        let finalized = false;
        function assertOpen() {
            if (finalized) throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "signature already finalized");
        }
        function finish() {
            assertOpen();
            finalized = true;
            const data = new makeUint8Array(length);
            let position = 0;
            for (let i = 0; i < count; i++) {
                typedArraySet(data, chunks[i], position);
                position += taByteLengthOf(chunks[i]);
            }
            chunks.length = 0;
            return data;
        }
        const result = {
            update(data, encoding) {
                assertOpen();
                const input = toBytes(data, encoding ?? "utf8");
                const size = taByteLengthOf(input);
                if (length + size > MAX_TO_BYTES || count >= 65536) {
                    throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "signer input exceeds its buffer limit");
                }
                if (size !== 0) {
                    defineDataProp(chunks, count++, copyKeyBytes(input));
                    length += size;
                }
                return this;
            },
        };
        if (verify) result.verify = (key, sig, encoding) => nodeSignature(algorithm, finish(), key, toBytes(sig, encoding ?? "utf8"), true);
        else result.sign = (key, encoding) => {
            const sig = nodeSignature(algorithm, finish(), key, undefined, false);
            return encoding === undefined || encoding === "buffer" ? sig : host.bufferEncode(sig, normalizeEncoding(encoding));
        };
        return result;
    }

    function nodeRsaCrypt(inputKey, input, encrypt) {
        const options = keyOptions(inputKey);
        const key = createAsymmetricKey(options, encrypt ? "public" : "private");
        const padding = ownOpt(options, "padding") ?? 4;
        if (padding !== 4 && padding !== 1) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "invalid RSA encryption padding");
        }
        const label = ownOpt(options, "oaepLabel");
        const params = { padding: padding === 4 ? "oaep" : "pkcs1", hash: nodeAsymmetricHash(ownOpt(options, "oaepHash") ?? "sha1") };
        return toBuffer(asymmetricOp(encrypt ? "encrypt" : "decrypt", params, weakMapGet(keyObjectMaterial, key),
            toBytes(input, "utf8"), label === undefined ? emptyCryptoBytes : toBytes(label, "utf8")));
    }

    function generateKeyPairOptions(type, options) {
        let kind = assertString(type, "type");
        if (kind === "ec") {
            const curve = ownOpt(options, "namedCurve");
            if (curve === "prime256v1" || curve === "secp256r1") kind = "P-256";
            else if (curve === "secp384r1") kind = "P-384";
            else if (curve === "secp521r1") kind = "P-521";
            else if (isEcCurve(curve)) kind = curve;
            else throw makeNodeError(makeError, "ERR_CRYPTO_UNSUPPORTED_OPERATION", "Unsupported named curve");
        } else if (kind === "ed25519") kind = "Ed25519";
        else if (kind === "x25519") kind = "X25519";
        const hash = ownOpt(options, "hashAlgorithm");
        const mgf1Hash = ownOpt(options, "mgf1HashAlgorithm");
        return {
            kind, bits: ownOpt(options, "modulusLength"), exponent: ownOpt(options, "publicExponent") ?? 65537,
            hash: hash === undefined ? undefined : nodeAsymmetricHash(hash),
            mgf1Hash: mgf1Hash === undefined ? undefined : nodeAsymmetricHash(mgf1Hash),
            saltLength: ownOpt(options, "saltLength"),
        };
    }

    function finishNodeKeyPair(privateBytes, options) {
        try {
            const privateKey = asymmetricKeyObject(privateBytes);
            const publicKey = asymmetricKeyObject(asymmetricOp("public", null, privateBytes));
            const privateEncoding = ownOpt(options, "privateKeyEncoding");
            const publicEncoding = ownOpt(options, "publicKeyEncoding");
            return {
                __proto__: null,
                publicKey: publicEncoding === undefined ? publicKey : publicKey.export(publicEncoding),
                privateKey: privateEncoding === undefined ? privateKey : privateKey.export(privateEncoding),
            };
        } finally {
            typedArrayFill(privateBytes, 0);
        }
    }

    function generateKeyPairSyncFn(type, options = {}) {
        const pair = finishNodeKeyPair(asymmetricOp("generate", generateKeyPairOptions(type, options)), options);
        return { publicKey: pair.publicKey, privateKey: pair.privateKey };
    }

    function generateKeyPairFn(type, options, callback) {
        if (typeof options === "function" && callback === undefined) { callback = options; options = undefined; }
        assertCryptoCallback(callback);
        options ??= {};
        const params = generateKeyPairOptions(type, options);
        return cryptoCallback(callback, async () => finishNodeKeyPair((await asymmetricOpAsync("generate", params)).bytes, options),
            (cb, pair) => cb(null, pair.publicKey, pair.privateKey));
    }

    function diffieHellmanFn(options) {
        const privateKey = weakMapGet(keyObjectMaterial, createPrivateKeyFn(ownOpt(options, "privateKey")));
        const publicKey = weakMapGet(keyObjectMaterial, createAsymmetricKey(ownOpt(options, "publicKey"), "public"));
        return toBuffer(asymmetricOp("derive", null, privateKey, emptyCryptoBytes, publicKey));
    }

    function createHmacFn(algorithm, key) {
        const material = key instanceof KeyObject ? keyMaterialBytes(key) : toBytes(key, "utf8");
        if (key instanceof KeyObject && key.type !== "secret") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "createHmac key must be a secret KeyObject");
        }
        return new Hash(host.cryptoHmacCreate(assertString(algorithm, "algorithm"), material));
    }

    function pbkdf2SyncFn(password, salt, iterations, keylen, digest) {
        if (!numberIsInteger(iterations) || iterations <= 0 || iterations > 0xffffffff) {
            throw new makeRangeError("iterations must be a positive 32-bit integer");
        }
        if (!numberIsInteger(keylen) || keylen < 0) {
            throw new makeRangeError("keylen must be a non-negative integer");
        }
        const pwBytes = toBytes(password, "utf8");
        const saltBytes = toBytes(salt, "utf8");
        const alg = assertString(digest, "digest");
        return toBuffer(host.cryptoPbkdf2Sync(pwBytes, saltBytes, iterations, keylen, alg));
    }

    function timingSafeEqualFn(a, b) {
        const va = readViewSlice(a);
        const vb = readViewSlice(b);
        if (va === null || vb === null) {
            throw new makeTypeError("The \"buf1\" and \"buf2\" arguments must be TypedArray or DataView instances");
        }
        const sa = new makeUint8Array(taByteLengthOf(va));
        typedArraySet(sa, va);
        const sb = new makeUint8Array(taByteLengthOf(vb));
        typedArraySet(sb, vb);
        return host.cryptoTimingSafeEqual(sa, sb);
    }

    function scryptSyncFn(password, salt, keylen, options) {
        const p = parseScryptParams(password, salt, keylen, options);
        return toBuffer(host.cryptoScryptSync(p.pwBytes, p.saltBytes, p.keylen, p.logN, p.r, p.p, p.maxmem));
    }

    function hkdfSyncFn(digest, ikm, salt, info, keylen) {
        if (!numberIsInteger(keylen) || keylen < 0) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "keylen must be a non-negative integer");
        }
        const out = host.cryptoHkdfSync(
            assertString(digest, "digest"),
            toBytes(ikm, "utf8"),
            toBytes(salt, "utf8"),
            toBytes(info, "utf8"),
            keylen,
        );
        return toArrayBufferCopy(out);
    }

    function hashOneShotFn(algorithm, data, outputEncoding = "hex") {
        const h = createHashFn(algorithm);
        h.update(data);
        return outputEncoding === "buffer" ? h.digest() : h.digest(outputEncoding);
    }

    function randomIntFn(minOrMax, maybeMax) {
        const { min, max } = parseRandomIntRange(minOrMax, maybeMax);
        return host.cryptoRandomInt(min, max);
    }

    function randomFillSyncFn(buffer, offset, size) {
        const { slice, byteLength } = parseRandomFillRange(buffer, offset, size);
        if (byteLength > 0) {
            typedArraySet(slice, host.cryptoRandomBytes(byteLength));
        }
        return buffer;
    }

    const setHas = fnCallBind(makeSet.prototype.has);
    const setAdd = fnCallBind(makeSet.prototype.add);

    const webCrypto = web.createCrypto({
        __proto__: null,
        decodeBytes: host.bufferDecode,
        encodeBytes: host.bufferEncode,
        hkdf: host.cryptoHkdfSync,
        pbkdf2: host.cryptoPbkdf2Sync,
        cipherCreate: host.cryptoCipherCreate,
        cipherSetAad: host.cryptoCipherSetAad,
        cipherSetTag: host.cryptoCipherSetTag,
        cipherUpdate: host.cryptoCipherUpdate,
        cipherFinal: host.cryptoCipherFinal,
        asymmetricOp, asymmetricOpAsync, asymmetricJson, encodedJwk, inspectAsymmetric,
    });

    const cryptoFields = {
        randomBytes: randomBytesFn,
        randomUUID: randomUUIDFn,
        createHash: createHashFn,
        createHmac: createHmacFn,
        pbkdf2Sync: pbkdf2SyncFn,
        timingSafeEqual: timingSafeEqualFn,
        createCipheriv(algorithm, key, iv, options) {
            return new Cipher(algorithm, key, iv, options);
        },
        createDecipheriv(algorithm, key, iv, options) {
            return new Decipher(algorithm, key, iv, options);
        },
        scryptSync: scryptSyncFn,
        hkdfSync: hkdfSyncFn,
        hash: hashOneShotFn,
        randomInt: randomIntFn,
        randomFillSync: randomFillSyncFn,
        getHashes() {
            return SUPPORTED_HASHES.slice();
        },
        webcrypto: webCrypto?.webcryptoMod,
        constants: cryptoConstants,
        KeyObject,
        createSecretKey: createSecretKeyFn,
        createPrivateKey: createPrivateKeyFn,
        createPublicKey: createPublicKeyFn,
        createSign: (algorithm) => signatureBuilder(algorithm, false),
        createVerify: (algorithm) => signatureBuilder(algorithm, true),
        sign: nodeSignFn,
        verify: nodeVerifyFn,
        generateKeyPairSync: generateKeyPairSyncFn,
        generateKeyPair: generateKeyPairFn,
        diffieHellman: diffieHellmanFn,
        publicEncrypt(key, buffer) {
            return nodeRsaCrypt(key, buffer, true);
        },
        privateDecrypt(key, buffer) {
            return nodeRsaCrypt(key, buffer, false);
        },
    };

    if (hasAsyncCrypto) {
        cryptoFields.scrypt = function scrypt(password, salt, keylen, optionsOrCb, maybeCb) {
            let options = optionsOrCb;
            let callback = maybeCb;
            if (typeof optionsOrCb === "function") {
                callback = optionsOrCb;
                options = undefined;
            }
            if (typeof callback !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
            }
            const p = parseScryptParams(password, salt, keylen, options);
            const promise = typeof host.cryptoScryptAsync === "function"
                ? host.cryptoScryptAsync(p.pwBytes, p.saltBytes, p.keylen, p.logN, p.r, p.p, p.maxmem)
                : Promise.resolve().then(() => host.cryptoScryptSync(p.pwBytes, p.saltBytes, p.keylen, p.logN, p.r, p.p, p.maxmem));
            promise.then(
                (bytes) => callback(null, toBuffer(bytes)),
                (err) => callback(err),
            );
        };
        cryptoFields.hkdf = function hkdf(digest, ikm, salt, info, keylen, callback) {
            if (typeof callback !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
            }
            if (!numberIsInteger(keylen) || keylen < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "keylen must be a non-negative integer");
            }
            const alg = assertString(digest, "digest");
            const ikmBytes = toBytes(ikm, "utf8");
            const saltBytes = toBytes(salt, "utf8");
            const infoBytes = toBytes(info, "utf8");
            const promise = typeof host.cryptoHkdfAsync === "function"
                ? host.cryptoHkdfAsync(alg, ikmBytes, saltBytes, infoBytes, keylen)
                : Promise.resolve().then(() => host.cryptoHkdfSync(alg, ikmBytes, saltBytes, infoBytes, keylen));
            promise.then(
                (bytes) => callback(null, toArrayBufferCopy(bytes)),
                (err) => callback(err),
            );
        };
        cryptoFields.pbkdf2 = function pbkdf2(password, salt, iterations, keylen, digest, callback) {
            if (typeof callback !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
            }
            if (!numberIsInteger(iterations) || iterations <= 0 || iterations > 0xffffffff) {
                throw new makeRangeError("iterations must be a positive 32-bit integer");
            }
            if (!numberIsInteger(keylen) || keylen < 0) {
                throw new makeRangeError("keylen must be a non-negative integer");
            }
            const pwBytes = toBytes(password, "utf8");
            const saltBytes = toBytes(salt, "utf8");
            const alg = assertString(digest, "digest");
            const promise = typeof host.cryptoPbkdf2Async === "function"
                ? host.cryptoPbkdf2Async(pwBytes, saltBytes, iterations, keylen, alg)
                : Promise.resolve().then(() => host.cryptoPbkdf2Sync(pwBytes, saltBytes, iterations, keylen, alg));
            promise.then(
                (bytes) => callback(null, toBuffer(bytes)),
                (err) => callback(err),
            );
        };
        cryptoFields.randomFill = function randomFill(buffer, offsetOrCb, sizeOrCb, maybeCb) {
            let offset = offsetOrCb;
            let size = sizeOrCb;
            let callback = maybeCb;
            if (typeof offsetOrCb === "function") {
                callback = offsetOrCb;
                offset = undefined;
                size = undefined;
            } else if (typeof sizeOrCb === "function") {
                callback = sizeOrCb;
                size = undefined;
            }
            if (typeof callback !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
            }
            const { slice, byteLength } = parseRandomFillRange(buffer, offset, size);
            const promise = byteLength === 0
                ? Promise.resolve(new makeUint8Array(0))
                : (typeof host.cryptoRandomBytesAsync === "function"
                    ? host.cryptoRandomBytesAsync(byteLength)
                    : Promise.resolve().then(() => host.cryptoRandomBytes(byteLength)));
            promise.then(
                (bytes) => {
                    if (byteLength > 0) typedArraySet(slice, bytes);
                    callback(null, buffer);
                },
                (err) => callback(err),
            );
        };
    }

    const cryptoMod = Object.freeze(cryptoFields);
