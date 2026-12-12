    "use strict";

    const isV8 = Boolean(host.isV8);
    const hasTimers = host.hasTimers !== undefined ? Boolean(host.hasTimers) : isV8;
    const hasFsPromises = host.hasFsPromises !== undefined ? Boolean(host.hasFsPromises) : isV8;
    const hasAsyncZlib = host.hasAsyncZlib !== undefined ? Boolean(host.hasAsyncZlib) : isV8;
    const hasAsyncCrypto = host.hasAsyncCrypto !== undefined ? Boolean(host.hasAsyncCrypto) : isV8;
    const hasAsyncChildProcess = host.hasAsyncChildProcess !== undefined ? Boolean(host.hasAsyncChildProcess) : isV8;
    let wrapAsyncCallback = null;

    const MAX_CHILD_ARGS = 4096;
    const MAX_CHILD_ENV = 4096;
    const MAX_MAX_BUFFER = 64 * 1024 * 1024;

    const objectCreate = Object.create;
    const objectKeys = Object.keys;
    const objectFreeze = Object.freeze;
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
    const numberCoerce = Number;
    const mathTrunc = Math.trunc;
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
    const bootPromiseThen = fnCallBind(Promise.prototype.then);
    const hasOwn = fnCallBind(Object.prototype.hasOwnProperty);
    const weakMapGet = fnCallBind(WeakMap.prototype.get);
    const weakMapSet = fnCallBind(WeakMap.prototype.set);

    function ownOpt(obj, key) {
        return hasOwn(obj, key) ? obj[key] : undefined;
    }

    const taBufferOf = fnCallBind(getOwnPropertyDescriptor(typedArrayProto, "buffer").get);
    const taByteOffsetOf = fnCallBind(getOwnPropertyDescriptor(typedArrayProto, "byteOffset").get);
    const taByteLengthOf = fnCallBind(getOwnPropertyDescriptor(typedArrayProto, "byteLength").get);
    const taTagOf = fnCallBind(getOwnPropertyDescriptor(typedArrayProto, Symbol.toStringTag).get);
    const typedArraySet = fnCallBind(typedArrayProto.set);
    const typedArraySubarray = fnCallBind(typedArrayProto.subarray);

    const dvBufferOf = fnCallBind(getOwnPropertyDescriptor(dataViewProto, "buffer").get);
    const dvByteOffsetOf = fnCallBind(getOwnPropertyDescriptor(dataViewProto, "byteOffset").get);
    const dvByteLengthOf = fnCallBind(getOwnPropertyDescriptor(dataViewProto, "byteLength").get);

    const abByteLengthOf = fnCallBind(getOwnPropertyDescriptor(arrayBufferProto, "byteLength").get);
    const sabByteLengthOf = typeof SharedArrayBuffer === "function"
        ? fnCallBind(getOwnPropertyDescriptor(SharedArrayBuffer.prototype, "byteLength").get)
        : null;
    const stringIndexOf = fnCallBind(String.prototype.indexOf);
    const stringSlice = fnCallBind(String.prototype.slice);
    const stringStartsWith = fnCallBind(String.prototype.startsWith);
    const stringEndsWith = fnCallBind(String.prototype.endsWith);
    const stringTrim = fnCallBind(String.prototype.trim);
    const bootStringCharCodeAt = fnCallBind(String.prototype.charCodeAt);
    const stringReplaceAll = typeof String.prototype.replaceAll === "function"
        ? fnCallBind(String.prototype.replaceAll)
        : null;
    const stringToUpperCase = fnCallBind(String.prototype.toUpperCase);
    const stringToLowerCase = fnCallBind(String.prototype.toLowerCase);
    const stringReplace = fnCallBind(String.prototype.replace);
    const stringFromCharCode = String.fromCharCode;
    const stringCoerce = String;
    const regExpTest = fnCallBind(RegExp.prototype.test);
    const BLOB_TYPE_RE = /^[\x20-\x7e]*$/;
    const reflectOwnKeys = Reflect.ownKeys;
    const reflectConstruct = Reflect.construct;
    const bootDecodeURIComponent = decodeURIComponent;
    const NativeWeakRef = typeof WeakRef === "function" ? WeakRef : undefined;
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
    const bootNumberIsNaN = Number.isNaN;
    const bootNumberIsSafeInteger = Number.isSafeInteger;
    const bootNumberParseInt = Number.parseInt;
    const bootErrorCaptureStackTrace = typeof Error.captureStackTrace === "function"
        ? Error.captureStackTrace.bind(Error)
        : null;
    const bootQueueMicrotask = typeof queueMicrotask === "function" ? queueMicrotask : null;
    const bootProtos = (() => {
        const NativeWeakMapCtor = WeakMap;
        const NativeWeakSetCtor = WeakSet;
        const NativeMapCtor = Map;
        const NativeSetCtor = Set;
        const NativePromiseCtor = Promise;
        const speciesKey = Symbol.species;
        const promiseSpeciesGetter = getOwnPropertyDescriptor(NativePromiseCtor, speciesKey).get;
        const NativeDateCtor = Date;
        const NativeRegExpCtor = RegExp;
        const NativeBigIntCtor = typeof BigInt === "function" ? BigInt : undefined;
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
            hasDefaultPromiseSpecies() {
                const ctor = getOwnPropertyDescriptor(NativePromiseCtor.prototype, "constructor");
                const species = getOwnPropertyDescriptor(NativePromiseCtor, speciesKey);
                return ctor !== undefined && hasOwn(ctor, "value") && ctor.value === NativePromiseCtor
                    && species !== undefined && hasOwn(species, "get") && species.get === promiseSpeciesGetter;
            },
            boundPromiseThen: bootPromiseThen,
            promiseResolveIntrinsic: bootPromiseResolve,
            arrayJoinIntrinsic: fnCallBind(arrayPrototype.join),
            arraySliceIntrinsic: fnCallBind(arrayPrototype.slice),
            arrayFilterIntrinsic: fnCallBind(arrayPrototype.filter),
            arrayIndexOfIntrinsic: fnCallBind(arrayPrototype.indexOf),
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
            setAdd: NativeSetCtor.prototype.add,
            setHas: NativeSetCtor.prototype.has,
            setDelete: NativeSetCtor.prototype.delete,
            setValues: NativeSetCtor.prototype.values,
            setSizeGet: fnCallBind(getOwnPropertyDescriptor(NativeSetCtor.prototype, "size").get),
            setAddIntrinsic: fnCallBind(NativeSetCtor.prototype.add),
            setHasIntrinsic: fnCallBind(NativeSetCtor.prototype.has),
            setDeleteIntrinsic: fnCallBind(NativeSetCtor.prototype.delete),
            setValuesIntrinsic: fnCallBind(NativeSetCtor.prototype.values),
            stringCharCodeAt: bootStringCharCodeAt,
            typedArrayCtors,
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
            NativeNumber: numberCoerce,
            NativeString: stringCoerce,
            NativeError: makeError,
            NativeBigInt: NativeBigIntCtor,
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
        if (typeof val === "function" && val.name) return ` Received function ${val.name}`;
        if (typeof val === "object") {
            const ctorName = val.constructor && val.constructor.name;
            return ctorName ? ` Received an instance of ${ctorName}` : " Received an instance of Object";
        }
        return ` Received type ${typeof val} (${String(val)})`;
    }

    function scheduleMicrotask(fn) {
        const wrapped = wrapAsyncCallback ? wrapAsyncCallback(fn) : fn;
        if (typeof queueMicrotask === "function") {
            queueMicrotask(wrapped);
        } else {
            Promise.resolve().then(wrapped);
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

    function readViewSlice(value) {
        if (value === null || typeof value !== "object") return null;
        try {
            if (taTagOf(value) !== undefined) {
                return new makeUint8Array(taBufferOf(value), taByteOffsetOf(value), taByteLengthOf(value));
            }
        } catch {
            // Fall through to DataView check.
        }
        try {
            const buf = dvBufferOf(value);
            return new makeUint8Array(buf, dvByteOffsetOf(value), dvByteLengthOf(value));
        } catch {
            return null;
        }
    }

    function assertString(value, name) {
        if (typeof value !== "string") {
            throw new makeTypeError(`${name} must be a string`);
        }
        return value;
    }

    function normalizeEncoding(enc, fallback = "utf8") {
        if (enc === undefined || enc === null) {
            return fallback;
        }
        if (typeof enc !== "string") {
            throw new makeTypeError("encoding must be a string");
        }
        const lower = enc.toLowerCase();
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
        switch (enc.toLowerCase()) {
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
    const MAX_BLOB_BYTES = MAX_TO_BYTES;

    function toBytes(input, encoding) {
        let bytes;
        if (typeof input === "string") {
            bytes = host.bufferDecode(input, normalizeEncoding(encoding, "utf8"));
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
        MAX_LENGTH: 4294967296,
        MAX_STRING_LENGTH: 536870888,
    });

    function bufferSizeOutOfRange(size) {
        return makeNodeError(
            makeRangeError,
            "ERR_OUT_OF_RANGE",
            `The value of "size" is out of range. It must be >= 0 and <= ${BUFFER_CONSTANTS.MAX_LENGTH}. Received ${size}`,
        );
    }

    function checkBufferOffset(buf, offset, byteLen) {
        if (typeof offset !== "number" || !numberIsInteger(offset)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"offset\" argument must be of type number");
        }
        if (offset < 0 || offset + byteLen > buf.length) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `The value of "offset" is out of range. It must be >= 0 and <= ${buf.length - byteLen}. Received ${offset}`,
            );
        }
    }

    function checkIntRange(value, min, max) {
        if (typeof value !== "number" || !numberIsInteger(value)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"value\" argument must be of type number");
        }
        if (value < min || value > max) {
            throw makeNodeError(
                makeRangeError,
                "ERR_OUT_OF_RANGE",
                `The value of "value" is out of range. It must be >= ${min} and <= ${max}. Received ${value}`,
            );
        }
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
    }

    function bufferSliceIndex(idx, len, defaultVal) {
        if (idx === undefined) return defaultVal;
        let n = Number(idx);
        if (Number.isNaN(n)) return 0;
        n = mathTrunc(n);
        if (n < 0) n += len;
        if (n < 0) return 0;
        if (n > len) return len;
        return n;
    }

    function compareByteSlices(a, aStart, aEnd, b, bStart, bEnd) {
        const aLen = aEnd - aStart;
        const bLen = bEnd - bStart;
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

    function searchBufferBytes(haystack, needle, byteOffset, dir, isUcs2) {
        const hLen = haystack.length;
        const nLen = needle.length;
        if (nLen === 0) {
            if (byteOffset === undefined) return dir > 0 ? 0 : hLen;
            let pos = mathTrunc(Number(byteOffset));
            if (Number.isNaN(pos)) pos = 0;
            if (pos < 0) pos = hLen + pos;
            if (pos < 0) return 0;
            if (pos > hLen) return hLen;
            return isUcs2 ? pos - (pos % 2) : pos;
        }
        if (nLen > hLen) return -1;
        const step = isUcs2 ? 2 : 1;
        if (dir > 0) {
            let start = byteOffset === undefined ? 0 : mathTrunc(Number(byteOffset));
            if (Number.isNaN(start)) start = 0;
            if (start < 0) start = hLen + start;
            if (start < 0) start = 0;
            if (isUcs2 && (start % 2) !== 0) start += 1;
            const limit = hLen - nLen;
            for (let i = start; i <= limit; i += step) {
                let matched = true;
                for (let j = 0; j < nLen; j++) {
                    if (haystack[i + j] !== needle[j]) {
                        matched = false;
                        break;
                    }
                }
                if (matched) return i;
            }
            return -1;
        }
        let start = byteOffset === undefined ? hLen - nLen : mathTrunc(Number(byteOffset));
        if (Number.isNaN(start)) start = hLen - nLen;
        if (start < 0) start = hLen + start;
        if (start > hLen - nLen) start = hLen - nLen;
        if (isUcs2 && (start % 2) !== 0) start -= 1;
        if (start < 0) return -1;
        for (let i = start; i >= 0; i -= step) {
            let matched = true;
            for (let j = 0; j < nLen; j++) {
                if (haystack[i + j] !== needle[j]) {
                    matched = false;
                    break;
                }
            }
            if (matched) return i;
        }
        return -1;
    }

    function bufferDataView(buf) {
        return new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    }

    function allocCheckedBuffer(size) {
        if (!numberIsInteger(size) || size < 0) {
            throw new makeRangeError("Buffer size must be a non-negative integer");
        }
        if (size > BUFFER_CONSTANTS.MAX_LENGTH) {
            throw bufferSizeOutOfRange(size);
        }
        return new BufferImpl(size);
    }

    class BufferImpl extends Uint8Array {
        constructor(arg, encodingOrOffset, length) {
            if (typeof arg === "number") {
                super(arg);
                return;
            }
            if (typeof arg === "string") {
                const enc = normalizeEncoding(encodingOrOffset === undefined ? "utf8" : encodingOrOffset, "utf8");
                const bytes = host.bufferDecode(arg, enc);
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
            if (arg !== null && typeof arg === "object" && typeof arg[Symbol.iterator] === "function") {
                const arr = makeUint8Array.from(arg);
                super(taBufferOf(arr));
                return;
            }
            if (arg === undefined) {
                throw new makeTypeError("The first argument must be of type number or string or an instance of Buffer or ArrayBuffer");
            }
            throw new makeTypeError("The first argument must be of type string, Buffer, ArrayBuffer, Array, or Array-like Object");
        }

        static from(value, encodingOrOffset, length) {
            if (typeof value === "string") {
                const enc = normalizeEncoding(encodingOrOffset, "utf8");
                const bytes = host.bufferDecode(value, enc);
                return new Buffer(taBufferOf(bytes), taByteOffsetOf(bytes), taByteLengthOf(bytes));
            }
            if (isRealArrayBuffer(value)) {
                const offset = encodingOrOffset ?? 0;
                if (length === undefined) {
                    return new Buffer(value, offset);
                }
                return new Buffer(value, offset, length);
            }
            const view = readViewSlice(value);
            if (view !== null) {
                const viewLen = taByteLengthOf(view);
                const copy = new makeUint8Array(viewLen);
                typedArraySet(copy, view);
                return new Buffer(taBufferOf(copy));
            }
            if (arrayIsArray(value) || (value !== null && typeof value === "object" && typeof value[Symbol.iterator] === "function")) {
                const arr = makeUint8Array.from(value);
                return new Buffer(taBufferOf(arr));
            }
            throw new makeTypeError("The first argument must be of type string, Buffer, ArrayBuffer, Array, or Array-like Object");
        }

        static alloc(size, fill, encoding) {
            // Throw before construction: `allocCheckedBuffer` is the allocator.
            const buf = allocCheckedBuffer(size);
            if (fill !== undefined && size > 0) {
                buf.fill(fill, 0, size, encoding);
            }
            return buf;
        }

        static allocUnsafe(size) {
            // Throw before construction: `allocCheckedBuffer` is the allocator.
            return allocCheckedBuffer(size);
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
                if (!numberIsInteger(totalLength) || totalLength < 0) {
                    throw new makeRangeError("totalLength must be a non-negative integer");
                }
                total = totalLength;
            }
            if (list.length === 0) {
                return new Buffer(0);
            }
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
                    typedArraySet(out, typedArraySubarray(item, 0, remaining), offset);
                    offset = total;
                }
            }
            return out;
        }

        static isBuffer(val) {
            return val instanceof Buffer;
        }

        static isEncoding(encoding) {
            return isKnownEncoding(encoding);
        }

        static byteLength(input, encoding) {
            if (typeof input === "string") {
                return host.bufferByteLength(input, normalizeEncoding(encoding, "utf8"));
            }
            if (ArrayBuffer.isView(input) || isRealArrayBuffer(input)) {
                return input.byteLength;
            }
            throw new makeTypeError("The \"string\" argument must be of type string or an instance of Buffer or ArrayBuffer");
        }

        static compare(buf1, buf2) {
            const v1 = readViewSlice(buf1);
            if (v1 === null || !(buf1 instanceof makeUint8Array)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "buf1" argument must be an instance of Buffer or Uint8Array.${formatArgTypeReceived(buf1)}`,
                );
            }
            const v2 = readViewSlice(buf2);
            if (v2 === null || !(buf2 instanceof makeUint8Array)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "buf2" argument must be an instance of Buffer or Uint8Array.${formatArgTypeReceived(buf2)}`,
                );
            }
            return compareByteSlices(v1, 0, v1.length, v2, 0, v2.length);
        }

        static copyBytesFrom(view, offset = 0, length) {
            if (!ArrayBuffer.isView(view)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"view\" argument must be an instance of ArrayBufferView");
            }
            const bpe = view.BYTES_PER_ELEMENT || 1;
            const totalUnits = Math.floor(view.byteLength / bpe);
            let startUnit = mathTrunc(Number(offset));
            if (Number.isNaN(startUnit) || startUnit < 0) startUnit = 0;
            if (startUnit > totalUnits) startUnit = totalUnits;
            let countUnits = length === undefined ? totalUnits - startUnit : mathTrunc(Number(length));
            if (Number.isNaN(countUnits) || countUnits < 0) countUnits = 0;
            if (startUnit + countUnits > totalUnits) countUnits = totalUnits - startUnit;
            const byteStart = view.byteOffset + startUnit * bpe;
            const byteLen = countUnits * bpe;
            const copy = new makeUint8Array(view.buffer, byteStart, byteLen);
            const out = new Buffer(byteLen);
            out.set(copy);
            return out;
        }

        toString(encoding = "utf8", start = 0, end = this.length) {
            const len = this.length;
            const s = bufferSliceIndex(start, len, 0);
            const e = bufferSliceIndex(end, len, len);
            const enc = normalizeEncoding(encoding, "utf8");
            if (s >= e) return "";
            return host.bufferEncode(this.subarray(s, e), enc);
        }

        toJSON() {
            return { type: "Buffer", data: Array.from(this) };
        }

        equals(other) {
            if (!(other instanceof makeUint8Array)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "otherBuffer" argument must be an instance of Buffer or Uint8Array.${formatArgTypeReceived(other)}`,
                );
            }
            if (this.length !== other.length) return false;
            for (let i = 0; i < this.length; i++) {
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
            if (!numberIsInteger(offset) || offset < 0 || offset > this.length) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "offset" is out of range`);
            }
            if (!numberIsInteger(length) || length < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `The value of "length" is out of range`);
            }
            const normalizedEnc = normalizeEncoding(enc, "utf8");
            const remaining = this.length - offset;
            const maxBytes = length < remaining ? length : remaining;
            if (maxBytes <= 0 || str.length === 0) return 0;
            const encoded = host.bufferDecode(str, normalizedEnc);
            if (encoded.length <= maxBytes) {
                this.set(encoded, offset);
                return encoded.length;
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
            this.set(encoded.subarray(0, writeLen), offset);
            return writeLen;
        }

        copy(target, targetStart = 0, sourceStart = 0, sourceEnd = this.length) {
            if (!(target instanceof makeUint8Array)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"target\" argument must be an instance of Buffer or Uint8Array");
            }
            let tStart = targetStart === undefined ? 0 : mathTrunc(Number(targetStart));
            let sStart = sourceStart === undefined ? 0 : mathTrunc(Number(sourceStart));
            let sEnd = sourceEnd === undefined ? this.length : mathTrunc(Number(sourceEnd));
            if (Number.isNaN(tStart) || tStart < 0) tStart = 0;
            if (Number.isNaN(sStart) || sStart < 0) sStart = 0;
            if (Number.isNaN(sEnd) || sEnd > this.length) sEnd = this.length;
            if (tStart >= target.length || sStart >= sEnd || sStart >= this.length) return 0;
            const count = Math.min(sEnd - sStart, target.length - tStart);
            target.set(this.subarray(sStart, sStart + count), tStart);
            return count;
        }

        compare(target, targetStart = 0, targetEnd, sourceStart = 0, sourceEnd) {
            if (!(target instanceof makeUint8Array)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "target" argument must be an instance of Buffer or Uint8Array.${formatArgTypeReceived(target)}`,
                );
            }
            const tLen = target.length;
            const sLen = this.length;
            const tStart = targetStart === undefined ? 0 : mathTrunc(Number(targetStart));
            const tEnd = targetEnd === undefined ? tLen : mathTrunc(Number(targetEnd));
            const sStart = sourceStart === undefined ? 0 : mathTrunc(Number(sourceStart));
            const sEnd = sourceEnd === undefined ? sLen : mathTrunc(Number(sourceEnd));
            if (tStart < 0 || tEnd > tLen || sStart < 0 || sEnd > sLen) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "compare range out of bounds");
            }
            return compareByteSlices(this, sStart, sEnd, target, tStart, tEnd);
        }

        includes(value, byteOffset, encoding) {
            return this.indexOf(value, byteOffset, encoding) !== -1;
        }

        subarray(begin, end) {
            const view = typedArraySubarray(this, begin, end);
            return new Buffer(taBufferOf(view), taByteOffsetOf(view), taByteLengthOf(view));
        }

        slice(start, end) {
            return this.subarray(start, end);
        }

        fill(value, offset = 0, end = this.length, encoding = "utf8") {
            let startIdx = offset;
            let endIdx = end;
            let enc = encoding;
            if (typeof offset === "string") {
                enc = offset;
                startIdx = 0;
                endIdx = this.length;
            } else if (typeof end === "string") {
                enc = end;
                endIdx = this.length;
            }
            const s = bufferSliceIndex(startIdx, this.length, 0);
            const e = bufferSliceIndex(endIdx, this.length, this.length);
            if (s >= e) return this;
            if (typeof value === "number") {
                super.fill(value & 0xff, s, e);
                return this;
            }
            if (typeof value === "boolean") {
                super.fill(value ? 1 : 0, s, e);
                return this;
            }
            const pattern = typeof value === "string"
                ? host.bufferDecode(value, normalizeEncoding(enc, "utf8"))
                : (value instanceof makeUint8Array ? value : Buffer.from(String(value), normalizeEncoding(enc, "utf8")));
            if (pattern.length === 0) {
                super.fill(0, s, e);
                return this;
            }
            if (pattern.length === 1) {
                super.fill(pattern[0], s, e);
                return this;
            }
            for (let pos = s; pos < e; pos += pattern.length) {
                const rem = e - pos;
                this.set(rem >= pattern.length ? pattern : pattern.subarray(0, rem), pos);
            }
            return this;
        }

        readUInt8(offset = 0) {
            checkBufferOffset(this, offset, 1);
            return this[offset];
        }
        readInt8(offset = 0) {
            checkBufferOffset(this, offset, 1);
            return (this[offset] << 24) >> 24;
        }
        readUInt16BE(offset = 0) {
            checkBufferOffset(this, offset, 2);
            return bufferDataView(this).getUint16(offset, false);
        }
        readUInt16LE(offset = 0) {
            checkBufferOffset(this, offset, 2);
            return bufferDataView(this).getUint16(offset, true);
        }
        readInt16BE(offset = 0) {
            checkBufferOffset(this, offset, 2);
            return bufferDataView(this).getInt16(offset, false);
        }
        readInt16LE(offset = 0) {
            checkBufferOffset(this, offset, 2);
            return bufferDataView(this).getInt16(offset, true);
        }
        readUInt32BE(offset = 0) {
            checkBufferOffset(this, offset, 4);
            return bufferDataView(this).getUint32(offset, false);
        }
        readUInt32LE(offset = 0) {
            checkBufferOffset(this, offset, 4);
            return bufferDataView(this).getUint32(offset, true);
        }
        readInt32BE(offset = 0) {
            checkBufferOffset(this, offset, 4);
            return bufferDataView(this).getInt32(offset, false);
        }
        readInt32LE(offset = 0) {
            checkBufferOffset(this, offset, 4);
            return bufferDataView(this).getInt32(offset, true);
        }
        readBigUInt64BE(offset = 0) {
            checkBufferOffset(this, offset, 8);
            return bufferDataView(this).getBigUint64(offset, false);
        }
        readBigUInt64LE(offset = 0) {
            checkBufferOffset(this, offset, 8);
            return bufferDataView(this).getBigUint64(offset, true);
        }
        readBigInt64BE(offset = 0) {
            checkBufferOffset(this, offset, 8);
            return bufferDataView(this).getBigInt64(offset, false);
        }
        readBigInt64LE(offset = 0) {
            checkBufferOffset(this, offset, 8);
            return bufferDataView(this).getBigInt64(offset, true);
        }
        readFloatBE(offset = 0) {
            checkBufferOffset(this, offset, 4);
            return bufferDataView(this).getFloat32(offset, false);
        }
        readFloatLE(offset = 0) {
            checkBufferOffset(this, offset, 4);
            return bufferDataView(this).getFloat32(offset, true);
        }
        readDoubleBE(offset = 0) {
            checkBufferOffset(this, offset, 8);
            return bufferDataView(this).getFloat64(offset, false);
        }
        readDoubleLE(offset = 0) {
            checkBufferOffset(this, offset, 8);
            return bufferDataView(this).getFloat64(offset, true);
        }

        writeUInt8(value, offset = 0) {
            checkIntRange(value, 0, 255);
            checkBufferOffset(this, offset, 1);
            this[offset] = value;
            return offset + 1;
        }
        writeInt8(value, offset = 0) {
            checkIntRange(value, -128, 127);
            checkBufferOffset(this, offset, 1);
            this[offset] = value & 0xff;
            return offset + 1;
        }
        writeUInt16BE(value, offset = 0) {
            checkIntRange(value, 0, 65535);
            checkBufferOffset(this, offset, 2);
            bufferDataView(this).setUint16(offset, value, false);
            return offset + 2;
        }
        writeUInt16LE(value, offset = 0) {
            checkIntRange(value, 0, 65535);
            checkBufferOffset(this, offset, 2);
            bufferDataView(this).setUint16(offset, value, true);
            return offset + 2;
        }
        writeInt16BE(value, offset = 0) {
            checkIntRange(value, -32768, 32767);
            checkBufferOffset(this, offset, 2);
            bufferDataView(this).setInt16(offset, value, false);
            return offset + 2;
        }
        writeInt16LE(value, offset = 0) {
            checkIntRange(value, -32768, 32767);
            checkBufferOffset(this, offset, 2);
            bufferDataView(this).setInt16(offset, value, true);
            return offset + 2;
        }
        writeUInt32BE(value, offset = 0) {
            checkIntRange(value, 0, 4294967295);
            checkBufferOffset(this, offset, 4);
            bufferDataView(this).setUint32(offset, value, false);
            return offset + 4;
        }
        writeUInt32LE(value, offset = 0) {
            checkIntRange(value, 0, 4294967295);
            checkBufferOffset(this, offset, 4);
            bufferDataView(this).setUint32(offset, value, true);
            return offset + 4;
        }
        writeInt32BE(value, offset = 0) {
            checkIntRange(value, -2147483648, 2147483647);
            checkBufferOffset(this, offset, 4);
            bufferDataView(this).setInt32(offset, value, false);
            return offset + 4;
        }
        writeInt32LE(value, offset = 0) {
            checkIntRange(value, -2147483648, 2147483647);
            checkBufferOffset(this, offset, 4);
            bufferDataView(this).setInt32(offset, value, true);
            return offset + 4;
        }
        writeBigUInt64BE(value, offset = 0) {
            checkBigIntRange(value, 0n, 18446744073709551615n);
            checkBufferOffset(this, offset, 8);
            bufferDataView(this).setBigUint64(offset, value, false);
            return offset + 8;
        }
        writeBigUInt64LE(value, offset = 0) {
            checkBigIntRange(value, 0n, 18446744073709551615n);
            checkBufferOffset(this, offset, 8);
            bufferDataView(this).setBigUint64(offset, value, true);
            return offset + 8;
        }
        writeBigInt64BE(value, offset = 0) {
            checkBigIntRange(value, -9223372036854775808n, 9223372036854775807n);
            checkBufferOffset(this, offset, 8);
            bufferDataView(this).setBigInt64(offset, value, false);
            return offset + 8;
        }
        writeBigInt64LE(value, offset = 0) {
            checkBigIntRange(value, -9223372036854775808n, 9223372036854775807n);
            checkBufferOffset(this, offset, 8);
            bufferDataView(this).setBigInt64(offset, value, true);
            return offset + 8;
        }
        writeFloatBE(value, offset = 0) {
            checkBufferOffset(this, offset, 4);
            bufferDataView(this).setFloat32(offset, Number(value), false);
            return offset + 4;
        }
        writeFloatLE(value, offset = 0) {
            checkBufferOffset(this, offset, 4);
            bufferDataView(this).setFloat32(offset, Number(value), true);
            return offset + 4;
        }
        writeDoubleBE(value, offset = 0) {
            checkBufferOffset(this, offset, 8);
            bufferDataView(this).setFloat64(offset, Number(value), false);
            return offset + 8;
        }
        writeDoubleLE(value, offset = 0) {
            checkBufferOffset(this, offset, 8);
            bufferDataView(this).setFloat64(offset, Number(value), true);
            return offset + 8;
        }

        swap16() {
            const len = this.length;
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
            const len = this.length;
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
            const len = this.length;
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
        const haystack = readViewSlice(self);
        if (haystack === null) {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "buffer" argument must be an instance of Buffer, TypedArray, or DataView.${formatArgTypeReceived(self)}`,
            );
        }
        let enc = "utf8";
        let offset = byteOffset;
        if (typeof byteOffset === "string") {
            enc = byteOffset;
            offset = dir > 0 ? 0 : undefined;
        } else if (encoding !== undefined) {
            enc = encoding;
        }
        if (typeof value === "number") {
            const needle = new makeUint8Array(1);
            needle[0] = value & 0xff;
            return searchBufferBytes(haystack, needle, offset, dir, false);
        }
        if (typeof value === "string") {
            const normEnc = normalizeEncoding(enc, "utf8");
            const needle = host.bufferDecode(value, normEnc);
            return searchBufferBytes(haystack, needle, offset, dir, normEnc === "utf16le");
        }
        if (value instanceof makeUint8Array) {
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

    function Buffer(arg, encodingOrOffset, length) {
        const args = [arg];
        if (encodingOrOffset !== undefined) args.push(encodingOrOffset);
        if (length !== undefined) args.push(length);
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
    defineEnumerableData(Buffer, "poolSize", 8 * 1024);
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

    function toBuffer(u8) {
        if (u8 instanceof Buffer) return u8;
        return new Buffer(u8.buffer, u8.byteOffset, u8.byteLength);
    }

    const blobState = new makeWeakMap();

    function getBlobState(blob) {
        return blob && typeof blob === "object" ? weakMapGet(blobState, blob) : undefined;
    }

    function normalizeBlobType(rawTypeVal) {
        const rawType = rawTypeVal === undefined ? "" : stringToLowerCase(stringCoerce(rawTypeVal));
        return regExpTest(BLOB_TYPE_RE, rawType) ? rawType : "";
    }

    class Blob {
        constructor(sources = [], options = {}) {
            if (sources !== undefined && sources !== null && typeof sources[symbolIterator] !== "function") {
                throw new makeTypeError("Blob sources must be iterable");
            }
            const opts = options && typeof options === "object" ? options : {};
            const type = normalizeBlobType(ownOpt(opts, "type"));
            const parts = [];
            let total = 0;
            const pushPart = (part) => {
                let bytes;
                const partState = getBlobState(part);
                if (partState !== undefined) {
                    bytes = partState.bytes;
                } else if (typeof part === "string") {
                    bytes = host.bufferDecode(part, "utf8");
                } else {
                    const view = readViewSlice(part);
                    if (view !== null) {
                        const vLen = taByteLengthOf(view);
                        if (vLen > MAX_TO_BYTES - total) {
                            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "Blob exceeds maximum size");
                        }
                        bytes = new makeUint8Array(vLen);
                        typedArraySet(bytes, view);
                    } else if (isRealArrayBuffer(part)) {
                        bytes = copyArrayBufferBytes(part, MAX_TO_BYTES - total);
                    } else {
                        bytes = host.bufferDecode(stringCoerce(part), "utf8");
                    }
                }
                const bLen = taByteLengthOf(bytes);
                if (bLen > MAX_TO_BYTES - total) {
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
            if (sources) {
                for (const part of sources) {
                    pushPart(part);
                }
            }
            const merged = new makeUint8Array(total);
            let offset = 0;
            for (let i = 0; i < parts.length; i++) {
                const p = parts[i];
                typedArraySet(merged, p, offset);
                offset += taByteLengthOf(p);
            }
            weakMapSet(blobState, this, { bytes: merged, type });
        }

        get size() {
            const state = getBlobState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return taByteLengthOf(state.bytes);
        }

        get type() {
            const state = getBlobState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return state.type;
        }

        async arrayBuffer() {
            const state = getBlobState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return toArrayBufferCopy(state.bytes);
        }

        async bytes() {
            const state = getBlobState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return copyUint8ArrayExact(state.bytes);
        }

        async text() {
            const state = getBlobState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return host.bufferEncode(state.bytes, "utf8");
        }

        slice(start = 0, end = undefined, contentType = "") {
            const state = getBlobState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            const len = taByteLengthOf(state.bytes);
            let s = start === undefined ? 0 : numberCoerce(start);
            s = Number.isNaN(s) ? 0 : mathTrunc(s);
            let e = end === undefined ? len : numberCoerce(end);
            e = Number.isNaN(e) ? 0 : mathTrunc(e);
            if (s < 0) s = len + s < 0 ? 0 : len + s;
            else if (s > len) s = len;
            if (e < 0) e = len + e < 0 ? 0 : len + e;
            else if (e > len) e = len;
            const sliceLen = s < e ? (e - s) : 0;
            const copy = new makeUint8Array(sliceLen);
            if (sliceLen > 0) {
                typedArraySet(
                    copy,
                    new makeUint8Array(taBufferOf(state.bytes), taByteOffsetOf(state.bytes) + s, sliceLen),
                );
            }
            return createBlobFromPrivateBytes(copy, contentType);
        }

        stream() {
            const state = getBlobState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            const bytes = copyUint8ArrayExact(state.bytes);
            return new ReadableStream({
                start(controller) {
                    if (taByteLengthOf(bytes) > 0) {
                        controller.enqueue(bytes);
                    }
                    controller.close();
                },
            });
        }
    }

    const blobPrototype = Blob.prototype;

    function createBlobFromPrivateBytes(bytes, type = "") {
        if (taByteLengthOf(bytes) > MAX_BLOB_BYTES) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "Blob exceeds maximum size");
        }
        const obj = objectCreate(blobPrototype);
        weakMapSet(blobState, obj, {
            bytes,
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
        if (taByteLengthOf(bytes) > MAX_BLOB_BYTES) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "Blob exceeds maximum size");
        }
        const obj = objectCreate(filePrototype);
        weakMapSet(blobState, obj, {
            bytes,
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

    function atobFn(data) {
        const str = String(data).replace(/[\t\n\f\r ]+/g, "");
        if ((str.length % 4) === 1) {
            throw makeNodeError(makeError, "ERR_INVALID_CHARACTER", "Invalid character in base64 string");
        }
        const bytes = host.bufferDecode(str, "base64");
        return host.bufferEncode(bytes, "latin1");
    }

    function btoaFn(data) {
        const str = String(data);
        for (let i = 0; i < str.length; i++) {
            if (str.charCodeAt(i) > 0xff) {
                throw makeNodeError(makeError, "ERR_INVALID_CHARACTER", "The string to be encoded contains characters outside of the Latin1 range.");
            }
        }
        const bytes = host.bufferDecode(str, "latin1");
        return host.bufferEncode(bytes, "base64");
    }

    function isUtf8(input) {
        const view = readViewSlice(input);
        if (view !== null) return host.bufferIsUtf8(view);
        if (isRealArrayBuffer(input)) return host.bufferIsUtf8(new makeUint8Array(input));
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"input\" argument must be an instance of ArrayBuffer or ArrayBufferView");
    }

    function isAscii(input) {
        const view = readViewSlice(input);
        if (view !== null) return host.bufferIsAscii(view);
        if (isRealArrayBuffer(input)) return host.bufferIsAscii(new makeUint8Array(input));
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"input\" argument must be an instance of ArrayBuffer or ArrayBufferView");
    }

    const bufferMod = Object.freeze({
        Buffer,
        SlowBuffer,
        Blob,
        atob: atobFn,
        btoa: btoaFn,
        isUtf8,
        isAscii,
        constants: BUFFER_CONSTANTS,
    });

    // -------------------------------------------------------------------------
    // node:url
    // -------------------------------------------------------------------------
    const urlState = new makeWeakMap();

    function getUrlState(url) {
        const st = url && typeof url === "object" ? weakMapGet(urlState, url) : undefined;
        if (!st) throw new makeTypeError("Illegal invocation");
        return st;
    }

    function updateUrlState(url, component, value) {
        const st = getUrlState(url);
        const next = host.urlUpdate(st.parsed.href, component, String(value));
        st.parsed = next;
        if (component === "search" || component === "href") {
            const pState = getSearchParamsState(st.searchParams);
            if (pState) pState.entries = parseQueryPairs(next.search);
        }
    }

    function syncUrlFromParams(url) {
        const st = getUrlState(url);
        const serialized = st.searchParams.toString();
        const next = host.urlUpdate(st.parsed.href, "search", serialized ? `?${serialized}` : "");
        st.parsed = next;
    }

    function encodeFormComponent(str) {
        return encodeURIComponent(str)
            .replace(/%20/g, "+")
            .replace(/[!'()~*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
    }

    function decodeFormComponent(str) {
        return bootDecodeURIComponent(str.replace(/\+/g, " "));
    }

    function parseQueryPairs(query) {
        const pairs = [];
        if (!query) return pairs;
        const raw = stringStartsWith(query, "?") ? stringSlice(query, 1) : query;
        if (!raw) return pairs;
        let start = 0;
        while (start < raw.length) {
            let amp = stringIndexOf(raw, "&", start);
            if (amp === -1) amp = raw.length;
            const part = stringSlice(raw, start, amp);
            start = amp + 1;
            if (part === "") continue;
            const eq = stringIndexOf(part, "=");
            if (eq === -1) {
                pairs.push([decodeFormComponent(part), ""]);
            } else {
                pairs.push([
                    decodeFormComponent(stringSlice(part, 0, eq)),
                    decodeFormComponent(stringSlice(part, eq + 1)),
                ]);
            }
        }
        return pairs;
    }

    const searchParamsState = new makeWeakMap();

    function getSearchParamsState(params) {
        return params && typeof params === "object" ? weakMapGet(searchParamsState, params) : undefined;
    }

    function getSearchParamsEntries(params) {
        const st = getSearchParamsState(params);
        return st ? st.entries : null;
    }

    class URLSearchParams {
        constructor(init = "") {
            const entries = [];
            weakMapSet(searchParamsState, this, { entries, owner: null });
            if (init === undefined || init === null || init === "") {
                return;
            }
            const state = weakMapGet(searchParamsState, this);
            if (typeof init === "string") {
                state.entries = parseQueryPairs(init);
            } else {
                const otherEntries = getSearchParamsEntries(init);
                if (otherEntries !== null) {
                    for (const [k, v] of otherEntries) {
                        state.entries.push([k, v]);
                    }
                } else if (Array.isArray(init)) {
                    for (const pair of init) {
                        if (!Array.isArray(pair) || pair.length !== 2) {
                            throw new TypeError("URLSearchParams sequence initializer elements must be [name, value] pairs");
                        }
                        state.entries.push([String(pair[0]), String(pair[1])]);
                    }
                } else if (typeof init === "object") {
                    if (typeof init[Symbol.iterator] === "function") {
                        for (const pair of init) {
                            if (!pair || typeof pair[Symbol.iterator] !== "function") {
                                throw new TypeError("URLSearchParams iterable elements must be [name, value] pairs");
                            }
                            const arr = Array.from(pair);
                            if (arr.length !== 2) {
                                throw new TypeError("URLSearchParams iterable elements must have length 2");
                            }
                            state.entries.push([String(arr[0]), String(arr[1])]);
                        }
                    } else {
                        for (const key of objectKeys(init)) {
                            state.entries.push([String(key), String(init[key])]);
                        }
                    }
                } else {
                    state.entries = parseQueryPairs(String(init));
                }
            }
        }

        _notify() {
            const state = getSearchParamsState(this);
            if (state && state.owner) {
                syncUrlFromParams(state.owner);
            }
        }

        get size() {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return state.entries.length;
        }

        append(name, value) {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            state.entries.push([String(name), String(value)]);
            this._notify();
        }

        delete(name, value) {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            const key = String(name);
            if (value === undefined) {
                state.entries = state.entries.filter(([k]) => k !== key);
            } else {
                const val = String(value);
                state.entries = state.entries.filter(([k, v]) => !(k === key && v === val));
            }
            this._notify();
        }

        get(name) {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            const key = String(name);
            for (const [k, v] of state.entries) {
                if (k === key) return v;
            }
            return null;
        }

        getAll(name) {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            const key = String(name);
            const out = [];
            for (const [k, v] of state.entries) {
                if (k === key) out.push(v);
            }
            return out;
        }

        has(name, value) {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            const key = String(name);
            if (value === undefined) {
                return state.entries.some(([k]) => k === key);
            }
            const val = String(value);
            return state.entries.some(([k, v]) => k === key && v === val);
        }

        set(name, value) {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            const key = String(name);
            const val = String(value);
            let replaced = false;
            const next = [];
            for (const pair of state.entries) {
                if (pair[0] === key) {
                    if (!replaced) {
                        next.push([key, val]);
                        replaced = true;
                    }
                } else {
                    next.push(pair);
                }
            }
            if (!replaced) next.push([key, val]);
            state.entries = next;
            this._notify();
        }

        sort() {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            state.entries.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
            this._notify();
        }

        *keys() {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            for (const [k] of state.entries) yield k;
        }

        *values() {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            for (const [, v] of state.entries) yield v;
        }

        *entries() {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            for (const pair of state.entries) yield [pair[0], pair[1]];
        }

        [Symbol.iterator]() {
            return this.entries();
        }

        forEach(callback, thisArg) {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            if (typeof callback !== "function") {
                throw new TypeError("callback must be a function");
            }
            for (const [k, v] of state.entries) {
                callback.call(thisArg, v, k, this);
            }
        }

        toString() {
            const state = getSearchParamsState(this);
            if (!state) throw new makeTypeError("Illegal invocation");
            return state.entries
                .map(([k, v]) => `${encodeFormComponent(k)}=${encodeFormComponent(v)}`)
                .join("&");
        }
    }

    class URL {
        constructor(input, base) {
            if (arguments.length < 1) {
                throw new TypeError("URL constructor requires at least 1 argument");
            }
            const rawInput = String(input);
            const rawBase = base === undefined ? undefined : String(base);
            const parsed = host.urlParse(rawInput, rawBase);
            const params = new URLSearchParams(parsed.search);
            const pState = getSearchParamsState(params);
            if (pState) pState.owner = this;
            weakMapSet(urlState, this, { parsed, searchParams: params });
        }

        get href() { return getUrlState(this).parsed.href; }
        set href(val) { updateUrlState(this, "href", val); }

        get origin() { return getUrlState(this).parsed.origin; }

        get protocol() { return getUrlState(this).parsed.protocol; }
        set protocol(val) { updateUrlState(this, "protocol", val); }

        get username() { return getUrlState(this).parsed.username; }
        set username(val) { updateUrlState(this, "username", val); }

        get password() { return getUrlState(this).parsed.password; }
        set password(val) { updateUrlState(this, "password", val); }

        get host() { return getUrlState(this).parsed.host; }
        set host(val) { updateUrlState(this, "host", val); }

        get hostname() { return getUrlState(this).parsed.hostname; }
        set hostname(val) { updateUrlState(this, "hostname", val); }

        get port() { return getUrlState(this).parsed.port; }
        set port(val) { updateUrlState(this, "port", val); }

        get pathname() { return getUrlState(this).parsed.pathname; }
        set pathname(val) { updateUrlState(this, "pathname", val); }

        get search() { return getUrlState(this).parsed.search; }
        set search(val) { updateUrlState(this, "search", val); }

        get searchParams() { return getUrlState(this).searchParams; }

        get hash() { return getUrlState(this).parsed.hash; }
        set hash(val) { updateUrlState(this, "hash", val); }

        toString() { return getUrlState(this).parsed.href; }
        toJSON() { return getUrlState(this).parsed.href; }

        static canParse(input, base) {
            try {
                host.urlParse(String(input), base === undefined ? undefined : String(base));
                return true;
            } catch {
                return false;
            }
        }

        static parse(input, base) {
            try {
                return new URL(input, base);
            } catch {
                return null;
            }
        }
    }

    function fileURLToPath(url) {
        const str = url instanceof URL ? url.href : assertString(url, "url");
        return host.urlFileToPath(str);
    }

    function pathToFileURL(p) {
        const urlStr = host.urlPathToFile(assertString(p, "path"));
        return new URL(urlStr);
    }

    const urlMod = {
        fileURLToPath,
        pathToFileURL,
        URL,
        URLSearchParams,
    };

    // -------------------------------------------------------------------------
    // node:path, node:path/posix, node:path/win32
    // -------------------------------------------------------------------------
    function validateFormatObj(obj) {
        if (obj === null || typeof obj !== "object") {
            throw new TypeError("The \"pathObject\" argument must be of type object");
        }
        const out = objectCreate(null);
        for (const key of ["root", "dir", "base", "ext", "name"]) {
            const val = ownOpt(obj, key);
            if (val !== undefined) {
                if (typeof val !== "string") {
                    throw new TypeError(`pathObject.${key} must be a string`);
                }
                out[key] = val;
            }
        }
        return out;
    }

    const pathInfo = host.pathInfo();

    function makePathDialect(isWin) {
        const sep = isWin ? "\\" : "/";
        const delimiter = isWin ? ";" : ":";
        return {
            sep,
            delimiter,
            join(...paths) {
                for (let i = 0; i < paths.length; i++) {
                    assertString(paths[i], "path");
                }
                return host.pathJoin(isWin, paths);
            },
            resolve(...paths) {
                for (let i = 0; i < paths.length; i++) {
                    assertString(paths[i], "path");
                }
                return host.pathResolve(isWin, paths);
            },
            normalize(p) {
                return host.pathNormalize(isWin, assertString(p, "path"));
            },
            relative(from, to) {
                return host.pathRelative(isWin, assertString(from, "from"), assertString(to, "to"));
            },
            dirname(p) {
                return host.pathDirname(isWin, assertString(p, "path"));
            },
            basename(p, suffix) {
                return host.pathBasename(
                    isWin,
                    assertString(p, "path"),
                    suffix === undefined ? undefined : assertString(suffix, "suffix"),
                );
            },
            extname(p) {
                return host.pathExtname(isWin, assertString(p, "path"));
            },
            parse(p) {
                return host.pathParse(isWin, assertString(p, "path"));
            },
            format(obj) {
                return host.pathFormat(isWin, validateFormatObj(obj));
            },
            isAbsolute(p) {
                return host.pathIsAbsolute(isWin, assertString(p, "path"));
            },
            matchesGlob(p, pattern) {
                return host.pathMatchesGlob(isWin, assertString(p, "path"), assertString(pattern, "pattern"));
            },
            toNamespacedPath(p) {
                return host.pathToNamespacedPath(isWin, assertString(p, "path"));
            },
        };
    }

    const pathPosix = makePathDialect(false);
    const pathWin32 = makePathDialect(true);
    pathPosix.posix = pathPosix;
    pathPosix.win32 = pathWin32;
    pathWin32.posix = pathPosix;
    pathWin32.win32 = pathWin32;
    Object.freeze(pathPosix);
    Object.freeze(pathWin32);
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
        const username = String(info.username);
        const homedirValue = String(info.homedir);
        const shell = info.shell === undefined || info.shell === null ? null : String(info.shell);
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
            const name = String(row.name);
            if (!out[name]) out[name] = [];
            const entry = {
                address: String(row.address),
                netmask: String(row.netmask),
                family: String(row.family),
                mac: String(row.mac),
                internal: Boolean(row.internal),
                cidr: row.cidr === undefined || row.cidr === null ? null : String(row.cidr),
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
            host.cryptoCipherSetPadding(this._handle, Boolean(autoPadding));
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
        const totalUnits = Math.floor(view.byteLength / bpe);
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
            slice: typedArraySubarray(view, offUnits * bpe, (offUnits + sizeUnits) * bpe),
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
    const keyObjectMaterial = new WeakMap();
    const keyObjectMeta = new WeakMap();

    function copyKeyBytes(bytes) {
        const out = new makeUint8Array(bytes.length);
        typedArraySet(out, bytes);
        return out;
    }

    function looksLikePem(text) {
        return typeof text === "string" && text.includes("-----BEGIN ") && text.includes("-----END ");
    }

    function pemKind(text) {
        if (text.includes("PRIVATE KEY")) return "private";
        if (text.includes("PUBLIC KEY") || text.includes("CERTIFICATE")) return "public";
        return undefined;
    }

    function asymmetricTypeFromPem(text) {
        if (text.includes("BEGIN RSA PRIVATE KEY") || text.includes("BEGIN RSA PUBLIC KEY")) return "rsa";
        if (text.includes("BEGIN EC PRIVATE KEY") || text.includes("BEGIN EC PUBLIC KEY")) return "ec";
        return undefined;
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
            keyObjectMaterial.set(this, stored);
            keyObjectMeta.set(this, {
                type,
                asymmetricKeyType: type === "secret" ? undefined : (meta && meta.asymmetricKeyType) || undefined,
                asymmetricKeyDetails: type === "secret" ? undefined : (meta && meta.asymmetricKeyDetails) || undefined,
                symmetricKeySize: type === "secret" ? stored.length : undefined,
            });
        }

        get type() {
            const meta = keyObjectMeta.get(this);
            return meta ? meta.type : undefined;
        }

        get asymmetricKeyType() {
            const meta = keyObjectMeta.get(this);
            return meta ? meta.asymmetricKeyType : undefined;
        }

        get asymmetricKeyDetails() {
            const meta = keyObjectMeta.get(this);
            return meta ? meta.asymmetricKeyDetails : undefined;
        }

        get symmetricKeySize() {
            const meta = keyObjectMeta.get(this);
            return meta ? meta.symmetricKeySize : undefined;
        }

        export(options) {
            const stored = keyObjectMaterial.get(this);
            if (!stored) {
                throw makeNodeError(makeError, "ERR_CRYPTO_INVALID_KEY_OBJECT", "Invalid key object");
            }
            const encoding = options && typeof options === "object" ? ownOpt(options, "encoding") : undefined;
            if (this.type === "secret") {
                if (encoding === undefined || encoding === null || encoding === "buffer") {
                    return toBuffer(copyKeyBytes(stored));
                }
                return host.bufferEncode(stored, normalizeEncoding(encoding));
            }
            const format = options && typeof options === "object" ? ownOpt(options, "format") : undefined;
            if (format !== undefined && format !== "pem") {
                throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", "KeyObject export format " + format + " is not implemented");
            }
            if (encoding === undefined || encoding === null || encoding === "utf8") {
                return host.bufferEncode(stored, "utf8");
            }
            if (encoding === "buffer") return toBuffer(copyKeyBytes(stored));
            return host.bufferEncode(stored, normalizeEncoding(encoding));
        }

        equals(other) {
            if (!(other instanceof KeyObject)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"otherKey\" argument must be an instance of KeyObject",
                );
            }
            if (other.type !== this.type) return false;
            const a = keyObjectMaterial.get(this);
            const b = keyObjectMaterial.get(other);
            if (!a || !b || a.length !== b.length) return false;
            return host.cryptoTimingSafeEqual(a, b);
        }
    }

    function keyMaterialBytes(key, encoding) {
        if (key instanceof KeyObject) {
            const stored = keyObjectMaterial.get(key);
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

    function createAsymmetricKey(key, expectedType) {
        if (key instanceof KeyObject) {
            if (expectedType === "public" && key.type === "private") {
                throw makeNodeError(
                    makeError,
                    "ERR_NOT_IMPLEMENTED",
                    "deriving a public key from a private key is not implemented",
                );
            }
            if (key.type !== expectedType) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "key type does not match " + expectedType);
            }
            return key;
        }
        let material = key;
        let format;
        if (material && typeof material === "object" && !(material instanceof Uint8Array) && !isRealArrayBuffer(material)) {
            format = ownOpt(material, "format");
            const inner = ownOpt(material, "key");
            if (inner !== undefined) material = inner;
        }
        let text;
        if (typeof material === "string") {
            text = material;
        } else {
            const bytes = toBytes(material, "utf8");
            text = host.bufferEncode(bytes, "utf8");
        }
        if (!looksLikePem(text)) {
            throw makeNodeError(makeError, "ERR_INVALID_ARG_VALUE", "key is not PEM encoded");
        }
        const kind = pemKind(text);
        if (expectedType === "private" && kind !== "private") {
            throw makeNodeError(makeError, "ERR_INVALID_ARG_VALUE", "key is not a private key");
        }
        if (expectedType === "public" && kind === "private") {
            throw makeNodeError(
                makeError,
                "ERR_NOT_IMPLEMENTED",
                "deriving a public key from a private key is not implemented",
            );
        }
        if (expectedType === "public" && kind !== "public") {
            throw makeNodeError(makeError, "ERR_INVALID_ARG_VALUE", "key is not a public key");
        }
        const bytes = host.bufferDecode(text, "utf8");
        if (bytes.length > MAX_TO_BYTES) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "data exceeds maximum length of 67108864 bytes");
        }
        return new KeyObject(KEY_OBJECT_BRAND, expectedType, bytes, {
            asymmetricKeyType: asymmetricTypeFromPem(text),
            asymmetricKeyDetails: undefined,
            format,
        });
    }

    function createPrivateKeyFn(key) {
        return createAsymmetricKey(key, "private");
    }

    function createPublicKeyFn(key) {
        return createAsymmetricKey(key, "public");
    }

    function acceptCryptoKey(key) {
        if (key instanceof KeyObject) return keyMaterialBytes(key);
        if (key && typeof key === "object" && key.key instanceof KeyObject) return keyMaterialBytes(key.key);
        if (key && typeof key === "object" && ownOpt(key, "key") !== undefined && !(key instanceof Uint8Array)) {
            return keyMaterialBytes(ownOpt(key, "key"));
        }
        return keyMaterialBytes(key);
    }

    function notImplementedCrypto(name) {
        throw makeNodeError(makeError, "ERR_NOT_IMPLEMENTED", name + " is not implemented");
    }

    function createSignFn(algorithm) {
        assertString(algorithm, "algorithm");
        const chunks = [];
        return {
            update(data, encoding) {
                chunks.push(toBytes(data, encoding === undefined ? "utf8" : encoding));
                return this;
            },
            sign(key, _encoding) {
                acceptCryptoKey(key);
                notImplementedCrypto("crypto.sign");
            },
        };
    }

    function createVerifyFn(algorithm) {
        assertString(algorithm, "algorithm");
        const chunks = [];
        return {
            update(data, encoding) {
                chunks.push(toBytes(data, encoding === undefined ? "utf8" : encoding));
                return this;
            },
            verify(key, _signature, _encoding) {
                acceptCryptoKey(key);
                notImplementedCrypto("crypto.verify");
            },
        };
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

    const cryptoKeySlots = new makeWeakMap();
    const cryptoKeyRawBytes = new makeWeakMap();
    const setHas = fnCallBind(makeSet.prototype.has);
    const setAdd = fnCallBind(makeSet.prototype.add);

    function normalizeWebAlgName(alg) {
        if (typeof alg === "string") return stringToUpperCase(alg);
        if (alg && typeof alg === "object" && typeof alg.name === "string") {
            return stringToUpperCase(alg.name);
        }
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "algorithm must be a string or object with name");
    }

    function normalizeWebHashName(hashAlg) {
        return stringToLowerCase(stringReplace(normalizeWebAlgName(hashAlg), "-", ""));
    }

    const WEB_CRYPTO_HASH_NAMES = objectFreeze({
        SHA1: "SHA-1",
        SHA256: "SHA-256",
        SHA384: "SHA-384",
        SHA512: "SHA-512",
    });

    const WEB_CRYPTO_ALG_POLICY = objectFreeze({
        HMAC: objectFreeze({
            allowedUsages: new makeSet(["sign", "verify"]),
            allowGenerate: true,
            requireExtractableFalse: false,
        }),
        "AES-GCM": objectFreeze({
            allowedUsages: new makeSet(["encrypt", "decrypt"]),
            allowGenerate: true,
            requireExtractableFalse: false,
        }),
        "AES-CBC": objectFreeze({
            allowedUsages: new makeSet(["encrypt", "decrypt"]),
            allowGenerate: true,
            requireExtractableFalse: false,
        }),
        HKDF: objectFreeze({
            allowedUsages: new makeSet(["deriveBits", "deriveKey"]),
            allowGenerate: false,
            requireExtractableFalse: true,
        }),
        PBKDF2: objectFreeze({
            allowedUsages: new makeSet(["deriveBits", "deriveKey"]),
            allowGenerate: false,
            requireExtractableFalse: true,
        }),
    });

    function normalizeWebHashAlgDict(hashAlg) {
        const raw = stringReplace(normalizeWebAlgName(hashAlg), /-/g, "");
        const name = ownOpt(WEB_CRYPTO_HASH_NAMES, raw);
        if (name === undefined) {
            throw makeNodeError(
                makeError,
                "NotSupportedError",
                `Unsupported digest algorithm: ${normalizeWebAlgName(hashAlg)}`,
            );
        }
        return objectFreeze({ name });
    }

    function isHostSupportedWebHash(hashAlg) {
        const raw = stringReplace(normalizeWebAlgName(hashAlg), /-/g, "");
        return raw === "SHA256" || raw === "SHA384" || raw === "SHA512";
    }

    function toArrayBufferCopy(u8) {
        const off = taByteOffsetOf(u8);
        const len = taByteLengthOf(u8);
        const dst = new makeArrayBuffer(len);
        if (len > 0) {
            typedArraySet(new makeUint8Array(dst), new makeUint8Array(taBufferOf(u8), off, len));
        }
        return dst;
    }

    const kWebCryptoConstruct = Symbol("webCryptoConstruct");

    function cloneWebKeyAlgorithm(alg) {
        const copy = objectCreate(Object.prototype);
        const keys = objectKeys(alg);
        for (let i = 0; i < keys.length; i++) {
            const k = keys[i];
            const v = alg[k];
            if (k === "hash" && v !== null && typeof v === "object") {
                const hCopy = objectCreate(Object.prototype);
                defineDataProp(hCopy, "name", v.name);
                objectFreeze(hCopy);
                defineDataProp(copy, k, hCopy);
            } else {
                defineDataProp(copy, k, v);
            }
        }
        return objectFreeze(copy);
    }

    function freezeUsagesCopy(usages) {
        const arr = [];
        const len = usages.length;
        for (let i = 0; i < len; i++) {
            objectDefineProperty(arr, i, {
                value: usages[i],
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }
        return objectFreeze(arr);
    }

    function normalizeKeyUsages(algName, keyUsages, extractable, isGenerate) {
        const policy = ownOpt(WEB_CRYPTO_ALG_POLICY, algName);
        if (!policy) {
            throw makeNodeError(makeError, "NotSupportedError", `Unsupported algorithm: ${algName}`);
        }
        if (isGenerate && !policy.allowGenerate) {
            throw makeNodeError(makeError, "NotSupportedError", `Unsupported generateKey algorithm: ${algName}`);
        }
        if (policy.requireExtractableFalse && !!extractable) {
            throw makeNodeError(makeError, "SyntaxError", `${algName} keys must not be extractable`);
        }
        if (keyUsages === null || keyUsages === undefined) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "keyUsages must be iterable");
        }
        const seen = new makeSet();
        const out = [];
        const addUsage = (item) => {
            const u = stringCoerce(item);
            if (!setHas(policy.allowedUsages, u)) {
                throw makeNodeError(makeError, "SyntaxError", `Unsupported key usage ${u} for ${algName}`);
            }
            if (!setHas(seen, u)) {
                setAdd(seen, u);
                objectDefineProperty(out, out.length, {
                    value: u,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
        };
        // Plain ordinary arrays use indexed iteration so ambient
        // `Array.prototype[Symbol.iterator]` poisoning cannot widen permissions,
        // while explicit own iterators and non-Array iterables honor `for..of`.
        if (
            arrayIsArray(keyUsages)
            && getPrototypeOf(keyUsages) === arrayPrototype
            && !hasOwn(keyUsages, symbolIterator)
        ) {
            const len = keyUsages.length;
            for (let i = 0; i < len; i++) {
                addUsage(keyUsages[i]);
            }
        } else {
            if (typeof keyUsages[symbolIterator] !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "keyUsages must be iterable");
            }
            for (const item of keyUsages) {
                addUsage(item);
            }
        }
        if (out.length === 0) {
            throw makeNodeError(makeError, "SyntaxError", `Key usages cannot be empty for ${algName}`);
        }
        return objectFreeze(out);
    }

    class CryptoKey {
        constructor(type, extractable, algorithm, usages, rawKey, token) {
            if (token !== kWebCryptoConstruct) {
                throw new makeTypeError("Illegal constructor");
            }
            const slot = objectFreeze({
                type: stringCoerce(type),
                extractable: !!extractable,
                algorithm: cloneWebKeyAlgorithm(algorithm),
                usages: freezeUsagesCopy(usages),
            });
            weakMapSet(cryptoKeySlots, this, slot);
            weakMapSet(cryptoKeyRawBytes, this, rawKey);
            objectFreeze(this);
        }

        get type() {
            const slot = weakMapGet(cryptoKeySlots, this);
            if (!slot) throw new makeTypeError("Illegal invocation");
            return slot.type;
        }

        get extractable() {
            const slot = weakMapGet(cryptoKeySlots, this);
            if (!slot) throw new makeTypeError("Illegal invocation");
            return slot.extractable;
        }

        get algorithm() {
            const slot = weakMapGet(cryptoKeySlots, this);
            if (!slot) throw new makeTypeError("Illegal invocation");
            return cloneWebKeyAlgorithm(slot.algorithm);
        }

        get usages() {
            const slot = weakMapGet(cryptoKeySlots, this);
            if (!slot) throw new makeTypeError("Illegal invocation");
            return freezeUsagesCopy(slot.usages);
        }
    }

    for (const prop of ["type", "extractable", "algorithm", "usages"]) {
        const desc = getOwnPropertyDescriptor(CryptoKey.prototype, prop);
        if (desc) {
            objectDefineProperty(CryptoKey.prototype, prop, {
                get: desc.get,
                enumerable: true,
                configurable: false,
            });
        }
    }

    function getCryptoKeySlot(key) {
        if (!key || typeof key !== "object") return undefined;
        return weakMapGet(cryptoKeySlots, key);
    }

    function getCryptoKeyRawBytes(key) {
        if (!key || typeof key !== "object") return undefined;
        return weakMapGet(cryptoKeyRawBytes, key);
    }

    function assertKeyBinding(key, usage, expectedAlgName) {
        const slot = getCryptoKeySlot(key);
        const rawKey = getCryptoKeyRawBytes(key);
        if (!slot || !rawKey) {
            throw makeNodeError(makeError, "InvalidAccessError", "Invalid CryptoKey");
        }
        if (slot.algorithm.name !== expectedAlgName) {
            throw makeNodeError(
                makeError,
                "InvalidAccessError",
                `Key algorithm (${slot.algorithm.name}) does not match operation (${expectedAlgName})`,
            );
        }
        let supported = false;
        for (let i = 0; i < slot.usages.length; i++) {
            if (slot.usages[i] === usage) {
                supported = true;
                break;
            }
        }
        if (!supported) {
            throw makeNodeError(makeError, "InvalidAccessError", `CryptoKey does not support usage: ${usage}`);
        }
        return { slot, rawKey };
    }

    function aesCipherName(mode, rawKey) {
        const bits = taByteLengthOf(rawKey) * 8;
        if (bits !== 128 && bits !== 192 && bits !== 256) {
            throw makeNodeError(makeError, "DataError", `Invalid AES key length: ${bits} bits`);
        }
        return `aes-${bits}-${mode}`;
    }

    function webCryptoKeyAlgorithm(algName, algorithm, raw, generation) {
        const rawLen = taByteLengthOf(raw);
        if (algName === "HMAC") {
            if (!generation && rawLen === 0) {
                throw makeNodeError(makeError, "DataError", "Zero-length key is not supported");
            }
            const hashSource = typeof algorithm === "object" && algorithm !== null
                ? ownOpt(algorithm, "hash")
                : undefined;
            return objectFreeze({
                name: algName,
                hash: normalizeWebHashAlgDict(hashSource),
                length: rawLen * 8,
            });
        }
        if (algName === "AES-GCM" || algName === "AES-CBC") {
            return objectFreeze({ name: algName, length: rawLen * 8 });
        }
        return objectFreeze({ name: algName });
    }

    function validateAesLengthBits(algorithm) {
        const len = typeof algorithm === "object" && algorithm !== null ? ownOpt(algorithm, "length") : undefined;
        if (len !== 128 && len !== 192 && len !== 256) {
            throw makeNodeError(makeError, "OperationError", "AES key length must be 128, 192, or 256 bits");
        }
        return len;
    }

    function deriveRawKdfBytes(algName, algorithm, rawKey, keylen) {
        if (algName === "HKDF") {
            const digest = normalizeWebHashName(ownOpt(algorithm, "hash"));
            const salt = toBytes(ownOpt(algorithm, "salt"), "utf8");
            const info = toBytes(ownOpt(algorithm, "info"), "utf8");
            return host.cryptoHkdfSync(digest, rawKey, salt, info, keylen);
        }
        if (algName === "PBKDF2") {
            const iterations = ownOpt(algorithm, "iterations");
            if (!numberIsInteger(iterations) || iterations <= 0 || iterations > 0xffffffff) {
                throw makeNodeError(makeRangeError, "OperationError", "iterations must be a positive 32-bit integer");
            }
            const salt = toBytes(ownOpt(algorithm, "salt"), "utf8");
            const digest = normalizeWebHashName(ownOpt(algorithm, "hash"));
            return host.cryptoPbkdf2Sync(rawKey, salt, iterations, keylen, digest);
        }
        throw makeNodeError(makeError, "NotSupportedError", `Unsupported derive algorithm: ${algName}`);
    }

    function importKeyInternal(algName, raw, algorithm, extractableBool, normalizedUsages) {
        if (algName === "AES-GCM" || algName === "AES-CBC") {
            const bits = taByteLengthOf(raw) * 8;
            if (bits !== 128 && bits !== 192 && bits !== 256) {
                throw makeNodeError(makeError, "DataError", `Invalid AES key length: ${bits} bits`);
            }
        }
        const meta = webCryptoKeyAlgorithm(algName, algorithm, raw, false);
        return new CryptoKey(
            "secret",
            !!extractableBool,
            meta,
            normalizedUsages,
            raw,
            kWebCryptoConstruct,
        );
    }

    class SubtleCrypto {
        constructor(token) {
            if (token !== kWebCryptoConstruct) {
                throw new makeTypeError("Illegal constructor");
            }
        }

        async digest(algorithm, data) {
            const alg = normalizeWebHashName(algorithm);
            const bytes = toBytes(data, "utf8");
            const handle = host.cryptoHashCreate(alg);
            host.cryptoHashUpdate(handle, bytes);
            return toArrayBufferCopy(host.cryptoHashDigest(handle));
        }

        async importKey(format, keyData, algorithm, extractable, keyUsages) {
            if (format !== "raw") {
                throw makeNodeError(makeError, "NotSupportedError", `Key format ${format} is not supported`);
            }
            const algName = normalizeWebAlgName(algorithm);
            const extractableBool = !!extractable;
            const usages = normalizeKeyUsages(algName, keyUsages, extractableBool, false);
            const view = toBytes(keyData, "utf8");
            const raw = copyUint8ArrayExact(view);
            return importKeyInternal(algName, raw, algorithm, extractableBool, usages);
        }

        async exportKey(format, key) {
            if (format !== "raw") {
                throw makeNodeError(makeError, "NotSupportedError", `Export format ${format} is not supported`);
            }
            const slot = getCryptoKeySlot(key);
            const rawKey = getCryptoKeyRawBytes(key);
            if (!slot || !rawKey || !slot.extractable) {
                throw makeNodeError(makeError, "InvalidAccessError", "Key is not extractable");
            }
            return toArrayBufferCopy(rawKey);
        }

        async generateKey(algorithm, extractable, keyUsages) {
            const algName = normalizeWebAlgName(algorithm);
            const extractableBool = !!extractable;
            const usages = normalizeKeyUsages(algName, keyUsages, extractableBool, true);
            let byteLen = 32;
            const lenOpt = typeof algorithm === "object" && algorithm !== null ? ownOpt(algorithm, "length") : undefined;
            if (algName === "AES-GCM" || algName === "AES-CBC") {
                byteLen = validateAesLengthBits(algorithm) / 8;
            } else if (typeof lenOpt === "number") {
                if (!numberIsInteger(lenOpt) || lenOpt <= 0 || (lenOpt % 8) !== 0) {
                    throw makeNodeError(makeError, "OperationError", "Invalid key length");
                }
                byteLen = lenOpt / 8;
            }
            const raw = copyUint8ArrayExact(host.cryptoRandomBytes(byteLen));
            const meta = webCryptoKeyAlgorithm(algName, algorithm, raw, true);
            return new CryptoKey(
                "secret",
                extractableBool,
                meta,
                usages,
                raw,
                kWebCryptoConstruct,
            );
        }

        async sign(algorithm, key, data) {
            const algName = normalizeWebAlgName(algorithm);
            if (algName !== "HMAC") {
                throw makeNodeError(makeError, "NotSupportedError", `Unsupported sign algorithm: ${algName}`);
            }
            const { slot, rawKey } = assertKeyBinding(key, "sign", "HMAC");
            if (!isHostSupportedWebHash(slot.algorithm.hash)) {
                throw makeNodeError(makeError, "NotSupportedError", "SHA-1 HMAC is not supported");
            }
            const hashAlg = normalizeWebHashName(slot.algorithm.hash);
            const handle = host.cryptoHmacCreate(hashAlg, rawKey);
            host.cryptoHashUpdate(handle, toBytes(data, "utf8"));
            return toArrayBufferCopy(host.cryptoHashDigest(handle));
        }

        async verify(algorithm, key, signature, data) {
            const algName = normalizeWebAlgName(algorithm);
            if (algName !== "HMAC") {
                throw makeNodeError(makeError, "NotSupportedError", `Unsupported verify algorithm: ${algName}`);
            }
            const { slot, rawKey } = assertKeyBinding(key, "verify", "HMAC");
            if (!isHostSupportedWebHash(slot.algorithm.hash)) {
                throw makeNodeError(makeError, "NotSupportedError", "SHA-1 HMAC is not supported");
            }
            const hashAlg = normalizeWebHashName(slot.algorithm.hash);
            const handle = host.cryptoHmacCreate(hashAlg, rawKey);
            host.cryptoHashUpdate(handle, toBytes(data, "utf8"));
            const expected = host.cryptoHashDigest(handle);
            const actual = toBytes(signature, "utf8");
            if (taByteLengthOf(expected) !== taByteLengthOf(actual)) return false;
            return host.cryptoTimingSafeEqual(expected, actual);
        }

        async encrypt(algorithm, key, data) {
            const algName = normalizeWebAlgName(algorithm);
            if (algName !== "AES-GCM" && algName !== "AES-CBC") {
                throw makeNodeError(makeError, "NotSupportedError", `Unsupported encrypt algorithm: ${algName}`);
            }
            const { rawKey } = assertKeyBinding(key, "encrypt", algName);
            const iv = toBytes(ownOpt(algorithm, "iv"), "utf8");
            const pt = toBytes(data, "utf8");
            if (algName === "AES-GCM") {
                const handle = host.cryptoCipherCreate(true, aesCipherName("gcm", rawKey), rawKey, iv, true);
                const aad = ownOpt(algorithm, "additionalData");
                if (aad !== undefined) host.cryptoCipherSetAad(handle, toBytes(aad, "utf8"));
                host.cryptoCipherUpdate(handle, pt);
                const res = host.cryptoCipherFinal(handle);
                const ct = ownOpt(res, "data") ?? res;
                const tag = ownOpt(res, "authTag");
                const ctLen = taByteLengthOf(ct);
                const tagLen = tag ? taByteLengthOf(tag) : 0;
                const combined = new makeUint8Array(ctLen + tagLen);
                typedArraySet(combined, ct, 0);
                if (tag) typedArraySet(combined, tag, ctLen);
                return toArrayBufferCopy(combined);
            }
            const handle = host.cryptoCipherCreate(true, aesCipherName("cbc", rawKey), rawKey, iv, true);
            host.cryptoCipherUpdate(handle, pt);
            const res = host.cryptoCipherFinal(handle);
            return toArrayBufferCopy(ownOpt(res, "data") ?? res);
        }

        async decrypt(algorithm, key, data) {
            const algName = normalizeWebAlgName(algorithm);
            if (algName !== "AES-GCM" && algName !== "AES-CBC") {
                throw makeNodeError(makeError, "NotSupportedError", `Unsupported decrypt algorithm: ${algName}`);
            }
            const { rawKey } = assertKeyBinding(key, "decrypt", algName);
            const iv = toBytes(ownOpt(algorithm, "iv"), "utf8");
            const ctAll = toBytes(data, "utf8");
            if (algName === "AES-GCM") {
                const tagLengthOpt = ownOpt(algorithm, "tagLength");
                const tagBytes = (tagLengthOpt ?? 128) / 8;
                const ctAllLen = taByteLengthOf(ctAll);
                if (ctAllLen < tagBytes) throw makeNodeError(makeError, "OperationError", "Ciphertext too short");
                const ct = typedArraySubarray(ctAll, 0, ctAllLen - tagBytes);
                const tag = typedArraySubarray(ctAll, ctAllLen - tagBytes);
                const handle = host.cryptoCipherCreate(false, aesCipherName("gcm", rawKey), rawKey, iv, true);
                const aad = ownOpt(algorithm, "additionalData");
                if (aad !== undefined) host.cryptoCipherSetAad(handle, toBytes(aad, "utf8"));
                host.cryptoCipherSetTag(handle, tag);
                host.cryptoCipherUpdate(handle, ct);
                const res = host.cryptoCipherFinal(handle);
                return toArrayBufferCopy(ownOpt(res, "data") ?? res);
            }
            const handle = host.cryptoCipherCreate(false, aesCipherName("cbc", rawKey), rawKey, iv, true);
            host.cryptoCipherUpdate(handle, ctAll);
            const res = host.cryptoCipherFinal(handle);
            return toArrayBufferCopy(ownOpt(res, "data") ?? res);
        }

        async deriveBits(algorithm, baseKey, length) {
            const algName = normalizeWebAlgName(algorithm);
            if (algName !== "HKDF" && algName !== "PBKDF2") {
                throw makeNodeError(makeError, "NotSupportedError", `Unsupported deriveBits algorithm: ${algName}`);
            }
            const { rawKey } = assertKeyBinding(baseKey, "deriveBits", algName);
            if (!numberIsInteger(length) || length < 0 || (length % 8) !== 0) {
                throw makeNodeError(makeError, "OperationError", "Derived bit length must be a non-negative multiple of 8");
            }
            const keylen = length / 8;
            return toArrayBufferCopy(deriveRawKdfBytes(algName, algorithm, rawKey, keylen));
        }

        async deriveKey(algorithm, baseKey, derivedKeyType, extractable, keyUsages) {
            const algName = normalizeWebAlgName(algorithm);
            if (algName !== "HKDF" && algName !== "PBKDF2") {
                throw makeNodeError(makeError, "NotSupportedError", `Unsupported deriveKey algorithm: ${algName}`);
            }
            const { rawKey } = assertKeyBinding(baseKey, "deriveKey", algName);
            const derivedAlg = normalizeWebAlgName(derivedKeyType);
            const extractableBool = !!extractable;
            const normalizedUsages = normalizeKeyUsages(derivedAlg, keyUsages, extractableBool, false);
            const derivedLen = typeof derivedKeyType === "object" && derivedKeyType !== null
                ? ownOpt(derivedKeyType, "length")
                : undefined;
            const bitsLen = (derivedAlg === "AES-GCM" || derivedAlg === "AES-CBC")
                ? validateAesLengthBits(derivedKeyType)
                : (typeof derivedLen === "number" ? derivedLen : 256);
            if (!numberIsInteger(bitsLen) || bitsLen <= 0 || (bitsLen % 8) !== 0) {
                throw makeNodeError(makeError, "OperationError", "Derived key length must be a positive multiple of 8");
            }
            const keylen = bitsLen / 8;
            const derived = copyUint8ArrayExact(deriveRawKdfBytes(algName, algorithm, rawKey, keylen));
            return importKeyInternal(derivedAlg, derived, derivedKeyType, extractableBool, normalizedUsages);
        }
    }

    const subtleCryptoInstance = objectFreeze(new SubtleCrypto(kWebCryptoConstruct));

    class Crypto {
        constructor(token) {
            if (token !== kWebCryptoConstruct) {
                throw new makeTypeError("Illegal constructor");
            }
            defineDataProp(this, "subtle", subtleCryptoInstance);
        }

        randomUUID() {
            return randomUUIDFn();
        }

        getRandomValues(typedArray) {
            const view = readViewSlice(typedArray);
            if (view === null || typeof typedArray.BYTES_PER_ELEMENT !== "number") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "Expected an integer TypedArray");
            }
            const tag = taTagOf(typedArray);
            if (tag === "Float32Array" || tag === "Float64Array") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "Floating point TypedArrays are not supported");
            }
            const byteLen = taByteLengthOf(view);
            if (byteLen > 65536) {
                throw makeNodeError(makeRangeError, "QuotaExceededError", "Byte length exceeds 65536");
            }
            if (byteLen > 0) {
                typedArraySet(view, host.cryptoRandomBytes(byteLen));
            }
            return typedArray;
        }
    }

    const webcryptoMod = objectFreeze(new Crypto(kWebCryptoConstruct));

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
        webcrypto: webcryptoMod,
        constants: cryptoConstants,
        KeyObject,
        createSecretKey: createSecretKeyFn,
        createPrivateKey: createPrivateKeyFn,
        createPublicKey: createPublicKeyFn,
        createSign: createSignFn,
        createVerify: createVerifyFn,
        sign(algorithm, data, key) {
            acceptCryptoKey(key);
            assertString(algorithm, "algorithm");
            toBytes(data, "utf8");
            notImplementedCrypto("crypto.sign");
        },
        verify(algorithm, data, key, signature) {
            acceptCryptoKey(key);
            assertString(algorithm, "algorithm");
            toBytes(data, "utf8");
            toBytes(signature, "utf8");
            notImplementedCrypto("crypto.verify");
        },
        publicEncrypt(key, buffer) {
            acceptCryptoKey(key);
            toBytes(buffer, "utf8");
            notImplementedCrypto("crypto.publicEncrypt");
        },
        privateDecrypt(key, buffer) {
            acceptCryptoKey(key);
            toBytes(buffer, "utf8");
            notImplementedCrypto("crypto.privateDecrypt");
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
