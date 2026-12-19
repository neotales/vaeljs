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
    const objectSetPrototypeOf = Object.setPrototypeOf;
    const jsonParse = JSON.parse;
    const jsonStringify = JSON.stringify;
    const objectDefineProperty = Object.defineProperty;
    const objectFromEntries = Object.fromEntries;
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
    const bigIntToString = fnCallBind(BigInt.prototype.toString);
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
        // Blocked entries were normalized (lowercased, trailing slashes
        // trimmed) when the policy set was built; normalize lookups the
        // same way so e.g. "NODE:FS" or "node:fs/" cannot slip past.
        key = normalizeBlockedBuiltin(key);
        if (key.length === 0) return false;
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

    // Node reads options by ordinary property access, so values inherited
    // from a prototype (e.g. `Object.create({ maxOutputLength })`) apply.
    // Walk the chain explicitly, stopping before `Object.prototype` so a
    // polluted `Object.prototype` cannot inject options.
    const objectPrototypeForInherit = getPrototypeOf({});
    function inheritedOpt(obj, key) {
        let current = obj;
        while (current !== null && current !== undefined && current !== objectPrototypeForInherit) {
            if (hasOwn(current, key)) return current[key];
            current = getPrototypeOf(current);
        }
        return undefined;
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
    const dvSetUint32 = fnCallBind(dataViewProto.setUint32);
    const dvGetInt32 = fnCallBind(dataViewProto.getInt32);
    const dvSetInt32 = fnCallBind(dataViewProto.setInt32);
    const bootArraySlice = fnCallBind(arrayPrototype.slice);
    const makeInt32Array = Int32Array;
    const dateGetUTCDate = fnCallBind(Date.prototype.getUTCDate);
    const dateGetUTCMonth = fnCallBind(Date.prototype.getUTCMonth);
    const dateGetUTCHours = fnCallBind(Date.prototype.getUTCHours);
    const dateGetUTCMinutes = fnCallBind(Date.prototype.getUTCMinutes);
    const dateGetUTCSeconds = fnCallBind(Date.prototype.getUTCSeconds);
    const dateGetUTCFullYear = fnCallBind(Date.prototype.getUTCFullYear);

    const abByteLengthOf = fnCallBind(getOwnPropertyDescriptor(arrayBufferProto, "byteLength").get);
    const sabByteLengthOf = typeof SharedArrayBuffer === "function"
        ? fnCallBind(getOwnPropertyDescriptor(SharedArrayBuffer.prototype, "byteLength").get)
        : null;
    const stringIndexOf = fnCallBind(String.prototype.indexOf);
    const stringMatch = fnCallBind(String.prototype.match);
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
    const arrayJoin = fnCallBind(Array.prototype.join);
    const numberToString = fnCallBind(Number.prototype.toString);
    const makeDate = Date;
    const dateUTC = Date.UTC;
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
    // Private one-time sink for the boot-captured `MessageEvent`
    // constructor: `installWebGlobals` fills this in exactly once through
    // the frozen `__vaelWebGlobals` bag, and `channels.js` (same factory
    // closure) constructs port/broadcast events from it — never from the
    // mutable global `MessageEvent` binding.
    const vaelMessageEventHolder = objectCreate(null);
    vaelMessageEventHolder.MessageEvent = null;
    vaelMessageEventHolder.readMessageEventData = null;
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
        const generatorProto = getPrototypeOf((function* () {})());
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
            arrayMapIntrinsic: fnCallBind(arrayPrototype.map),
            generatorNext: fnCallBind(generatorProto.next),
            generatorThrow: fnCallBind(generatorProto.throw),
            generatorReturn: fnCallBind(generatorProto.return),
            NativeBlob: (() => {
                try { return typeof Blob === "function" ? Blob : null; } catch { return null; }
            })(),
            NativeTextDecoder: (() => {
                try { return typeof TextDecoder === "function" ? TextDecoder : null; } catch { return null; }
            })(),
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
            mapClearIntrinsic: fnCallBind(NativeMapCtor.prototype.clear),
            mapKeysIntrinsic: fnCallBind(NativeMapCtor.prototype.keys),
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
            setClearIntrinsic: fnCallBind(NativeSetCtor.prototype.clear),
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
            symbolAsyncIterator: NativeSymbolCtor.asyncIterator,
            mapForEach: fnCallBind(NativeMapCtor.prototype.forEach),
            jsonStringifyIntrinsic: JSON.stringify,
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
    // Boot-captured URL brand getters for `node:fs` path classification
    // (SEC-L7): defining them here covers the eager factory, where the
    // lazy core factory's later copy was absent and referencing them
    // threw `ReferenceError`. Calling these on a non-URL throws, and
    // consulting them never reads the mutable `URL` constructor's
    // `Symbol.hasInstance` or any `Object.prototype` property.
    // SEC-R4-L2: `URL` is in TDZ here (`const { URL } = web.url` is
    // declared far below), so initializing from `URL.prototype` at
    // this point always failed and left both getters null. Declare
    // null here and populate them right after that declaration.
    let bootUrlHrefGet = null;
    let bootUrlProtocolGet = null;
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
            bootPromiseThen(bootPromiseResolve(), wrapped);
        }
    }

    // Real `process.nextTick` queue (NPROC-16): Node drains the tick queue
    // completely before promise reactions at every checkpoint. A plain
    // `queueMicrotask` alias cannot reorder a tick scheduled after a
    // `Promise.resolve().then(...)` call, so a checkpoint microtask is
    // enqueued before promise reactions (via the `then` wrapper below and
    // the `queueMicrotask` wrapper) and at tick-scheduling time; whichever
    // enqueues first places the drain ahead of later reactions.
    const nextTickQueue = [];
    let nextTickHead = 0;
    let nextTickCheckpointScheduled = false;
    function drainNextTickQueue() {
        // Lite host hook: the Rust job-budget accounting exempts ONLY a
        // strictly zero-work checkpoint job (no queued ticks, hence zero
        // user callbacks ran) from the guest job budget. A checkpoint that
        // executes any user `nextTick` callback is always charged, so an
        // infinite `process.nextTick` reschedule loop still hits the job
        // budget. Absent on V8.
        if (nextTickHead >= nextTickQueue.length && typeof host.nextTickCheckpointEmpty === "function") {
            host.nextTickCheckpointEmpty();
        }
        nextTickCheckpointScheduled = false;
        try {
            while (nextTickHead < nextTickQueue.length) {
                const task = nextTickQueue[nextTickHead];
                nextTickQueue[nextTickHead] = undefined;
                nextTickHead += 1;
                if (nextTickHead === nextTickQueue.length) {
                    nextTickQueue.length = 0;
                    nextTickHead = 0;
                }
                reflectApplyIntrinsic(task.fn, undefined, task.args);
            }
        } finally {
            // If a callback threw (and is handled by uncaughtException
            // reporting), remaining queued ticks must still drain.
            if (nextTickHead < nextTickQueue.length) {
                enqueueNextTickCheckpoint();
            }
        }
    }
    function enqueueNextTickCheckpoint() {
        if (nextTickCheckpointScheduled) return;
        nextTickCheckpointScheduled = true;
        if (bootQueueMicrotask !== null) {
            bootQueueMicrotask(drainNextTickQueue);
        } else {
            bootPromiseThen(bootPromiseResolve(), drainNextTickQueue);
        }
    }
    function scheduleNextTick(fn, args) {
        const wrapped = wrapAsyncCallback ? wrapAsyncCallback(fn) : fn;
        arrayPushIntrinsic(nextTickQueue, { fn: wrapped, args });
        enqueueNextTickCheckpoint();
    }
    {
        // Enqueue the tick checkpoint before any promise reaction queued
        // from now on, so ticks scheduled later in this turn still run
        // first. Internal code uses the captured `bootPromiseThen`, which
        // bypasses this wrapper and is unaffected.
        const origPromiseThen = bootProtos.promiseThen;
        function vaelPromiseThen(onFulfilled, onRejected) {
            enqueueNextTickCheckpoint();
            return reflectApplyIntrinsic(origPromiseThen, this, [onFulfilled, onRejected]);
        }
        try {
            objectDefineProperty(bootProtos.NativePromise.prototype, "then", {
                value: vaelPromiseThen,
                writable: true,
                configurable: true,
                enumerable: false,
            });
        } catch { /* immutable Promise.prototype: ticks keep FIFO order */ }
        const bootGlobal = bootProtos.globalObject;
        if (bootGlobal !== null && typeof bootGlobal.queueMicrotask === "function") {
            const plainQueueMicrotask = bootGlobal.queueMicrotask;
            try {
                objectDefineProperty(bootGlobal, "queueMicrotask", {
                    value: function queueMicrotask(callback) {
                        enqueueNextTickCheckpoint();
                        return plainQueueMicrotask(callback);
                    },
                    writable: true,
                    configurable: true,
                    enumerable: false,
                });
            } catch { /* immutable global: ticks keep FIFO order */ }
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
        if (bootProtos.mapHasIntrinsic(envOverrides, key)) {
            return bootProtos.mapGetIntrinsic(envOverrides, key);
        }
        if (reflectApplyIntrinsic(bootProtos.setHas, envDeleted, [key])) return undefined;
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
    // node:zlib accepts much larger inputs than the generic `toBytes` cap
    // (compression and crc32 have no Node input limit); 1 GiB is the
    // documented ceiling shared with the Rust zlib core.
    const MAX_ZLIB_INPUT_BYTES = 1024 * 1024 * 1024;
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

    function toZlibBytes(input, encoding) {
        let bytes;
        if (typeof input === "string") {
            bytes = encodeStringToBytes(input, normalizeEncoding(encoding, "utf8"));
        } else {
            const view = readViewSlice(input);
            if (view !== null) {
                bytes = view;
            } else if (isRealArrayBuffer(input)) {
                bytes = new makeUint8Array(input);
            } else if (sabByteLengthOf !== null && isSharedArrayBuffer(input)) {
                bytes = new makeUint8Array(input);
            } else {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "data must be a string, TypedArray, DataView, or ArrayBuffer",
                );
            }
        }
        if (taByteLengthOf(bytes) > MAX_ZLIB_INPUT_BYTES) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                "data exceeds maximum length of 1073741824 bytes",
            );
        }
        // Snapshot SharedArrayBuffer-backed views into a fresh buffer: the
        // host ops reject shared backing stores, and Node copies the bytes
        // at the boundary in any case.
        if (isSharedArrayBuffer(taBufferOf(bytes))) {
            const copy = new makeUint8Array(taByteLengthOf(bytes));
            typedArraySet(copy, bytes);
            return copy;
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

        dispose() {
            const stored = weakMapGet(keyObjectMaterial, this);
            if (stored) typedArrayFill(stored, 0);
            weakMapDelete(keyObjectMaterial, this);
            weakMapDelete(keyObjectMeta, this);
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
    const bootBufferIsEncoding = fnCallBind(BufferImpl.isEncoding);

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
    const { URL, URLSearchParams, URLPattern } = web.url;

    // SEC-R4-L2: now that `URL` is initialized, capture its brand
    // getters (see the TDZ note at their `null` declarations above).
    // `helpers.rs` later re-captures these after `url.js` runs.
    try {
        const desc = getOwnPropertyDescriptor(URL.prototype, "href");
        if (desc && typeof desc.get === "function") bootUrlHrefGet = fnCallBind(desc.get);
    } catch {}
    try {
        const desc = getOwnPropertyDescriptor(URL.prototype, "protocol");
        if (desc && typeof desc.get === "function") bootUrlProtocolGet = fnCallBind(desc.get);
    } catch {}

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
        URLPattern,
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
    // Platform-derived constants (NOS-02/NOS-03, merged with the 5A-1
    // NCONST-05/06/07 platform tables): values mirror Node
    // v26's per-platform tables (Linux/glibc, Darwin/BSD, Windows/MSVC+WSA).
    // Only `signals` is frozen, matching Node; the container and the other
    // groups are null-prototype and extensible (NOS-10).
    function makeOsConstantsTable(entries) {
        const table = objectCreate(null);
        const keys = objectKeys(entries);
        for (let i = 0; i < keys.length; i++) {
            defineDataProp(table, keys[i], entries[keys[i]]);
        }
        return table;
    }
    const osLinuxSignals = {
        SIGHUP: 1, SIGINT: 2, SIGQUIT: 3, SIGILL: 4, SIGTRAP: 5, SIGABRT: 6,
        SIGIOT: 6, SIGBUS: 7, SIGFPE: 8, SIGKILL: 9, SIGUSR1: 10, SIGSEGV: 11,
        SIGUSR2: 12, SIGPIPE: 13, SIGALRM: 14, SIGTERM: 15, SIGCHLD: 17,
        SIGSTKFLT: 16, SIGCONT: 18, SIGSTOP: 19, SIGTSTP: 20, SIGTTIN: 21,
        SIGTTOU: 22, SIGURG: 23, SIGXCPU: 24, SIGXFSZ: 25, SIGVTALRM: 26,
        SIGPROF: 27, SIGWINCH: 28, SIGIO: 29, SIGPOLL: 29, SIGPWR: 30, SIGSYS: 31,
    };
    const osLinuxErrno = {
        E2BIG: 7, EACCES: 13, EADDRINUSE: 98, EADDRNOTAVAIL: 99, EAFNOSUPPORT: 97,
        EAGAIN: 11, EALREADY: 114, EBADF: 9, EBADMSG: 74, EBUSY: 16, ECANCELED: 125,
        ECHILD: 10, ECONNABORTED: 103, ECONNREFUSED: 111, ECONNRESET: 104,
        EDEADLK: 35, EDESTADDRREQ: 89, EDOM: 33, EDQUOT: 122, EEXIST: 17, EFAULT: 14,
        EFBIG: 27, EHOSTUNREACH: 113, EIDRM: 43, EILSEQ: 84, EINPROGRESS: 115,
        EINTR: 4, EINVAL: 22, EIO: 5, EISCONN: 106, EISDIR: 21, ELOOP: 40, EMFILE: 24,
        EMLINK: 31, EMSGSIZE: 90, EMULTIHOP: 72, ENAMETOOLONG: 36, ENETDOWN: 100,
        ENETRESET: 102, ENETUNREACH: 101, ENFILE: 23, ENOBUFS: 105, ENODATA: 61,
        ENODEV: 19, ENOENT: 2, ENOEXEC: 8, ENOLCK: 37, ENOLINK: 67, ENOMEM: 12, ENXIO: 6,
        ENOMSG: 42, ENOPROTOOPT: 92, ENOSPC: 28, ENOSR: 63, ENOSTR: 60, ENOSYS: 38,
        ENOTCONN: 107, ENOTDIR: 20, ENOTEMPTY: 39, ENOTSOCK: 88, ENOTSUP: 95,
        ENOTTY: 25, EOPNOTSUPP: 95, EOVERFLOW: 75, EPERM: 1, EPIPE: 32, EPROTO: 71,
        EPROTONOSUPPORT: 93, EPROTOTYPE: 91, ERANGE: 34, EROFS: 30, ESPIPE: 29,
        ESRCH: 3, ESTALE: 116, ETIME: 62, ETIMEDOUT: 110, ETXTBSY: 26,
        EWOULDBLOCK: 11, EXDEV: 18,
    };
    const osBsdSignals = {
        SIGHUP: 1, SIGINT: 2, SIGQUIT: 3, SIGILL: 4, SIGTRAP: 5, SIGABRT: 6,
        SIGIOT: 6, SIGBUS: 10, SIGFPE: 8, SIGKILL: 9, SIGUSR1: 30, SIGSEGV: 11,
        SIGUSR2: 31, SIGPIPE: 13, SIGALRM: 14, SIGTERM: 15, SIGCHLD: 20,
        SIGCONT: 19, SIGSTOP: 17, SIGTSTP: 18, SIGTTIN: 21, SIGTTOU: 22,
        SIGURG: 16, SIGXCPU: 24, SIGXFSZ: 25, SIGVTALRM: 26, SIGPROF: 27,
        SIGWINCH: 28, SIGIO: 23, SIGPOLL: 23, SIGINFO: 29, SIGSYS: 12,
    };
    const osBsdErrno = {
        E2BIG: 7, EACCES: 13, EADDRINUSE: 48, EADDRNOTAVAIL: 49, EAFNOSUPPORT: 47,
        EAGAIN: 35, EALREADY: 37, EBADF: 9, EBADMSG: 94, EBUSY: 16, ECANCELED: 89,
        ECHILD: 10, ECONNABORTED: 53, ECONNREFUSED: 61, ECONNRESET: 54, EDEADLK: 11,
        EDESTADDRREQ: 39, EDOM: 33, EDQUOT: 69, EEXIST: 17, EFAULT: 14, EFBIG: 27,
        EHOSTUNREACH: 65, EIDRM: 90, EILSEQ: 92, EINPROGRESS: 36, EINTR: 4,
        EINVAL: 22, EIO: 5, EISCONN: 56, EISDIR: 21, ELOOP: 62, EMFILE: 24,
        EMLINK: 31, EMSGSIZE: 40, EMULTIHOP: 95, ENAMETOOLONG: 63, ENETDOWN: 50,
        ENETRESET: 52, ENETUNREACH: 51, ENFILE: 23, ENOBUFS: 55, ENODATA: 96,
        ENODEV: 19, ENOENT: 2, ENOEXEC: 8, ENOLCK: 77, ENOLINK: 97, ENOMEM: 12, ENXIO: 6,
        ENOMSG: 91, ENOPROTOOPT: 42, ENOSPC: 28, ENOSR: 98, ENOSTR: 99, ENOSYS: 78,
        ENOTCONN: 57, ENOTDIR: 20, ENOTEMPTY: 66, ENOTSOCK: 38, ENOTSUP: 45,
        ENOTTY: 25, EOPNOTSUPP: 102, EOVERFLOW: 84, EPERM: 1, EPIPE: 32, EPROTO: 100,
        EPROTONOSUPPORT: 43, EPROTOTYPE: 41, ERANGE: 34, EROFS: 30, ESPIPE: 29,
        ESRCH: 3, ESTALE: 70, ETIME: 101, ETIMEDOUT: 60, ETXTBSY: 26,
        EWOULDBLOCK: 35, EXDEV: 18,
    };
    const osWindowsSignals = {
        SIGINT: 2, SIGILL: 4, SIGFPE: 8, SIGSEGV: 11, SIGTERM: 15, SIGBREAK: 21,
        SIGABRT: 22,
    };
    const osWindowsErrno = {
        E2BIG: 7, EACCES: 13, EADDRINUSE: 100, EADDRNOTAVAIL: 101, EAFNOSUPPORT: 102,
        EAGAIN: 11, EALREADY: 103, EBADF: 9, EBADMSG: 104, EBUSY: 16, ECANCELED: 105,
        ECHILD: 10, ECONNABORTED: 106, ECONNREFUSED: 107, ECONNRESET: 108, EDEADLK: 36,
        EDESTADDRREQ: 109, EDOM: 33, EEXIST: 17, EFAULT: 14, EFBIG: 27, EHOSTUNREACH: 110,
        EIDRM: 111, EILSEQ: 42, EINPROGRESS: 112, EINTR: 4, EINVAL: 22, EIO: 5,
        EISCONN: 113, EISDIR: 21, ELOOP: 114, EMFILE: 24, EMLINK: 31, EMSGSIZE: 115,
        ENAMETOOLONG: 38, ENETDOWN: 116, ENETRESET: 117, ENETUNREACH: 118, ENFILE: 23,
        ENOBUFS: 119, ENODATA: 120, ENODEV: 19, ENOENT: 2, ENOEXEC: 8, ENOLCK: 39,
        ENOLINK: 121, ENOMEM: 12, ENOMSG: 122, ENOPROTOOPT: 123, ENOSPC: 28, ENOSR: 124,
        ENOSTR: 125, ENOSYS: 40, ENOTCONN: 126, ENOTDIR: 20, ENOTEMPTY: 41, ENOTSOCK: 128,
        ENOTSUP: 129, ENOTTY: 25, ENXIO: 6, EOPNOTSUPP: 130, EOVERFLOW: 132, EPERM: 1,
        EPIPE: 32, EPROTO: 134, EPROTONOSUPPORT: 135, EPROTOTYPE: 136, ERANGE: 34,
        EROFS: 30, ESPIPE: 29, ESRCH: 3, ETIME: 137, ETIMEDOUT: 138, ETXTBSY: 139,
        EWOULDBLOCK: 140, EXDEV: 18,
        WSAEINTR: 10004, WSAEBADF: 10009, WSAEACCES: 10013, WSAEFAULT: 10014,
        WSAEINVAL: 10022, WSAEMFILE: 10024, WSAEWOULDBLOCK: 10035,
        WSAEINPROGRESS: 10036, WSAEALREADY: 10037, WSAENOTSOCK: 10038,
        WSAEDESTADDRREQ: 10039, WSAEMSGSIZE: 10040, WSAEPROTOTYPE: 10041,
        WSAENOPROTOOPT: 10042, WSAEPROTONOSUPPORT: 10043, WSAESOCKTNOSUPPORT: 10044,
        WSAEOPNOTSUPP: 10045, WSAEPFNOSUPPORT: 10046, WSAEAFNOSUPPORT: 10047,
        WSAEADDRINUSE: 10048, WSAEADDRNOTAVAIL: 10049, WSAENETDOWN: 10050,
        WSAENETUNREACH: 10051, WSAENETRESET: 10052, WSAECONNABORTED: 10053,
        WSAECONNRESET: 10054, WSAENOBUFS: 10055, WSAEISCONN: 10056,
        WSAENOTCONN: 10057, WSAESHUTDOWN: 10058, WSAETOOMANYREFS: 10059,
        WSAETIMEDOUT: 10060, WSAECONNREFUSED: 10061, WSAELOOP: 10062,
        WSAENAMETOOLONG: 10063, WSAEHOSTDOWN: 10064, WSAEHOSTUNREACH: 10065,
        WSAENOTEMPTY: 10066, WSAEPROCLIM: 10067, WSAEUSERS: 10068, WSAEDQUOT: 10069,
        WSAESTALE: 10070, WSAEREMOTE: 10071, WSASYSNOTREADY: 10091,
        WSAVERNOTSUPPORTED: 10092, WSANOTINITIALISED: 10093, WSAEDISCON: 10101,
        WSAENOMORE: 10102, WSAECANCELLED: 10103, WSAEINVALIDPROCTABLE: 10104,
        WSAEINVALIDPROVIDER: 10105, WSAEPROVIDERFAILEDINIT: 10106,
        WSASERVICE_NOT_FOUND: 10108, WSATYPE_NOT_FOUND: 10109, WSA_E_NO_MORE: 10110,
        WSA_E_CANCELLED: 10111, WSAEREFUSED: 10112,
    };
    const osIsWindows = osMeta.platform === "win32";
    const osIsBsd = osMeta.platform === "darwin" || osMeta.platform === "freebsd"
        || osMeta.platform === "openbsd" || osMeta.platform === "netbsd";
    const osConstants = objectCreate(null);
    defineDataProp(osConstants, "UV_UDP_REUSEADDR", 4);
    defineDataProp(osConstants, "dlopen", makeOsConstantsTable(osIsWindows
        ? {}
        : osIsBsd
          ? { RTLD_LAZY: 1, RTLD_NOW: 2, RTLD_GLOBAL: 8, RTLD_LOCAL: 4 }
          : { RTLD_LAZY: 1, RTLD_NOW: 2, RTLD_GLOBAL: 256, RTLD_LOCAL: 0, RTLD_DEEPBIND: 8 }));
    defineDataProp(osConstants, "errno", makeOsConstantsTable(osIsWindows
        ? osWindowsErrno
        : osIsBsd ? osBsdErrno : osLinuxErrno));
    // Private frozen boot-time signal table (Sec M1-residual): the same
    // frozen null-prototype table is exposed as `os.constants.signals`,
    // but internal consumers (child_process kill validation) read ONLY
    // this private binding, never the mutable container property, so a
    // guest replacing `os.constants.signals` cannot widen the allowlist.
    const osSignals = objectFreeze(makeOsConstantsTable(osIsWindows
        ? osWindowsSignals
        : osIsBsd ? osBsdSignals : osLinuxSignals));
    defineDataProp(osConstants, "signals", osSignals);
    defineDataProp(osConstants, "priority", makeOsConstantsTable({
        PRIORITY_LOW: 19,
        PRIORITY_BELOW_NORMAL: 10,
        PRIORITY_NORMAL: 0,
        PRIORITY_ABOVE_NORMAL: -7,
        PRIORITY_HIGH: -14,
        PRIORITY_HIGHEST: -20,
    }));

    function unsupportedOs(name) {
        throw makeNodeError(makeError, "ERR_UNSUPPORTED", `os.${name} is not supported on this platform`);
    }

    function readOsUserInfo(options) {
        // Node treats non-object options as defaults (NOS-11).
        let encoding = "utf8";
        if (options !== null && typeof options === "object") {
            const requested = ownOpt(options, "encoding");
            if (requested !== undefined) encoding = requested;
        }
        if (encoding !== "buffer") {
            if (typeof encoding !== "string" || !bootBufferIsEncoding(undefined, encoding)) {
                throw makeNodeError(makeTypeError, "ERR_UNKNOWN_ENCODING", `Unknown encoding: ${stringCoerce(encoding)}`);
            }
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
        const uid = numberCoerce(info.uid);
        const gid = numberCoerce(info.gid);
        if (encoding === "buffer") {
            return {
                uid,
                gid,
                username: bootBufferFrom(username, "utf8"),
                homedir: bootBufferFrom(homedirValue, "utf8"),
                shell: shell === null ? null : bootBufferFrom(shell, "utf8"),
            };
        }
        if (encoding !== "utf8" && encoding !== "utf-8") {
            const decodeField = (value) => bootBufferToString(bootBufferFrom(value, "utf8"), encoding);
            return {
                uid,
                gid,
                username: decodeField(username),
                homedir: decodeField(homedirValue),
                shell: shell === null ? null : decodeField(shell),
            };
        }
        return {
            uid,
            gid,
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
        // Plain object in host enumeration order (NOS-15); rows arrive as
        // flat [name, address, netmask, family, mac, internal, cidr, scopeId]
        // tuples grouped by interface name (NOS-19).
        const out = {};
        for (let i = 0; i < rows.length; i++) {
            const row = rows[i];
            if (!arrayIsArray(row) || row.length < 7) continue;
            const name = row[0];
            if (typeof name !== "string") continue;
            if (!hasOwn(out, name)) defineDataProp(out, name, []);
            const entry = {
                address: row[1],
                netmask: row[2],
                family: row[3],
                mac: row[4],
                internal: !!row[5],
                cidr: row[6] === undefined ? null : row[6],
            };
            if (row[7] !== undefined && row[7] !== null) {
                entry.scopeid = row[7];
            }
            arrayPushIntrinsic(out[name], entry);
        }
        return out;
    }

    function validateOsPriorityPid(pid) {
        if (typeof pid !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "pid" argument must be of type number.${formatArgTypeReceived(pid)}`);
        }
        if (!numberIsInteger(pid) || pid < -2147483648 || pid > 2147483647) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "pid" is out of range. It must be >= -2147483648 && <= 2147483647. Received ${pid}`);
        }
        return pid;
    }

    function validateOsPriorityValue(priority) {
        if (typeof priority !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "priority" argument must be of type number.${formatArgTypeReceived(priority)}`);
        }
        if (!numberIsInteger(priority) || priority < -20 || priority > 19) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "priority" is out of range. It must be >= -20 && <= 19. Received ${priority}`);
        }
        return priority;
    }

    function translateOsPriorityError(err, fnName) {
        const code = err && ownOpt(err, "code");
        if (code === "ESRCH" || code === "EPERM" || code === "EINVAL" || code === "EACCES") {
            const desc = code === "ESRCH"
                ? "no such process"
                : code === "EINVAL" ? "invalid argument" : "operation not permitted";
            throw makeNodeError(makeError, "ERR_SYSTEM_ERROR", `A system error occurred: uv_os_${fnName} returned ${code} (${desc})`);
        }
        throw err;
    }

    function osGetPriority(pid) {
        const target = pid === undefined ? 0 : validateOsPriorityPid(pid);
        try {
            return host.osGetPriority(target);
        } catch (err) {
            translateOsPriorityError(err, "getpriority");
        }
    }

    function osSetPriority(pidOrPriority, maybePriority) {
        let pid = 0;
        let priority;
        if (maybePriority === undefined) {
            priority = validateOsPriorityValue(pidOrPriority);
        } else {
            pid = validateOsPriorityPid(pidOrPriority);
            priority = validateOsPriorityValue(maybePriority);
        }
        try {
            host.osSetPriority(pid, priority);
        } catch (err) {
            translateOsPriorityError(err, "setpriority");
        }
    }

    function osCpus() {
        if (typeof host.osCpus !== "function") {
            return bootArrayFrom({ length: osMeta.cpusCount }, () => ({
                model: "unknown",
                speed: 0,
                times: { user: 0, nice: 0, sys: 0, idle: 0, irq: 0 },
            }));
        }
        const rows = host.osCpus();
        if (!arrayIsArray(rows)) return [];
        const out = [];
        for (let i = 0; i < rows.length; i++) {
            const row = rows[i];
            if (arrayIsArray(row)) {
                // Flat [model, speed, user, nice, sys, idle, irq] rows.
                arrayPushIntrinsic(out, {
                    model: row[0],
                    speed: row[1],
                    times: { user: row[2], nice: row[3], sys: row[4], idle: row[5], irq: row[6] },
                });
            } else if (row && typeof row === "object") {
                arrayPushIntrinsic(out, row);
            }
        }
        return out;
    }

    const osMod = {
        platform: () => osMeta.platform,
        arch: () => osMeta.arch,
        EOL: osMeta.EOL,
        homedir: () => host.osHomedir(),
        tmpdir: () => host.osTmpdir(),
        hostname: () => host.osHostname(),
        cpus: osCpus,
        endianness: () => osMeta.endianness,
        type: () => osMeta.type,
        machine: () => osMeta.machine,
        availableParallelism: () => host.osAvailableParallelism(),
        release: () => host.osRelease(),
        devNull: host.osDevNull(),
        constants: osConstants,
        userInfo: readOsUserInfo,
        networkInterfaces: readNetworkInterfaces,
        totalmem: () => host.osTotalmem(),
        freemem: () => host.osFreemem(),
        uptime: () => host.osUptime(),
        loadavg: () => host.osLoadavg(),
        version: () => host.osVersion(),
        getPriority: osGetPriority,
        setPriority: osSetPriority,
    };
    // Node's default export is the mutable CommonJS exports object with a
    // non-writable but configurable EOL (NOS-10). The ESM namespace stays
    // immutable by module semantics.
    objectDefineProperty(osMod, "EOL", {
        value: osMeta.EOL,
        writable: false,
        enumerable: true,
        configurable: true,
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
    const HASH_BRAND = Symbol("vaelHash");
    const cryptoHandleRegistry = NativeFinalizationRegistry
        ? new NativeFinalizationRegistry((held) => {
            try {
                if (held.kind === "hash") {
                    if (typeof host.cryptoHashClose === "function") host.cryptoHashClose(held.handle);
                } else if (typeof host.cryptoCipherClose === "function") {
                    host.cryptoCipherClose(held.handle);
                }
            } catch {
                // The handle may already be released by digest/final.
            }
        })
        : null;
    function registerCryptoHandle(target, kind, handle) {
        if (cryptoHandleRegistry !== null) {
            finalizationRegister(cryptoHandleRegistry, target, { kind, handle }, target);
        }
    }
    function unregisterCryptoHandle(target) {
        if (cryptoHandleRegistry !== null) {
            finalizationUnregister(cryptoHandleRegistry, target);
        }
    }

    // Minimal Duplex shim over the incremental crypto ops: Node's Hash,
    // Cipheriv, Sign and Verify are `stream.Transform` subclasses, but the
    // stream classes are defined later in this bundle, so these classes
    // expose the write/end/read/pipe/on surface directly over update/final.
    function concatCryptoBytes(chunks) {
        let total = 0;
        for (let i = 0; i < chunks.length; i++) total += TA_LEN(chunks[i]);
        const out = new makeUint8Array(total);
        let offset = 0;
        for (let i = 0; i < chunks.length; i++) {
            typedArraySet(out, chunks[i], offset);
            offset += TA_LEN(chunks[i]);
        }
        return out;
    }
    function TA_LEN(view) { return taByteLengthOf(view); }

    function initCryptoStreamShim(self) {
        self._streamOutput = null;
        self._streamEnded = false;
        self._streamHandlers = objectCreate(null);
        self._pipeDest = null;
        self._destroyed = false;
    }
    function cryptoStreamFail(self, callback, err) {
        if (typeof callback === "function") {
            scheduleMicrotask(() => callback(err));
        } else if (self._streamHandlers.error) {
            const handler = self._streamHandlers.error;
            scheduleMicrotask(() => handler(err));
        } else {
            throw err;
        }
    }
    function cryptoStreamWrite(self, chunk, encoding, callback) {
        let cb = callback;
        let enc = encoding;
        if (typeof enc === "function") {
            cb = enc;
            enc = undefined;
        }
        if (cb !== undefined && typeof cb !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
        }
        if (self._destroyed || self._streamEnded) {
            cryptoStreamFail(self, cb, makeNodeError(makeError, "ERR_STREAM_DESTROYED", "stream is destroyed"));
            return false;
        }
        try {
            const result = self.update(chunk, enc);
            // Cipher updates return their output bytes (Hash/Sign return
            // `this`); deliver them like a Transform's readable side.
            if (result && result !== self && typeof result.length === "number" && result.length > 0) {
                if (self._streamHandlers.data) {
                    self._streamHandlers.data(result);
                } else if (self._pipeDest) {
                    self._pipeDest.write(result);
                } else {
                    self._streamOutput = self._streamOutput
                        ? concatCryptoBytes([self._streamOutput, result])
                        : result;
                }
            }
        } catch (err) {
            cryptoStreamFail(self, cb, err);
            return false;
        }
        if (typeof cb === "function") scheduleMicrotask(() => cb(null));
        return true;
    }
    function cryptoStreamEnd(self, chunk, encoding, callback, finalizeFn) {
        let cb = callback;
        let enc = encoding;
        let data = chunk;
        if (typeof data === "function") {
            cb = data;
            data = null;
        } else if (typeof enc === "function") {
            cb = enc;
            enc = undefined;
        }
        if (cb !== undefined && typeof cb !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
        }
        if (self._streamEnded) {
            if (typeof cb === "function") {
                scheduleMicrotask(() => cb(makeNodeError(makeError, "ERR_STREAM_DESTROYED", "stream is destroyed")));
            }
            return self;
        }
        try {
            if (data !== null && data !== undefined) self.update(data, enc);
            self._streamEnded = true;
            let out = finalizeFn();
            if (out !== null && out !== undefined && self._streamOutput) {
                out = concatCryptoBytes([self._streamOutput, out]);
            }
            self._streamOutput = out;
            if (out !== null && out !== undefined) {
                if (self._streamHandlers.data) {
                    const dataHandler = self._streamHandlers.data;
                    self._streamOutput = null;
                    dataHandler(out);
                }
                if (self._pipeDest) {
                    const dest = self._pipeDest;
                    self._streamOutput = null;
                    dest.write(out);
                    if (typeof dest.end === "function") dest.end();
                }
            }
            if (self._streamHandlers.finish) self._streamHandlers.finish();
            if (self._streamHandlers.end) self._streamHandlers.end();
        } catch (err) {
            cryptoStreamFail(self, cb, err);
            return self;
        }
        if (typeof cb === "function") scheduleMicrotask(() => cb());
        return self;
    }
    function cryptoStreamRead(self) {
        const out = self._streamOutput;
        self._streamOutput = null;
        return out === undefined ? null : out;
    }
    function cryptoStreamPipe(self, dest) {
        self._pipeDest = dest;
        if (self._streamOutput !== null && self._streamOutput !== undefined) {
            const out = self._streamOutput;
            self._streamOutput = null;
            dest.write(out);
            if (typeof dest.end === "function") dest.end();
        }
        return dest;
    }
    function cryptoStreamOn(self, event, callback) {
        if (typeof callback !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
        }
        self._streamHandlers[event] = callback;
        return self;
    }

    class Hash {
        constructor(algorithmOrBrand, handle) {
            if (algorithmOrBrand === HASH_BRAND) {
                this._handle = handle;
            } else {
                this._handle = host.cryptoHashCreate(assertString(algorithmOrBrand, "algorithm"));
            }
            this._digested = false;
            initCryptoStreamShim(this);
            registerCryptoHandle(this, "hash", this._handle);
        }
        update(data, inputEncoding) {
            if (this._digested) {
                throw new makeError("Digest already called");
            }
            if (this._destroyed) {
                throw makeNodeError(makeError, "ERR_STREAM_DESTROYED", "stream is destroyed");
            }
            const bytes = toBytes(data, inputEncoding);
            host.cryptoHashUpdate(this._handle, bytes);
            if (typeof data === "string") typedArrayFill(bytes, 0);
            return this;
        }
        digest(encoding) {
            if (this._digested) {
                throw new makeError("Digest already called");
            }
            const normalized = encoding === undefined || encoding === null || encoding === "buffer"
                ? null
                : normalizeEncoding(encoding);
            this._digested = true;
            let bytes;
            try {
                bytes = host.cryptoHashDigest(this._handle);
            } finally {
                unregisterCryptoHandle(this);
            }
            if (normalized === null) {
                return toBuffer(bytes);
            }
            return host.bufferEncode(bytes, normalized);
        }
        copy() {
            if (this._digested || this._destroyed) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "Digest already called");
            }
            return new Hash(HASH_BRAND, host.cryptoHashClone(this._handle));
        }
        write(chunk, encoding, callback) {
            return cryptoStreamWrite(this, chunk, encoding, callback);
        }
        end(chunk, encoding, callback) {
            return cryptoStreamEnd(this, chunk, encoding, callback, () => this.digest());
        }
        read() {
            return cryptoStreamRead(this);
        }
        pipe(dest) {
            return cryptoStreamPipe(this, dest);
        }
        on(event, callback) {
            return cryptoStreamOn(this, event, callback);
        }
        destroy(err, callback) {
            if (!this._destroyed) {
                this._destroyed = true;
                unregisterCryptoHandle(this);
                if (!this._digested && typeof host.cryptoHashClose === "function") {
                    try { host.cryptoHashClose(this._handle); } catch {}
                }
            }
            if (typeof callback === "function") scheduleMicrotask(() => callback(err || null));
            return this;
        }
        close() {
            return this.destroy();
        }
    }

    function hmacKeyMaterial(key) {
        if (key instanceof KeyObject) {
            if (key.type !== "secret") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "createHmac key must be a secret KeyObject");
            }
            return keyMaterialBytes(key);
        }
        const slot = webCrypto?.getCryptoKeySlot?.(key);
        if (slot) {
            const tempKey = KeyObject.from(key);
            try {
                return copyKeyBytes(keyMaterialBytes(tempKey));
            } finally {
                tempKey.dispose();
            }
        }
        return toBytes(key, "utf8");
    }

    class Hmac extends Hash {
        constructor(algorithmOrBrand, keyOrHandle) {
            if (algorithmOrBrand === HASH_BRAND) {
                super(algorithmOrBrand, keyOrHandle);
                return;
            }
            const material = hmacKeyMaterial(keyOrHandle);
            // `hmacKeyMaterial` returns the stored bytes themselves for a
            // KeyObject (never wipe those), a fresh copy for a CryptoKey
            // or a string conversion (always wipe our copy).
            const wipeMaterial = typeof keyOrHandle === "string"
                || (!(keyOrHandle instanceof KeyObject) && !!webCrypto?.getCryptoKeySlot?.(keyOrHandle));
            try {
                super(HASH_BRAND, host.cryptoHmacCreate(assertString(algorithmOrBrand, "algorithm"), material));
            } finally {
                if (wipeMaterial) typedArrayFill(material, 0);
            }
        }
    }

    function cipherModeOf(algorithm) {
        const lower = stringToLowerCase(algorithm);
        if (lower === "chacha20-poly1305") return "chacha20-poly1305";
        const dash = stringLastIndexOf(lower, "-");
        return dash >= 0 ? stringSlice(lower, dash + 1) : lower;
    }

    function validateCcmPlaintextLength(value, ivLength) {
        if (!numberIsInteger(value) || value < 0) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", `The property 'options.plaintextLength' is invalid. Received ${formatArgTypeReceived(value)}`);
        }
        if (ivLength >= 7 && ivLength <= 13) {
            const ell = 15 - ivLength;
            if (ell < 8 && value >= 2 ** (8 * ell)) {
                throw makeNodeError(makeRangeError, "ERR_CRYPTO_INVALID_MESSAGELEN", "Invalid message length");
            }
        }
        return value;
    }

    class CipherBase {
        constructor(isEncrypt, algorithm, key, iv, options) {
            const alg = assertString(algorithm, "algorithm");
            const mode = cipherModeOf(alg);
            let authTagLength = 16;
            let authTagLengthRequested = false;
            let encoding = "utf8";
            let plaintextLength;
            if (options !== undefined && options !== null) {
                if (typeof options !== "object") {
                    throw new makeTypeError("options must be an object");
                }
                const requestedTagLength = ownOpt(options, "authTagLength");
                if (requestedTagLength !== undefined) {
                    authTagLengthRequested = true;
                    // Per-mode tag policy: GCM {4, 8, 12..16} (SP 800-38D),
                    // CCM even lengths {4, 6, .., 16}, ChaCha20-Poly1305
                    // exactly 16 (RFC 8439 section 2.8).
                    const tagValid = mode === "gcm"
                        ? requestedTagLength === 4 || requestedTagLength === 8
                            || (requestedTagLength >= 12 && requestedTagLength <= 16)
                        : mode === "ccm"
                            ? requestedTagLength >= 4 && requestedTagLength <= 16 && requestedTagLength % 2 === 0
                            : mode === "chacha20-poly1305"
                                ? requestedTagLength === 16
                                : requestedTagLength >= 4 && requestedTagLength <= 16;
                    if (!numberIsInteger(requestedTagLength) || !tagValid) {
                        throw makeNodeError(makeTypeError, "ERR_CRYPTO_INVALID_AUTH_TAG", "Invalid authentication tag length");
                    }
                    authTagLength = requestedTagLength;
                }
                const requestedEncoding = ownOpt(options, "encoding");
                if (requestedEncoding !== undefined && requestedEncoding !== null) {
                    encoding = normalizeEncoding(requestedEncoding);
                }
                plaintextLength = ownOpt(options, "plaintextLength");
            }
            if (mode === "ccm" && !authTagLengthRequested) {
                throw makeNodeError(makeTypeError, "ERR_CRYPTO_INVALID_AUTH_TAG", `authTagLength required for ${stringToLowerCase(alg)}`);
            }
            this._isEncrypt = isEncrypt;
            this._algorithm = alg;
            this._authTagLength = authTagLength;
            this._ccmPlaintextLength = plaintextLength;
            this._finalized = false;
            this._authTag = null;
            this._inputLength = 0;
            let keyObject = key;
            let tempKeyObject = null;
            if (!(keyObject instanceof KeyObject) && webCrypto?.getCryptoKeySlot?.(keyObject)) {
                tempKeyObject = KeyObject.from(keyObject);
                keyObject = tempKeyObject;
            }
            const keyBytes = keyObject instanceof KeyObject
                ? keyMaterialBytes(keyObject)
                : toBytes(keyObject, encoding);
            const ivBytes = iv === null || iv === undefined
                ? new makeUint8Array(0)
                : iv instanceof KeyObject
                    ? keyMaterialBytes(iv)
                    : toBytes(iv, encoding);
            this._ccmIvLength = taByteLengthOf(ivBytes);
            if (mode === "ccm" && plaintextLength !== undefined) {
                validateCcmPlaintextLength(plaintextLength, this._ccmIvLength);
            }
            try {
                this._handle = host.cryptoCipherCreate(isEncrypt, alg, keyBytes, ivBytes, true, authTagLength);
                if (mode === "ccm" && plaintextLength !== undefined) {
                    try {
                        host.cryptoCipherSetPlaintextLength(this._handle, plaintextLength);
                    } catch (err) {
                        try { host.cryptoCipherClose(this._handle); } catch {}
                        throw err;
                    }
                }
            } finally {
                if (typeof key === "string") typedArrayFill(keyBytes, 0);
                if (typeof iv === "string") typedArrayFill(ivBytes, 0);
                if (tempKeyObject !== null) tempKeyObject.dispose();
            }
            initCryptoStreamShim(this);
            registerCryptoHandle(this, "cipher", this._handle);
        }
        update(data, inputEncoding, outputEncoding) {
            if (this._finalized) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "Cipher already finalized");
            }
            if (this._destroyed) {
                throw makeNodeError(makeError, "ERR_STREAM_DESTROYED", "stream is destroyed");
            }
            // Validate the output encoding before consuming any input, so a
            // failed call never advances cipher state.
            const outEncoding = outputEncoding !== undefined && outputEncoding !== null && outputEncoding !== "buffer"
                ? normalizeEncoding(outputEncoding)
                : null;
            const inputBytes = toBytes(data, inputEncoding);
            this._inputLength += taByteLengthOf(inputBytes);
            let out;
            try {
                out = host.cryptoCipherUpdate(this._handle, inputBytes);
            } finally {
                if (typeof data === "string") typedArrayFill(inputBytes, 0);
            }
            const bytes = out ? out : new makeUint8Array(0);
            if (outEncoding !== null) {
                return host.bufferEncode(bytes, outEncoding);
            }
            return toBuffer(bytes);
        }
        final(outputEncoding) {
            if (this._finalized) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "Cipher already finalized");
            }
            const outEncoding = outputEncoding !== undefined && outputEncoding !== null && outputEncoding !== "buffer"
                ? normalizeEncoding(outputEncoding)
                : null;
            if (cipherModeOf(this._algorithm) === "ccm"
                && this._ccmPlaintextLength !== undefined
                && this._ccmPlaintextLength !== this._inputLength) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "Invalid plaintextLength for CCM");
            }
            let res;
            try {
                res = host.cryptoCipherFinal(this._handle);
            } finally {
                this._finalized = true;
                unregisterCryptoHandle(this);
            }
            const bytes = res && ownOpt(res, "data") !== undefined ? ownOpt(res, "data") : res;
            const resAuthTag = res ? ownOpt(res, "authTag") : undefined;
            this._authTag = resAuthTag ? resAuthTag : null;
            if (outEncoding !== null) {
                return host.bufferEncode(bytes, outEncoding);
            }
            return toBuffer(bytes);
        }
        setAutoPadding(autoPadding = true) {
            const mode = cipherModeOf(this._algorithm);
            if (mode === "cbc" || mode === "ecb") {
                host.cryptoCipherSetPadding(this._handle, !!autoPadding);
            }
            return this;
        }
        setAAD(buffer, options) {
            let encoding = "utf8";
            let requestedPlaintextLength;
            if (options !== undefined && options !== null) {
                if (typeof options !== "object") {
                    throw new makeTypeError("options must be an object");
                }
                const requestedEncoding = ownOpt(options, "encoding");
                if (requestedEncoding !== undefined && requestedEncoding !== null) {
                    encoding = normalizeEncoding(requestedEncoding);
                }
                requestedPlaintextLength = ownOpt(options, "plaintextLength");
            }
            const isCcm = cipherModeOf(this._algorithm) === "ccm";
            // Stage the new length first; `this._ccmPlaintextLength` is
            // only updated after both host calls succeed, so a failed
            // setAAD never leaves JS state claiming a length the host
            // never accepted.
            let pendingPlaintextLength = this._ccmPlaintextLength;
            if (isCcm) {
                if (requestedPlaintextLength === undefined || requestedPlaintextLength === null) {
                    throw makeNodeError(makeTypeError, "ERR_MISSING_ARGS", "options.plaintextLength required for CCM mode with AAD");
                }
                pendingPlaintextLength = validateCcmPlaintextLength(requestedPlaintextLength, this._ccmIvLength);
            } else if (requestedPlaintextLength !== undefined) {
                pendingPlaintextLength = requestedPlaintextLength;
            }
            const bytes = toBytes(buffer, encoding);
            try {
                if (isCcm) host.cryptoCipherSetPlaintextLength(this._handle, pendingPlaintextLength);
                host.cryptoCipherSetAad(this._handle, bytes);
                this._ccmPlaintextLength = pendingPlaintextLength;
            } finally {
                if (typeof buffer === "string") typedArrayFill(bytes, 0);
            }
            return this;
        }
        write(chunk, encoding, callback) {
            const result = cryptoStreamWrite(this, chunk, encoding, callback);
            return result;
        }
        end(chunk, encoding, callback) {
            return cryptoStreamEnd(this, chunk, encoding, callback, () => this.final());
        }
        read() {
            return cryptoStreamRead(this);
        }
        pipe(dest) {
            return cryptoStreamPipe(this, dest);
        }
        on(event, callback) {
            return cryptoStreamOn(this, event, callback);
        }
        destroy(err, callback) {
            if (!this._destroyed) {
                this._destroyed = true;
                unregisterCryptoHandle(this);
                if (!this._finalized && typeof host.cryptoCipherClose === "function") {
                    try { host.cryptoCipherClose(this._handle); } catch {}
                }
            }
            if (typeof callback === "function") scheduleMicrotask(() => callback(err || null));
            return this;
        }
        close() {
            return this.destroy();
        }
    }

    class Cipheriv extends CipherBase {
        constructor(algorithm, key, iv, options) {
            super(true, algorithm, key, iv, options);
        }
        getAuthTag() {
            if (!this._finalized || this._authTag === null) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "Unable to get auth tag");
            }
            return toBuffer(uint8ViewSlice(this._authTag, 0, taByteLengthOf(this._authTag)));
        }
    }

    class Decipheriv extends CipherBase {
        constructor(algorithm, key, iv, options) {
            super(false, algorithm, key, iv, options);
        }
        setAuthTag(buffer) {
            const bytes = toBytes(buffer, "utf8");
            try {
                host.cryptoCipherSetTag(this._handle, bytes);
            } finally {
                if (typeof buffer === "string") typedArrayFill(bytes, 0);
            }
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
        // Exact power-of-two test without 32-bit truncation: halve until
        // odd; logN<31 is Node's bound (2^31 would overflow scrypt's N).
        let logN = 0;
        let nProbe = nVal;
        let pow2 = numberIsInteger(nVal) && nVal > 1;
        if (pow2) {
            while (nProbe % 2 === 0) {
                nProbe /= 2;
                logN += 1;
            }
            pow2 = nProbe === 1 && logN < 31;
        }
        if (!pow2) {
            throw makeNodeError(makeRangeError, "ERR_CRYPTO_INVALID_SCRYPT_PARAMS", "N must be a power of 2 greater than 1");
        }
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
        if (typeof min !== "number" || !bootNumberIsSafeInteger(min)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "min must be a safe integer");
        }
        if (typeof max !== "number" || !bootNumberIsSafeInteger(max)) {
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

    const cryptoConstants = objectFreeze({
        OPENSSL_VERSION_NUMBER: 810549392,
        SSL_OP_ALL: 2147485776,
        SSL_OP_ALLOW_NO_DHE_KEX: 1024,
        SSL_OP_ALLOW_UNSAFE_LEGACY_RENEGOTIATION: 262144,
        SSL_OP_CIPHER_SERVER_PREFERENCE: 4194304,
        SSL_OP_CISCO_ANYCONNECT: 32768,
        SSL_OP_COOKIE_EXCHANGE: 8192,
        SSL_OP_CRYPTOPRO_TLSEXT_BUG: 2147483648,
        SSL_OP_DONT_INSERT_EMPTY_FRAGMENTS: 2048,
        SSL_OP_LEGACY_SERVER_CONNECT: 4,
        SSL_OP_NO_COMPRESSION: 131072,
        SSL_OP_NO_ENCRYPT_THEN_MAC: 524288,
        SSL_OP_NO_QUERY_MTU: 4096,
        SSL_OP_NO_RENEGOTIATION: 1073741824,
        SSL_OP_NO_SESSION_RESUMPTION_ON_RENEGOTIATION: 65536,
        SSL_OP_NO_SSLv2: 0,
        SSL_OP_NO_SSLv3: 33554432,
        SSL_OP_NO_TICKET: 16384,
        SSL_OP_NO_TLSv1: 67108864,
        SSL_OP_NO_TLSv1_1: 268435456,
        SSL_OP_NO_TLSv1_2: 134217728,
        SSL_OP_NO_TLSv1_3: 536870912,
        SSL_OP_PRIORITIZE_CHACHA: 2097152,
        SSL_OP_TLS_ROLLBACK_BUG: 8388608,
        RSA_PKCS1_PADDING: 1,
        RSA_SSLV23_PADDING: 2,
        RSA_NO_PADDING: 3,
        RSA_PKCS1_OAEP_PADDING: 4,
        RSA_X931_PADDING: 5,
        RSA_PKCS1_PSS_PADDING: 6,
        RSA_PSS_SALTLEN_DIGEST: -1,
        RSA_PSS_SALTLEN_MAX_SIGN: -2,
        RSA_PSS_SALTLEN_AUTO: -2,
        POINT_CONVERSION_COMPRESSED: 2,
        POINT_CONVERSION_UNCOMPRESSED: 4,
        POINT_CONVERSION_HYBRID: 6,
        ENGINE_METHOD_RSA: 1,
        ENGINE_METHOD_DSA: 2,
        ENGINE_METHOD_DH: 4,
        ENGINE_METHOD_RAND: 8,
        ENGINE_METHOD_EC: 2048,
        ENGINE_METHOD_CIPHERS: 64,
        ENGINE_METHOD_DIGESTS: 128,
        ENGINE_METHOD_PKEY_METHS: 512,
        ENGINE_METHOD_PKEY_ASN1_METHS: 1024,
        ENGINE_METHOD_ALL: 65535,
        ENGINE_METHOD_NONE: 0,
        DH_CHECK_P_NOT_SAFE_PRIME: 2,
        DH_CHECK_P_NOT_PRIME: 1,
        DH_UNABLE_TO_CHECK_GENERATOR: 4,
        DH_NOT_SUITABLE_GENERATOR: 8,
        TLS1_VERSION: 769,
        TLS1_1_VERSION: 770,
        TLS1_2_VERSION: 771,
        TLS1_3_VERSION: 772,
        defaultCoreCipherList: "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384:DHE-RSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-SHA256:DHE-RSA-AES128-SHA256:ECDHE-RSA-AES256-SHA384:DHE-RSA-AES256-SHA384:ECDHE-RSA-AES256-SHA256:DHE-RSA-AES256-SHA256:HIGH:!aNULL:!eNULL:!EXPORT:!DES:!RC4:!MD5:!PSK:!SRP:!CAMELLIA",
        defaultCipherList: "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384:DHE-RSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-SHA256:DHE-RSA-AES128-SHA256:ECDHE-RSA-AES256-SHA384:DHE-RSA-AES256-SHA384:ECDHE-RSA-AES256-SHA256:DHE-RSA-AES256-SHA256:HIGH:!aNULL:!eNULL:!EXPORT:!DES:!RC4:!MD5:!PSK:!SRP:!CAMELLIA",
    });

    const SUPPORTED_HASHES = objectFreeze(["sha256", "sha384", "sha512"]);

    function randomBytesFn(size, callback) {
        if (!numberIsInteger(size) || size < 0) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "The value of \"size\" is out of range");
        }
        if (callback !== undefined && typeof callback !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
        }
        const buf = toBuffer(host.cryptoRandomBytes(size));
        if (typeof callback === "function") {
            scheduleMicrotask(() => callback(null, buf));
            return undefined;
        }
        return buf;
    }

    function randomUUIDFn(options) {
        if (options !== undefined && options !== null && typeof options !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
        }
        return host.cryptoRandomUUID();
    }

    function randomUUIDv7Fn() {
        const bytes = host.cryptoRandomBytes(16);
        const time = dateNow();
        bytes[0] = mathFloor(time / 281474976710656) & 0xff;
        bytes[1] = mathFloor(time / 1099511627776) & 0xff;
        bytes[2] = mathFloor(time / 4294967296) & 0xff;
        bytes[3] = mathFloor(time / 16777216) & 0xff;
        bytes[4] = mathFloor(time / 65536) & 0xff;
        bytes[5] = mathFloor(time / 256) & 0xff;
        bytes[6] = (bytes[6] & 0x0f) | 0x70;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        const hex = host.bufferEncode(bytes, "hex");
        return stringSlice(hex, 0, 8) + "-" + stringSlice(hex, 8, 12) + "-" + stringSlice(hex, 12, 16)
            + "-" + stringSlice(hex, 16, 20) + "-" + stringSlice(hex, 20, 32);
    }

    function getRandomValuesFn(array) {
        const view = readViewSlice(array);
        if (view === null) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"array\" argument must be a TypedArray");
        }
        const length = taByteLengthOf(view);
        if (length > 65536) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "The \"array\" argument must not be longer than 65536 bytes");
        }
        if (length > 0) {
            typedArraySet(view, host.cryptoRandomBytes(length));
        }
        return array;
    }

    function createHashFn(algorithm, options) {
        if (options !== undefined && options !== null && typeof options !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
        }
        return new Hash(assertString(algorithm, "algorithm"));
    }

    const weakMapDelete = fnCallBind(WeakMap.prototype.delete);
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
            if (hasOwn(result, "publicExponent")) result.publicExponent = BigIntCtor(result.publicExponent);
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
                // Secret exports always return the raw buffer; `encoding`
                // is not a secret-key export concept in Node.
                return toBuffer(copyKeyBytes(stored));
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

        dispose() {
            const stored = weakMapGet(keyObjectMaterial, this);
            if (stored) typedArrayFill(stored, 0);
            weakMapDelete(keyObjectMaterial, this);
            weakMapDelete(keyObjectMeta, this);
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

    if (typeof Symbol.dispose === "symbol") {
        objectDefineProperty(KeyObject.prototype, Symbol.dispose, {
            value: function dispose() { this.dispose(); },
            configurable: true,
        });
    }

    function keyMaterialBytes(key, encoding) {
        if (key instanceof KeyObject) {
            const stored = weakMapGet(keyObjectMaterial, key);
            if (!stored) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_KEY_OBJECT", "Invalid key object");
            }
            // Host ops copy key bytes synchronously during the call, so
            // passing the stored view avoids a second un-wiped copy.
            return stored;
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
        const bytes = typeof key === "string" ? toBytes(key, encoding ?? "utf8") : toBytes(key, "utf8");
        const keyObject = new KeyObject(KEY_OBJECT_BRAND, "secret", bytes);
        if (typeof key === "string") typedArrayFill(bytes, 0);
        return keyObject;
    }

    function createAsymmetricKey(key, expectedType, rejectPublicHandle = false) {
        const options = keyOptions(key);
        let material = ownOpt(options, "key");
        // A temporary KeyObject converted from a CryptoKey is disposed
        // on every path that does not return it to the caller.
        let tempKeyObject = null;
        const disposeTempKeyObject = () => {
            if (tempKeyObject !== null) {
                tempKeyObject.dispose();
                tempKeyObject = null;
            }
        };
        if (webCrypto?.getCryptoKeySlot(material)) {
            tempKeyObject = KeyObject.from(material);
            material = tempKeyObject;
        }
        let meta = weakMapGet(keyObjectMeta, material);
        if (rejectPublicHandle && meta?.type === "public") {
            disposeTempKeyObject();
            throw makeNodeError(makeTypeError, "ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE", "Expected a private KeyObject");
        }
        if (!meta) {
            const format = ownOpt(options, "format") ?? "pem";
            const type = ownOpt(options, "type");
            if (ownOpt(options, "passphrase") !== undefined) {
                disposeTempKeyObject();
                throw makeNodeError(makeError, "ERR_CRYPTO_UNSUPPORTED_OPERATION", "encrypted PEM and DER are not supported");
            }
            if (format !== "pem" && format !== "jwk" && format !== "der") {
                disposeTempKeyObject();
                throw invalidKeyObject();
            }
            if (format === "der" && type !== "pkcs8" && type !== "spki" && type !== "pkcs1" && type !== "sec1") {
                disposeTempKeyObject();
                throw invalidKeyObject();
            }
            const input = format === "jwk" ? encodedJwk(material) : keyInputBytes(material);
            disposeTempKeyObject();
            material = asymmetricKeyObject(asymmetricOp("import", { format: format === "der" ? type : format }, input));
            meta = weakMapGet(keyObjectMeta, material);
        }
        if (meta.type === expectedType) return material;
        if (meta.type === "private" && expectedType === "public") {
            const derived = asymmetricKeyObject(asymmetricOp("public", null, weakMapGet(keyObjectMaterial, material)));
            disposeTempKeyObject();
            return derived;
        }
        disposeTempKeyObject();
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

    function nodeSignature(algorithm, data, inputKey, signature, verify, asynchronous = false, prehashed = false) {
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
        const params = { hash, padding: padding === 6 ? "pss" : "pkcs1", saltLength, der: encoding === "der", prehash: !!prehashed };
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

    const MAX_SIGN_INPUT_BYTES = 1024 * 1024 * 1024;

    function initSigner(self, algorithm, verify) {
        self._verify = verify;
        self._algorithm = algorithm;
        self._hashName = nodeAsymmetricHash(algorithm);
        self._hash = new Hash(HASH_BRAND, host.cryptoHashCreate(self._hashName));
        self._inputLength = 0;
        self._finalized = false;
        initCryptoStreamShim(self);
    }

    function signerUpdate(self, data, encoding) {
        if (self._finalized) {
            throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "signature already finalized");
        }
        if (self._destroyed) {
            throw makeNodeError(makeError, "ERR_STREAM_DESTROYED", "stream is destroyed");
        }
        const input = toBytes(data, encoding ?? "utf8");
        const size = taByteLengthOf(input);
        if (self._inputLength + size > MAX_SIGN_INPUT_BYTES) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "signer input exceeds its buffer limit");
        }
        self._inputLength += size;
        self._hash.update(input);
        if (typeof data === "string") typedArrayFill(input, 0);
        return self;
    }

    function signerFinish(self) {
        if (self._finalized) {
            throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "signature already finalized");
        }
        self._finalized = true;
        return self._hash.digest();
    }

    class Sign {
        constructor(algorithm) {
            initSigner(this, algorithm, false);
        }
        update(data, encoding) {
            return signerUpdate(this, data, encoding);
        }
        sign(key, encoding) {
            const digest = signerFinish(this);
            const sig = nodeSignature(this._algorithm, digest, key, undefined, false, false, true);
            return encoding === undefined || encoding === null || encoding === "buffer" ? sig : host.bufferEncode(sig, normalizeEncoding(encoding));
        }
        write(chunk, encoding, callback) {
            return cryptoStreamWrite(this, chunk, encoding, callback);
        }
        end(chunk, encoding, callback) {
            return cryptoStreamEnd(this, chunk, encoding, callback, () => null);
        }
        read() {
            return cryptoStreamRead(this);
        }
        pipe(dest) {
            return cryptoStreamPipe(this, dest);
        }
        on(event, callback) {
            return cryptoStreamOn(this, event, callback);
        }
        destroy(err, callback) {
            if (!this._destroyed) {
                this._destroyed = true;
                if (this._hash && typeof this._hash.destroy === "function" && !this._finalized) {
                    try { this._hash.destroy(); } catch {}
                }
            }
            if (typeof callback === "function") scheduleMicrotask(() => callback(err || null));
            return this;
        }
        close() {
            return this.destroy();
        }
    }

    class Verify {
        constructor(algorithm) {
            initSigner(this, algorithm, true);
        }
        update(data, encoding) {
            return signerUpdate(this, data, encoding);
        }
        verify(key, sig, encoding) {
            const digest = signerFinish(this);
            return nodeSignature(this._algorithm, digest, key, toBytes(sig, encoding ?? "utf8"), true, false, true);
        }
        write(chunk, encoding, callback) {
            return cryptoStreamWrite(this, chunk, encoding, callback);
        }
        end(chunk, encoding, callback) {
            return cryptoStreamEnd(this, chunk, encoding, callback, () => null);
        }
        read() {
            return cryptoStreamRead(this);
        }
        pipe(dest) {
            return cryptoStreamPipe(this, dest);
        }
        on(event, callback) {
            return cryptoStreamOn(this, event, callback);
        }
        destroy(err, callback) {
            if (!this._destroyed) {
                this._destroyed = true;
                if (this._hash && typeof this._hash.destroy === "function" && !this._finalized) {
                    try { this._hash.destroy(); } catch {}
                }
            }
            if (typeof callback === "function") scheduleMicrotask(() => callback(err || null));
            return this;
        }
        close() {
            return this.destroy();
        }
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

    function createHmacFn(algorithm, key, options) {
        if (options !== undefined && options !== null && typeof options !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
        }
        return new Hmac(algorithm, key);
    }

    function pbkdf2SyncFn(password, salt, iterations, keylen, digest) {
        if (!numberIsInteger(iterations) || iterations <= 0 || iterations > 0xffffffff) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "iterations must be a positive 32-bit integer");
        }
        if (!numberIsInteger(keylen) || keylen < 0) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "keylen must be a non-negative integer");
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
        const aBytes = isSharedArrayBuffer(taBufferOf(va)) ? copyUint8ArrayExact(va) : va;
        const bBytes = isSharedArrayBuffer(taBufferOf(vb)) ? copyUint8ArrayExact(vb) : vb;
        return host.cryptoTimingSafeEqual(aBytes, bBytes);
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

    function randomIntFn(minOrMax, maybeMax, maybeCallback) {
        let callback = maybeCallback;
        let maxArg = maybeMax;
        if (typeof maybeMax === "function") {
            callback = maybeMax;
            maxArg = undefined;
        }
        if (callback !== undefined && typeof callback !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
        }
        const { min, max } = parseRandomIntRange(minOrMax, maxArg);
        const value = host.cryptoRandomInt(min, max);
        if (typeof callback === "function") {
            scheduleMicrotask(() => callback(null, value));
            return undefined;
        }
        return value;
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

    // -------------------------------------------------------------------------
    // node:crypto additions: X509Certificate, ECDH, Diffie-Hellman, primes
    // -------------------------------------------------------------------------

    function invalidCertificate() {
        return makeNodeError(makeTypeError, "ERR_CRYPTO_INVALID_KEY_OBJECT", "Invalid certificate");
    }

    function derReadLength(bytes, offset) {
        if (offset >= bytes.length) throw invalidCertificate();
        let length = bytes[offset];
        let pos = offset + 1;
        if (length < 0x80) return [length, pos];
        const count = length & 0x7f;
        if (count === 0 || count > 4 || pos + count > bytes.length) throw invalidCertificate();
        // Canonical DER: long form must be minimal (no leading zero length
        // octets, and lengths < 128 must use the short form).
        if (bytes[pos] === 0) throw invalidCertificate();
        length = 0;
        for (let i = 0; i < count; i++) {
            length = length * 256 + bytes[pos];
            pos++;
        }
        if (length < 128) throw invalidCertificate();
        return [length, pos];
    }

    function derReadTlv(bytes, offset, end) {
        if (offset >= end || offset >= bytes.length) throw invalidCertificate();
        const tag = bytes[offset];
        const parsed = derReadLength(bytes, offset + 1);
        const contentStart = parsed[1];
        const contentEnd = contentStart + parsed[0];
        if (contentEnd > end || contentEnd > bytes.length) throw invalidCertificate();
        return { tag, contentStart, contentEnd, totalStart: offset, totalEnd: contentEnd };
    }

    function derChildren(bytes, tlv) {
        const out = [];
        let pos = tlv.contentStart;
        while (pos < tlv.contentEnd) {
            const child = derReadTlv(bytes, pos, tlv.contentEnd);
            defineDataProp(out, out.length, child);
            pos = child.totalEnd;
        }
        return out;
    }

    function derOidString(bytes, tlv) {
        if (tlv.contentEnd <= tlv.contentStart) throw invalidCertificate();
        // First subidentifier is a base-128 varint like the rest; a
        // truncated final byte (continuation bit set at content end) or
        // an overflowing arc is malformed DER.
        let parts;
        let value = 0;
        let i = tlv.contentStart;
        let firstDone = false;
        while (i < tlv.contentEnd) {
            if (value > 9007199254740991 / 128) throw invalidCertificate();
            value = value * 128 + (bytes[i] & 0x7f);
            i++;
            if ((bytes[i - 1] & 0x80) === 0) {
                if (!firstDone) {
                    if (value < 80) {
                        parts = [mathFloor(value / 40), value % 40];
                    } else {
                        parts = [2, value - 80];
                    }
                    firstDone = true;
                } else {
                    defineDataProp(parts, parts.length, value);
                }
                value = 0;
            }
        }
        if (!firstDone || (bytes[tlv.contentEnd - 1] & 0x80) !== 0) throw invalidCertificate();
        return arrayJoin(parts, ".");
    }

    const HEX_UPPER = "0123456789ABCDEF";
    function bytesToUpperHex(bytes, start, end) {
        let stripped = start;
        while (stripped < end - 1 && bytes[stripped] === 0) stripped++;
        let out = "";
        for (let i = stripped; i < end; i++) {
            out += stringSlice(HEX_UPPER, bytes[i] >> 4, (bytes[i] >> 4) + 1)
                + stringSlice(HEX_UPPER, bytes[i] & 0x0f, (bytes[i] & 0x0f) + 1);
        }
        return out;
    }

    function derTimeToDate(bytes, tlv) {
        const text = host.bufferEncode(uint8ViewSlice(bytes, tlv.contentStart, tlv.contentEnd), "utf8");
        let year;
        let pos;
        if (tlv.tag === 0x17) {
            const shortYear = bootNumberParseInt(stringSlice(text, 0, 2), 10);
            year = shortYear < 50 ? 2000 + shortYear : 1900 + shortYear;
            pos = 2;
        } else {
            year = bootNumberParseInt(stringSlice(text, 0, 4), 10);
            pos = 4;
        }
        const month = bootNumberParseInt(stringSlice(text, pos, pos + 2), 10);
        const day = bootNumberParseInt(stringSlice(text, pos + 2, pos + 4), 10);
        const hour = bootNumberParseInt(stringSlice(text, pos + 4, pos + 6), 10);
        const minute = bootNumberParseInt(stringSlice(text, pos + 6, pos + 8), 10);
        const second = bootNumberParseInt(stringSlice(text, pos + 8, pos + 10), 10);
        return new makeDate(dateUTC(year, month - 1, day, hour, minute, second));
    }

    const NODE_MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    function pad2(value) {
        return value < 10 ? "0" + value : "" + value;
    }
    function formatNodeDate(date) {
        const day = dateGetUTCDate(date);
        return NODE_MONTHS[dateGetUTCMonth(date)] + " " + (day < 10 ? " " : "") + day
            + " " + pad2(dateGetUTCHours(date)) + ":" + pad2(dateGetUTCMinutes(date)) + ":" + pad2(dateGetUTCSeconds(date))
            + " " + dateGetUTCFullYear(date) + " GMT";
    }

    const X509_NAME_TYPES = objectCreate(null);
    X509_NAME_TYPES["2.5.4.3"] = "CN";
    X509_NAME_TYPES["2.5.4.4"] = "SN";
    X509_NAME_TYPES["2.5.4.5"] = "serialNumber";
    X509_NAME_TYPES["2.5.4.6"] = "C";
    X509_NAME_TYPES["2.5.4.7"] = "L";
    X509_NAME_TYPES["2.5.4.8"] = "ST";
    X509_NAME_TYPES["2.5.4.9"] = "street";
    X509_NAME_TYPES["2.5.4.10"] = "O";
    X509_NAME_TYPES["2.5.4.11"] = "OU";
    X509_NAME_TYPES["2.5.4.41"] = "name";
    X509_NAME_TYPES["2.5.4.42"] = "GN";
    X509_NAME_TYPES["2.5.4.43"] = "initials";
    X509_NAME_TYPES["2.5.4.46"] = "dnQualifier";
    X509_NAME_TYPES["2.5.4.65"] = "pseudonym";
    X509_NAME_TYPES["2.5.4.97"] = "organizationIdentifier";
    X509_NAME_TYPES["1.2.840.113549.1.9.1"] = "emailAddress";
    X509_NAME_TYPES["0.9.2342.19200300.100.1.25"] = "DC";
    X509_NAME_TYPES["0.9.2342.19200300.100.1.1"] = "UID";

    function derNameValueString(bytes, tlv) {
        const slice = uint8ViewSlice(bytes, tlv.contentStart, tlv.contentEnd);
        if (tlv.tag === 0x1e) {
            // BMPString: UTF-16BE code units.
            let out = "";
            for (let i = 0; i + 1 < slice.length; i += 2) {
                out += stringFromCharCode((slice[i] << 8) | slice[i + 1]);
            }
            return out;
        }
        if (tlv.tag === 0x14) {
            return host.bufferEncode(slice, "latin1");
        }
        return host.bufferEncode(slice, "utf8");
    }

    function derEscapeDnValue(value) {
        let out = "";
        for (let i = 0; i < value.length; i++) {
            const ch = stringSlice(value, i, i + 1);
            const code = bootStringCharCodeAt(value, i);
            if (code === 10) out += "\\n";
            else if (code === 13) out += "\\r";
            else if (code === 9) out += "\\t";
            else if (code < 0x20 || code === 0x7f) {
                out += "\\" + stringSlice(HEX_UPPER, code >> 4, (code >> 4) + 1) + stringSlice(HEX_UPPER, code & 0x0f, (code & 0x0f) + 1);
            } else if (ch === "\\" || ch === "," || ch === "+" || ch === "\"" || ch === "<" || ch === ">" || ch === ";" || ch === "=") {
                out += "\\" + ch;
            } else if (i === 0 && ch === "#") {
                out += "\\#";
            } else if (i === 0 && ch === " ") {
                out += "\\ ";
            } else if (i === value.length - 1 && ch === " ") {
                out += "\\ ";
            } else {
                out += ch;
            }
        }
        return out;
    }

    // Structured DN: array of RDNs, each an array of { type, value } with
    // raw (unescaped) values. String forms escape on render; the legacy
    // object is built from these parts directly (no string splitting).
    function derNameParts(bytes, tlv) {
        const rdns = derChildren(bytes, tlv);
        const out = [];
        for (let i = 0; i < rdns.length; i++) {
            const attributes = derChildren(bytes, rdns[i]);
            const rdn = [];
            for (let j = 0; j < attributes.length; j++) {
                const pair = derChildren(bytes, attributes[j]);
                if (pair.length !== 2) throw invalidCertificate();
                const oid = derOidString(bytes, pair[0]);
                const type = X509_NAME_TYPES[oid] !== undefined ? X509_NAME_TYPES[oid] : oid;
                defineDataProp(rdn, rdn.length, { type, value: derNameValueString(bytes, pair[1]) });
            }
            defineDataProp(out, out.length, rdn);
        }
        return out;
    }

    function derNameToString(bytes, tlv) {
        return derNamePartsToString(derNameParts(bytes, tlv));
    }

    function derNamePartsToString(rdns) {
        const lines = [];
        for (let i = 0; i < rdns.length; i++) {
            const parts = [];
            for (let j = 0; j < rdns[i].length; j++) {
                defineDataProp(parts, parts.length, rdns[i][j].type + "=" + derEscapeDnValue(rdns[i][j].value));
            }
            defineDataProp(lines, lines.length, arrayJoin(parts, "+"));
        }
        return arrayJoin(lines, "\n");
    }

    // Pure-JS SHA-1 used only for X509 fingerprints. Inputs are capped at
    // 1 MiB by the certificate size bound, so this stays bounded; the
    // native digest surface deliberately excludes unkeyed SHA-1.
    function sha1Pure(input) {
        const bytes = input;
        const bitLen = bytes.length * 8;
        const paddedLen = (((bytes.length + 8) >> 6) + 1) << 6;
        const msg = new makeUint8Array(paddedLen);
        typedArraySet(msg, bytes);
        msg[bytes.length] = 0x80;
        const view = new NativeDataView(taBufferOf(msg), taByteOffsetOf(msg), paddedLen);
        dvSetUint32(view, paddedLen - 4, bitLen >>> 0, false);
        dvSetUint32(view, paddedLen - 8, mathFloor(bitLen / 4294967296) >>> 0, false);
        let h0 = 0x67452301 | 0;
        let h1 = 0xefcdab89 | 0;
        let h2 = 0x98badcfe | 0;
        let h3 = 0x10325476 | 0;
        let h4 = 0xc3d2e1f0 | 0;
        const w = new makeInt32Array(80);
        for (let block = 0; block < paddedLen; block += 64) {
            for (let i = 0; i < 16; i++) {
                w[i] = dvGetInt32(view, block + i * 4, false);
            }
            for (let i = 16; i < 80; i++) {
                const x = w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16];
                w[i] = (x << 1) | (x >>> 31);
            }
            let a = h0;
            let b = h1;
            let c = h2;
            let d = h3;
            let e = h4;
            for (let i = 0; i < 80; i++) {
                let f;
                let k;
                if (i < 20) {
                    f = (b & c) | (~b & d);
                    k = 0x5a827999 | 0;
                } else if (i < 40) {
                    f = b ^ c ^ d;
                    k = 0x6ed9eba1 | 0;
                } else if (i < 60) {
                    f = (b & c) | (b & d) | (c & d);
                    k = 0x8f1bbcdc | 0;
                } else {
                    f = b ^ c ^ d;
                    k = 0xca62c1d6 | 0;
                }
                const temp = (((a << 5) | (a >>> 27)) + f + e + k + w[i]) | 0;
                e = d;
                d = c;
                c = (b << 30) | (b >>> 2);
                b = a;
                a = temp;
            }
            h0 = (h0 + a) | 0;
            h1 = (h1 + b) | 0;
            h2 = (h2 + c) | 0;
            h3 = (h3 + d) | 0;
            h4 = (h4 + e) | 0;
        }
        const out = new makeUint8Array(20);
        const outView = new NativeDataView(taBufferOf(out), taByteOffsetOf(out), 20);
        dvSetInt32(outView, 0, h0, false);
        dvSetInt32(outView, 4, h1, false);
        dvSetInt32(outView, 8, h2, false);
        dvSetInt32(outView, 12, h3, false);
        dvSetInt32(outView, 16, h4, false);
        return out;
    }

    function fingerprintColonHex(digestBytes) {
        const parts = [];
        for (let i = 0; i < digestBytes.length; i++) {
            defineDataProp(parts, parts.length,
                stringSlice(HEX_UPPER, digestBytes[i] >> 4, (digestBytes[i] >> 4) + 1)
                + stringSlice(HEX_UPPER, digestBytes[i] & 0x0f, (digestBytes[i] & 0x0f) + 1));
        }
        return arrayJoin(parts, ":");
    }

    const X509_SIG_ALGORITHMS = objectCreate(null);
    X509_SIG_ALGORITHMS["1.2.840.113549.1.1.4"] = { name: "md5WithRSAEncryption", hash: null };
    X509_SIG_ALGORITHMS["1.2.840.113549.1.1.5"] = { name: "sha1WithRSAEncryption", hash: "sha1" };
    X509_SIG_ALGORITHMS["1.2.840.113549.1.1.11"] = { name: "sha256WithRSAEncryption", hash: "sha256" };
    X509_SIG_ALGORITHMS["1.2.840.113549.1.1.12"] = { name: "sha384WithRSAEncryption", hash: "sha384" };
    X509_SIG_ALGORITHMS["1.2.840.113549.1.1.13"] = { name: "sha512WithRSAEncryption", hash: "sha512" };
    X509_SIG_ALGORITHMS["1.2.840.10045.4.1"] = { name: "ecdsa-with-SHA1", hash: "sha1" };
    X509_SIG_ALGORITHMS["1.2.840.10045.4.3.1"] = { name: "ecdsa-with-SHA224", hash: null };
    X509_SIG_ALGORITHMS["1.2.840.10045.4.3.2"] = { name: "ecdsa-with-SHA256", hash: "sha256" };
    X509_SIG_ALGORITHMS["1.2.840.10045.4.3.3"] = { name: "ecdsa-with-SHA384", hash: "sha384" };
    X509_SIG_ALGORITHMS["1.2.840.10045.4.3.4"] = { name: "ecdsa-with-SHA512", hash: "sha512" };
    X509_SIG_ALGORITHMS["1.3.101.112"] = { name: "Ed25519", hash: null, ed25519: true };
    X509_SIG_ALGORITHMS["1.3.101.113"] = { name: "Ed448", hash: null };

    class X509Certificate {
        constructor(input) {
            let der;
            if (typeof input === "string") {
                if (input.length > 2 * 1024 * 1024) throw invalidCertificate();
                const begin = stringIndexOf(input, "-----BEGIN CERTIFICATE-----");
                const end = stringIndexOf(input, "-----END CERTIFICATE-----");
                if (begin < 0 || end < 0) throw invalidCertificate();
                const body = stringReplace(stringSlice(input, begin + 27, end), /\s+/g, "");
                der = host.bufferDecode(body, "base64");
            } else {
                der = toZlibBytes(input, "utf8");
            }
            // Bound work before parsing/hashing: certificates over 1 MiB
            // are rejected outright.
            if (der.length > 1024 * 1024) throw invalidCertificate();
            const bytes = copyKeyBytes(der);
            const top = derReadTlv(bytes, 0, bytes.length);
            if (top.tag !== 0x30 || top.totalEnd !== bytes.length) throw invalidCertificate();
            const topChildren = derChildren(bytes, top);
            if (topChildren.length !== 3) throw invalidCertificate();
            const tbs = topChildren[0];
            const sigAlg = topChildren[1];
            const sigBits = topChildren[2];
            if (tbs.tag !== 0x30 || sigAlg.tag !== 0x30 || sigBits.tag !== 0x03) throw invalidCertificate();
            if (sigBits.contentEnd - sigBits.contentStart < 1 || bytes[sigBits.contentStart] !== 0) {
                throw invalidCertificate();
            }
            const tbsChildren = derChildren(bytes, tbs);
            let index = 0;
            this.version = 1;
            if (tbsChildren[0] !== undefined && tbsChildren[0].tag === 0xa0) {
                const versionChildren = derChildren(bytes, tbsChildren[0]);
                if (versionChildren.length !== 1 || versionChildren[0].tag !== 0x02
                    || versionChildren[0].contentEnd - versionChildren[0].contentStart < 1) {
                    throw invalidCertificate();
                }
                this.version = bytes[versionChildren[0].contentStart] + 1;
                index = 1;
            }
            const serialTlv = tbsChildren[index++];
            const tbsSigAlg = tbsChildren[index++];
            const issuerTlv = tbsChildren[index++];
            const validityTlv = tbsChildren[index++];
            const subjectTlv = tbsChildren[index++];
            const spkiTlv = tbsChildren[index++];
            if (!serialTlv || !tbsSigAlg || !issuerTlv || !validityTlv || !subjectTlv || !spkiTlv) {
                throw invalidCertificate();
            }
            const validityChildren = derChildren(bytes, validityTlv);
            if (validityChildren.length !== 2) throw invalidCertificate();
            const notBeforeDate = derTimeToDate(bytes, validityChildren[0]);
            const notAfterDate = derTimeToDate(bytes, validityChildren[1]);
            const sigAlgChildren = derChildren(bytes, sigAlg);
            if (sigAlgChildren.length < 1 || sigAlgChildren[0].tag !== 0x06) throw invalidCertificate();
            const signatureAlgorithmOid = derOidString(bytes, sigAlgChildren[0]);
            const sigInfo = X509_SIG_ALGORITHMS[signatureAlgorithmOid];
            let subjectAltName = "";
            let ca = false;
            const extensions = [];
            for (let i = index; i < tbsChildren.length; i++) {
                const child = tbsChildren[i];
                if (child.tag !== 0xa3) continue;
                const extSeqWrappers = derChildren(bytes, child);
                if (extSeqWrappers.length !== 1 || extSeqWrappers[0].tag !== 0x30) continue;
                const extList = derChildren(bytes, extSeqWrappers[0]);
                for (let j = 0; j < extList.length; j++) {
                    const extParts = derChildren(bytes, extList[j]);
                    if (extParts.length < 2) continue;
                    const extOid = derOidString(bytes, extParts[0]);
                    let valueTlv = extParts[extParts.length - 1];
                    if (valueTlv.tag !== 0x04) continue;
                    let critical = false;
                    if (extParts.length === 3) {
                        if (extParts[1].tag !== 0x01 || extParts[1].contentEnd - extParts[1].contentStart < 1) continue;
                        critical = bytes[extParts[1].contentStart] !== 0;
                    }
                    const extValue = copyKeyBytes(uint8ViewSlice(bytes, valueTlv.contentStart, valueTlv.contentEnd));
                    defineDataProp(extensions, extensions.length, {
                        oid: extOid,
                        critical,
                        value: toBuffer(extValue),
                    });
                    if (extOid === "2.5.29.17") {
                        const sanSeq = derChildren(extValue, derReadTlv(extValue, 0, extValue.length));
                        const names = [];
                        for (let k = 0; k < sanSeq.length; k++) {
                            const entry = sanSeq[k];
                            const slice = uint8ViewSlice(extValue, entry.contentStart, entry.contentEnd);
                            if (entry.tag === 0x82) {
                                defineDataProp(names, names.length, "DNS:" + host.bufferEncode(slice, "utf8"));
                            } else if (entry.tag === 0x81) {
                                defineDataProp(names, names.length, host.bufferEncode(slice, "utf8"));
                            } else if (entry.tag === 0x86) {
                                defineDataProp(names, names.length, "URI:" + host.bufferEncode(slice, "utf8"));
                            } else if (entry.tag === 0x87) {
                                if (slice.length === 4) {
                                    defineDataProp(names, names.length, "IP Address:" + slice[0] + "." + slice[1] + "." + slice[2] + "." + slice[3]);
                                } else if (slice.length === 16) {
                                    const groups = [];
                                    for (let g = 0; g < 8; g++) {
                                        defineDataProp(groups, groups.length, numberToString((slice[g * 2] << 8) | slice[g * 2 + 1], 16));
                                    }
                                    defineDataProp(names, names.length, "IP Address:" + arrayJoin(groups, ":"));
                                }
                            }
                        }
                        subjectAltName = arrayJoin(names, ", ");
                    } else if (extOid === "2.5.29.19") {
                        const bcSeq = derChildren(extValue, derReadTlv(extValue, 0, extValue.length));
                        if (bcSeq.length > 0 && bcSeq[0].tag === 0x01
                            && bcSeq[0].contentEnd - bcSeq[0].contentStart >= 1) {
                            ca = extValue[bcSeq[0].contentStart] !== 0;
                        }
                    }
                }
            }
            this._der = bytes;
            this._tbsBytes = copyKeyBytes(uint8ViewSlice(bytes, tbs.totalStart, tbs.totalEnd));
            this._signatureBytes = copyKeyBytes(uint8ViewSlice(bytes, sigBits.contentStart + 1, sigBits.contentEnd));
            this._issuerDer = copyKeyBytes(uint8ViewSlice(bytes, issuerTlv.totalStart, issuerTlv.totalEnd));
            this._subjectDer = copyKeyBytes(uint8ViewSlice(bytes, subjectTlv.totalStart, subjectTlv.totalEnd));
            this._spkiBytes = copyKeyBytes(uint8ViewSlice(bytes, spkiTlv.totalStart, spkiTlv.totalEnd));
            this._sigAlgDer = copyKeyBytes(uint8ViewSlice(bytes, sigAlg.totalStart, sigAlg.totalEnd));
            this._tbsSigAlgDer = copyKeyBytes(uint8ViewSlice(bytes, tbsSigAlg.totalStart, tbsSigAlg.totalEnd));
            this._subjectParts = derNameParts(bytes, subjectTlv);
            this._issuerParts = derNameParts(bytes, issuerTlv);
            this._sigInfo = sigInfo === undefined ? null : sigInfo;
            this._publicKey = null;
            this.subject = derNamePartsToString(this._subjectParts);
            this.issuer = derNamePartsToString(this._issuerParts);
            this.subjectAltName = subjectAltName;
            this.serialNumber = bytesToUpperHex(bytes, serialTlv.contentStart, serialTlv.contentEnd);
            this.validFrom = formatNodeDate(notBeforeDate);
            this.validTo = formatNodeDate(notAfterDate);
            this.validFromDate = notBeforeDate;
            this.validToDate = notAfterDate;
            this.notBefore = this.validFrom;
            this.notAfter = this.validTo;
            this.fingerprint = fingerprintColonHex(sha1Pure(bytes));
            this.fingerprint256 = fingerprintColonHex(createHashFn("sha256").update(bytes).digest());
            this.fingerprint512 = fingerprintColonHex(createHashFn("sha512").update(bytes).digest());
            this.signatureAlgorithmOid = signatureAlgorithmOid;
            this.signatureAlgorithm = sigInfo === undefined ? signatureAlgorithmOid : sigInfo.name;
            this.extensions = extensions;
            this.ca = ca;
            this.raw = toBuffer(copyKeyBytes(bytes));
            this.tbs = toBuffer(copyKeyBytes(this._tbsBytes));
            this.signature = toBuffer(copyKeyBytes(this._signatureBytes));
        }
        get publicKey() {
            if (this._publicKey === null) {
                this._publicKey = createPublicKeyFn({ key: this._spkiBytes, format: "der", type: "spki" });
            }
            return this._publicKey;
        }
        checkIssuedBy(other) {
            if (!(other instanceof X509Certificate)) return false;
            if (this._issuerDer.length !== other._subjectDer.length) return false;
            for (let i = 0; i < this._issuerDer.length; i++) {
                if (this._issuerDer[i] !== other._subjectDer[i]) return false;
            }
            return this.verify(other.publicKey);
        }
        checkIssued(other) {
            return this.checkIssuedBy(other);
        }
        checkPrivateKey(privateKey) {
            const priv = createPrivateKeyFn(privateKey);
            const derived = asymmetricOp("public", null, weakMapGet(keyObjectMaterial, priv));
            if (derived.length !== this._spkiBytes.length) return false;
            for (let i = 0; i < derived.length; i++) {
                if (derived[i] !== this._spkiBytes[i]) return false;
            }
            return true;
        }
        verify(publicKey) {
            // RFC 5280 section 4.1.1.2: tbsCertificate.signature must equal
            // the outer Certificate.signatureAlgorithm DER.
            if (this._tbsSigAlgDer.length !== this._sigAlgDer.length) return false;
            for (let i = 0; i < this._sigAlgDer.length; i++) {
                if (this._tbsSigAlgDer[i] !== this._sigAlgDer[i]) return false;
            }
            const info = this._sigInfo;
            if (info === null || info.hash === null && !info.ed25519) {
                throw makeNodeError(makeError, "ERR_CRYPTO_UNSUPPORTED_OPERATION", "unsupported certificate signature algorithm");
            }
            if (info.ed25519) {
                return nodeSignature(null, this._tbsBytes, publicKey, this._signatureBytes, true);
            }
            return nodeSignature(info.hash, this._tbsBytes, publicKey, this._signatureBytes, true);
        }
        toString() {
            const b64 = host.bufferEncode(this._der, "base64");
            let out = "-----BEGIN CERTIFICATE-----\n";
            for (let i = 0; i < b64.length; i += 64) {
                out += stringSlice(b64, i, i + 64) + "\n";
            }
            return out + "-----END CERTIFICATE-----\n";
        }
        toLegacyObject() {
            const nameObject = (rdns) => {
                const obj = {};
                for (let i = 0; i < rdns.length; i++) {
                    for (let j = 0; j < rdns[i].length; j++) {
                        defineDataProp(obj, rdns[i][j].type, rdns[i][j].value);
                    }
                }
                return obj;
            };
            const legacy = {};
            defineDataProp(legacy, "subject", nameObject(this._subjectParts));
            defineDataProp(legacy, "issuer", nameObject(this._issuerParts));
            defineDataProp(legacy, "subjectaltname", this.subjectAltName);
            defineDataProp(legacy, "notBefore", this.validFrom);
            defineDataProp(legacy, "notAfter", this.validTo);
            defineDataProp(legacy, "serialNumber", this.serialNumber);
            return legacy;
        }
        toJSON() {
            return this.toLegacyObject();
        }
    }

    class Certificate extends X509Certificate {}

    function normalizeEcCurveName(name) {
        const lower = stringToLowerCase(name);
        if (lower === "prime256v1" || lower === "secp256r1" || lower === "p-256") return "P-256";
        if (lower === "secp384r1" || lower === "p-384") return "P-384";
        if (lower === "secp521r1" || lower === "p-521") return "P-521";
        throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_CURVE", "Invalid EC curve name");
    }

    const EC_CURVE_SIZES = objectCreate(null);
    EC_CURVE_SIZES["P-256"] = 32;
    EC_CURVE_SIZES["P-384"] = 48;
    EC_CURVE_SIZES["P-521"] = 66;

    const EC_SPKI_PREFIXES = objectCreate(null);
    EC_SPKI_PREFIXES["P-256"] = "3059301306072a8648ce3d020106082a8648ce3d030107034200";
    EC_SPKI_PREFIXES["P-384"] = "3076301006072a8648ce3d020106052b81040022036200";
    EC_SPKI_PREFIXES["P-521"] = "30819b301006072a8648ce3d020106052b8104002303818600";

    function ecPointFromJwk(jwk) {
        const size = EC_CURVE_SIZES[jwk.crv];
        const pad = (hex) => {
            const bytes = host.bufferDecode(hex, "base64url");
            if (bytes.length === size) return bytes;
            const out = new makeUint8Array(size);
            typedArraySet(out, bytes, size - bytes.length);
            return out;
        };
        const point = new makeUint8Array(1 + size * 2);
        point[0] = 4;
        typedArraySet(point, pad(jwk.x), 1);
        typedArraySet(point, pad(jwk.y), size + 1);
        return point;
    }

    function ecSpkiFromPoint(curve, point) {
        const prefix = host.bufferDecode(EC_SPKI_PREFIXES[curve], "hex");
        const out = new makeUint8Array(prefix.length + point.length);
        typedArraySet(out, prefix, 0);
        typedArraySet(out, point, prefix.length);
        return out;
    }

    function ecPublicKeyObjectFromPoint(curve, point) {
        return createPublicKeyFn({ key: ecSpkiFromPoint(curve, point), format: "der", type: "spki" });
    }

    function bigintFromBytes(bytes) {
        let value = 0n;
        for (let i = 0; i < bytes.length; i++) {
            value = (value << 8n) | BigIntCtor(bytes[i]);
        }
        return value;
    }

    function bigintToBytes(value) {
        if (value === 0n) return new makeUint8Array(0);
        let hex = bigIntToString(value, 16);
        if (hex.length % 2 !== 0) hex = "0" + hex;
        return host.bufferDecode(hex, "hex");
    }

    function bigintBitLength(value) {
        return value === 0n ? 0 : bigIntToString(value, 2).length;
    }

    function modPowBigInt(base, exponent, modulus) {
        let result = 1n;
        let b = base % modulus;
        let e = exponent;
        while (e > 0n) {
            if ((e & 1n) !== 0n) result = (result * b) % modulus;
            e >>= 1n;
            if (e > 0n) b = (b * b) % modulus;
        }
        return result;
    }

    function compressEcPoint(curve, point) {
        const size = EC_CURVE_SIZES[curve];
        if (point.length !== 1 + size * 2 || point[0] !== 4) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "point must be an uncompressed EC point");
        }
        const yLast = point[point.length - 1];
        const out = new makeUint8Array(1 + size);
        out[0] = (yLast & 1) !== 0 ? 3 : 2;
        typedArraySet(out, uint8ViewSlice(point, 1, 1 + size), 1);
        return out;
    }

    class ECDH {
        constructor(curveName) {
            this._curve = normalizeEcCurveName(assertString(curveName, "curveName"));
            this._privateKey = null;
            this._publicPoint = null;
        }
        generateKeys(encoding, compressed) {
            const pair = generateKeyPairSyncFn("ec", { namedCurve: this._curve });
            this._privateKey = pair.privateKey;
            this._publicPoint = ecPointFromJwk(pair.publicKey.export({ format: "jwk" }));
            return this.getPublicKey(encoding, compressed);
        }
        getPublicKey(encoding, compressed) {
            if (this._publicPoint === null) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "ECDH keys not generated");
            }
            const size = EC_CURVE_SIZES[this._curve];
            const isCompressed = this._publicPoint.length === 1 + size;
            let point = this._publicPoint;
            if (compressed && !isCompressed) {
                point = compressEcPoint(this._curve, point);
            } else if (!compressed && isCompressed) {
                throw makeNodeError(makeError, "ERR_CRYPTO_UNSUPPORTED_OPERATION", "decompressing ECDH points is not supported");
            }
            if (encoding === undefined || encoding === null || encoding === "buffer") return toBuffer(point);
            return host.bufferEncode(point, normalizeEncoding(encoding));
        }
        getPrivateKey(encoding) {
            if (this._privateKey === null) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "ECDH keys not generated");
            }
            const jwk = this._privateKey.export({ format: "jwk" });
            const scalar = host.bufferDecode(jwk.d, "base64url");
            if (encoding === undefined || encoding === null || encoding === "buffer") return toBuffer(scalar);
            return host.bufferEncode(scalar, normalizeEncoding(encoding));
        }
        setPublicKey(key, encoding) {
            // Accept raw points (string/bytes) and KeyObject/key-descriptor
            // public keys. Raw compressed points are validated by import.
            let rawPoint;
            if (key instanceof KeyObject || (key !== null && typeof key === "object" && !bootArrayBufferIsView(key) && !(key instanceof makeArrayBuffer))) {
                rawPoint = ecPointFromJwk(createPublicKeyFn(key).export({ format: "jwk" }));
            } else {
                rawPoint = toBytes(key, encoding ?? "utf8");
            }
            ecPublicKeyObjectFromPoint(this._curve, rawPoint);
            this._publicPoint = rawPoint;
            return this;
        }
        setPrivateKey(key) {
            this._privateKey = createPrivateKeyFn(key);
            this._publicPoint = ecPointFromJwk(
                createPublicKeyFn(this._privateKey).export({ format: "jwk" }),
            );
            return this;
        }
        computeSecret(otherPublicKey, inputEncoding, outputEncoding) {
            if (this._privateKey === null) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "ECDH keys not generated");
            }
            let spki;
            if (otherPublicKey instanceof KeyObject) {
                spki = weakMapGet(keyObjectMaterial, createPublicKeyFn(otherPublicKey));
            } else if (typeof otherPublicKey === "string") {
                const point = toBytes(otherPublicKey, inputEncoding ?? "utf8");
                spki = ecSpkiFromPoint(this._curve, point);
            } else {
                const point = toBytes(otherPublicKey, inputEncoding ?? "utf8");
                spki = ecSpkiFromPoint(this._curve, point);
            }
            const secret = asymmetricOp("derive", null, weakMapGet(keyObjectMaterial, this._privateKey), emptyCryptoBytes, spki);
            if (outputEncoding === undefined || outputEncoding === null || outputEncoding === "buffer") {
                return toBuffer(secret);
            }
            return host.bufferEncode(secret, normalizeEncoding(outputEncoding));
        }
    }

    function createECDHFn(curveName) {
        return new ECDH(curveName);
    }

    // Constant-time native modular exponentiation (Montgomery) for DH:
    // exponent bits never drive JS BigInt variable-time loops.
    function dhModPowNative(base, exponent, modulus) {
        const result = asymmetricOp("dhModPow", null, bigintToBytes(base), bigintToBytes(exponent), bigintToBytes(modulus));
        return bigintFromBytes(result);
    }

    function nativePrimeCheck(value) {
        if (value < 2n) return false;
        return asymmetricOp("primeCheck", null, bigintToBytes(value))[0] === 1;
    }

    function gcdBigInt(a, b) {
        let x = a < 0n ? -a : a;
        let y = b < 0n ? -b : b;
        while (y !== 0n) {
            const t = x % y;
            x = y;
            y = t;
        }
        return x;
    }

    function dhToBigInt(value, name) {
        if (typeof value === "bigint") return value;
        if (typeof value === "number") {
            if (!numberIsInteger(value) || value < 0) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "${name}" argument must be a valid integer`);
            }
            return BigIntCtor(value);
        }
        if (typeof value === "string") {
            return bigintFromBytes(toBytes(value, "latin1"));
        }
        if (value instanceof KeyObject) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `The "${name}" argument must not be a KeyObject`);
        }
        return bigintFromBytes(toBytes(value, "utf8"));
    }

    function dhEncode(value, encoding) {
        const bytes = bigintToBytes(value);
        if (encoding === undefined || encoding === null || encoding === "buffer") return toBuffer(bytes);
        return host.bufferEncode(bytes, normalizeEncoding(encoding));
    }

    // OpenSSL DH_check-style bitmask: DH_CHECK_P_NOT_PRIME=1,
    // DH_CHECK_P_NOT_SAFE_PRIME=2, DH_UNABLE_TO_CHECK_GENERATOR=4,
    // DH_NOT_SUITABLE_GENERATOR=8. Built-in MODP groups report 0.
    function dhVerifyError(p, g, dh) {
        let flags = 0;
        const pPrime = nativePrimeCheck(p);
        if (!pPrime) {
            dh._safePrime = false;
            flags |= 1;
            flags |= 4;
            return flags;
        }
        const q = (p - 1n) / 2n;
        const safePrime = nativePrimeCheck(q);
        dh._safePrime = safePrime;
        if (!safePrime) {
            flags |= 2;
        } else if (g >= p - 1n || dhModPowNative(g, q, p) !== 1n) {
            flags |= 8;
        }
        if (g < 2n || g >= p) flags |= 8;
        return flags;
    }

    class DiffieHellman {
        constructor(prime, generator, fromGroup = false) {
            const p = dhToBigInt(prime, "prime");
            const g = generator === undefined ? 2n : dhToBigInt(generator, "generator");
            if (p < 2n || g < 2n || g >= p || bigintBitLength(p) < 32) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "Invalid DH parameters");
            }
            if (bigintBitLength(p) > 8192) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "DH prime exceeds 8192 bits");
            }
            this._prime = p;
            this._generator = g;
            this._privateKey = null;
            this._publicKey = null;
            this._safePrime = fromGroup ? true : null;
            this.verifyError = fromGroup ? 0 : dhVerifyError(p, g, this);
        }
        generateKeys(encoding) {
            const byteLength = mathFloor((bigintBitLength(this._prime) + 7) / 8);
            let priv = 0n;
            while (priv < 2n || priv >= this._prime - 1n) {
                priv = bigintFromBytes(host.cryptoRandomBytes(byteLength));
            }
            this._privateKey = priv;
            this._publicKey = dhModPowNative(this._generator, priv, this._prime);
            return dhEncode(this._publicKey, encoding);
        }
        computeSecret(otherPublicKey, inputEncoding, outputEncoding) {
            if (this._privateKey === null) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "DiffieHellman keys not generated");
            }
            const peer = typeof otherPublicKey === "string"
                ? bigintFromBytes(toBytes(otherPublicKey, inputEncoding ?? "utf8"))
                : dhToBigInt(otherPublicKey, "otherPublicKey");
            if (peer < 2n || peer >= this._prime - 1n) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "Invalid other public key");
            }
            if (this._safePrime === null) {
                this._safePrime = nativePrimeCheck((this._prime - 1n) / 2n);
            }
            if (this._safePrime && dhModPowNative(peer, (this._prime - 1n) / 2n, this._prime) !== 1n) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "Invalid other public key");
            }
            const secret = dhModPowNative(peer, this._privateKey, this._prime);
            return dhEncode(secret, outputEncoding);
        }
        getPublicKey(encoding) {
            if (this._publicKey === null) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "DiffieHellman keys not generated");
            }
            return dhEncode(this._publicKey, encoding);
        }
        getPrivateKey(encoding) {
            if (this._privateKey === null) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_STATE", "DiffieHellman keys not generated");
            }
            return dhEncode(this._privateKey, encoding);
        }
        setPublicKey(key, encoding) {
            this._publicKey = typeof key === "string"
                ? bigintFromBytes(toBytes(key, encoding ?? "utf8"))
                : dhToBigInt(key, "publicKey");
            return this;
        }
        setPrivateKey(key, encoding) {
            const priv = typeof key === "string"
                ? bigintFromBytes(toBytes(key, encoding ?? "utf8"))
                : dhToBigInt(key, "privateKey");
            if (priv <= 1n || priv >= this._prime - 1n) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "Invalid private key");
            }
            this._privateKey = priv;
            this._publicKey = dhModPowNative(this._generator, priv, this._prime);
            return this;
        }
        getPrimeKey(encoding) {
            return dhEncode(this._prime, encoding);
        }
        getPrime(encoding) {
            return dhEncode(this._prime, encoding);
        }
        getGenerator(encoding) {
            return dhEncode(this._generator, encoding);
        }
    }

    const MODP_GROUPS = objectCreate(null);
    const MODP14_HEX =
        "ffffffffffffffffc90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74" +
        "020bbea63b139b22514a08798e3404ddef9519b3cd3a431b302b0a6df25f1437" +
        "4fe1356d6d51c245e485b576625e7ec6f44c42e9a637ed6b0bff5cb6f406b7ed" +
        "ee386bfb5a899fa5ae9f24117c4b1fe649286651ece45b3dc2007cb8a163bf05" +
        "98da48361c55d39a69163fa8fd24cf5f83655d23dca3ad961c62f356208552bb" +
        "9ed529077096966d670c354e4abc9804f1746c08ca18217c32905e462e36ce3b" +
        "e39e772c180e86039b2783a2ec07a28fb5c55df06f4c52c9de2bcbf695581718" +
        "3995497cea956ae515d2261898fa051015728e5a8aacaa68ffffffffffffffff";
    MODP_GROUPS.modp14 = { prime: BigIntCtor("0x" + MODP14_HEX), generator: 2n };
    const MODP15_HEX =
        "ffffffffffffffffc90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74" +
        "020bbea63b139b22514a08798e3404ddef9519b3cd3a431b302b0a6df25f1437" +
        "4fe1356d6d51c245e485b576625e7ec6f44c42e9a637ed6b0bff5cb6f406b7ed" +
        "ee386bfb5a899fa5ae9f24117c4b1fe649286651ece45b3dc2007cb8a163bf05" +
        "98da48361c55d39a69163fa8fd24cf5f83655d23dca3ad961c62f356208552bb" +
        "9ed529077096966d670c354e4abc9804f1746c08ca18217c32905e462e36ce3b" +
        "e39e772c180e86039b2783a2ec07a28fb5c55df06f4c52c9de2bcbf695581718" +
        "3995497cea956ae515d2261898fa051015728e5a8aaac42dad33170d04507a33" +
        "a85521abdf1cba64ecfb850458dbef0a8aea71575d060c7db3970f85a6e1e4c7" +
        "abf5ae8cdb0933d71e8c94e04a25619dcee3d2261ad2ee6bf12ffa06d98a0864" +
        "d87602733ec86a64521f2b18177b200cbbe117577a615d6c770988c0bad946e2" +
        "08e24fa074e5ab3143db5bfce0fd108e4b82d120a93ad2caffffffffffffffff";
    MODP_GROUPS.modp15 = { prime: BigIntCtor("0x" + MODP15_HEX), generator: 2n };
    const MODP16_HEX =
        "ffffffffffffffffc90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74" +
        "020bbea63b139b22514a08798e3404ddef9519b3cd3a431b302b0a6df25f1437" +
        "4fe1356d6d51c245e485b576625e7ec6f44c42e9a637ed6b0bff5cb6f406b7ed" +
        "ee386bfb5a899fa5ae9f24117c4b1fe649286651ece45b3dc2007cb8a163bf05" +
        "98da48361c55d39a69163fa8fd24cf5f83655d23dca3ad961c62f356208552bb" +
        "9ed529077096966d670c354e4abc9804f1746c08ca18217c32905e462e36ce3b" +
        "e39e772c180e86039b2783a2ec07a28fb5c55df06f4c52c9de2bcbf695581718" +
        "3995497cea956ae515d2261898fa051015728e5a8aaac42dad33170d04507a33" +
        "a85521abdf1cba64ecfb850458dbef0a8aea71575d060c7db3970f85a6e1e4c7" +
        "abf5ae8cdb0933d71e8c94e04a25619dcee3d2261ad2ee6bf12ffa06d98a0864" +
        "d87602733ec86a64521f2b18177b200cbbe117577a615d6c770988c0bad946e2" +
        "08e24fa074e5ab3143db5bfce0fd108e4b82d120a92108011a723c12a787e6d7" +
        "88719a10bdba5b2699c327186af4e23c1a946834b6150bda2583e9ca2ad44ce8" +
        "dbbbc2db04de8ef92e8efc141fbecaa6287c59474e6bc05d99b2964fa090c3a2" +
        "233ba186515be7ed1f612970cee2d7afb81bdd762170481cd0069127d5b05aa9" +
        "93b4ea988d8fddc186ffb7dc90a6c08f4df435c934063199ffffffffffffffff";
    MODP_GROUPS.modp16 = { prime: BigIntCtor("0x" + MODP16_HEX), generator: 2n };
    const MODP17_HEX =
        "ffffffffffffffffc90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74" +
        "020bbea63b139b22514a08798e3404ddef9519b3cd3a431b302b0a6df25f1437" +
        "4fe1356d6d51c245e485b576625e7ec6f44c42e9a637ed6b0bff5cb6f406b7ed" +
        "ee386bfb5a899fa5ae9f24117c4b1fe649286651ece45b3dc2007cb8a163bf05" +
        "98da48361c55d39a69163fa8fd24cf5f83655d23dca3ad961c62f356208552bb" +
        "9ed529077096966d670c354e4abc9804f1746c08ca18217c32905e462e36ce3b" +
        "e39e772c180e86039b2783a2ec07a28fb5c55df06f4c52c9de2bcbf695581718" +
        "3995497cea956ae515d2261898fa051015728e5a8aaac42dad33170d04507a33" +
        "a85521abdf1cba64ecfb850458dbef0a8aea71575d060c7db3970f85a6e1e4c7" +
        "abf5ae8cdb0933d71e8c94e04a25619dcee3d2261ad2ee6bf12ffa06d98a0864" +
        "d87602733ec86a64521f2b18177b200cbbe117577a615d6c770988c0bad946e2" +
        "08e24fa074e5ab3143db5bfce0fd108e4b82d120a92108011a723c12a787e6d7" +
        "88719a10bdba5b2699c327186af4e23c1a946834b6150bda2583e9ca2ad44ce8" +
        "dbbbc2db04de8ef92e8efc141fbecaa6287c59474e6bc05d99b2964fa090c3a2" +
        "233ba186515be7ed1f612970cee2d7afb81bdd762170481cd0069127d5b05aa9" +
        "93b4ea988d8fddc186ffb7dc90a6c08f4df435c93402849236c3fab4d27c7026" +
        "c1d4dcb2602646dec9751e763dba37bdf8ff9406ad9e530ee5db382f413001ae" +
        "b06a53ed9027d831179727b0865a8918da3edbebcf9b14ed44ce6cbaced4bb1b" +
        "db7f1447e6cc254b332051512bd7af426fb8f401378cd2bf5983ca01c64b92ec" +
        "f032ea15d1721d03f482d7ce6e74fef6d55e702f46980c82b5a84031900b1c9e" +
        "59e7c97fbec7e8f323a97a7e36cc88be0f1d45b7ff585ac54bd407b22b4154aa" +
        "cc8f6d7ebf48e1d814cc5ed20f8037e0a79715eef29be32806a1d58bb7c5da76" +
        "f550aa3d8a1fbff0eb19ccb1a313d55cda56c9ec2ef29632387fe8d76e3c0468" +
        "043e8f663f4860ee12bf2d5b0b7474d6e694f91e6dcc4024ffffffffffffffff";
    MODP_GROUPS.modp17 = { prime: BigIntCtor("0x" + MODP17_HEX), generator: 2n };
    const MODP18_HEX =
        "ffffffffffffffffc90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74" +
        "020bbea63b139b22514a08798e3404ddef9519b3cd3a431b302b0a6df25f1437" +
        "4fe1356d6d51c245e485b576625e7ec6f44c42e9a637ed6b0bff5cb6f406b7ed" +
        "ee386bfb5a899fa5ae9f24117c4b1fe649286651ece45b3dc2007cb8a163bf05" +
        "98da48361c55d39a69163fa8fd24cf5f83655d23dca3ad961c62f356208552bb" +
        "9ed529077096966d670c354e4abc9804f1746c08ca18217c32905e462e36ce3b" +
        "e39e772c180e86039b2783a2ec07a28fb5c55df06f4c52c9de2bcbf695581718" +
        "3995497cea956ae515d2261898fa051015728e5a8aaac42dad33170d04507a33" +
        "a85521abdf1cba64ecfb850458dbef0a8aea71575d060c7db3970f85a6e1e4c7" +
        "abf5ae8cdb0933d71e8c94e04a25619dcee3d2261ad2ee6bf12ffa06d98a0864" +
        "d87602733ec86a64521f2b18177b200cbbe117577a615d6c770988c0bad946e2" +
        "08e24fa074e5ab3143db5bfce0fd108e4b82d120a92108011a723c12a787e6d7" +
        "88719a10bdba5b2699c327186af4e23c1a946834b6150bda2583e9ca2ad44ce8" +
        "dbbbc2db04de8ef92e8efc141fbecaa6287c59474e6bc05d99b2964fa090c3a2" +
        "233ba186515be7ed1f612970cee2d7afb81bdd762170481cd0069127d5b05aa9" +
        "93b4ea988d8fddc186ffb7dc90a6c08f4df435c93402849236c3fab4d27c7026" +
        "c1d4dcb2602646dec9751e763dba37bdf8ff9406ad9e530ee5db382f413001ae" +
        "b06a53ed9027d831179727b0865a8918da3edbebcf9b14ed44ce6cbaced4bb1b" +
        "db7f1447e6cc254b332051512bd7af426fb8f401378cd2bf5983ca01c64b92ec" +
        "f032ea15d1721d03f482d7ce6e74fef6d55e702f46980c82b5a84031900b1c9e" +
        "59e7c97fbec7e8f323a97a7e36cc88be0f1d45b7ff585ac54bd407b22b4154aa" +
        "cc8f6d7ebf48e1d814cc5ed20f8037e0a79715eef29be32806a1d58bb7c5da76" +
        "f550aa3d8a1fbff0eb19ccb1a313d55cda56c9ec2ef29632387fe8d76e3c0468" +
        "043e8f663f4860ee12bf2d5b0b7474d6e694f91e6dbe115974a3926f12fee5e4" +
        "38777cb6a932df8cd8bec4d073b931ba3bc832b68d9dd300741fa7bf8afc47ed" +
        "2576f6936ba424663aab639c5ae4f5683423b4742bf1c978238f16cbe39d652d" +
        "e3fdb8befc848ad922222e04a4037c0713eb57a81a23f0c73473fc646cea306b" +
        "4bcbc8862f8385ddfa9d4b7fa2c087e879683303ed5bdd3a062b3cf5b3a278a6" +
        "6d2a13f83f44f82ddf310ee074ab6a364597e899a0255dc164f31cc50846851d" +
        "f9ab48195ded7ea1b1d510bd7ee74d73faf36bc31ecfa268359046f4eb879f92" +
        "4009438b481c6cd7889a002ed5ee382bc9190da6fc026e479558e4475677e9aa" +
        "9e3050e2765694dfc81f56e880b96e7160c980dd98edd3dfffffffffffffffff";
    MODP_GROUPS.modp18 = { prime: BigIntCtor("0x" + MODP18_HEX), generator: 2n };

    class DiffieHellmanGroup {
        constructor(name) {
            if (typeof name !== "string") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "Group name must be a string");
            }
            const group = MODP_GROUPS[name];
            if (group === undefined) {
                throw makeNodeError(makeError, "ERR_CRYPTO_UNKNOWN_DH_GROUP", "Unknown DH group");
            }
            this._dh = new DiffieHellman(group.prime, group.generator, true);
            this.verifyError = 0;
        }
        generateKeys(encoding) {
            return this._dh.generateKeys(encoding);
        }
        computeSecret(otherPublicKey, inputEncoding, outputEncoding) {
            return this._dh.computeSecret(otherPublicKey, inputEncoding, outputEncoding);
        }
        getPrime(encoding) {
            return this._dh.getPrime(encoding);
        }
        getGenerator(encoding) {
            return this._dh.getGenerator(encoding);
        }
        getPublicKey(encoding) {
            return this._dh.getPublicKey(encoding);
        }
        getPrivateKey(encoding) {
            return this._dh.getPrivateKey(encoding);
        }
    }

    function createDiffieHellmanFn(prime, generator) {
        return new DiffieHellman(prime, generator);
    }

    function createDiffieHellmanGroupFn(name) {
        return new DiffieHellmanGroup(name);
    }

    function getDiffieHellmanFn(name) {
        return new DiffieHellmanGroup(name);
    }

    const SMALL_PRIMES = [2n, 3n, 5n, 7n, 11n, 13n, 17n, 19n, 23n, 29n, 31n, 37n];

    function isPrimeBigInt(n) {
        if (n < 2n) return false;
        for (let i = 0; i < SMALL_PRIMES.length; i++) {
            const p = SMALL_PRIMES[i];
            if (n === p) return true;
            if (n % p === 0n) return false;
        }
        let d = n - 1n;
        let r = 0n;
        while ((d & 1n) === 0n) {
            d >>= 1n;
            r += 1n;
        }
        const bases = n < (1n << 64n)
            ? SMALL_PRIMES
            : null;
        const runBase = (a) => {
            let x = modPowBigInt(a, d, n);
            if (x === 1n || x === n - 1n) return true;
            for (let i = 1n; i < r; i++) {
                x = (x * x) % n;
                if (x === n - 1n) return true;
            }
            return false;
        };
        if (bases !== null) {
            for (let i = 0; i < bases.length; i++) {
                if (bases[i] < n && !runBase(bases[i])) return false;
            }
            return true;
        }
        const byteLength = mathFloor((bigintBitLength(n) + 7) / 8);
        for (let i = 0; i < 16; i++) {
            const a = 2n + (bigintFromBytes(host.cryptoRandomBytes(byteLength)) % (n - 3n));
            if (!runBase(a)) return false;
        }
        return true;
    }

    function checkPrimeSyncFn(value) {
        const n = dhToBigInt(value, "value");
        if (bigintBitLength(n) > 8192) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "checkPrime input exceeds 8192 bits");
        }
        return nativePrimeCheck(n);
    }

    function checkPrimeFn(value, callback) {
        if (typeof callback !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
        }
        const result = checkPrimeSyncFn(value);
        scheduleMicrotask(() => callback(null, result));
        return undefined;
    }

    function generatePrimeSyncFn(size, options) {
        if (!numberIsInteger(size) || size < 2) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "size must be a positive integer");
        }
        if (size > 8192) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "prime size too large");
        }
        const opts = options ?? {};
        if (typeof opts !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
        }
        const safe = ownOpt(opts, "safe") === true;
        const addValue = ownOpt(opts, "add");
        const remValue = ownOpt(opts, "rem");
        const hasAdd = addValue !== undefined;
        const add = hasAdd ? dhToBigInt(addValue, "add") : 0n;
        const rem = remValue === undefined ? 1n : dhToBigInt(remValue, "rem");
        if (hasAdd && add <= 0n) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "add must be a positive integer");
        }
        if (rem < 0n) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "rem must be a non-negative integer");
        }
        if (safe && size < 3) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "size too small for a safe prime");
        }
        if (hasAdd) {
            if (rem >= add) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "rem must be less than add");
            }
            if (add % 2n === 0n && rem % 2n === 0n) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "add and rem admit no odd candidate");
            }
            if (gcdBigInt(add, rem) > 1n) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "add and rem are not coprime");
            }
            const lo = 1n << BigIntCtor(size - 1);
            const hi = 1n << BigIntCtor(size);
            let first = lo + (((rem - (lo % add)) % add) + add) % add;
            if (first < lo) first += add;
            if (first >= hi) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "size too small for add/rem");
            }
            if (safe && rem === 1n && add > 2n) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "add/rem are incompatible with a safe prime");
            }
            if (safe && add % 4n === 0n && rem % 4n !== 3n) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "add/rem are incompatible with a safe prime");
            }
        }
        const generated = asymmetricOp("primeGenerate", {
            size,
            safe,
            add: hasAdd ? host.bufferEncode(bigintToBytes(add), "hex") : null,
            rem: hasAdd ? host.bufferEncode(bigintToBytes(rem), "hex") : null,
        });
        return toArrayBufferCopy(bigintToBytes(bigintFromBytes(generated)));
    }

    function generatePrimeFn(size, options, callback) {
        let opts = options;
        let cb = callback;
        if (typeof opts === "function") {
            cb = opts;
            opts = undefined;
        }
        if (typeof cb !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
        }
        const result = generatePrimeSyncFn(size, opts);
        scheduleMicrotask(() => cb(null, result));
        return undefined;
    }

    function generateSecretKeyOfType(type, options) {
        const opts = options ?? {};
        if (typeof opts !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
        }
        if (type === "hmac") {
            const bits = ownOpt(opts, "length") ?? 128;
            if (!numberIsInteger(bits) || bits <= 0 || bits % 8 !== 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "length must be a positive multiple of 8");
            }
            return createSecretKeyFn(host.cryptoRandomBytes(bits / 8));
        }
        if (type === "aes") {
            const bits = ownOpt(opts, "length") ?? 128;
            if (bits !== 128 && bits !== 192 && bits !== 256) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "length must be one of 128, 192, 256");
            }
            return createSecretKeyFn(host.cryptoRandomBytes(bits / 8));
        }
        throw makeNodeError(makeError, "ERR_CRYPTO_UNSUPPORTED_OPERATION", "generateKey type is not supported");
    }

    function generateKeySyncFn(type, options) {
        return generateSecretKeyOfType(assertString(type, "type"), options);
    }

    function generateKeyFn(type, options, callback) {
        let opts = options;
        let cb = callback;
        if (typeof opts === "function") {
            cb = opts;
            opts = undefined;
        }
        if (typeof cb !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "callback must be a function");
        }
        const key = generateSecretKeyOfType(assertString(type, "type"), opts);
        scheduleMicrotask(() => cb(null, key));
        return undefined;
    }

    function nodeRsaRawCrypt(inputKey, input, encrypt) {
        const options = keyOptions(inputKey);
        const key = createAsymmetricKey(options, encrypt ? "private" : "public");
        const padding = ownOpt(options, "padding") ?? 1;
        if (padding !== 1) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "invalid RSA padding for privateEncrypt/publicDecrypt");
        }
        return toBuffer(asymmetricOp(
            encrypt ? "privateEncrypt" : "publicDecrypt",
            null,
            weakMapGet(keyObjectMaterial, key),
            toBytes(input, "utf8"),
            emptyCryptoBytes,
        ));
    }

    function unsupportedCryptoFn(name) {
        return function unsupported() {
            throw makeNodeError(makeError, "ERR_CRYPTO_UNSUPPORTED_OPERATION", `${name} is not supported in this build`);
        };
    }

    const SUPPORTED_CIPHERS = objectFreeze([
        "aes-128-cbc", "aes-192-cbc", "aes-256-cbc",
        "aes-128-ccm", "aes-192-ccm", "aes-256-ccm",
        "aes-128-cfb", "aes-192-cfb", "aes-256-cfb",
        "aes-128-ctr", "aes-192-ctr", "aes-256-ctr",
        "aes-128-ecb", "aes-192-ecb", "aes-256-ecb",
        "aes-128-gcm", "aes-192-gcm", "aes-256-gcm",
        "chacha20-poly1305",
    ]);
    const SUPPORTED_CURVES = objectFreeze(["prime256v1", "secp384r1", "secp521r1", "X25519", "Ed25519"]);

    function getCipherInfoFn(name) {
        const requested = stringToLowerCase(assertString(name, "name"));
        let found = null;
        for (let i = 0; i < SUPPORTED_CIPHERS.length; i++) {
            if (SUPPORTED_CIPHERS[i] === requested) {
                found = SUPPORTED_CIPHERS[i];
                break;
            }
        }
        if (found === null) return undefined;
        const isChaCha = found === "chacha20-poly1305";
        const mode = isChaCha ? "stream" : stringSlice(found, stringLastIndexOf(found, "-") + 1);
        const keyLength = isChaCha ? 32 : bootNumberParseInt(stringSlice(found, 4, 7), 10) / 8;
        const info = {
            mode,
            name: mode === "gcm" || mode === "ccm" ? "id-" + found : found,
            nid: 0,
            keyLength,
        };
        if (mode === "cbc" || mode === "ecb") {
            info.blockSize = 16;
        } else if (!isChaCha) {
            info.blockSize = 1;
        }
        if (mode === "cbc" || mode === "ctr" || mode === "cfb" || mode === "ofb") {
            info.ivLength = 16;
        } else if (mode === "gcm" || mode === "ccm" || isChaCha) {
            info.ivLength = 12;
        }
        return info;
    }


    const cryptoFields = {
        randomBytes: randomBytesFn,
        randomUUID: randomUUIDFn,
        createHash: createHashFn,
        createHmac: createHmacFn,
        pbkdf2Sync: pbkdf2SyncFn,
        timingSafeEqual: timingSafeEqualFn,
        createCipheriv(algorithm, key, iv, options) {
            return new Cipheriv(algorithm, key, iv, options);
        },
        createDecipheriv(algorithm, key, iv, options) {
            return new Decipheriv(algorithm, key, iv, options);
        },
        scryptSync: scryptSyncFn,
        hkdfSync: hkdfSyncFn,
        hash: hashOneShotFn,
        randomInt: randomIntFn,
        randomFillSync: randomFillSyncFn,
        getHashes() {
            return bootArraySlice(SUPPORTED_HASHES);
        },
        webcrypto: webCrypto?.webcryptoMod,
        subtle: webCrypto?.webcryptoMod?.subtle,
        getRandomValues: getRandomValuesFn,
        randomUUIDv7: randomUUIDv7Fn,
        Hash,
        Hmac,
        Sign,
        Verify,
        Cipheriv,
        Decipheriv,
        X509Certificate,
        Certificate,
        ECDH,
        createECDH: createECDHFn,
        DiffieHellman,
        createDiffieHellman: createDiffieHellmanFn,
        DiffieHellmanGroup,
        createDiffieHellmanGroup: createDiffieHellmanGroupFn,
        getDiffieHellman: getDiffieHellmanFn,
        checkPrime: checkPrimeFn,
        checkPrimeSync: checkPrimeSyncFn,
        generatePrime: generatePrimeFn,
        generatePrimeSync: generatePrimeSyncFn,
        generateKey: generateKeyFn,
        generateKeySync: generateKeySyncFn,
        getCiphers() {
            return bootArraySlice(SUPPORTED_CIPHERS);
        },
        getCurves() {
            return bootArraySlice(SUPPORTED_CURVES);
        },
        getCipherInfo: getCipherInfoFn,
        getFips() {
            return 0;
        },
        setFips(mode) {
            if (!numberIsInteger(mode) || (mode !== 0 && mode !== 1)) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "mode must be 0 or 1");
            }
            return 0;
        },
        secureHeapUsed() {
            return { total: 0, used: 0, utilization: null, min: 2 };
        },
        constants: cryptoConstants,
        KeyObject,
        createSecretKey: createSecretKeyFn,
        createPrivateKey: createPrivateKeyFn,
        createPublicKey: createPublicKeyFn,
        createSign: (algorithm) => new Sign(algorithm),
        createVerify: (algorithm) => new Verify(algorithm),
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
        privateEncrypt(key, buffer) {
            return nodeRsaRawCrypt(key, buffer, true);
        },
        publicDecrypt(key, buffer) {
            return nodeRsaRawCrypt(key, buffer, false);
        },
        argon2: unsupportedCryptoFn("argon2"),
        argon2Sync: unsupportedCryptoFn("argon2Sync"),
        encapsulate: unsupportedCryptoFn("encapsulate"),
        decapsulate: unsupportedCryptoFn("decapsulate"),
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
                : bootPromiseThen(bootPromiseResolve(), () => host.cryptoScryptSync(p.pwBytes, p.saltBytes, p.keylen, p.logN, p.r, p.p, p.maxmem));
            bootPromiseThen(promise,
                (bytes) => callback(null, toBuffer(bootArrayBufferIsView(bytes) ? bytes : new makeUint8Array(bytes))),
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
                : bootPromiseThen(bootPromiseResolve(), () => host.cryptoHkdfSync(alg, ikmBytes, saltBytes, infoBytes, keylen));
            bootPromiseThen(promise,
                (bytes) => callback(null, toArrayBufferCopy(bootArrayBufferIsView(bytes) ? bytes : new makeUint8Array(bytes))),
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
                : bootPromiseThen(bootPromiseResolve(), () => host.cryptoPbkdf2Sync(pwBytes, saltBytes, iterations, keylen, alg));
            bootPromiseThen(promise,
                (bytes) => callback(null, toBuffer(bootArrayBufferIsView(bytes) ? bytes : new makeUint8Array(bytes))),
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
                ? bootPromiseResolve(new makeUint8Array(0))
                : (typeof host.cryptoRandomBytesAsync === "function"
                    ? host.cryptoRandomBytesAsync(byteLength)
                    : bootPromiseThen(bootPromiseResolve(), () => host.cryptoRandomBytes(byteLength)));
            bootPromiseThen(promise,
                (bytes) => {
                    try {
                        if (byteLength > 0) typedArraySet(slice, bytes);
                    } catch (err) {
                        callback(err);
                        return;
                    }
                    callback(null, buffer);
                },
                (err) => callback(err),
            );
        };
    }

    const cryptoMod = objectFreeze(cryptoFields);
