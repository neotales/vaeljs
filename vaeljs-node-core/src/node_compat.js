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
    const callBind = Function.prototype.call.bind(Function.prototype.bind);
    const fnCallBind = (fn) => callBind(Function.prototype.call, fn);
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
    const arrayBufferSlice = fnCallBind(arrayBufferProto.slice);
    const sabByteLengthOf = typeof SharedArrayBuffer === "function"
        ? fnCallBind(getOwnPropertyDescriptor(SharedArrayBuffer.prototype, "byteLength").get)
        : null;
    const stringIndexOf = fnCallBind(String.prototype.indexOf);
    const stringSlice = fnCallBind(String.prototype.slice);
    const stringStartsWith = fnCallBind(String.prototype.startsWith);
    const stringToUpperCase = fnCallBind(String.prototype.toUpperCase);
    const stringToLowerCase = fnCallBind(String.prototype.toLowerCase);
    const stringReplace = fnCallBind(String.prototype.replace);
    const stringFromCharCode = String.fromCharCode;
    const stringCoerce = String;
    const regExpTest = fnCallBind(RegExp.prototype.test);
    const BLOB_TYPE_RE = /^[\x20-\x7e]*$/;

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
            // Throw before `new Buffer(size)`: construction is the allocator.
            if (!numberIsInteger(size) || size < 0) {
                throw new makeRangeError("Buffer size must be a non-negative integer");
            }
            if (size > BUFFER_CONSTANTS.MAX_LENGTH) {
                throw bufferSizeOutOfRange(size);
            }
            const buf = new Buffer(size);
            if (fill !== undefined && size > 0) {
                buf.fill(fill, 0, size, encoding);
            }
            return buf;
        }

        static allocUnsafe(size) {
            // Throw before `new Buffer(size)`: construction is the allocator.
            // `allocUnsafeSlow` calls this, so it inherits the same cap.
            if (!numberIsInteger(size) || size < 0) {
                throw new makeRangeError("Buffer size must be a non-negative integer");
            }
            if (size > BUFFER_CONSTANTS.MAX_LENGTH) {
                throw bufferSizeOutOfRange(size);
            }
            return new Buffer(size);
        }

        static allocUnsafeSlow(size) {
            return BufferImpl.allocUnsafe(size);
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
            return Reflect.construct(BufferImpl, args, target);
        }
        return Reflect.construct(BufferImpl, args, BufferImpl);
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
    const URL_INTERNAL = Symbol("urlInternal");

    function encodeFormComponent(str) {
        return encodeURIComponent(str)
            .replace(/%20/g, "+")
            .replace(/[!'()~*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
    }

    function decodeFormComponent(str) {
        return decodeURIComponent(str.replace(/\+/g, " "));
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
                state.owner._syncFromParams();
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
            this[URL_INTERNAL] = parsed;
            const params = new URLSearchParams(parsed.search);
            const pState = getSearchParamsState(params);
            if (pState) pState.owner = this;
            this._searchParams = params;
        }

        _update(component, value) {
            const next = host.urlUpdate(this[URL_INTERNAL].href, component, String(value));
            this[URL_INTERNAL] = next;
            if (component === "search" || component === "href") {
                const pState = getSearchParamsState(this._searchParams);
                if (pState) pState.entries = parseQueryPairs(next.search);
            }
        }

        _syncFromParams() {
            const serialized = this._searchParams.toString();
            const next = host.urlUpdate(this[URL_INTERNAL].href, "search", serialized ? `?${serialized}` : "");
            this[URL_INTERNAL] = next;
        }

        get href() { return this[URL_INTERNAL].href; }
        set href(val) { this._update("href", val); }

        get origin() { return this[URL_INTERNAL].origin; }

        get protocol() { return this[URL_INTERNAL].protocol; }
        set protocol(val) { this._update("protocol", val); }

        get username() { return this[URL_INTERNAL].username; }
        set username(val) { this._update("username", val); }

        get password() { return this[URL_INTERNAL].password; }
        set password(val) { this._update("password", val); }

        get host() { return this[URL_INTERNAL].host; }
        set host(val) { this._update("host", val); }

        get hostname() { return this[URL_INTERNAL].hostname; }
        set hostname(val) { this._update("hostname", val); }

        get port() { return this[URL_INTERNAL].port; }
        set port(val) { this._update("port", val); }

        get pathname() { return this[URL_INTERNAL].pathname; }
        set pathname(val) { this._update("pathname", val); }

        get search() { return this[URL_INTERNAL].search; }
        set search(val) { this._update("search", val); }

        get searchParams() { return this._searchParams; }

        get hash() { return this[URL_INTERNAL].hash; }
        set hash(val) { this._update("hash", val); }

        toString() { return this[URL_INTERNAL].href; }
        toJSON() { return this[URL_INTERNAL].href; }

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

    // -------------------------------------------------------------------------
    // node:child_process
    // -------------------------------------------------------------------------
    function isSharedArrayBuffer(value) {
        if (sabByteLengthOf === null || value === null || typeof value !== "object") return false;
        try {
            sabByteLengthOf(value);
            return true;
        } catch {
            return false;
        }
    }

    function isUint8ArrayPath(value) {
        if (value instanceof makeUint8Array) return true;
        try {
            return taTagOf(value) === "Uint8Array";
        } catch {
            return false;
        }
    }

    function rejectNulPath(path) {
        if (typeof path === "string" && path.indexOf("\0") !== -1) {
            throw makeNodeError(makeError, "EINVAL", "path must not contain a NUL byte");
        }
    }

    function toFsPath(pathLike) {
        if (typeof pathLike === "string") {
            rejectNulPath(pathLike);
            return pathLike;
        }
        if (pathLike instanceof URL) {
            return host.urlFileToPath(pathLike.href);
        }
        if (isUint8ArrayPath(pathLike)) {
            let backing = null;
            try {
                backing = taBufferOf(pathLike);
            } catch {
                backing = null;
            }
            if (backing !== null && isSharedArrayBuffer(backing)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"path\" argument must not be a SharedArrayBuffer view",
                );
            }
            // Fail closed before encode. `bufferEncode` replaces invalid UTF-8
            // with U+FFFD, and a C-string encode could also stop at NUL.
            if (!host.bufferIsUtf8(pathLike)) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_VALUE",
                    "path buffer contains invalid UTF-8 bytes",
                );
            }
            const byteLength = pathLike.byteLength;
            for (let i = 0; i < byteLength; i++) {
                if (pathLike[i] === 0) {
                    throw makeNodeError(
                        makeTypeError,
                        "ERR_INVALID_ARG_VALUE",
                        "path must not contain a NUL byte",
                    );
                }
            }
            const decoded = host.bufferEncode(pathLike, "utf8");
            if (typeof decoded !== "string") {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"path\" argument must be a string, URL, Buffer, or Uint8Array",
                );
            }
            rejectNulPath(decoded);
            return decoded;
        }
        if (pathLike !== null && typeof pathLike === "object") {
            let tag;
            try {
                tag = taTagOf(pathLike);
            } catch {
                tag = undefined;
            }
            if (tag !== undefined) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"path\" argument must be a string, URL, Buffer, or Uint8Array",
                );
            }
        }
        throw makeNodeError(
            makeTypeError,
            "ERR_INVALID_ARG_TYPE",
            "The \"path\" argument must be a string, URL, Buffer, or Uint8Array",
        );
    }

    function parseChildArgs(file, argsOrOpts, maybeOpts) {
        const command = assertString(file, "command");
        const args = [];
        let options = objectCreate(null);
        if (argsOrOpts !== undefined && argsOrOpts !== null) {
            if (arrayIsArray(argsOrOpts)) {
                const argCount = argsOrOpts.length;
                if (!numberIsInteger(argCount) || argCount < 0 || argCount > MAX_CHILD_ARGS) {
                    throw new makeRangeError(`args length exceeds maximum (${MAX_CHILD_ARGS})`);
                }
                for (let i = 0; i < argCount; i++) {
                    const a = argsOrOpts[i];
                    if (typeof a !== "string") {
                        throw new makeTypeError("args must be an array of strings");
                    }
                    args[i] = a;
                }
                if (maybeOpts !== undefined && maybeOpts !== null) {
                    if (typeof maybeOpts !== "object") {
                        throw new makeTypeError("options must be an object");
                    }
                    options = maybeOpts;
                }
            } else if (typeof argsOrOpts === "object") {
                options = argsOrOpts;
            } else {
                throw new makeTypeError("args must be an array of strings");
            }
        }
        if (ownOpt(options, "shell")) {
            const err = new makeError("shell execution is disabled in vaeljs");
            defineDataProp(err, "code", "ERR_UNSUPPORTED");
            throw err;
        }
        const stdio = parseStdioOption(options);
        let cwd;
        const rawCwd = ownOpt(options, "cwd");
        if (rawCwd !== undefined) {
            cwd = toFsPath(rawCwd);
        }
        let env;
        let clearEnv = false;
        const rawEnv = ownOpt(options, "env");
        if (rawEnv !== undefined) {
            if (rawEnv === null || typeof rawEnv !== "object") {
                throw new makeTypeError("options.env must be an object");
            }
            const keys = objectKeys(rawEnv);
            if (keys.length > MAX_CHILD_ENV) {
                throw new makeRangeError(`options.env exceeds maximum entries (${MAX_CHILD_ENV})`);
            }
            env = [];
            let envIdx = 0;
            for (let i = 0; i < keys.length; i++) {
                const key = keys[i];
                const val = ownOpt(rawEnv, key);
                if (val !== undefined && val !== null) {
                    env[envIdx++] = [String(key), String(val)];
                }
            }
            // Explicit `options.env` replaces the environment. Do not overlay overrides.
            clearEnv = true;
        } else {
            env = snapshotProcessEnv();
            clearEnv = true;
        }
        let input;
        const rawInput = ownOpt(options, "input");
        if (rawInput !== undefined && rawInput !== null) {
            input = toBytes(rawInput, "utf8");
        }
        let timeoutMs;
        const rawTimeout = ownOpt(options, "timeout");
        if (rawTimeout !== undefined) {
            if (typeof rawTimeout !== "number" || !numberIsFinite(rawTimeout) || rawTimeout < 0) {
                throw new makeRangeError("options.timeout must be a non-negative finite number");
            }
            timeoutMs = mathTrunc(rawTimeout);
        }
        let maxBuffer;
        const rawMaxBuffer = ownOpt(options, "maxBuffer");
        if (rawMaxBuffer !== undefined) {
            if (
                typeof rawMaxBuffer !== "number" ||
                !numberIsFinite(rawMaxBuffer) ||
                rawMaxBuffer < 0 ||
                rawMaxBuffer > MAX_MAX_BUFFER
            ) {
                throw new makeRangeError(
                    `options.maxBuffer must be a non-negative finite number <= ${MAX_MAX_BUFFER}`,
                );
            }
            maxBuffer = mathTrunc(rawMaxBuffer);
        }
        let encoding = null;
        const rawEncoding = ownOpt(options, "encoding");
        if (rawEncoding !== undefined && rawEncoding !== null && rawEncoding !== "buffer") {
            encoding = normalizeEncoding(rawEncoding);
        }
        const nativeOpts = objectCreate(null);
        nativeOpts.cwd = cwd;
        nativeOpts.env = env;
        nativeOpts.clearEnv = clearEnv;
        nativeOpts.input = input;
        nativeOpts.timeoutMs = timeoutMs;
        nativeOpts.maxBuffer = maxBuffer;
        nativeOpts.stdinMode = stdio[0];
        nativeOpts.stdoutMode = stdio[1];
        nativeOpts.stderrMode = stdio[2];
        return {
            command,
            args,
            nativeOpts,
            encoding,
            stdio,
        };
    }

    function unsupportedChild(message) {
        const err = new makeError(message);
        defineDataProp(err, "code", "ERR_UNSUPPORTED");
        throw err;
    }

    function parseStdioSlot(value) {
        if (value === null || value === undefined) return "pipe";
        if (typeof value === "number" || typeof value === "object") {
            unsupportedChild("numeric file descriptors and stream objects are not supported for stdio");
        }
        if (typeof value !== "string") {
            unsupportedChild("stdio must be 'pipe', 'inherit', 'ignore', or a 3-element array");
        }
        if (value === "pipe" || value === "inherit" || value === "ignore") return value;
        if (value === "ipc" || value === "overlapped") {
            unsupportedChild(`stdio mode '${value}' is not supported`);
        }
        unsupportedChild(`stdio mode '${value}' is not supported`);
    }

    function parseStdioOption(options) {
        const raw = ownOpt(options, "stdio");
        if (raw === undefined) return ["pipe", "pipe", "pipe"];
        if (typeof raw === "string") {
            const mode = parseStdioSlot(raw);
            return [mode, mode, mode];
        }
        if (arrayIsArray(raw)) {
            if (raw.length > 3) {
                unsupportedChild("stdio arrays longer than 3 are not supported");
            }
            const out = ["pipe", "pipe", "pipe"];
            for (let i = 0; i < raw.length && i < 3; i++) {
                out[i] = parseStdioSlot(raw[i]);
            }
            return out;
        }
        unsupportedChild("stdio must be 'pipe', 'inherit', 'ignore', or a 3-element array");
    }

    function decodeStdio(bytes, encoding) {
        return encoding === null ? toBuffer(bytes) : host.bufferEncode(bytes, encoding);
    }

    function formatChildError(res, stdout, stderr) {
        let message = res.errorMessage;
        if (!message) {
            if (res.timedOut) {
                message = "Command timed out";
            } else if (res.signal) {
                message = `Command failed with signal ${res.signal}`;
            } else {
                message = `Command failed with exit code ${res.status}`;
            }
        }
        const err = new makeError(message);
        defineDataProp(err, "code", res.errorCode ?? (res.timedOut ? "ETIMEDOUT" : undefined));
        defineDataProp(err, "status", res.status);
        defineDataProp(err, "signal", res.signal);
        defineDataProp(err, "stdout", stdout);
        defineDataProp(err, "stderr", stderr);
        defineDataProp(err, "timedOut", res.timedOut);
        return err;
    }

    const childSyncFields = {
        spawnSync(command, argsOrOpts, maybeOpts) {
            const parsed = parseChildArgs(command, argsOrOpts, maybeOpts);
            const res = host.childSpawnSync(parsed.command, parsed.args, parsed.nativeOpts);
            const stdout = parsed.stdio[1] === "pipe" ? decodeStdio(res.stdout, parsed.encoding) : null;
            const stderr = parsed.stdio[2] === "pipe" ? decodeStdio(res.stderr, parsed.encoding) : null;
            let error;
            if (res.errorCode || res.timedOut) {
                error = formatChildError(res, stdout, stderr);
            }
            return {
                status: res.status,
                signal: res.signal,
                stdout,
                stderr,
                error,
                timedOut: res.timedOut,
            };
        },
        execFileSync(file, argsOrOpts, maybeOpts) {
            const parsed = parseChildArgs(file, argsOrOpts, maybeOpts);
            const res = host.childSpawnSync(parsed.command, parsed.args, parsed.nativeOpts);
            const stdout = parsed.stdio[1] === "pipe" ? decodeStdio(res.stdout, parsed.encoding) : null;
            const stderr = parsed.stdio[2] === "pipe" ? decodeStdio(res.stderr, parsed.encoding) : null;
            if (res.errorCode || res.timedOut || res.status !== 0) {
                throw formatChildError(res, stdout, stderr);
            }
            return stdout;
        },
    };

    if (hasAsyncChildProcess) {
        childSyncFields.execFile = function execFile(file, argsOrOptsOrCb, optsOrCb, maybeCb) {
            let argsOrOpts = argsOrOptsOrCb;
            let maybeOpts = optsOrCb;
            let callback = null;
            if (typeof maybeCb === "function") {
                callback = maybeCb;
            } else if (typeof optsOrCb === "function") {
                callback = optsOrCb;
                maybeOpts = undefined;
            } else if (typeof argsOrOptsOrCb === "function") {
                callback = argsOrOptsOrCb;
                argsOrOpts = undefined;
                maybeOpts = undefined;
            }
            const parsed = parseChildArgs(file, argsOrOpts, maybeOpts);
            const promise = host.childExecFileAsync(parsed.command, parsed.args, parsed.nativeOpts)
                .then((res) => {
                    const stdout = parsed.stdio[1] === "pipe" ? decodeStdio(res.stdout, parsed.encoding) : null;
                    const stderr = parsed.stdio[2] === "pipe" ? decodeStdio(res.stderr, parsed.encoding) : null;
                    if (res.errorCode || res.timedOut || res.status !== 0) {
                        throw formatChildError(res, stdout, stderr);
                    }
                    return { stdout, stderr };
                });
            if (callback !== null) {
                promise.then(
                    ({ stdout, stderr }) => callback(null, stdout, stderr),
                    (err) => callback(err, err.stdout ?? "", err.stderr ?? ""),
                );
                return undefined;
            }
            return promise;
        };
    }

    const childProcessMod = childSyncFields;

    // -------------------------------------------------------------------------
    // node:fs & node:fs/promises
    // -------------------------------------------------------------------------
    function readEncodingOption(options) {
        if (options === undefined || options === null) return null;
        if (typeof options === "string") return normalizeEncoding(options);
        if (typeof options === "object") {
            const rawEnc = ownOpt(options, "encoding");
            return rawEnc === undefined || rawEnc === null
                ? null
                : normalizeEncoding(rawEnc);
        }
        throw new makeTypeError("options must be a string or an object");
    }

    function writeOptions(options, defaultAppend) {
        if (options === undefined || options === null) {
            return { encoding: "utf8", append: defaultAppend };
        }
        if (typeof options === "string") {
            return { encoding: normalizeEncoding(options), append: defaultAppend };
        }
        if (typeof options === "object") {
            const rawEnc = ownOpt(options, "encoding");
            const encoding = rawEnc === undefined || rawEnc === null
                ? "utf8"
                : normalizeEncoding(rawEnc);
            const append = defaultAppend || ownOpt(options, "flag") === "a";
            return { encoding, append };
        }
        throw new makeTypeError("options must be a string or an object");
    }

    function validateNonNegInt(value, name) {
        if (typeof value !== "number" || !numberIsInteger(value) || value < 0) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `${name} must be a non-negative integer`);
        }
        return value;
    }

    function parseFd(fd) {
        if (typeof fd !== "number" || !numberIsInteger(fd) || fd < 0) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "fd must be a non-negative integer");
        }
        return fd;
    }

    function parseOpenFlagsArg(flags) {
        if (flags === undefined || flags === null) return "r";
        if (typeof flags === "string" || (typeof flags === "number" && numberIsInteger(flags) && flags >= 0)) {
            return flags;
        }
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "flags must be a string or non-negative integer");
    }

    function parseModeArg(mode, fallback) {
        if (mode === undefined || mode === null) {
            if (fallback !== undefined) return fallback;
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "mode must be a number or octal string");
        }
        if (typeof mode === "number") {
            if (!numberIsInteger(mode) || mode < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "mode must be a non-negative integer");
            }
            return mode;
        }
        if (typeof mode === "string") {
            const parsed = Number.parseInt(mode, 8);
            if (!numberIsInteger(parsed) || parsed < 0) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "mode must be a valid octal string");
            }
            return parsed;
        }
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "mode must be a number or octal string");
    }

    function parsePositionArg(pos) {
        if (pos === undefined || pos === null) return null;
        return validateNonNegInt(pos, "position");
    }

    function parseReadBufferArgs(buffer, offsetOrOpts, length, position) {
        const view = readViewSlice(buffer);
        if (view === null) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "buffer must be an ArrayBufferView");
        }
        let off = 0;
        let len;
        let pos = null;
        if (offsetOrOpts !== undefined && offsetOrOpts !== null && typeof offsetOrOpts === "object") {
            off = ownOpt(offsetOrOpts, "offset") ?? 0;
            len = ownOpt(offsetOrOpts, "length");
            pos = parsePositionArg(ownOpt(offsetOrOpts, "position"));
        } else {
            if (offsetOrOpts !== undefined && offsetOrOpts !== null) off = offsetOrOpts;
            len = length;
            pos = parsePositionArg(position);
        }
        validateNonNegInt(off, "offset");
        if (off > view.byteLength) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "offset is out of range");
        }
        const resolvedLen = len === undefined || len === null ? view.byteLength - off : validateNonNegInt(len, "length");
        if (off + resolvedLen > view.byteLength) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "length extends beyond buffer");
        }
        return { slice: typedArraySubarray(view, off, off + resolvedLen), position: pos };
    }

    function parseWriteBufferArgs(dataOrBuf, offsetOrPos, lengthOrEnc, position) {
        if (typeof dataOrBuf === "string") {
            const pos = parsePositionArg(offsetOrPos);
            const enc = lengthOrEnc === undefined || lengthOrEnc === null ? "utf8" : lengthOrEnc;
            const bytes = host.bufferDecode(dataOrBuf, normalizeEncoding(enc));
            return { slice: bytes, position: pos, isString: true };
        }
        const view = readViewSlice(dataOrBuf);
        if (view === null) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "buffer must be a string or ArrayBufferView");
        }
        const off = offsetOrPos === undefined || offsetOrPos === null ? 0 : validateNonNegInt(offsetOrPos, "offset");
        if (off > view.byteLength) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "offset is out of range");
        }
        const resolvedLen = lengthOrEnc === undefined || lengthOrEnc === null
            ? view.byteLength - off
            : validateNonNegInt(lengthOrEnc, "length");
        if (off + resolvedLen > view.byteLength) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "length extends beyond buffer");
        }
        return {
            slice: typedArraySubarray(view, off, off + resolvedLen),
            position: parsePositionArg(position),
            isString: false,
        };
    }

    function formatReadlinkTarget(target, options) {
        if (options === undefined || options === null) return target;
        let enc = null;
        if (typeof options === "string") {
            enc = options;
        } else if (typeof options === "object") {
            enc = ownOpt(options, "encoding") ?? null;
        } else {
            throw new makeTypeError("options must be a string or an object");
        }
        if (enc === null || enc === "utf8" || enc === "utf-8") return target;
        const bytes = host.bufferDecode(target, "utf8");
        if (enc === "buffer") return toBuffer(bytes);
        return host.bufferEncode(bytes, normalizeEncoding(enc));
    }

    function normalizeCpOptions(options) {
        if (options === undefined || options === null) {
            return {
                nativeOpts: { recursive: false, force: true, errorOnExist: false, dereference: false, verbatimSymlinks: false },
                filter: null,
            };
        }
        if (typeof options !== "object") {
            throw new makeTypeError("options must be an object");
        }
        const filter = ownOpt(options, "filter");
        if (filter !== undefined && typeof filter !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.filter must be a function");
        }
        return {
            nativeOpts: {
                recursive: Boolean(ownOpt(options, "recursive")),
                force: ownOpt(options, "force") === undefined ? true : Boolean(ownOpt(options, "force")),
                errorOnExist: Boolean(ownOpt(options, "errorOnExist")),
                dereference: Boolean(ownOpt(options, "dereference")),
                verbatimSymlinks: Boolean(ownOpt(options, "verbatimSymlinks")),
            },
            filter: filter ?? null,
        };
    }

    class Stats {
        constructor(raw) {
            this.size = raw.size ?? 0;
            this.mode = raw.mode ?? 0;
            this.atimeMs = raw.atimeMs ?? 0;
            this.atime = new Date(this.atimeMs);
            this.mtimeMs = raw.mtimeMs ?? 0;
            this.mtime = new Date(this.mtimeMs);
            this.ctimeMs = raw.ctimeMs ?? 0;
            this.ctime = new Date(this.ctimeMs);
            this.birthtimeMs = raw.birthtimeMs ?? 0;
            this.birthtime = new Date(this.birthtimeMs);
            this._isFile = Boolean(raw.isFile);
            this._isDirectory = Boolean(raw.isDirectory);
            this._isSymbolicLink = Boolean(raw.isSymbolicLink);
            this._isFIFO = Boolean(raw.isFIFO);
            this._isSocket = Boolean(raw.isSocket);
            this._isBlockDevice = Boolean(raw.isBlockDevice);
            this._isCharacterDevice = Boolean(raw.isCharacterDevice);
        }
        isFile() { return this._isFile; }
        isDirectory() { return this._isDirectory; }
        isSymbolicLink() { return this._isSymbolicLink; }
        isFIFO() { return this._isFIFO; }
        isSocket() { return this._isSocket; }
        isBlockDevice() { return this._isBlockDevice; }
        isCharacterDevice() { return this._isCharacterDevice; }
    }

    class Dirent {
        constructor(raw, parentPath) {
            this.name = raw.name;
            this.parentPath = raw.parentPath ?? parentPath;
            // Node 22 aliases `dirent.path` to `parentPath`.
            this.path = this.parentPath;
            this._isFile = Boolean(raw.isFile);
            this._isDirectory = Boolean(raw.isDirectory);
            this._isSymbolicLink = Boolean(raw.isSymbolicLink);
        }
        isFile() { return this._isFile; }
        isDirectory() { return this._isDirectory; }
        isSymbolicLink() { return this._isSymbolicLink; }
    }

    function readdirFlags(options) {
        const obj = options && typeof options === "object" ? options : null;
        return {
            withFileTypes: Boolean(obj && ownOpt(obj, "withFileTypes")),
            recursive: Boolean(obj && ownOpt(obj, "recursive")),
        };
    }

    function mapReaddirEntries(entries, resolved, flags) {
        if (flags.recursive) {
            return flags.withFileTypes
                ? entries.map((e) => new Dirent(e, e.parentPath ?? resolved))
                : entries.map((e) => e.relativePath);
        }
        return flags.withFileTypes
            ? entries.map((e) => new Dirent(e, resolved))
            : entries.map((e) => e.name);
    }

    function parseTimeLike(value, name) {
        if (value instanceof Date) {
            const ms = value.getTime();
            if (!numberIsFinite(ms)) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `${name} must be a valid Date`);
            }
            return ms / 1000;
        }
        if (typeof value === "number") {
            if (!numberIsFinite(value)) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `${name} must be a finite number`);
            }
            return value;
        }
        if (typeof value === "string") {
            if (value.length === 0) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", `${name} must be a numeric string`);
            }
            const parsed = Number(value);
            if (!numberIsFinite(parsed)) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `${name} must be a finite numeric string`);
            }
            return parsed;
        }
        throw makeNodeError(
            makeTypeError,
            "ERR_INVALID_ARG_TYPE",
            `${name} must be a Date, finite number, or numeric string`,
        );
    }

    const fsConstants = Object.freeze({
        F_OK: 0,
        R_OK: 4,
        W_OK: 2,
        X_OK: 1,
        COPYFILE_EXCL: 1,
        COPYFILE_FICLONE: 2,
        COPYFILE_FICLONE_FORCE: 4,
    });

    const MAX_CP_DEPTH = 64;
    const MAX_CP_ENTRIES = 100000;
    const MAX_FS_READ_BYTES = 64 * 1024 * 1024;

    function validateCpStep(state, depth) {
        if (depth > MAX_CP_DEPTH) {
            throw makeNodeError(makeError, "ERR_FS_CP_EINVAL", "cp exceeded maximum directory depth");
        }
        state.entries += 1;
        if (state.entries > MAX_CP_ENTRIES) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `cp exceeded maximum entry count (${MAX_CP_ENTRIES})`);
        }
    }

    function isSameOrDescendantPath(srcCanon, destResolved) {
        const isWin = osMeta.platform === "win32";
        const s = isWin ? srcCanon.toLowerCase() : srcCanon;
        const d = isWin ? destResolved.toLowerCase() : destResolved;
        if (d === s) return true;
        const prefix = s.endsWith(pathMod.sep) ? s : s + pathMod.sep;
        return d.startsWith(prefix);
    }

    function assertCpCopyableType(st) {
        if (!st.isFile && !st.isDirectory && !st.isSymbolicLink) {
            throw makeNodeError(makeError, "EINVAL", "cp only supports regular files, directories, and symbolic links");
        }
    }

    function lstatMaybeSync(p) {
        try {
            return host.fsStatSync(p, false);
        } catch (err) {
            if (err && err.code === "ENOENT") return null;
            throw err;
        }
    }

    function resolveCpDescendantSync(p) {
        let probe = pathMod.resolve(p);
        const tail = [];
        while (true) {
            if (lstatMaybeSync(probe) !== null) {
                let resolved = host.fsRealpathSync(probe);
                for (let i = tail.length - 1; i >= 0; i--) {
                    resolved = pathMod.join(resolved, tail[i]);
                }
                return resolved;
            }
            const parent = pathMod.dirname(probe);
            if (parent === probe) return probe;
            tail.push(pathMod.basename(probe));
            probe = parent;
        }
    }

    function checkCpPreflightSync(src, dest, nativeOpts) {
        const st = nativeOpts.dereference ? host.fsStatSync(src, true) : host.fsStatSync(src, false);
        if (st.isDirectory) {
            if (!nativeOpts.recursive) {
                throw makeNodeError(makeError, "EISDIR", `Cannot copy directory without recursive: true: ${src}`);
            }
            const srcCanon = host.fsRealpathSync(src);
            const destResolved = resolveCpDescendantSync(dest);
            if (isSameOrDescendantPath(srcCanon, destResolved)) {
                throw makeNodeError(makeError, "ERR_FS_CP_EINVAL", "cannot copy a directory into itself or its own descendant");
            }
        } else {
            const destMeta = lstatMaybeSync(dest);
            if (destMeta !== null && !destMeta.isSymbolicLink) {
                const srcCanon = host.fsRealpathSync(src);
                const destCanon = host.fsRealpathSync(dest);
                if (srcCanon === destCanon) {
                    throw makeNodeError(makeError, "ERR_FS_CP_EINVAL", "cannot copy an entry onto itself");
                }
            }
        }
    }

    function cpSyncWithFilter(src, dest, nativeOpts, filter, state, depth) {
        validateCpStep(state, depth);
        if (!filter(src, dest)) return;
        const st = nativeOpts.dereference ? host.fsStatSync(src, true) : host.fsStatSync(src, false);
        if (st.isDirectory) {
            if (!nativeOpts.recursive) {
                throw makeNodeError(makeError, "EISDIR", `Cannot copy directory without recursive: true: ${src}`);
            }
            let canonDir = null;
            if (nativeOpts.dereference) {
                canonDir = host.fsRealpathSync(src);
                if (state.activeDirs.has(canonDir)) {
                    throw makeNodeError(makeError, "ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY", `cp detected directory symlink cycle: ${src}`);
                }
                state.activeDirs.add(canonDir);
            }
            try {
                const destMeta = lstatMaybeSync(dest);
                if (destMeta !== null) {
                    if (!destMeta.isDirectory) {
                        if (!nativeOpts.force) {
                            if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", `Destination exists: ${dest}`);
                            return;
                        }
                        host.fsUnlinkSync(dest);
                        host.fsMkdirSync(dest, false);
                    }
                } else {
                    host.fsMkdirSync(dest, true);
                }
                const entries = host.fsReaddirSync(src);
                for (let i = 0; i < entries.length; i++) {
                    const name = entries[i].name;
                    cpSyncWithFilter(pathMod.join(src, name), pathMod.join(dest, name), nativeOpts, filter, state, depth + 1);
                }
            } finally {
                if (canonDir !== null) state.activeDirs.delete(canonDir);
            }
            return;
        }
        if (st.isSymbolicLink && !nativeOpts.dereference) {
            const target = host.fsReadlinkSync(src);
            const destMeta = lstatMaybeSync(dest);
            if (destMeta !== null) {
                if (!nativeOpts.force) {
                    if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", `Destination exists: ${dest}`);
                    return;
                }
                host.fsUnlinkSync(dest);
            }
            let symType = "file";
            try {
                if (host.fsStatSync(src, true).isDirectory) symType = "dir";
            } catch {
                symType = "file";
            }
            host.fsSymlinkSync(target, dest, symType);
            return;
        }
        assertCpCopyableType(st);
        const destMeta = lstatMaybeSync(dest);
        if (!nativeOpts.force && destMeta !== null) {
            if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", `Destination exists: ${dest}`);
            return;
        }
        host.fsCopyFileSync(src, dest, nativeOpts.force);
    }

    const MAX_RMDIR_RETRIES = 31;
    const MAX_RMDIR_RETRY_DELAY_MS = 1000;

    function parseRmdirOptions(options) {
        if (options === undefined || options === null) {
            return { recursive: false, maxRetries: 0, retryDelay: 100 };
        }
        if (typeof options !== "object" || arrayIsArray(options)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"options\" argument must be of type object");
        }
        const recursive = Boolean(ownOpt(options, "recursive"));
        let maxRetries = ownOpt(options, "maxRetries");
        if (maxRetries === undefined || maxRetries === null) maxRetries = 0;
        if (typeof maxRetries !== "number" || !numberIsInteger(maxRetries) || maxRetries < 0 || maxRetries > MAX_RMDIR_RETRIES) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "maxRetries must be an integer in 0..=31");
        }
        let retryDelay = ownOpt(options, "retryDelay");
        if (retryDelay === undefined || retryDelay === null) retryDelay = 100;
        if (typeof retryDelay !== "number" || !numberIsInteger(retryDelay) || retryDelay < 0 || retryDelay > MAX_RMDIR_RETRY_DELAY_MS) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "retryDelay must be an integer in 0..=1000");
        }
        return { recursive, maxRetries, retryDelay };
    }

    function isRetryableRmdir(err) {
        const code = err && err.code;
        return code === "EBUSY" || code === "EMFILE" || code === "ENFILE" || code === "ENOTEMPTY" || code === "EPERM";
    }

    function delayRmdirRetry(ms) {
        if (ms <= 0) return Promise.resolve();
        // timersMod is assigned later in this factory when node:timers exists.
        if (typeof timersMod !== "undefined" && timersMod && typeof timersMod.setTimeout === "function") {
            return new Promise((resolve) => {
                timersMod.setTimeout(resolve, ms);
            });
        }
        return Promise.reject(makeNodeError(
            makeError,
            "ERR_NOT_IMPLEMENTED",
            "rmdir retryDelay requires node:timers",
        ));
    }

    function assertRmdirDirectory(stat) {
        if (!stat || !stat.isDirectory) {
            throw makeNodeError(makeError, "ENOTDIR", "not a directory, rmdir");
        }
    }

    function rmdirOnceSync(resolved, recursive) {
        const stat = host.fsStatSync(resolved, false);
        assertRmdirDirectory(stat);
        host.fsRmSync(resolved, recursive, false);
    }

    function rmdirSyncImpl(path, options) {
        const resolved = toFsPath(path);
        const opts = parseRmdirOptions(options);
        // Sync retryDelay is not a sleep. The isolate has no sync yield, so
        // retries run immediately instead of busy-spinning. Async rmdir waits
        // on node:timers when that module is available.
        const attempts = opts.recursive ? opts.maxRetries + 1 : 1;
        let lastErr;
        for (let i = 0; i < attempts; i++) {
            try {
                rmdirOnceSync(resolved, opts.recursive);
                return;
            } catch (err) {
                lastErr = err;
                if (!opts.recursive || !isRetryableRmdir(err) || i + 1 >= attempts) {
                    throw err;
                }
            }
        }
        throw lastErr;
    }

    async function rmdirOnceAsync(resolved, recursive) {
        const stat = await host.fsStatAsync(resolved, false);
        assertRmdirDirectory(stat);
        await host.fsRmAsync(resolved, recursive, false);
    }

    async function rmdirAsyncImpl(path, options) {
        const resolved = toFsPath(path);
        const opts = parseRmdirOptions(options);
        const attempts = opts.recursive ? opts.maxRetries + 1 : 1;
        let lastErr;
        for (let i = 0; i < attempts; i++) {
            try {
                await rmdirOnceAsync(resolved, opts.recursive);
                return;
            } catch (err) {
                lastErr = err;
                if (!opts.recursive || !isRetryableRmdir(err) || i + 1 >= attempts) {
                    throw err;
                }
                await delayRmdirRetry(opts.retryDelay);
            }
        }
        throw lastErr;
    }

    const fsSyncFields = {
        readFileSync(path, options) {
            const enc = readEncodingOption(options);
            const bytes = host.fsReadFileSync(toFsPath(path));
            return enc === null ? toBuffer(bytes) : host.bufferEncode(bytes, enc);
        },
        writeFileSync(path, data, options) {
            const opts = writeOptions(options, false);
            host.fsWriteFileSync(toFsPath(path), toBytes(data, opts.encoding), opts.append);
        },
        appendFileSync(path, data, options) {
            const opts = writeOptions(options, true);
            host.fsWriteFileSync(toFsPath(path), toBytes(data, opts.encoding), opts.append);
        },
        existsSync(path) {
            return host.fsExistsSync(toFsPath(path));
        },
        statSync(path) {
            return new Stats(host.fsStatSync(toFsPath(path), true));
        },
        lstatSync(path) {
            return new Stats(host.fsStatSync(toFsPath(path), false));
        },
        readdirSync(path, options) {
            const resolved = toFsPath(path);
            const flags = readdirFlags(options);
            const entries = flags.recursive
                ? host.fsReaddirRecursiveSync(resolved)
                : host.fsReaddirSync(resolved);
            return mapReaddirEntries(entries, resolved, flags);
        },
        utimesSync(path, atime, mtime) {
            host.fsUtimesSync(toFsPath(path), parseTimeLike(atime, "atime"), parseTimeLike(mtime, "mtime"));
        },
        mkdirSync(path, options) {
            const recursive = Boolean(options && typeof options === "object" && ownOpt(options, "recursive"));
            host.fsMkdirSync(toFsPath(path), recursive);
        },
        rmSync(path, options) {
            const recursive = Boolean(options && typeof options === "object" && ownOpt(options, "recursive"));
            const force = Boolean(options && typeof options === "object" && ownOpt(options, "force"));
            host.fsRmSync(toFsPath(path), recursive, force);
        },
        rmdirSync(path, options) {
            rmdirSyncImpl(path, options);
        },
        unlinkSync(path) {
            host.fsUnlinkSync(toFsPath(path));
        },
        renameSync(oldPath, newPath) {
            host.fsRenameSync(toFsPath(oldPath), toFsPath(newPath));
        },
        copyFileSync(src, dest, mode = 0) {
            const overwrite = (Number(mode) & fsConstants.COPYFILE_EXCL) === 0;
            host.fsCopyFileSync(toFsPath(src), toFsPath(dest), overwrite);
        },
        realpathSync(path) {
            return host.fsRealpathSync(toFsPath(path));
        },
        mkdtempSync(prefix) {
            return host.fsMkdtempSync(assertString(prefix, "prefix"));
        },
        openSync(path, flags, mode) {
            return host.fsOpenSync(toFsPath(path), parseOpenFlagsArg(flags), parseModeArg(mode, 0o666));
        },
        readSync(fd, buffer, offsetOrOpts, length, position) {
            const parsed = parseReadBufferArgs(buffer, offsetOrOpts, length, position);
            return host.fsReadSync(parseFd(fd), parsed.slice, parsed.position);
        },
        writeSync(fd, data, offsetOrPos, lengthOrEnc, position) {
            const parsed = parseWriteBufferArgs(data, offsetOrPos, lengthOrEnc, position);
            return host.fsWriteSync(parseFd(fd), parsed.slice, parsed.position);
        },
        closeSync(fd) {
            host.fsCloseSync(parseFd(fd));
        },
        fstatSync(fd) {
            return new Stats(host.fsFstatSync(parseFd(fd)));
        },
        fsyncSync(fd) {
            host.fsFsyncSync(parseFd(fd));
        },
        ftruncateSync(fd, len = 0) {
            host.fsFtruncateSync(parseFd(fd), validateNonNegInt(len ?? 0, "len"));
        },
        truncateSync(path, len = 0) {
            host.fsTruncateSync(toFsPath(path), validateNonNegInt(len ?? 0, "len"));
        },
        accessSync(path, mode = fsConstants.F_OK) {
            host.fsAccessSync(toFsPath(path), parseModeArg(mode, fsConstants.F_OK));
        },
        symlinkSync(target, path, type) {
            host.fsSymlinkSync(
                toFsPath(target),
                toFsPath(path),
                type === undefined || type === null ? undefined : assertString(type, "type"),
            );
        },
        readlinkSync(path, options) {
            return formatReadlinkTarget(host.fsReadlinkSync(toFsPath(path)), options);
        },
        chmodSync(path, mode) {
            host.fsChmodSync(toFsPath(path), parseModeArg(mode));
        },
        cpSync(src, dest, options) {
            const srcPath = toFsPath(src);
            const destPath = toFsPath(dest);
            const { nativeOpts, filter } = normalizeCpOptions(options);
            if (filter !== null) {
                checkCpPreflightSync(srcPath, destPath, nativeOpts);
                cpSyncWithFilter(srcPath, destPath, nativeOpts, filter, { entries: 0, activeDirs: new Set() }, 0);
            } else {
                host.fsCpSync(srcPath, destPath, nativeOpts);
            }
        },
        constants: fsConstants,
        Dirent,
    };

    let fsPromisesMod;
    if (hasFsPromises) {
        class FileHandle {
            constructor(fd) {
                this._fd = fd;
                this._closed = false;
            }
            get fd() {
                return this._fd;
            }
            _ensureOpen() {
                if (this._closed) {
                    throw makeNodeError(makeError, "EBADF", "file closed");
                }
            }
            async read(buffer, offset, length, position) {
                this._ensureOpen();
                const parsed = parseReadBufferArgs(buffer, offset, length, position);
                const bytesRead = await host.fsReadAsync(this._fd, parsed.slice, parsed.position);
                return { bytesRead, buffer };
            }
            async write(data, offsetOrPos, lengthOrEnc, position) {
                this._ensureOpen();
                const parsed = parseWriteBufferArgs(data, offsetOrPos, lengthOrEnc, position);
                const bytesWritten = await host.fsWriteAsync(this._fd, parsed.slice, parsed.position);
                return { bytesWritten, buffer: data };
            }
            async readFile(options) {
                this._ensureOpen();
                const enc = readEncodingOption(options);
                const chunks = [];
                let total = 0;
                const chunkBuf = new makeUint8Array(65536);
                while (true) {
                    const n = await host.fsReadAsync(this._fd, chunkBuf, null);
                    if (n === 0) break;
                    if (total + n > MAX_FS_READ_BYTES) {
                        throw makeNodeError(
                            makeRangeError,
                            "ERR_OUT_OF_RANGE",
                            `File size exceeds maximum read limit (${MAX_FS_READ_BYTES} bytes)`,
                        );
                    }
                    const copy = chunkBuf.slice(0, n);
                    chunks.push(copy);
                    total += n;
                }
                const out = new makeUint8Array(total);
                let pos = 0;
                for (let i = 0; i < chunks.length; i++) {
                    typedArraySet(out, chunks[i], pos);
                    pos += chunks[i].length;
                }
                return enc === null ? toBuffer(out) : host.bufferEncode(out, enc);
            }
            async writeFile(data, options) {
                this._ensureOpen();
                const opts = writeOptions(options, false);
                const bytes = toBytes(data, opts.encoding);
                let offset = 0;
                while (offset < bytes.length) {
                    const n = await host.fsWriteAsync(this._fd, typedArraySubarray(bytes, offset), null);
                    if (n === 0) break;
                    offset += n;
                }
            }
            async appendFile(data, options) {
                await this.writeFile(data, options);
            }
            async stat() {
                this._ensureOpen();
                return new Stats(await host.fsFstatAsync(this._fd));
            }
            async sync() {
                this._ensureOpen();
                await host.fsFsyncAsync(this._fd);
            }
            async datasync() {
                this._ensureOpen();
                if (typeof host.fsFdatasyncAsync === "function") {
                    await host.fsFdatasyncAsync(this._fd);
                } else {
                    await host.fsFsyncAsync(this._fd);
                }
            }
            async truncate(len = 0) {
                this._ensureOpen();
                await host.fsFtruncateAsync(this._fd, validateNonNegInt(len ?? 0, "len"));
            }
            async chmod(mode) {
                this._ensureOpen();
                await host.fsFchmodAsync(this._fd, parseModeArg(mode));
            }
            async close() {
                if (this._closed) return;
                this._closed = true;
                await host.fsCloseAsync(this._fd);
            }
            async [Symbol.asyncDispose]() {
                await this.close();
            }
        }

        async function lstatMaybeAsync(p) {
            try {
                return await host.fsStatAsync(p, false);
            } catch (err) {
                if (err && err.code === "ENOENT") return null;
                throw err;
            }
        }

        async function resolveCpDescendantAsync(p) {
            let probe = pathMod.resolve(p);
            const tail = [];
            while (true) {
                if ((await lstatMaybeAsync(probe)) !== null) {
                    let resolved = await host.fsRealpathAsync(probe);
                    for (let i = tail.length - 1; i >= 0; i--) {
                        resolved = pathMod.join(resolved, tail[i]);
                    }
                    return resolved;
                }
                const parent = pathMod.dirname(probe);
                if (parent === probe) return probe;
                tail.push(pathMod.basename(probe));
                probe = parent;
            }
        }

        async function checkCpPreflightAsync(src, dest, nativeOpts) {
            const st = nativeOpts.dereference ? await host.fsStatAsync(src, true) : await host.fsStatAsync(src, false);
            if (st.isDirectory) {
                if (!nativeOpts.recursive) {
                    throw makeNodeError(makeError, "EISDIR", `Cannot copy directory without recursive: true: ${src}`);
                }
                const srcCanon = await host.fsRealpathAsync(src);
                const destResolved = await resolveCpDescendantAsync(dest);
                if (isSameOrDescendantPath(srcCanon, destResolved)) {
                    throw makeNodeError(makeError, "ERR_FS_CP_EINVAL", "cannot copy a directory into itself or its own descendant");
                }
            } else {
                const destMeta = await lstatMaybeAsync(dest);
                if (destMeta !== null && !destMeta.isSymbolicLink) {
                    const srcCanon = await host.fsRealpathAsync(src);
                    const destCanon = await host.fsRealpathAsync(dest);
                    if (srcCanon === destCanon) {
                        throw makeNodeError(makeError, "ERR_FS_CP_EINVAL", "cannot copy an entry onto itself");
                    }
                }
            }
        }

        async function cpAsyncWithFilter(src, dest, nativeOpts, filter, state, depth) {
            validateCpStep(state, depth);
            if (!(await filter(src, dest))) return;
            const st = nativeOpts.dereference ? await host.fsStatAsync(src, true) : await host.fsStatAsync(src, false);
            if (st.isDirectory) {
                if (!nativeOpts.recursive) {
                    throw makeNodeError(makeError, "EISDIR", `Cannot copy directory without recursive: true: ${src}`);
                }
                let canonDir = null;
                if (nativeOpts.dereference) {
                    canonDir = await host.fsRealpathAsync(src);
                    if (state.activeDirs.has(canonDir)) {
                        throw makeNodeError(makeError, "ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY", `cp detected directory symlink cycle: ${src}`);
                    }
                    state.activeDirs.add(canonDir);
                }
                try {
                    const destMeta = await lstatMaybeAsync(dest);
                    if (destMeta !== null) {
                        if (!destMeta.isDirectory) {
                            if (!nativeOpts.force) {
                                if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", `Destination exists: ${dest}`);
                                return;
                            }
                            await host.fsUnlinkAsync(dest);
                            await host.fsMkdirAsync(dest, false);
                        }
                    } else {
                        await host.fsMkdirAsync(dest, true);
                    }
                    const entries = await host.fsReaddirAsync(src);
                    for (let i = 0; i < entries.length; i++) {
                        const name = entries[i].name;
                        await cpAsyncWithFilter(pathMod.join(src, name), pathMod.join(dest, name), nativeOpts, filter, state, depth + 1);
                    }
                } finally {
                    if (canonDir !== null) state.activeDirs.delete(canonDir);
                }
                return;
            }
            if (st.isSymbolicLink && !nativeOpts.dereference) {
                const target = await host.fsReadlinkAsync(src);
                const destMeta = await lstatMaybeAsync(dest);
                if (destMeta !== null) {
                    if (!nativeOpts.force) {
                        if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", `Destination exists: ${dest}`);
                        return;
                    }
                    await host.fsUnlinkAsync(dest);
                }
                let symType = "file";
                try {
                    if ((await host.fsStatAsync(src, true)).isDirectory) symType = "dir";
                } catch {
                    symType = "file";
                }
                await host.fsSymlinkAsync(target, dest, symType);
                return;
            }
            assertCpCopyableType(st);
            const destMeta = await lstatMaybeAsync(dest);
            if (!nativeOpts.force && destMeta !== null) {
                if (nativeOpts.errorOnExist) throw makeNodeError(makeError, "ERR_FS_CP_EEXIST", `Destination exists: ${dest}`);
                return;
            }
            await host.fsCopyFileAsync(src, dest, nativeOpts.force);
        }

        function parseWatchOptions(options) {
            let persistent = true;
            let recursive = false;
            let encoding = "utf8";
            let signal = null;
            if (typeof options === "string") {
                encoding = options === "buffer" ? "buffer" : normalizeEncoding(options);
            } else if (options !== undefined && options !== null) {
                if (typeof options !== "object") {
                    throw new makeTypeError("options must be a string or an object");
                }
                if (ownOpt(options, "persistent") !== undefined) persistent = Boolean(ownOpt(options, "persistent"));
                if (ownOpt(options, "recursive") !== undefined) recursive = Boolean(ownOpt(options, "recursive"));
                const rawEnc = ownOpt(options, "encoding");
                if (rawEnc !== undefined && rawEnc !== null) {
                    encoding = rawEnc === "buffer" ? "buffer" : normalizeEncoding(rawEnc);
                }
                signal = ownOpt(options, "signal") ?? null;
            }
            return { persistent, recursive, encoding, signal };
        }

        fsPromisesMod = Object.freeze({
            async readFile(path, options) {
                const enc = readEncodingOption(options);
                const bytes = await host.fsReadFileAsync(toFsPath(path));
                return enc === null ? toBuffer(bytes) : host.bufferEncode(bytes, enc);
            },
            async writeFile(path, data, options) {
                const opts = writeOptions(options, false);
                await host.fsWriteFileAsync(toFsPath(path), toBytes(data, opts.encoding), opts.append);
            },
            async appendFile(path, data, options) {
                const opts = writeOptions(options, true);
                await host.fsWriteFileAsync(toFsPath(path), toBytes(data, opts.encoding), opts.append);
            },
            async stat(path) {
                return new Stats(await host.fsStatAsync(toFsPath(path), true));
            },
            async lstat(path) {
                return new Stats(await host.fsStatAsync(toFsPath(path), false));
            },
            async readdir(path, options) {
                const resolved = toFsPath(path);
                const flags = readdirFlags(options);
                const entries = flags.recursive
                    ? await host.fsReaddirRecursiveAsync(resolved)
                    : await host.fsReaddirAsync(resolved);
                return mapReaddirEntries(entries, resolved, flags);
            },
            async utimes(path, atime, mtime) {
                await host.fsUtimesAsync(
                    toFsPath(path),
                    parseTimeLike(atime, "atime"),
                    parseTimeLike(mtime, "mtime"),
                );
            },
            async mkdir(path, options) {
                const recursive = Boolean(options && typeof options === "object" && ownOpt(options, "recursive"));
                await host.fsMkdirAsync(toFsPath(path), recursive);
            },
            async rm(path, options) {
                const recursive = Boolean(options && typeof options === "object" && ownOpt(options, "recursive"));
                const force = Boolean(options && typeof options === "object" && ownOpt(options, "force"));
                await host.fsRmAsync(toFsPath(path), recursive, force);
            },
            async rmdir(path, options) {
                await rmdirAsyncImpl(path, options);
            },
            async unlink(path) {
                await host.fsUnlinkAsync(toFsPath(path));
            },
            async rename(oldPath, newPath) {
                await host.fsRenameAsync(toFsPath(oldPath), toFsPath(newPath));
            },
            async copyFile(src, dest, mode = 0) {
                const overwrite = (Number(mode) & fsConstants.COPYFILE_EXCL) === 0;
                await host.fsCopyFileAsync(toFsPath(src), toFsPath(dest), overwrite);
            },
            async realpath(path) {
                return await host.fsRealpathAsync(toFsPath(path));
            },
            async mkdtemp(prefix) {
                return await host.fsMkdtempAsync(assertString(prefix, "prefix"));
            },
            async open(path, flags, mode) {
                const fd = await host.fsOpenAsync(toFsPath(path), parseOpenFlagsArg(flags), parseModeArg(mode, 0o666));
                return new FileHandle(fd);
            },
            async access(path, mode = fsConstants.F_OK) {
                await host.fsAccessAsync(toFsPath(path), parseModeArg(mode, fsConstants.F_OK));
            },
            async symlink(target, path, type) {
                await host.fsSymlinkAsync(
                    toFsPath(target),
                    toFsPath(path),
                    type === undefined || type === null ? undefined : assertString(type, "type"),
                );
            },
            async readlink(path, options) {
                return formatReadlinkTarget(await host.fsReadlinkAsync(toFsPath(path)), options);
            },
            async chmod(path, mode) {
                await host.fsChmodAsync(toFsPath(path), parseModeArg(mode));
            },
            async cp(src, dest, options) {
                const srcPath = toFsPath(src);
                const destPath = toFsPath(dest);
                const { nativeOpts, filter } = normalizeCpOptions(options);
                if (filter !== null) {
                    await checkCpPreflightAsync(srcPath, destPath, nativeOpts);
                    await cpAsyncWithFilter(srcPath, destPath, nativeOpts, filter, { entries: 0, activeDirs: new Set() }, 0);
                } else {
                    await host.fsCpAsync(srcPath, destPath, nativeOpts);
                }
            },
            async truncate(path, len = 0) {
                await host.fsTruncateAsync(toFsPath(path), validateNonNegInt(len ?? 0, "len"));
            },
            watch(filename, options) {
                const targetPath = toFsPath(filename);
                const opts = parseWatchOptions(options);
                const queue = [];
                const waiters = [];
                let closed = false;
                let watcherId = null;

                const settle = (err, item) => {
                    if (waiters.length > 0) {
                        const w = waiters.shift();
                        if (err) w.reject(err);
                        else w.resolve(item);
                    } else {
                        queue.push(err ? { err } : { item });
                    }
                };

                const closeWatcher = () => {
                    if (closed) return;
                    closed = true;
                    if (watcherId !== null) {
                        host.fsWatchClose(watcherId);
                        watcherId = null;
                    }
                    while (waiters.length > 0) {
                        waiters.shift().resolve({ value: undefined, done: true });
                    }
                };

                if (opts.signal && opts.signal.aborted) {
                    const err = opts.signal.reason !== undefined
                        ? opts.signal.reason
                        : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                    return {
                        async next() { throw err; },
                        async return() { return { value: undefined, done: true }; },
                        [Symbol.asyncIterator]() { return this; },
                    };
                }

                watcherId = host.fsWatch(targetPath, { persistent: opts.persistent, recursive: opts.recursive }, (eventType, changedFile, err) => {
                    if (closed) return;
                    if (err) {
                        settle(err, null);
                        closeWatcher();
                        return;
                    }
                    let formattedName = changedFile ?? null;
                    if (formattedName !== null && opts.encoding !== "utf8") {
                        const bytes = host.bufferDecode(formattedName, "utf8");
                        formattedName = opts.encoding === "buffer" ? toBuffer(bytes) : host.bufferEncode(bytes, opts.encoding);
                    }
                    settle(null, { value: { eventType, filename: formattedName }, done: false });
                });

                if (opts.signal && typeof opts.signal.addEventListener === "function") {
                    opts.signal.addEventListener("abort", () => {
                        const err = opts.signal.reason !== undefined
                            ? opts.signal.reason
                            : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                        settle(err, null);
                        closeWatcher();
                    }, { once: true });
                }

                return {
                    next() {
                        if (queue.length > 0) {
                            const entry = queue.shift();
                            return entry.err ? Promise.reject(entry.err) : Promise.resolve(entry.item);
                        }
                        if (closed) return Promise.resolve({ value: undefined, done: true });
                        return new Promise((resolve, reject) => waiters.push({ resolve, reject }));
                    },
                    return() {
                        closeWatcher();
                        return Promise.resolve({ value: undefined, done: true });
                    },
                    [Symbol.asyncIterator]() { return this; },
                };
            },
            constants: fsConstants,
        });
        fsSyncFields.promises = fsPromisesMod;

        let ReadStreamCtor = null;
        let WriteStreamCtor = null;
        let FsWatcherCtor = null;

        function getReadStreamCtor() {
            if (ReadStreamCtor !== null) return ReadStreamCtor;
            ReadStreamCtor = class ReadStream extends Readable {
                constructor(path, options) {
                    const opts = typeof options === "string"
                        ? { encoding: options }
                        : (options && typeof options === "object" ? options : {});
                    super({
                        highWaterMark: ownOpt(opts, "highWaterMark") ?? 65536,
                        encoding: ownOpt(opts, "encoding") ?? null,
                        autoDestroy: ownOpt(opts, "autoClose") !== false,
                        emitClose: ownOpt(opts, "emitClose") !== false,
                    });
                    this.path = path;
                    this.bytesRead = 0;
                    this._flags = ownOpt(opts, "flags") ?? "r";
                    this._mode = ownOpt(opts, "mode") ?? 0o666;
                    this._autoClose = ownOpt(opts, "autoClose") !== false;
                    this._emitClose = ownOpt(opts, "emitClose") !== false;
                    this._start = ownOpt(opts, "start");
                    this._end = ownOpt(opts, "end") ?? Infinity;
                    this._pos = this._start !== undefined ? this._start : null;
                    this._fd = ownOpt(opts, "fd") ?? null;
                    this._ownsFd = this._fd === null;
                    this.pending = this._fd === null;
                    this._closed = false;
                    this._closeEmitted = false;
                    this._readInFlight = false;
                    this._readPending = false;
                    this._readPendingSize = 0;
                    this._eof = false;
                    if (this._fd === null) {
                        host.fsOpenAsync(toFsPath(path), parseOpenFlagsArg(this._flags), parseModeArg(this._mode, 0o666))
                            .then((fd) => {
                                if (this._closed || this.destroyed) {
                                    this.pending = false;
                                    return host.fsCloseAsync(fd).catch(() => {});
                                }
                                this._fd = fd;
                                this.pending = false;
                                this.emit("open", fd);
                                this.emit("ready");
                                if (this._reading) {
                                    this._reading = false;
                                    this._doRead(this._readSize || 65536);
                                }
                            })
                            .catch((err) => {
                                this.pending = false;
                                this.destroy(err);
                            });
                    } else {
                        scheduleMicrotask(() => {
                            if (!this._closed && !this.destroyed) {
                                this.emit("open", this._fd);
                                this.emit("ready");
                            }
                        });
                    }
                }
                _read(size) {
                    if (this._closed || this.destroyed || this._eof) return;
                    if (this._fd === null) {
                        this._reading = true;
                        this._readSize = size;
                        return;
                    }
                    this._reading = false;
                    this._doRead(size);
                }
                _doRead(size) {
                    if (this._closed || this.destroyed || this._fd === null || this._eof) return;
                    if (this._readInFlight) {
                        this._readPending = true;
                        this._readPendingSize = size;
                        return;
                    }
                    let toRead = size;
                    if (this._end !== Infinity) {
                        const curPos = this._pos ?? this.bytesRead;
                        const remaining = this._end - curPos + 1;
                        if (remaining <= 0) {
                            this._eof = true;
                            this.push(null);
                            return;
                        }
                        if (toRead > remaining) toRead = remaining;
                    }
                    this._readInFlight = true;
                    const buf = Buffer.allocUnsafe(toRead);
                    host.fsReadAsync(this._fd, buf, this._pos)
                        .then((n) => {
                            if (this._closed || this.destroyed) {
                                this._readInFlight = false;
                                this._readPending = false;
                                return;
                            }
                            if (n === 0) {
                                this._eof = true;
                                this._readInFlight = false;
                                this._readPending = false;
                                this.push(null);
                                return;
                            }
                            this.bytesRead += n;
                            if (this._pos !== null) this._pos += n;
                            this._readInFlight = false;
                            this.push(buf.subarray(0, n));
                            if (this._readPending && !this._closed && !this.destroyed && !this._eof) {
                                const nextSize = this._readPendingSize || size;
                                this._readPending = false;
                                scheduleMicrotask(() => {
                                    if (!this._closed && !this.destroyed && !this._eof) {
                                        this._doRead(nextSize);
                                    }
                                });
                            } else {
                                this._readPending = false;
                            }
                        })
                        .catch((err) => {
                            this._readInFlight = false;
                            this._readPending = false;
                            this.destroy(err);
                        });
                }
                close(cb) {
                    if (this._closed) {
                        if (typeof cb === "function") scheduleMicrotask(() => cb(null));
                        return;
                    }
                    this._closed = true;
                    const finish = (err) => {
                        if (this._emitClose && !this._closeEmitted) {
                            this._closeEmitted = true;
                            if (this[kReadableState]) this[kReadableState].closed = true;
                            this.emit("close");
                        }
                        if (typeof cb === "function") cb(err ?? null);
                    };
                    if (this._fd !== null && this._ownsFd) {
                        const fd = this._fd;
                        this._fd = null;
                        host.fsCloseAsync(fd).then(() => finish(null), (err) => finish(err));
                    } else {
                        scheduleMicrotask(() => finish(null));
                    }
                }
                _destroy(err, cb) {
                    if (this._autoClose && !this._closed) {
                        this.close((closeErr) => cb(err || closeErr));
                    } else {
                        cb(err);
                    }
                }
            };
            return ReadStreamCtor;
        }

        function getWriteStreamCtor() {
            if (WriteStreamCtor !== null) return WriteStreamCtor;
            WriteStreamCtor = class WriteStream extends Writable {
                constructor(path, options) {
                    const opts = typeof options === "string"
                        ? { encoding: options }
                        : (options && typeof options === "object" ? options : {});
                    super({
                        highWaterMark: ownOpt(opts, "highWaterMark") ?? 16384,
                        defaultEncoding: ownOpt(opts, "encoding") ?? "utf8",
                        autoDestroy: ownOpt(opts, "autoClose") !== false,
                        emitClose: ownOpt(opts, "emitClose") !== false,
                    });
                    this.path = path;
                    this.bytesWritten = 0;
                    this._flags = ownOpt(opts, "flags") ?? "w";
                    this._mode = ownOpt(opts, "mode") ?? 0o666;
                    this._autoClose = ownOpt(opts, "autoClose") !== false;
                    this._emitClose = ownOpt(opts, "emitClose") !== false;
                    this._flush = Boolean(ownOpt(opts, "flush"));
                    this._pos = ownOpt(opts, "start") ?? null;
                    this._fd = ownOpt(opts, "fd") ?? null;
                    this._ownsFd = this._fd === null;
                    this.pending = this._fd === null;
                    this._closed = false;
                    this._closeEmitted = false;
                    this._openError = null;
                    this._openPromise = this._fd === null
                        ? host.fsOpenAsync(toFsPath(path), parseOpenFlagsArg(this._flags), parseModeArg(this._mode, 0o666))
                            .then((fd) => {
                                if (this._closed || this.destroyed) {
                                    this.pending = false;
                                    if (this._ownsFd) {
                                        return host.fsCloseAsync(fd).catch(() => {}).then(() => null);
                                    }
                                    return null;
                                }
                                this._fd = fd;
                                this.pending = false;
                                this.emit("open", fd);
                                this.emit("ready");
                                return fd;
                            })
                            .catch((err) => {
                                this.pending = false;
                                this._openError = err;
                                this.destroy(err);
                                return null;
                            })
                        : Promise.resolve(this._fd);
                    if (this._fd !== null) {
                        scheduleMicrotask(() => {
                            if (!this._closed && !this.destroyed) {
                                this.emit("open", this._fd);
                                this.emit("ready");
                            }
                        });
                    }
                }
                _write(chunk, encoding, callback) {
                    const bytes = toBytes(chunk, encoding);
                    this._openPromise
                        .then(async (fd) => {
                            if (fd === null || this._closed || this.destroyed) {
                                callback(this._openError || null);
                                return;
                            }
                            let off = 0;
                            while (off < bytes.length) {
                                const n = await host.fsWriteAsync(fd, typedArraySubarray(bytes, off), this._pos);
                                if (n === 0) break;
                                off += n;
                                this.bytesWritten += n;
                                if (this._pos !== null) this._pos += n;
                            }
                            callback(null);
                        })
                        .catch((err) => callback(err));
                }
                _final(callback) {
                    this._openPromise
                        .then(async (fd) => {
                            if (fd === null) {
                                callback(this._openError || null);
                                return;
                            }
                            if (this._flush && !this._closed) await host.fsFsyncAsync(fd);
                            callback(null);
                        })
                        .catch((err) => callback(err));
                }
                close(cb) {
                    if (this._closed) {
                        if (typeof cb === "function") scheduleMicrotask(() => cb(null));
                        return;
                    }
                    this._closed = true;
                    const finish = (err) => {
                        if (this._emitClose && !this._closeEmitted) {
                            this._closeEmitted = true;
                            if (this._writableState) this._writableState.closed = true;
                            this.emit("close");
                        }
                        if (typeof cb === "function") cb(err ?? null);
                    };
                    if (this._fd !== null && this._ownsFd) {
                        const fd = this._fd;
                        this._fd = null;
                        host.fsCloseAsync(fd).then(() => finish(null), (err) => finish(err));
                    } else {
                        scheduleMicrotask(() => finish(null));
                    }
                }
                _destroy(err, cb) {
                    if (this._autoClose && !this._closed) {
                        this.close((closeErr) => cb(err || closeErr));
                    } else {
                        cb(err);
                    }
                }
            };
            return WriteStreamCtor;
        }

        function getFsWatcherCtor() {
            if (FsWatcherCtor !== null) return FsWatcherCtor;
            FsWatcherCtor = class FSWatcher extends EventEmitter {
                constructor(filename, options, listener) {
                    super();
                    const opts = parseWatchOptions(options);
                    this._closed = false;
                    if (typeof listener === "function") {
                        this.on("change", listener);
                    }
                    if (opts.signal && opts.signal.aborted) {
                        this._watcherId = null;
                        scheduleMicrotask(() => {
                            const err = opts.signal.reason !== undefined
                                ? opts.signal.reason
                                : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                            this.emit("error", err);
                            this.close();
                        });
                        return;
                    }
                    this._watcherId = host.fsWatch(
                        toFsPath(filename),
                        { persistent: opts.persistent, recursive: opts.recursive },
                        (eventType, changedFile, err) => {
                            if (this._closed) return;
                            if (err) {
                                this.emit("error", err);
                                return;
                            }
                            let formatted = changedFile ?? null;
                            if (formatted !== null && opts.encoding !== "utf8") {
                                const bytes = host.bufferDecode(formatted, "utf8");
                                formatted = opts.encoding === "buffer"
                                    ? toBuffer(bytes)
                                    : host.bufferEncode(bytes, opts.encoding);
                            }
                            this.emit("change", eventType, formatted);
                        },
                    );
                    if (opts.signal && typeof opts.signal.addEventListener === "function") {
                        opts.signal.addEventListener("abort", () => {
                            const err = opts.signal.reason !== undefined
                                ? opts.signal.reason
                                : makeNodeError(makeError, "ABORT_ERR", "The operation was aborted");
                            this.emit("error", err);
                            this.close();
                        }, { once: true });
                    }
                }
                close() {
                    if (this._closed) return;
                    this._closed = true;
                    if (this._watcherId !== null) {
                        host.fsWatchClose(this._watcherId);
                        this._watcherId = null;
                    }
                    this.emit("close");
                }
                ref() {
                    if (!this._closed && this._watcherId !== null && typeof host.fsWatchRef === "function") {
                        host.fsWatchRef(this._watcherId);
                    }
                    return this;
                }
                unref() {
                    if (!this._closed && this._watcherId !== null && typeof host.fsWatchUnref === "function") {
                        host.fsWatchUnref(this._watcherId);
                    }
                    return this;
                }
            };
            return FsWatcherCtor;
        }

        fsSyncFields.createReadStream = function createReadStream(path, options) {
            const Ctor = getReadStreamCtor();
            return new Ctor(path, options);
        };
        fsSyncFields.createWriteStream = function createWriteStream(path, options) {
            const Ctor = getWriteStreamCtor();
            return new Ctor(path, options);
        };
        fsSyncFields.watch = function watch(filename, optionsOrListener, maybeListener) {
            let options = optionsOrListener;
            let listener = maybeListener;
            if (typeof optionsOrListener === "function") {
                listener = optionsOrListener;
                options = undefined;
            }
            const Ctor = getFsWatcherCtor();
            return new Ctor(filename, options, listener);
        };
    }

    function requireFsCallback(callback) {
        if (typeof callback !== "function") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                "The \"callback\" argument must be of type function",
            );
        }
    }

    function deliverFsCallback(callback, passValue, err, value, failed) {
        if (failed) callback(err);
        else if (passValue) callback(null, value);
        else callback(null);
    }

    function dispatchFsCallback(callback, passValue, syncFn, promiseFn) {
        requireFsCallback(callback);
        // Invoke `callback` outside any fs try/catch and outside the fs promise's
        // rejection handler. A throw inside the user callback must surface once
        // and must never be caught and delivered again as an fs error.
        // `scheduleMicrotask` prefers `queueMicrotask`, so a throw is an uncaught
        // exception in that job, not a rejection of the fs promise. The
        // `Promise.resolve().then` fallback is a separate promise: its rejection
        // does not re-enter this handler, so `callback` still runs at most once.
        if (hasFsPromises) {
            let promise;
            try {
                promise = promiseFn();
            } catch (err) {
                scheduleMicrotask(() => callback(err));
                return;
            }
            promise.then(
                (val) => {
                    scheduleMicrotask(() => {
                        if (passValue) callback(null, val);
                        else callback(null);
                    });
                },
                (err) => {
                    scheduleMicrotask(() => callback(err));
                },
            );
            return;
        }
        scheduleMicrotask(() => {
            let value;
            let err;
            let failed = false;
            try {
                value = syncFn();
            } catch (caught) {
                failed = true;
                err = caught;
            }
            deliverFsCallback(callback, passValue, err, value, failed);
        });
    }

    function shiftOptional(middle, callback) {
        if (typeof middle === "function") {
            return { middle: undefined, callback: middle };
        }
        return { middle, callback };
    }

    function resolveCallbackPath(callback, path) {
        requireFsCallback(callback);
        return toFsPath(path);
    }

    fsSyncFields.readFile = function readFile(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => fsSyncFields.readFileSync(resolved, shifted.middle),
            () => fsPromisesMod.readFile(resolved, shifted.middle),
        );
    };
    fsSyncFields.writeFile = function writeFile(path, data, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.writeFileSync(resolved, data, shifted.middle),
            () => fsPromisesMod.writeFile(resolved, data, shifted.middle),
        );
    };
    fsSyncFields.appendFile = function appendFile(path, data, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.appendFileSync(resolved, data, shifted.middle),
            () => fsPromisesMod.appendFile(resolved, data, shifted.middle),
        );
    };
    fsSyncFields.stat = function stat(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => fsSyncFields.statSync(resolved),
            () => fsPromisesMod.stat(resolved),
        );
    };
    fsSyncFields.lstat = function lstat(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => fsSyncFields.lstatSync(resolved),
            () => fsPromisesMod.lstat(resolved),
        );
    };
    fsSyncFields.mkdir = function mkdir(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        // `mkdirSync` returns undefined, so success is `callback(null)` with
        // `arguments.length === 1` even when `recursive` is true.
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.mkdirSync(resolved, shifted.middle),
            () => fsPromisesMod.mkdir(resolved, shifted.middle),
        );
    };
    fsSyncFields.readdir = function readdir(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => fsSyncFields.readdirSync(resolved, shifted.middle),
            () => fsPromisesMod.readdir(resolved, shifted.middle),
        );
    };
    fsSyncFields.access = function access(path, mode, callback) {
        const shifted = shiftOptional(mode, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.accessSync(resolved, shifted.middle),
            () => fsPromisesMod.access(resolved, shifted.middle),
        );
    };
    fsSyncFields.mkdtemp = function mkdtemp(prefix, options, callback) {
        const shifted = shiftOptional(options, callback);
        requireFsCallback(shifted.callback);
        const resolved = assertString(prefix, "prefix");
        dispatchFsCallback(
            shifted.callback,
            true,
            () => fsSyncFields.mkdtempSync(resolved),
            () => fsPromisesMod.mkdtemp(resolved),
        );
    };
    fsSyncFields.rm = function rm(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.rmSync(resolved, shifted.middle),
            () => fsPromisesMod.rm(resolved, shifted.middle),
        );
    };
    fsSyncFields.rmdir = function rmdir(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.rmdirSync(resolved, shifted.middle),
            () => fsPromisesMod.rmdir(resolved, shifted.middle),
        );
    };
    fsSyncFields.unlink = function unlink(path, callback) {
        const resolved = resolveCallbackPath(callback, path);
        dispatchFsCallback(
            callback,
            false,
            () => fsSyncFields.unlinkSync(resolved),
            () => fsPromisesMod.unlink(resolved),
        );
    };
    fsSyncFields.rename = function rename(oldPath, newPath, callback) {
        requireFsCallback(callback);
        const resolvedOld = toFsPath(oldPath);
        const resolvedNew = toFsPath(newPath);
        dispatchFsCallback(
            callback,
            false,
            () => fsSyncFields.renameSync(resolvedOld, resolvedNew),
            () => fsPromisesMod.rename(resolvedOld, resolvedNew),
        );
    };
    fsSyncFields.copyFile = function copyFile(src, dest, mode, callback) {
        const shifted = shiftOptional(mode, callback);
        requireFsCallback(shifted.callback);
        const resolvedSrc = toFsPath(src);
        const resolvedDest = toFsPath(dest);
        dispatchFsCallback(
            shifted.callback,
            false,
            () => fsSyncFields.copyFileSync(resolvedSrc, resolvedDest, shifted.middle ?? 0),
            () => fsPromisesMod.copyFile(resolvedSrc, resolvedDest, shifted.middle ?? 0),
        );
    };
    fsSyncFields.realpath = function realpath(path, options, callback) {
        const shifted = shiftOptional(options, callback);
        const resolved = resolveCallbackPath(shifted.callback, path);
        dispatchFsCallback(
            shifted.callback,
            true,
            () => fsSyncFields.realpathSync(resolved),
            () => fsPromisesMod.realpath(resolved),
        );
    };
    fsSyncFields.utimes = function utimes(path, atime, mtime, callback) {
        requireFsCallback(callback);
        const atimeSec = parseTimeLike(atime, "atime");
        const mtimeSec = parseTimeLike(mtime, "mtime");
        const resolved = toFsPath(path);
        dispatchFsCallback(
            callback,
            false,
            () => host.fsUtimesSync(resolved, atimeSec, mtimeSec),
            () => host.fsUtimesAsync(resolved, atimeSec, mtimeSec),
        );
    };

    // Node's `require("node:fs")` object is extensible: `graceful-fs` and
    // `fs-extra` attach symbols and patch `ReadStream`/`WriteStream` on it.
    // The closures above stay private to this factory; only the facade object
    // is mutable, matching Node.
    const fsMod = fsSyncFields;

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
        return out.buffer.slice(out.byteOffset, out.byteOffset + out.byteLength);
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
                (bytes) => callback(null, bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength)),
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
