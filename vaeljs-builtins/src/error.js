function installVaelError(host) {
    "use strict";

    const NativeError = Error;
    const NativeTypeError = TypeError;
    const NativeRangeError = RangeError;
    const NativeErrorIsError =
        typeof NativeError.isError === "function" ? NativeError.isError : null;
    const NativeSuppressedError =
        typeof SuppressedError === "function" ? SuppressedError : null;
    const NativeAggregateError =
        typeof AggregateError === "function" ? AggregateError : null;
    const NativeDate = typeof Date === "function" ? Date : null;
    const NativeMap = typeof Map === "function" ? Map : null;
    const NativeSet = typeof Set === "function" ? Set : null;
    const defineProperty = Object.defineProperty;
    const getPrototypeOf = Object.getPrototypeOf;
    const setPrototypeOf = Object.setPrototypeOf;
    const objectCreate = Object.create;
    const objectKeys = Object.keys;
    const freeze = Object.freeze;
    const isArray = Array.isArray;
    const hasOwn =
        typeof Object.hasOwn === "function"
            ? Object.hasOwn
            : Function.prototype.call.bind(Object.prototype.hasOwnProperty);
    const arrayPush = Function.prototype.call.bind(Array.prototype.push);
    const arrayJoin = Function.prototype.call.bind(Array.prototype.join);
    const strIndexOf = Function.prototype.call.bind(String.prototype.indexOf);
    const strSlice = Function.prototype.call.bind(String.prototype.slice);
    const strCharCodeAt = Function.prototype.call.bind(String.prototype.charCodeAt);
    const strToLowerCase = Function.prototype.call.bind(String.prototype.toLowerCase);
    const objectToString = Function.prototype.call.bind(Object.prototype.toString);
    const uncurry = Function.prototype.call.bind(Function.prototype.call);
    const symbolHasInstance = Symbol.hasInstance;
    const arrayBufferIsView = ArrayBuffer.isView;
    const toBoolean = Boolean;
    const makeWeakSet = WeakSet;
    const weakSetHas = Function.prototype.call.bind(WeakSet.prototype.has);
    const weakSetAdd = Function.prototype.call.bind(WeakSet.prototype.add);
    const weakSetDelete = Function.prototype.call.bind(WeakSet.prototype.delete);
    const makeWeakMap = WeakMap;
    const weakMapGet = Function.prototype.call.bind(WeakMap.prototype.get);
    const weakMapSet = Function.prototype.call.bind(WeakMap.prototype.set);
    const makeSet = Set;
    const setHas = Function.prototype.call.bind(Set.prototype.has);
    const setAdd = Function.prototype.call.bind(Set.prototype.add);
    const toNativeString = String;
    const numberIsInteger = Number.isInteger;
    const numberIsFinite = Number.isFinite;
    const numberIsNaN = Number.isNaN;
    const mathMin = Math.min;
    const jsonStringify = JSON.stringify;
    const captureStackTrace = NativeError.captureStackTrace;
    const dateToISOString =
        NativeDate !== null && typeof NativeDate.prototype.toISOString === "function"
            ? NativeDate.prototype.toISOString
            : null;
    const mapForEach =
        NativeMap !== null && typeof NativeMap.prototype.forEach === "function"
            ? NativeMap.prototype.forEach
            : null;
    const mapEntries =
        NativeMap !== null && typeof NativeMap.prototype.entries === "function"
            ? NativeMap.prototype.entries
            : null;
    const setValues =
        NativeSet !== null && typeof NativeSet.prototype.values === "function"
            ? NativeSet.prototype.values
            : null;
    const mapIteratorNext =
        NativeMap !== null
            ? Object.getPrototypeOf(new NativeMap().entries()).next
            : null;
    const setIteratorNext =
        NativeSet !== null
            ? Object.getPrototypeOf(new NativeSet().values()).next
            : null;
    const mapSizeGet =
        NativeMap !== null
            ? Object.getOwnPropertyDescriptor(NativeMap.prototype, "size")?.get ?? null
            : null;
    const setForEach =
        NativeSet !== null && typeof NativeSet.prototype.forEach === "function"
            ? NativeSet.prototype.forEach
            : null;
    const setSizeGet =
        NativeSet !== null
            ? Object.getOwnPropertyDescriptor(NativeSet.prototype, "size")?.get ?? null
            : null;

    if (host !== undefined && host !== null && typeof host !== "object") {
        throw new NativeTypeError("vael:error host must be an object when provided");
    }

    const MAX_SERIALIZE_DEPTH = 8;
    const MAX_SERIALIZE_NODES = 1024;
    const MAX_SERIALIZE_STRING = 4096;
    const MAX_SERIALIZE_BYTES = 65536;
    const MAX_CAUSE_STACK_DEPTH = 8;
    const MAX_CAUSE_STACK_ENTRY = 2048;
    const MAX_CAUSE_STACK_BYTES = 32768;
    const DEFAULT_CAUSE_DEPTH = 32;
    const MAX_CAUSE_NODES = 256;
    const MAX_PROTOTYPE_HOPS = 64;

    // Private unforgeable brand registries. Using WeakSets/WeakMaps ensures user
    // code cannot inspect or forge brand symbols or bypass class checks via
    // Object.setPrototypeOf().
    const taggedErrors = new makeWeakSet();
    const panicErrors = new makeWeakSet();
    const unhandledErrors = new makeWeakSet();
    const timeoutErrors = new makeWeakSet();
    const cancelledErrors = new makeWeakSet();
    const instanceCtor = new makeWeakMap();
    const errorCtors = new makeWeakSet();
    const baseStacks = new makeWeakMap();

    function defineOwnData(
        target,
        key,
        value,
        enumerable,
        writable,
        configurable = true,
    ) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            enumerable,
            writable,
            configurable,
        });
    }

    // JSON.stringify walks the prototype for a callable toJSON. An own
    // non-enumerable undefined blocks an inherited Object/Array.prototype.toJSON
    // without changing enumeration or the object/array prototype.
    function blockInheritedToJSON(target) {
        defineOwnData(target, "toJSON", undefined, false, true);
        return target;
    }

    function readOwn(obj, key) {
        return hasOwn(obj, key) ? obj[key] : undefined;
    }

    function safeRead(obj, key) {
        try {
            return obj[key];
        } catch {
            return undefined;
        }
    }

    function safeHasProp(obj, key) {
        try {
            return key in obj;
        } catch {
            return false;
        }
    }

    function safeCtorPrototype(ctor) {
        if (ctor === null || ctor === undefined) return null;
        try {
            return ctor.prototype;
        } catch {
            return null;
        }
    }

    function hasBoundedPrototype(value, targetProto) {
        if (targetProto === null || targetProto === undefined) return false;
        if (value === null || (typeof value !== "object" && typeof value !== "function")) {
            return false;
        }
        let cur = value;
        for (let hops = 0; hops < MAX_PROTOTYPE_HOPS; hops++) {
            cur = safeGetPrototypeOf(cur);
            if (cur === targetProto) return true;
            if (cur === null) return false;
        }
        return false;
    }

    function safeInstanceOf(value, ctor) {
        if (ctor === null || ctor === undefined) return false;
        if (ctor === NativeError && NativeErrorIsError !== null) {
            try {
                if (NativeErrorIsError(value)) return true;
            } catch {
                // Fall through to the bounded prototype walk.
            }
        }
        return hasBoundedPrototype(value, safeCtorPrototype(ctor));
    }

    function safeReadKey(obj, key) {
        try {
            return obj[key];
        } catch {
            return "[Throws]";
        }
    }

    function safeIsArray(value) {
        try {
            return isArray(value);
        } catch {
            return false;
        }
    }

    function safeArrayBufferIsView(value) {
        try {
            return arrayBufferIsView(value);
        } catch {
            return false;
        }
    }

    function safeLength(value) {
        const len = safeRead(value, "length");
        if (typeof len !== "number" || !numberIsFinite(len) || len < 0) return 0;
        return len;
    }

    function safeObjectTag(value) {
        try {
            return objectToString(value);
        } catch {
            return "";
        }
    }

    function isErrorLike(value) {
        if (value === null || typeof value !== "object") return false;
        if (safeInstanceOf(value, NativeError)) return true;
        if (safeObjectTag(value) === "[object Error]") return true;
        let name;
        let message;
        try {
            name = value.name;
            message = value.message;
        } catch {
            return false;
        }
        return typeof name === "string" && typeof message === "string";
    }

    function escapeControl(text) {
        const input = typeof text === "string" ? text : toNativeString(text);
        let out = "";
        for (let i = 0; i < input.length; i++) {
            const code = strCharCodeAt(input, i);
            if (code === 10) out += "\\n";
            else if (code === 13) out += "\\r";
            else if (code === 9) out += "\\t";
            else if (code < 0x20 || code === 0x7f) out += "?";
            else out += strSlice(input, i, i + 1);
        }
        return out;
    }

    const DEFAULT_REDACT_KEYS = {
        __proto__: null,
        authorization: true,
        "proxy-authorization": true,
        cookie: true,
        "set-cookie": true,
        password: true,
        passwd: true,
        secret: true,
        token: true,
        access_token: true,
        refresh_token: true,
        api_key: true,
        apikey: true,
        "x-api-key": true,
        private_key: true,
        privatekey: true,
        client_secret: true,
    };

    function isRedactedKey(state, key) {
        if (typeof key !== "string") return false;
        if (state.redactExtra !== undefined) {
            for (let i = 0; i < state.redactExtra.length; i++) {
                if (state.redactExtra[i] === key) return true;
            }
        }
        if (state.redactDefault === false) return false;
        const lower = strToLowerCase(key);
        return hasOwn(DEFAULT_REDACT_KEYS, lower);
    }

    function redactedValueOr(state, key, produce) {
        if (isRedactedKey(state, key)) {
            chargeBudget(state, 12);
            return "[REDACTED]";
        }
        return produce();
    }

    function isStackSuppressed(state) {
        return (
            isRedactedKey(state, "name") ||
            isRedactedKey(state, "_tag") ||
            isRedactedKey(state, "message") ||
            isRedactedKey(state, "cause") ||
            isRedactedKey(state, "stack")
        );
    }

    // UTF-8 size of one code point: ASCII 1, <= U+07FF 2, BMP 3, supplementary 4.
    function utf8BytesForCode(code, next) {
        if (code <= 0x7f) return 1;
        if (code <= 0x7ff) return 2;
        if (code >= 0xd800 && code <= 0xdbff && next >= 0xdc00 && next <= 0xdfff) return 4;
        return 3;
    }

    function utf8ByteLength(text) {
        const input = typeof text === "string" ? text : toNativeString(text);
        let bytes = 0;
        for (let i = 0; i < input.length; i++) {
            const code = strCharCodeAt(input, i);
            const next = i + 1 < input.length ? strCharCodeAt(input, i + 1) : 0;
            const size = utf8BytesForCode(code, next);
            bytes += size;
            if (size === 4) i += 1;
        }
        return bytes;
    }

    // Byte length of JSON.stringify(text), including quotes. Matches both
    // engines: quotes, backslashes, and the short C0 escapes cost 2; other C0
    // controls and lone surrogates cost 6 (`\uXXXX`); a surrogate pair is the
    // 4-byte UTF-8 sequence JSON leaves unescaped.
    function jsonStringByteCost(text) {
        const input = typeof text === "string" ? text : toNativeString(text);
        let bytes = 2;
        for (let i = 0; i < input.length; i++) {
            const code = strCharCodeAt(input, i);
            if (code === 0x22 || code === 0x5c) {
                bytes += 2;
            } else if (code === 0x08 || code === 0x09 || code === 0x0a || code === 0x0c || code === 0x0d) {
                bytes += 2;
            } else if (code < 0x20) {
                bytes += 6;
            } else if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < input.length ? strCharCodeAt(input, i + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    bytes += 4;
                    i += 1;
                } else {
                    bytes += 6;
                }
            } else if (code >= 0xdc00 && code <= 0xdfff) {
                bytes += 6;
            } else {
                bytes += utf8BytesForCode(code, 0);
            }
        }
        return bytes;
    }

    function chargeBudget(state, cost) {
        if (cost <= 0) return true;
        if (state.bytes + cost > MAX_SERIALIZE_BYTES) {
            state.bytes = MAX_SERIALIZE_BYTES;
            return false;
        }
        state.bytes += cost;
        return true;
    }

    function fitJsonString(text, budget) {
        const marker = "...[MaxBytes]";
        if (jsonStringByteCost(text) <= budget) return text;
        if (budget < jsonStringByteCost(marker)) return "";
        let end = 0;
        for (let i = 0; i < text.length; ) {
            let next = i + 1;
            const code = strCharCodeAt(text, i);
            if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
                const low = strCharCodeAt(text, i + 1);
                if (low >= 0xdc00 && low <= 0xdfff) next = i + 2;
            }
            if (jsonStringByteCost(strSlice(text, 0, next) + marker) > budget) break;
            end = next;
            i = next;
        }
        return strSlice(text, 0, end) + marker;
    }

    function measuredJsonBytes(value) {
        let encoded;
        try {
            encoded = jsonStringify(value);
        } catch {
            return MAX_SERIALIZE_BYTES + 1;
        }
        if (typeof encoded !== "string") return 0;
        return utf8ByteLength(encoded);
    }

    // Last line of defense: the charged estimate can miss a punctuation byte,
    // but the value handed to JSON.stringify must still fit the cap.
    // Optional metadata, including _tag and helpUrl, is dropped before code
    // or message are shrunk.
    function enforceSerializeBudget(out) {
        if (measuredJsonBytes(out) <= MAX_SERIALIZE_BYTES) return out;
        const optionalFirst = ["_tag", "helpUrl", "cause"];
        for (let i = 0; i < optionalFirst.length; i++) {
            const key = optionalFirst[i];
            if (!hasOwn(out, key)) continue;
            delete out[key];
            if (measuredJsonBytes(out) <= MAX_SERIALIZE_BYTES) return out;
        }
        const keys = objectKeys(out);
        for (let i = keys.length - 1; i >= 0; i--) {
            const key = keys[i];
            if (key === "name" || key === "code" || key === "message") continue;
            delete out[key];
            if (measuredJsonBytes(out) <= MAX_SERIALIZE_BYTES) return out;
        }
        const shrinkable = ["message", "code", "name"];
        for (let i = 0; i < shrinkable.length; i++) {
            const key = shrinkable[i];
            if (!hasOwn(out, key)) continue;
            if (typeof out[key] === "string") out[key] = fitJsonString(out[key], 64);
            else delete out[key];
            if (measuredJsonBytes(out) <= MAX_SERIALIZE_BYTES) return out;
        }
        const rest = objectKeys(out);
        for (let i = 0; i < rest.length; i++) delete out[rest[i]];
        defineOwnData(out, "truncated", "[MaxBytes]", true, true);
        return out;
    }

    function chargeString(state, text) {
        if (state.bytes >= MAX_SERIALIZE_BYTES) return "";
        let out = typeof text === "string" ? text : toNativeString(text);
        const maxLen =
            typeof state.maxStringLength === "number"
                ? mathMin(state.maxStringLength, MAX_SERIALIZE_STRING)
                : MAX_SERIALIZE_STRING;
        if (out.length > maxLen) {
            out = strSlice(out, 0, maxLen) + "...[truncated]";
        }
        const remaining = MAX_SERIALIZE_BYTES - state.bytes;
        if (jsonStringByteCost(out) > remaining) {
            out = fitJsonString(out, remaining);
        }
        const cost = jsonStringByteCost(out);
        state.bytes += cost;
        if (state.bytes > MAX_SERIALIZE_BYTES) state.bytes = MAX_SERIALIZE_BYTES;
        return out;
    }

    // Reserve `"key":` plus the separating comma. The value's own JSON cost is
    // charged separately, so a property cannot hide its punctuation outside the cap.
    function noteKey(state, key) {
        const text = typeof key === "string" ? key : toNativeString(key);
        return chargeBudget(state, jsonStringByteCost(text) + 2);
    }

    // Charge a property name against the byte budget. A name that does not fit
    // is not copied into the output, so a huge key cannot bypass the cap.
    function takeKey(state, key) {
        const text = typeof key === "string" ? key : toNativeString(key);
        if (text.length > MAX_SERIALIZE_STRING) return null;
        if (state.bytes >= MAX_SERIALIZE_BYTES) return null;
        if (!noteKey(state, text)) return null;
        return text;
    }

    function assertOptionalOptions(options, name) {
        if (options !== undefined && options !== null && typeof options !== "object") {
            throw new NativeTypeError(name + " options must be an object when provided");
        }
    }

    function parseSerializeOptions(options, name) {
        assertOptionalOptions(options, name);
        const result = {
            __proto__: null,
            redactDefault: true,
            redactExtra: undefined,
            maxStringLength: undefined,
            includeCauseData: true,
        };
        if (options === undefined || options === null) return result;
        const rawRedact = readOwn(options, "redact");
        if (rawRedact === false) {
            result.redactDefault = false;
        } else if (rawRedact === true || rawRedact === undefined) {
            // Default denylist applies.
        } else if (safeIsArray(rawRedact)) {
            const extra = [];
            let length = 0;
            try {
                length = rawRedact.length;
            } catch (error) {
                throw new NativeRangeError(name + " redact array length is unreadable", {
                    __proto__: null,
                    cause: error,
                });
            }
            if (
                typeof length !== "number" ||
                !numberIsFinite(length) ||
                !numberIsInteger(length) ||
                length < 0
            ) {
                throw new NativeTypeError(
                    name + " redact array length must be a non-negative integer",
                );
            }
            if (length > MAX_SERIALIZE_NODES) {
                throw new NativeRangeError(
                    name + " redact array must have at most 1024 entries",
                );
            }
            for (let i = 0; i < length; i++) {
                const key = rawRedact[i];
                if (typeof key === "string") arrayPush(extra, key);
            }
            result.redactExtra = extra;
        } else {
            throw new NativeTypeError(name + " redact must be a boolean or string array");
        }
        const rawMax = readOwn(options, "maxStringLength");
        if (rawMax !== undefined) {
            if (typeof rawMax !== "number" || !numberIsFinite(rawMax) || rawMax < 1) {
                throw new NativeTypeError(
                    name + " maxStringLength must be a positive finite number",
                );
            }
            result.maxStringLength = mathMin(rawMax, MAX_SERIALIZE_STRING);
        }
        const rawInclude = readOwn(options, "includeCauseData");
        if (rawInclude !== undefined) {
            result.includeCauseData = toBoolean(rawInclude);
        }
        return result;
    }

    function formatSummary(value, maxStringLength, redactDefault, redactExtra) {
        switch (typeof value) {
            case "string":
                return chargeString(
                    {
                        __proto__: null,
                        nodes: 0,
                        bytes: 0,
                        redactDefault: redactDefault === false ? false : true,
                        redactExtra: undefined,
                        maxStringLength:
                            typeof maxStringLength === "number"
                                ? maxStringLength
                                : MAX_CAUSE_STACK_ENTRY,
                    },
                    escapeControl(value),
                );
            case "undefined":
                return "undefined";
            case "boolean":
            case "number":
            case "symbol":
                return toNativeString(value);
            case "bigint":
                return toNativeString(value) + "n";
            case "function": {
                const fnState = {
                    __proto__: null,
                    redactDefault: redactDefault === false ? false : true,
                    redactExtra: safeIsArray(redactExtra) ? redactExtra : undefined,
                };
                if (isRedactedKey(fnState, "name")) {
                    return "[Function: [REDACTED]]";
                }
                const fnName = safeRead(value, "name");
                if (typeof fnName === "string" && fnName) {
                    return "[Function: " + escapeControl(fnName) + "]";
                }
                return "[Function]";
            }
            case "object": {
                if (value === null) return "null";
                if (isErrorLike(value)) {
                    const errorState = {
                        __proto__: null,
                        redactDefault: redactDefault === false ? false : true,
                        redactExtra: safeIsArray(redactExtra) ? redactExtra : undefined,
                        maxStringLength:
                            typeof maxStringLength === "number"
                                ? maxStringLength
                                : MAX_CAUSE_STACK_ENTRY,
                    };
                    const name = safeRead(value, "name");
                    const msg = safeRead(value, "message");
                    const n =
                        typeof name === "string" && name
                            ? isRedactedKey(errorState, "name")
                                ? "[REDACTED]"
                                : name
                            : "Error";
                    if (typeof msg === "string" && msg) {
                        const text = isRedactedKey(errorState, "message")
                            ? "[REDACTED]"
                            : msg;
                        return escapeControl(n + ": " + text);
                    }
                    return escapeControl(n);
                }
                try {
                    const summaryState = {
                        __proto__: null,
                        nodes: 0,
                        bytes: 0,
                        redactDefault: redactDefault === false ? false : true,
                        redactExtra: safeIsArray(redactExtra) ? redactExtra : undefined,
                        maxStringLength:
                            typeof maxStringLength === "number"
                                ? maxStringLength
                                : MAX_CAUSE_STACK_ENTRY,
                    };
                    const bounded = serializeValue(
                        value,
                        new makeWeakSet(),
                        0,
                        summaryState,
                    );
                    const text = jsonStringify(bounded);
                    return text !== undefined ? text : "[Object]";
                } catch {
                    return "[Object]";
                }
            }
        }
    }

    function safeGetPrototypeOf(value) {
        try {
            return getPrototypeOf(value);
        } catch {
            return null;
        }
    }

    function isConstructorOrSubclass(actualCtor, targetCtor) {
        let cur = actualCtor;
        for (let hops = 0; typeof cur === "function" && hops < MAX_PROTOTYPE_HOPS; hops++) {
            if (cur === targetCtor) return true;
            cur = safeGetPrototypeOf(cur);
        }
        return false;
    }

    function checkBrand(brandSet, targetCtor, value) {
        if (typeof targetCtor !== "function") return false;
        if (!weakSetHas(brandSet, value)) return false;
        const actualCtor = weakMapGet(instanceCtor, value);
        return isConstructorOrSubclass(actualCtor, targetCtor);
    }

    function serializeValue(value, active, depth, state) {
        if (state.bytes === undefined) state.bytes = 0;
        if (state.redactDefault === undefined) state.redactDefault = true;
        if (state.nodes >= MAX_SERIALIZE_NODES) return "[MaxNodes]";
        if (state.bytes >= MAX_SERIALIZE_BYTES) return "[MaxBytes]";
        state.nodes += 1;

        if (value === null || value === undefined) return value;
        switch (typeof value) {
            case "string":
                return chargeString(state, value);
            case "number": {
                const numText = numberIsFinite(value) ? jsonStringify(value) : "null";
                if (typeof numText === "string") chargeBudget(state, utf8ByteLength(numText));
                return value;
            }
            case "boolean":
                chargeBudget(state, value ? 4 : 5);
                return value;
            case "bigint":
                return chargeString(state, toNativeString(value) + "n");
            case "symbol":
                return chargeString(state, toNativeString(value));
            case "function": {
                if (isRedactedKey(state, "name")) {
                    return "[Function: [REDACTED]]";
                }
                const fnName = safeRead(value, "name");
                if (typeof fnName === "string" && fnName) {
                    return "[Function: " + chargeString(state, fnName) + "]";
                }
                return "[Function]";
            }
            case "object":
                break;
        }

        if (depth >= MAX_SERIALIZE_DEPTH) return "[MaxDepth]";
        if (weakSetHas(active, value)) return "[Circular]";

        weakSetAdd(active, value);
        try {
            const tag = safeObjectTag(value);
            if (tag === "[object Date]") {
                let iso;
                if (dateToISOString !== null) {
                    try {
                        iso = uncurry(dateToISOString, value);
                    } catch {
                        iso = "Invalid Date";
                    }
                } else {
                    iso = "Invalid Date";
                }
                return chargeString(state, iso);
            }
            if (tag === "[object Map]" && mapEntries !== null && mapIteratorNext !== null) {
                const out = blockInheritedToJSON({});
                const entries = blockInheritedToJSON([]);
                let count = 0;
                try {
                    const iterator = uncurry(mapEntries, value);
                    while (count < MAX_SERIALIZE_NODES && state.nodes < MAX_SERIALIZE_NODES) {
                        const step = uncurry(mapIteratorNext, iterator);
                        if (!step || step.done) break;
                        count += 1;
                        const entry = step.value;
                        const entryKey = entry[0];
                        const pair = blockInheritedToJSON([]);
                        arrayPush(
                            pair,
                            serializeValue(entryKey, active, depth + 1, state),
                        );
                        if (isRedactedKey(state, entryKey)) {
                            chargeBudget(state, 12);
                            arrayPush(pair, "[REDACTED]");
                        } else {
                            arrayPush(
                                pair,
                                serializeValue(entry[1], active, depth + 1, state),
                            );
                        }
                        arrayPush(entries, pair);
                    }
                } catch {
                    return "[Unserializable]";
                }
                let size = count;
                if (mapSizeGet !== null) {
                    try {
                        size = uncurry(mapSizeGet, value);
                    } catch {
                        size = count;
                    }
                }
                defineOwnData(out, "[Map]", entries, true, true);
                defineOwnData(out, "size", size, true, true);
                return out;
            }
            if (tag === "[object Set]" && setValues !== null && setIteratorNext !== null) {
                const out = blockInheritedToJSON({});
                const values = blockInheritedToJSON([]);
                let count = 0;
                try {
                    const iterator = uncurry(setValues, value);
                    while (count < MAX_SERIALIZE_NODES && state.nodes < MAX_SERIALIZE_NODES) {
                        const step = uncurry(setIteratorNext, iterator);
                        if (!step || step.done) break;
                        count += 1;
                        arrayPush(values, serializeValue(step.value, active, depth + 1, state));
                    }
                } catch {
                    return "[Unserializable]";
                }
                let size = count;
                if (setSizeGet !== null) {
                    try {
                        size = uncurry(setSizeGet, value);
                    } catch {
                        size = count;
                    }
                }
                defineOwnData(out, "[Set]", values, true, true);
                defineOwnData(out, "size", size, true, true);
                return out;
            }
            if (tag === "[object RegExp]") {
                const src = safeRead(value, "source");
                const flags = safeRead(value, "flags");
                return chargeString(
                    state,
                    "/" +
                        (typeof src === "string" ? src : "") +
                        "/" +
                        (typeof flags === "string" ? flags : ""),
                );
            }
            if (safeIsArray(value)) {
                chargeBudget(state, 2);
                const arr = blockInheritedToJSON([]);
                const length = safeLength(value);
                const directLimit = mathMin(length, MAX_SERIALIZE_NODES);
                const directKeys = [];
                for (let i = 0; i < directLimit; i++) {
                    if (state.nodes >= MAX_SERIALIZE_NODES) {
                        arrayPush(arr, "[MaxNodes]");
                        break;
                    }
                    if (!hasOwn(value, i)) continue;
                    chargeBudget(state, 1);
                    arrayPush(arr, serializeValue(safeReadKey(value, i), active, depth + 1, state));
                }
                if (length > directLimit && state.nodes < MAX_SERIALIZE_NODES) {
                    // Sparse arrays can have a tiny set of entries past the direct
                    // scan window (for example sparse[1e8]); walk own enumerable
                    // keys with an early stop instead of materializing Object.keys.
                    for (const key in value) {
                        if (!hasOwn(value, key)) continue;
                        const idx = +key;
                        if (!numberIsInteger(idx) || idx < 0 || toNativeString(idx) !== key) {
                            continue;
                        }
                        if (idx < directLimit) continue;
                        chargeBudget(state, 1);
                        if (state.nodes >= MAX_SERIALIZE_NODES) {
                            arrayPush(arr, "[MaxNodes]");
                            break;
                        }
                        arrayPush(arr, serializeValue(safeReadKey(value, key), active, depth + 1, state));
                    }
                }
                return arr;
            }

            if (safeArrayBufferIsView(value)) {
                const out = blockInheritedToJSON({});
                const length = safeLength(value);
                const limit = mathMin(length, MAX_SERIALIZE_NODES);
                for (let i = 0; i < limit; i++) {
                    if (state.nodes >= MAX_SERIALIZE_NODES) {
                        defineOwnData(out, toNativeString(i), "[MaxNodes]", true, true);
                        break;
                    }
                    defineOwnData(
                        out,
                        toNativeString(i),
                        serializeValue(safeReadKey(value, i), active, depth + 1, state),
                        true,
                        true,
                    );
                }
                defineOwnData(out, "length", length, true, true);
                defineOwnData(out, "[TypedArray]", tag, true, true);
                return out;
            }

            if (isErrorLike(value)) {
                chargeBudget(state, 2);
                const out = blockInheritedToJSON({});
                const errName = safeRead(value, "name");
                const errMsg = safeRead(value, "message");
                defineOwnData(
                    out,
                    "name",
                    redactedValueOr(state, "name", () =>
                        typeof errName === "string" ? chargeString(state, errName) : "Error",
                    ),
                    true,
                    true,
                );
                if (hasOwn(value, "code")) {
                    defineOwnData(
                        out,
                        "code",
                        redactedValueOr(state, "code", () =>
                            serializeValue(
                                safeRead(value, "code"),
                                active,
                                depth + 1,
                                state,
                            ),
                        ),
                        true,
                        true,
                    );
                }
                defineOwnData(
                    out,
                    "message",
                    redactedValueOr(state, "message", () =>
                        typeof errMsg === "string" ? chargeString(state, errMsg) : "",
                    ),
                    true,
                    true,
                );
                let count = 0;
                for (const key in value) {
                    if (!hasOwn(value, key)) continue;
                    if (
                        key === "__proto__" ||
                        key === "name" ||
                        key === "code" ||
                        key === "message" ||
                        key === "cause"
                    ) {
                        continue;
                    }
                    count += 1;
                    if (state.nodes >= MAX_SERIALIZE_NODES || count > MAX_SERIALIZE_NODES) {
                        defineOwnData(out, "truncated", "[MaxNodes]", true, true);
                        break;
                    }
                    if (state.bytes >= MAX_SERIALIZE_BYTES) {
                        defineOwnData(out, "truncated", "[MaxBytes]", true, true);
                        break;
                    }
                    const storedKey = takeKey(state, key);
                    if (storedKey === null) {
                        defineOwnData(out, "truncated", "[MaxBytes]", true, true);
                        break;
                    }
                    let childValue;
                    if (
                        isRedactedKey(state, key) ||
                        (key === "stack" && isStackSuppressed(state))
                    ) {
                        childValue = "[REDACTED]";
                    } else {
                        childValue = serializeValue(
                            safeReadKey(value, key),
                            active,
                            depth + 1,
                            state,
                        );
                    }
                    defineOwnData(out, storedKey, childValue, true, true);
                }
                if (hasOwn(value, "cause") && state.bytes < MAX_SERIALIZE_BYTES) {
                    defineOwnData(
                        out,
                        "cause",
                        redactedValueOr(state, "cause", () =>
                            serializeValue(
                                safeRead(value, "cause"),
                                active,
                                depth + 1,
                                state,
                            ),
                        ),
                        true,
                        true,
                    );
                }
                return out;
            }

            chargeBudget(state, 2);
            const out = blockInheritedToJSON({});
            let count = 0;
            for (const key in value) {
                if (!hasOwn(value, key)) continue;
                if (key === "__proto__") continue;
                count += 1;
                if (state.nodes >= MAX_SERIALIZE_NODES || count > MAX_SERIALIZE_NODES) {
                    defineOwnData(out, "truncated", "[MaxNodes]", true, true);
                    break;
                }
                if (state.bytes >= MAX_SERIALIZE_BYTES) {
                    defineOwnData(out, "truncated", "[MaxBytes]", true, true);
                    break;
                }
                const storedKey = takeKey(state, key);
                if (storedKey === null) {
                    defineOwnData(out, "truncated", "[MaxBytes]", true, true);
                    break;
                }
                let childValue;
                if (
                    isRedactedKey(state, key) ||
                    (key === "stack" && isStackSuppressed(state))
                ) {
                    childValue = "[REDACTED]";
                } else {
                    childValue = serializeValue(
                        safeReadKey(value, key),
                        active,
                        depth + 1,
                        state,
                    );
                }
                defineOwnData(out, storedKey, childValue, true, true);
            }
            return out;
        } catch {
            return "[Unserializable]";
        } finally {
            weakSetDelete(active, value);
        }
    }

    function serializeMeta(value, active, state) {
        if (typeof value === "string") return chargeString(state, value);
        return serializeValue(value, active, 1, state);
    }

    function trimTrailingNewlines(text) {
        let end = text.length;
        while (end > 0) {
            const code = strCharCodeAt(text, end - 1);
            if (code === 10 || code === 13) end -= 1;
            else break;
        }
        return strSlice(text, 0, end);
    }

    function appendCauseStack(errInstance, cause) {
        const baseStack = safeRead(errInstance, "stack");
        if (typeof baseStack !== "string" || baseStack.length === 0) return;
        // Keep the un-augmented stack so outer wrappers can append this error
        // without copying its whole already-formatted cause chain.
        weakMapSet(baseStacks, errInstance, baseStack);

        const visited = new makeWeakSet();
        weakSetAdd(visited, errInstance);

        const parts = [baseStack];
        let totalBytes = baseStack.length;
        let cur = cause;
        let depth = 0;

        while (cur !== undefined && cur !== null && depth < MAX_CAUSE_STACK_DEPTH) {
            if (typeof cur === "object" || typeof cur === "function") {
                if (weakSetHas(visited, cur)) {
                    arrayPush(parts, "Caused by: [Circular]");
                    break;
                }
                weakSetAdd(visited, cur);
            }

            if (isErrorLike(cur)) {
                let curStack = weakMapGet(baseStacks, cur);
                if (typeof curStack !== "string") curStack = safeRead(cur, "stack");
                const summary = formatSummary(cur, MAX_CAUSE_STACK_ENTRY);
                let entry;
                if (typeof curStack === "string" && curStack.length > 0) {
                    const trimmed = trimTrailingNewlines(curStack);
                    let stackText =
                        trimmed.length > MAX_CAUSE_STACK_ENTRY
                            ? strSlice(trimmed, 0, MAX_CAUSE_STACK_ENTRY) + "...[truncated]"
                            : trimmed;
                    if (strIndexOf(stackText, summary) === 0) {
                        entry = "Caused by: " + stackText;
                    } else {
                        entry = "Caused by: " + summary + "\n" + stackText;
                    }
                } else {
                    entry = "Caused by: " + summary;
                }
                if (totalBytes + entry.length > MAX_CAUSE_STACK_BYTES) {
                    arrayPush(parts, "Caused by: ...[truncated]");
                    break;
                }
                arrayPush(parts, entry);
                totalBytes += entry.length;
                cur = hasOwn(cur, "cause") ? safeRead(cur, "cause") : undefined;
                depth += 1;
            } else {
                const summary = formatSummary(cur, MAX_CAUSE_STACK_ENTRY);
                const entry = "Caused by: " + summary;
                if (totalBytes + entry.length <= MAX_CAUSE_STACK_BYTES) {
                    arrayPush(parts, entry);
                }
                break;
            }
        }

        if (parts.length > 1) {
            defineOwnData(errInstance, "stack", arrayJoin(parts, "\n"), false, true);
        }
    }

    /**
     * Base error class for Vael error types with a non-enumerable `name`,
     * enumerable `code`, optional `helpUrl`, cause chaining, and cycle-safe
     * `toJSON()`.
     */
    class VaelError extends NativeError {
        constructor(message, options) {
            assertOptionalOptions(options, "VaelError");
            const msg = message === undefined ? "" : toNativeString(message);
            const hasCause = options != null && hasOwn(options, "cause");
            const cause = hasCause ? options.cause : undefined;
            super(msg, hasCause ? { __proto__: null, cause } : undefined);

            let initialName = "VaelError";
            const explicitName = options != null ? readOwn(options, "name") : undefined;
            if (explicitName !== undefined) {
                initialName = toNativeString(explicitName);
            } else if (new.target !== undefined && new.target !== VaelError) {
                const targetTag = safeRead(new.target, "tag");
                if (typeof targetTag === "string" && targetTag.length > 0) {
                    initialName = targetTag;
                } else {
                    const targetName = safeRead(new.target, "name");
                    if (typeof targetName === "string" && targetName.length > 0) {
                        initialName = targetName;
                    }
                }
            }
            defineOwnData(this, "name", initialName, false, false, false);

            const rawCode = options != null ? readOwn(options, "code") : undefined;
            const code = rawCode !== undefined ? toNativeString(rawCode) : "VAEL_ERROR";
            defineOwnData(this, "code", code, true, false);

            const rawHelpUrl = options != null ? readOwn(options, "helpUrl") : undefined;
            if (rawHelpUrl !== undefined) {
                defineOwnData(this, "helpUrl", toNativeString(rawHelpUrl), true, false, false);
            }

            if (new.target !== undefined) {
                setPrototypeOf(this, new.target.prototype);
            }
            if (typeof captureStackTrace === "function" && new.target !== undefined) {
                captureStackTrace(this, new.target);
            }
            if (hasCause && cause !== undefined) {
                appendCauseStack(this, cause);
            }
        }

        toJSON(options) {
            if (typeof options === "string" || typeof options === "number") {
                options = undefined;
            }
            const parsed = parseSerializeOptions(options, "VaelError.toJSON");
            const active = new makeWeakSet();
            weakSetAdd(active, this);
            const state = {
                __proto__: null,
                nodes: 1,
                bytes: 0,
                redactDefault: parsed.redactDefault !== false,
                redactExtra: parsed.redactExtra,
                maxStringLength: parsed.maxStringLength,
            };
            try {
                // name, code, and message are reserved before optional metadata so
                // an oversized _tag cannot erase the fields a caller needs.
                const out = blockInheritedToJSON({});
                chargeBudget(state, 2);
                if (noteKey(state, "name")) {
                    defineOwnData(
                        out,
                        "name",
                        redactedValueOr(state, "name", () => {
                            const name = safeRead(this, "name");
                            return chargeString(
                                state,
                                typeof name === "string" ? name : "VaelError",
                            );
                        }),
                        true,
                        true,
                    );
                }
                if (noteKey(state, "code")) {
                    defineOwnData(
                        out,
                        "code",
                        redactedValueOr(state, "code", () =>
                            serializeMeta(safeRead(this, "code"), active, state),
                        ),
                        true,
                        true,
                    );
                }
                if (noteKey(state, "message")) {
                    defineOwnData(
                        out,
                        "message",
                        redactedValueOr(state, "message", () => {
                            const message = safeRead(this, "message");
                            return chargeString(
                                state,
                                typeof message === "string" ? message : "",
                            );
                        }),
                        true,
                        true,
                    );
                }
                if (hasOwn(this, "_tag") && noteKey(state, "_tag")) {
                    defineOwnData(
                        out,
                        "_tag",
                        redactedValueOr(state, "_tag", () =>
                            serializeMeta(safeRead(this, "_tag"), active, state),
                        ),
                        true,
                        true,
                    );
                }
                if (hasOwn(this, "helpUrl") && noteKey(state, "helpUrl")) {
                    const helpUrl = safeRead(this, "helpUrl");
                    if (helpUrl !== undefined) {
                        defineOwnData(
                            out,
                            "helpUrl",
                            redactedValueOr(state, "helpUrl", () =>
                                serializeMeta(helpUrl, active, state),
                            ),
                            true,
                            true,
                        );
                    }
                }
                let customCount = 0;
                for (const key in this) {
                    if (!hasOwn(this, key)) continue;
                    if (
                        key === "__proto__" ||
                        key === "name" ||
                        key === "_tag" ||
                        key === "code" ||
                        key === "message" ||
                        key === "helpUrl" ||
                        key === "cause"
                    ) {
                        continue;
                    }
                    customCount += 1;
                    if (
                        state.nodes >= MAX_SERIALIZE_NODES ||
                        customCount > MAX_SERIALIZE_NODES
                    ) {
                        defineOwnData(out, "truncated", "[MaxNodes]", true, true);
                        break;
                    }
                    if (state.bytes >= MAX_SERIALIZE_BYTES) {
                        defineOwnData(out, "truncated", "[MaxBytes]", true, true);
                        break;
                    }
                    const storedKey = takeKey(state, key);
                    if (storedKey === null) {
                        defineOwnData(out, "truncated", "[MaxBytes]", true, true);
                        break;
                    }
                    let childValue;
                    if (isRedactedKey(state, key)) {
                        chargeBudget(state, 12);
                        childValue = "[REDACTED]";
                    } else {
                        childValue = serializeValue(
                            safeReadKey(this, key),
                            active,
                            1,
                            state,
                        );
                    }
                    defineOwnData(out, storedKey, childValue, true, true);
                }
                if (
                    parsed.includeCauseData !== false &&
                    hasOwn(this, "cause") &&
                    noteKey(state, "cause")
                ) {
                    defineOwnData(
                        out,
                        "cause",
                        redactedValueOr(state, "cause", () =>
                            serializeValue(safeRead(this, "cause"), active, 1, state),
                        ),
                        true,
                        true,
                    );
                }
                return enforceSerializeBudget(out);
            } finally {
                weakSetDelete(active, this);
            }
        }

        toString() {
            const rawName = safeRead(this, "name");
            const rawCode = safeRead(this, "code");
            const rawMsg = safeRead(this, "message");
            const name = typeof rawName === "string" && rawName ? rawName : "Error";
            const code = typeof rawCode === "string" && rawCode ? rawCode : "";
            const msg = typeof rawMsg === "string" ? rawMsg : "";
            const prefix = code && code !== name ? name + " [" + code + "]" : name;
            if (!msg || msg === name) return prefix;
            return prefix + ": " + escapeControl(msg);
        }
    }
    freeze(VaelError.prototype);

    const RESERVED_TAGGED_KEYS = objectCreate(null);
    defineOwnData(RESERVED_TAGGED_KEYS, "__proto__", true, true, true);
    RESERVED_TAGGED_KEYS._tag = true;
    RESERVED_TAGGED_KEYS.name = true;
    RESERVED_TAGGED_KEYS.code = true;
    RESERVED_TAGGED_KEYS.message = true;
    RESERVED_TAGGED_KEYS.cause = true;
    RESERVED_TAGGED_KEYS.helpUrl = true;
    RESERVED_TAGGED_KEYS.stack = true;
    RESERVED_TAGGED_KEYS.toString = true;
    RESERVED_TAGGED_KEYS.toJSON = true;
    RESERVED_TAGGED_KEYS.valueOf = true;
    RESERVED_TAGGED_KEYS.constructor = true;
    RESERVED_TAGGED_KEYS.then = true;

    /**
     * Create a base class for discriminated tagged errors with an unforgeable
     * runtime brand, readonly `_tag`, stable `code`, and cause propagation.
     */
    function TaggedError(tag, defaults) {
        if (typeof tag !== "string" || tag.length === 0) {
            throw new NativeTypeError("TaggedError tag must be a non-empty string");
        }
        assertOptionalOptions(defaults, "TaggedError");

        const rawDefaultCode = defaults != null ? readOwn(defaults, "code") : undefined;
        if (rawDefaultCode !== undefined && typeof rawDefaultCode !== "string") {
            throw new NativeTypeError("TaggedError defaults.code must be a string");
        }
        const defaultCode = rawDefaultCode !== undefined ? rawDefaultCode : tag;

        const rawDefaultHelpUrl =
            defaults != null ? readOwn(defaults, "helpUrl") : undefined;
        if (rawDefaultHelpUrl !== undefined && typeof rawDefaultHelpUrl !== "string") {
            throw new NativeTypeError("TaggedError defaults.helpUrl must be a string");
        }
        const defaultHelpUrl = rawDefaultHelpUrl;

        const classBrand = new makeWeakSet();

        class TaggedErrorClass extends VaelError {
            constructor(props) {
                if (props !== undefined && props !== null && typeof props !== "object") {
                    throw new NativeTypeError("TaggedError props must be an object");
                }
                const rawMsg = props != null ? readOwn(props, "message") : undefined;
                const msg = rawMsg !== undefined ? toNativeString(rawMsg) : tag;

                const rawCode = props != null ? readOwn(props, "code") : undefined;
                const code = rawCode !== undefined ? toNativeString(rawCode) : defaultCode;

                const rawHelpUrl = props != null ? readOwn(props, "helpUrl") : undefined;
                const helpUrl =
                    rawHelpUrl !== undefined ? toNativeString(rawHelpUrl) : defaultHelpUrl;

                const hasCause = props != null && hasOwn(props, "cause");
                const opts = { __proto__: null, code, name: tag };
                if (helpUrl !== undefined) {
                    opts.helpUrl = helpUrl;
                }
                if (hasCause) {
                    opts.cause = props.cause;
                }

                super(msg, opts);

                if (!hasOwn(this, "name")) {
                    defineOwnData(this, "name", tag, false, false, false);
                }
                defineOwnData(this, "code", code, true, false, false);
                defineOwnData(this, "_tag", tag, true, false, false);

                if (props != null) {
                    const keys = objectKeys(props);
                    for (let i = 0; i < keys.length; i++) {
                        const key = keys[i];
                        if (hasOwn(RESERVED_TAGGED_KEYS, key)) continue;
                        defineOwnData(this, key, props[key], true, false, false);
                    }
                }

                setPrototypeOf(this, new.target.prototype);
                weakSetAdd(taggedErrors, this);
                weakSetAdd(classBrand, this);
                weakMapSet(instanceCtor, this, new.target);
            }
        }

        weakSetAdd(errorCtors, TaggedErrorClass);
        defineOwnData(
            TaggedErrorClass,
            "is",
            function is(value) {
                const targetCtor =
                    typeof this === "function" ? this : TaggedErrorClass;
                return checkBrand(classBrand, targetCtor, value);
            },
            false,
            false,
            false,
        );
        defineOwnData(TaggedErrorClass, "tag", tag, true, false, false);
        defineOwnData(TaggedErrorClass, "name", tag, false, false, false);
        freeze(TaggedErrorClass.prototype);
        return TaggedErrorClass;
    }

    /**
     * Defect class representing programming bugs and invariant violations.
     * Deliberately not branded as a `TaggedError`, so typed `Result` error
     * boundaries (`gen`, `step`, `tryCatch`) propagate it rather than catching.
     */
    class Panic extends VaelError {
        constructor(message, options) {
            assertOptionalOptions(options, "Panic");
            const msg = message === undefined ? "Panic" : toNativeString(message);
            const hasCause = options != null && hasOwn(options, "cause");
            const cause = hasCause ? options.cause : undefined;
            const opts = { __proto__: null, code: "VAEL_ERROR_PANIC", name: "Panic" };
            if (hasCause) opts.cause = cause;
            super(msg, opts);

            if (!hasOwn(this, "name")) {
                defineOwnData(this, "name", "Panic", false, false, false);
            }
            defineOwnData(this, "_tag", "Panic", true, false, false);
            defineOwnData(this, "code", "VAEL_ERROR_PANIC", true, false, false);

            if (options != null && hasOwn(options, "suppressed") && options.suppressed !== undefined) {
                defineOwnData(this, "suppressed", options.suppressed, true, false, false);
            }

            weakSetAdd(panicErrors, this);
            weakMapSet(instanceCtor, this, new.target);
        }

        toJSON(options) {
            if (typeof options === "string" || typeof options === "number") {
                options = undefined;
            }
            const parsed = parseSerializeOptions(options, "Panic.toJSON");
            const active = new makeWeakSet();
            weakSetAdd(active, this);
            const state = {
                __proto__: null,
                nodes: 1,
                bytes: 0,
                redactDefault: parsed.redactDefault !== false,
                redactExtra: parsed.redactExtra,
                maxStringLength: parsed.maxStringLength,
            };
            try {
                const out = blockInheritedToJSON({});
                chargeBudget(state, 2);
                if (noteKey(state, "name")) {
                    defineOwnData(
                        out,
                        "name",
                        redactedValueOr(state, "name", () =>
                            chargeString(state, "Panic"),
                        ),
                        true,
                        true,
                    );
                }
                if (noteKey(state, "_tag")) {
                    defineOwnData(
                        out,
                        "_tag",
                        redactedValueOr(state, "_tag", () =>
                            chargeString(state, "Panic"),
                        ),
                        true,
                        true,
                    );
                }
                if (noteKey(state, "code")) {
                    defineOwnData(
                        out,
                        "code",
                        redactedValueOr(state, "code", () =>
                            chargeString(state, "VAEL_ERROR_PANIC"),
                        ),
                        true,
                        true,
                    );
                }
                if (noteKey(state, "message")) {
                    defineOwnData(
                        out,
                        "message",
                        redactedValueOr(state, "message", () => {
                            const msg = safeRead(this, "message");
                            return typeof msg === "string"
                                ? chargeString(state, msg)
                                : "";
                        }),
                        true,
                        true,
                    );
                }
                if (hasOwn(this, "suppressed") && parsed.includeCauseData !== false) {
                    defineOwnData(
                        out,
                        "suppressed",
                        redactedValueOr(state, "suppressed", () =>
                            serializeValue(
                                safeRead(this, "suppressed"),
                                active,
                                1,
                                state,
                            ),
                        ),
                        true,
                        true,
                    );
                }
                if (hasOwn(this, "cause") && parsed.includeCauseData !== false) {
                    defineOwnData(
                        out,
                        "cause",
                        redactedValueOr(state, "cause", () =>
                            serializeValue(safeRead(this, "cause"), active, 1, state),
                        ),
                        true,
                        true,
                    );
                }
                return enforceSerializeBudget(out);
            } finally {
                weakSetDelete(active, this);
            }
        }

        toString() {
            const msg = safeRead(this, "message");
            return typeof msg === "string" && msg
                ? "Panic [VAEL_ERROR_PANIC]: " + escapeControl(msg)
                : "Panic [VAEL_ERROR_PANIC]";
        }
    }
    weakSetAdd(errorCtors, Panic);
    defineOwnData(
        Panic,
        "is",
        function is(value) {
            const targetCtor = typeof this === "function" ? this : Panic;
            return checkBrand(panicErrors, targetCtor, value);
        },
        false,
        false,
        false,
    );
    freeze(Panic.prototype);

    /** Throw a `Panic` defect with `message` and optional `cause`. */
    function panic(message, cause) {
        if (arguments.length >= 2) {
            throw new Panic(message, { __proto__: null, cause });
        }
        throw new Panic(message);
    }

    /** Return whether `value` is an unforgeable `Panic` instance. */
    function isPanic(value) {
        return weakSetHas(panicErrors, value);
    }

    /**
     * Branded `TaggedError` wrapping an unknown thrown value captured by
     * `tryCatch`, `tryCatchSync`, or `failFrom`.
     */
    class UnhandledError extends VaelError {
        constructor(cause, message) {
            let msg;
            if (message !== undefined) {
                msg = toNativeString(message);
            } else if (isErrorLike(cause)) {
                const causeMsg = safeRead(cause, "message");
                msg =
                    typeof causeMsg === "string" && causeMsg.length > 0
                        ? causeMsg
                        : formatSummary(cause, MAX_CAUSE_STACK_ENTRY);
            } else {
                msg = formatSummary(cause, MAX_CAUSE_STACK_ENTRY);
            }
            super(msg, {
                __proto__: null,
                code: "VAEL_ERROR_UNHANDLED",
                name: "UnhandledError",
                cause,
            });
            if (!hasOwn(this, "name")) {
                defineOwnData(this, "name", "UnhandledError", false, false, false);
            }
            defineOwnData(this, "_tag", "UnhandledError", true, false, false);
            setPrototypeOf(this, new.target.prototype);
            weakSetAdd(taggedErrors, this);
            weakSetAdd(unhandledErrors, this);
            weakMapSet(instanceCtor, this, new.target);
        }
    }
    weakSetAdd(errorCtors, UnhandledError);
    defineOwnData(
        UnhandledError,
        "is",
        function is(value) {
            const targetCtor =
                typeof this === "function" ? this : UnhandledError;
            return checkBrand(unhandledErrors, targetCtor, value);
        },
        false,
        false,
        false,
    );
    defineOwnData(UnhandledError, "tag", "UnhandledError", true, false, false);
    freeze(UnhandledError.prototype);

    /** Branded `TaggedError` raised when an operation exceeds its timeout. */
    class TimeoutError extends VaelError {
        constructor(options) {
            if (options === null || options === undefined || typeof options !== "object") {
                throw new NativeTypeError("TimeoutError options must be an object");
            }
            const timeoutMs = readOwn(options, "timeoutMs");
            if (typeof timeoutMs !== "number") {
                throw new NativeTypeError("TimeoutError timeoutMs must be a number");
            }
            if (!numberIsFinite(timeoutMs) || timeoutMs < 0) {
                throw new NativeRangeError(
                    "TimeoutError timeoutMs must be a finite non-negative number",
                );
            }
            const rawMsg = readOwn(options, "message");
            const msg =
                rawMsg !== undefined
                    ? toNativeString(rawMsg)
                    : "Operation timed out after " + timeoutMs + "ms";

            const opts = { __proto__: null, code: "VAEL_TIMEOUT", name: "TimeoutError" };
            if (hasOwn(options, "cause")) {
                opts.cause = options.cause;
            }
            super(msg, opts);

            if (!hasOwn(this, "name")) {
                defineOwnData(this, "name", "TimeoutError", false, false, false);
            }
            defineOwnData(this, "_tag", "TimeoutError", true, false, false);
            defineOwnData(this, "timeoutMs", timeoutMs, true, false, false);
            setPrototypeOf(this, new.target.prototype);
            weakSetAdd(taggedErrors, this);
            weakSetAdd(timeoutErrors, this);
            weakMapSet(instanceCtor, this, new.target);
        }
    }
    weakSetAdd(errorCtors, TimeoutError);
    defineOwnData(
        TimeoutError,
        "is",
        function is(value) {
            const targetCtor = typeof this === "function" ? this : TimeoutError;
            return checkBrand(timeoutErrors, targetCtor, value);
        },
        false,
        false,
        false,
    );
    defineOwnData(TimeoutError, "tag", "TimeoutError", true, false, false);
    freeze(TimeoutError.prototype);

    /** Branded `TaggedError` raised when a cancellable operation is aborted. */
    class CancelledError extends VaelError {
        constructor(options) {
            assertOptionalOptions(options, "CancelledError");
            const hasReason =
                options != null &&
                hasOwn(options, "reason") &&
                options.reason !== undefined;
            const reason = hasReason ? options.reason : undefined;
            const rawMsg = options != null ? readOwn(options, "message") : undefined;
            let msg;
            if (rawMsg !== undefined) {
                msg = toNativeString(rawMsg);
            } else if (hasReason && isErrorLike(reason)) {
                const reasonMsg = safeRead(reason, "message");
                if (typeof reasonMsg === "string" && reasonMsg.length > 0) {
                    msg = reasonMsg;
                } else {
                    msg = "Operation cancelled";
                }
            } else if (typeof reason === "string" && reason.length > 0) {
                msg = reason;
            } else {
                msg = "Operation cancelled";
            }

            const opts = { __proto__: null, code: "VAEL_CANCELLED", name: "CancelledError" };
            if (options != null && hasOwn(options, "cause")) {
                opts.cause = options.cause;
            }
            super(msg, opts);

            if (!hasOwn(this, "name")) {
                defineOwnData(this, "name", "CancelledError", false, false, false);
            }
            defineOwnData(this, "_tag", "CancelledError", true, false, false);
            if (options != null && hasOwn(options, "reason")) {
                defineOwnData(this, "reason", safeRead(options, "reason"), true, false, false);
            }
            setPrototypeOf(this, new.target.prototype);
            weakSetAdd(taggedErrors, this);
            weakSetAdd(cancelledErrors, this);
            weakMapSet(instanceCtor, this, new.target);
        }
    }
    weakSetAdd(errorCtors, CancelledError);
    defineOwnData(
        CancelledError,
        "is",
        function is(value) {
            const targetCtor =
                typeof this === "function" ? this : CancelledError;
            return checkBrand(cancelledErrors, targetCtor, value);
        },
        false,
        false,
        false,
    );
    defineOwnData(CancelledError, "tag", "CancelledError", true, false, false);
    freeze(CancelledError.prototype);

    /** Check whether `value` is an unforgeable branded `TaggedError` (and optional `tag`). */
    function isTaggedError(value, tag) {
        if (!weakSetHas(taggedErrors, value)) return false;
        if (tag !== undefined) {
            if (typeof tag !== "string") {
                if (arguments.length >= 3) return true;
                throw new NativeTypeError("isTaggedError tag must be a string");
            }
            return value._tag === tag;
        }
        return true;
    }

    /** Check whether `value` is an error-like object carrying a string `code` (matching `code` if provided). */
    function hasCode(value, code) {
        if (value === null || typeof value !== "object") return false;
        if (code !== undefined && typeof code !== "string") {
            throw new NativeTypeError("hasCode code must be a string");
        }
        const valueCode = safeRead(value, "code");
        if (typeof valueCode !== "string") return false;
        return code === undefined ? true : valueCode === code;
    }

    /** Exhaustively match a branded `TaggedError` by `_tag`; throws `Panic` if unbranded or unhandled. */
    function matchError(error, handlers) {
        if (handlers === null || typeof handlers !== "object") {
            throw new NativeTypeError("matchError handlers must be an object");
        }
        if (!weakSetHas(taggedErrors, error)) {
            throw new Panic("matchError expected a branded TaggedError instance", {
                __proto__: null,
                cause: error,
            });
        }
        const tag = error._tag;
        if (!hasOwn(handlers, tag) || typeof handlers[tag] !== "function") {
            throw new Panic("Unhandled error tag in matchError: " + tag, {
                __proto__: null,
                cause: error,
            });
        }
        return handlers[tag](error);
    }

    /**
     * Partially match a branded `TaggedError` by `_tag`, invoking `onFallback`
     * when no handler is defined (or when a handler property is `undefined`).
     */
    function matchErrorPartial(error, handlers, onFallback) {
        if (handlers === null || typeof handlers !== "object") {
            throw new NativeTypeError("matchErrorPartial handlers must be an object");
        }
        if (typeof onFallback !== "function") {
            throw new NativeTypeError("matchErrorPartial onFallback must be a function");
        }
        if (!weakSetHas(taggedErrors, error)) {
            throw new Panic("matchErrorPartial expected a branded TaggedError instance", {
                __proto__: null,
                cause: error,
            });
        }
        const tag = error._tag;
        if (hasOwn(handlers, tag)) {
            const handler = handlers[tag];
            if (handler !== undefined) {
                if (typeof handler !== "function") {
                    throw new NativeTypeError(
                        "matchErrorPartial handler for " + tag + " must be a function",
                    );
                }
                return handler(error);
            }
        }
        return onFallback(error);
    }

    function collectCauseEntries(error, maxDepth, redactState) {
        const out = [];
        const visited = new makeSet();
        const queue = [{ node: error, depth: 0, label: "root" }];
        let head = 0;

        while (head < queue.length && out.length < MAX_CAUSE_NODES) {
            const entry = queue[head];
            head += 1;
            const node = entry.node;
            const depth = entry.depth;

            if (node === undefined || node === null) continue;
            if (typeof node === "object" || typeof node === "function") {
                if (setHas(visited, node)) continue;
                setAdd(visited, node);
            }

            arrayPush(out, entry);

            if (depth >= maxDepth || typeof node !== "object") continue;

            const pushEdge = (child, label, key) => {
                if (child === undefined || child === null) return;
                if (
                    redactState !== undefined &&
                    isRedactedKey(redactState, key)
                ) {
                    arrayPush(queue, {
                        node: "[REDACTED]",
                        depth: depth + 1,
                        label,
                        redacted: true,
                    });
                    return;
                }
                arrayPush(queue, {
                    node: child,
                    depth: depth + 1,
                    label,
                });
            };

            if (safeHasProp(node, "cause")) {
                pushEdge(safeRead(node, "cause"), "cause", "cause");
            }

            if (weakSetHas(cancelledErrors, node)) {
                if (safeHasProp(node, "reason")) {
                    pushEdge(safeRead(node, "reason"), "reason", "reason");
                }
            }

            const isSuppressedError =
                NativeSuppressedError !== null &&
                hasBoundedPrototype(
                    node,
                    safeCtorPrototype(NativeSuppressedError),
                );
            const isPanicNode = isPanic(node);
            if (isSuppressedError && safeHasProp(node, "error")) {
                pushEdge(safeRead(node, "error"), "suppressed", "error");
            }
            if (isSuppressedError || isPanicNode) {
                if (safeHasProp(node, "suppressed")) {
                    pushEdge(safeRead(node, "suppressed"), "suppressed", "suppressed");
                }
            }

            const isAggregateErrorNode =
                NativeAggregateError !== null &&
                hasBoundedPrototype(
                    node,
                    safeCtorPrototype(NativeAggregateError),
                );
            if (isAggregateErrorNode) {
                if (
                    redactState !== undefined &&
                    isRedactedKey(redactState, "errors")
                ) {
                    arrayPush(queue, {
                        node: "[REDACTED]",
                        depth: depth + 1,
                        label: "parallel",
                        redacted: true,
                    });
                } else {
                    const errorsArr = safeRead(node, "errors");
                    if (safeIsArray(errorsArr)) {
                        let added = 0;
                        const maxAdd = MAX_CAUSE_NODES * 2;
                        let length = 0;
                        try {
                            length = errorsArr.length;
                        } catch {
                            length = 0;
                        }
                        try {
                            let index = 0;
                            for (const key in errorsArr) {
                                if (!hasOwn(errorsArr, key)) continue;
                                index += 1;
                                if (index > MAX_CAUSE_NODES) break;
                                const idx = +key;
                                if (
                                    !numberIsInteger(idx) ||
                                    idx < 0 ||
                                    toNativeString(idx) !== key
                                ) {
                                    continue;
                                }
                                const subErr = safeRead(errorsArr, key);
                                if (subErr !== undefined && subErr !== null) {
                                    arrayPush(queue, {
                                        node: subErr,
                                        depth: depth + 1,
                                        label: "parallel",
                                    });
                                    added += 1;
                                }
                                if (added >= maxAdd || queue.length >= maxAdd) break;
                            }
                        } catch {
                            // Ignore hostile AggregateError.errors proxies.
                        }
                    }
                }
            }
        }

        return out;
    }

    /**
     * Collect the breadth-first, depth-bounded, cycle-safe cause chain starting
     * at `error` (traversing `.cause`, `CancelledError.reason`,
     * `SuppressedError`/`Panic.suppressed`, and `AggregateError.errors`).
     */
    function causeChain(error, maxDepth = DEFAULT_CAUSE_DEPTH) {
        if (error === undefined || error === null) {
            return [];
        }
        if (typeof maxDepth !== "number" || numberIsNaN(maxDepth)) {
            throw new NativeTypeError("causeChain maxDepth must be a number");
        }
        if (!numberIsInteger(maxDepth) || maxDepth < 0) {
            throw new NativeRangeError("causeChain maxDepth must be a non-negative integer");
        }
        const entries = collectCauseEntries(error, maxDepth);
        const out = [];
        for (let i = 0; i < entries.length; i++) {
            arrayPush(out, entries[i].node);
        }
        return out;
    }

    function isBrandedErrorClass(fn) {
        let cur = fn;
        for (let hops = 0; typeof cur === "function" && hops < MAX_PROTOTYPE_HOPS; hops++) {
            if (weakSetHas(errorCtors, cur)) return true;
            cur = safeGetPrototypeOf(cur);
        }
        return false;
    }

    function prototypeReaches(proto, target, maxHops) {
        let cur = proto;
        for (let hops = 0; ; hops++) {
            if (cur === target) return true;
            if (cur === null || hops >= maxHops) return false;
            cur = safeGetPrototypeOf(cur);
        }
    }

    function hasErrorPrototype(fn) {
        let proto;
        try {
            proto = fn.prototype;
        } catch {
            return false;
        }
        if (proto === null || (typeof proto !== "object" && typeof proto !== "function")) {
            return false;
        }
        return prototypeReaches(proto, NativeError.prototype, MAX_PROTOTYPE_HOPS);
    }

    function isErrorConstructor(fn) {
        if (fn === NativeError) return true;
        if (isBrandedErrorClass(fn)) return true;
        return hasErrorPrototype(fn);
    }

    function matchesErrorConstructor(value, ctor) {
        if (
            value === null ||
            (typeof value !== "object" && typeof value !== "function")
        ) {
            return false;
        }
        let proto;
        try {
            proto = ctor.prototype;
        } catch {
            return false;
        }
        if (proto === null || (typeof proto !== "object" && typeof proto !== "function")) {
            return false;
        }
        let cur = value;
        for (let hops = 0; hops < MAX_PROTOTYPE_HOPS; hops++) {
            cur = safeGetPrototypeOf(cur);
            if (cur === proto) return true;
            if (cur === null) return false;
        }
        return false;
    }

    function safeMatcherInstanceOf(item, matcher, useIs) {
        if (useIs) {
            try {
                return matcher.is(item);
            } catch {
                return false;
            }
        }
        return matchesErrorConstructor(item, matcher);
    }

    /**
     * Walk `causeChain(error)` and return the first entry matching `matcher`
     * (either an `Error`/`TaggedError` constructor or a predicate function).
     */
    function findCause(error, matcher) {
        if (typeof matcher !== "function") {
            throw new NativeTypeError(
                "findCause matcher must be an error constructor or predicate function",
            );
        }
        const chain = causeChain(error);
        if (isErrorConstructor(matcher)) {
            const useIs = isBrandedErrorClass(matcher);
            for (let i = 0; i < chain.length; i++) {
                const item = chain[i];
                if (safeMatcherInstanceOf(item, matcher, useIs)) {
                    return item;
                }
            }
            return undefined;
        }
        for (let i = 0; i < chain.length; i++) {
            const item = chain[i];
            try {
                if (matcher(item) === true) return item;
            } catch {
                return undefined;
            }
        }
        return undefined;
    }

    function filterInternalStack(stack) {
        let out = "";
        let lineStart = 0;
        for (let i = 0; i <= stack.length; i++) {
            const atEnd = i === stack.length;
            const atNewline = !atEnd && strCharCodeAt(stack, i) === 10;
            if (atEnd || atNewline) {
                const line = strSlice(stack, lineStart, i);
                const trimmedStart = strIndexOf(line, "    at ");
                const isInternal =
                    strIndexOf(line, "<anonymous>") !== -1 ||
                    strIndexOf(line, "at tryCatch") !== -1 ||
                    strIndexOf(line, "at installVael") !== -1 ||
                    strIndexOf(line, "at runGen") !== -1;
                if (!isInternal) {
                    if (out.length > 0) out += "\n";
                    out += line;
                }
                lineStart = i + 1;
                void trimmedStart;
            }
        }
        return out;
    }

    /** Format an error and its bounded cause chain into human-readable text. */
    function formatError(error, options) {
        const parsed = parseSerializeOptions(options, "formatError");
        const cleanStack =
            options != null && readOwn(options, "cleanStack") !== undefined
                ? toBoolean(readOwn(options, "cleanStack"))
                : false;
        const includeStack =
            options != null ? toBoolean(readOwn(options, "includeStack")) : false;
        const rawMaxDepth = options != null ? readOwn(options, "maxDepth") : undefined;
        const maxDepth = rawMaxDepth !== undefined ? rawMaxDepth : DEFAULT_CAUSE_DEPTH;
        if (typeof maxDepth !== "number" || numberIsNaN(maxDepth)) {
            throw new NativeTypeError("formatError maxDepth must be a number");
        }
        if (!numberIsInteger(maxDepth) || maxDepth < 0) {
            throw new NativeRangeError("formatError maxDepth must be a non-negative integer");
        }
        const maxString =
            parsed.maxStringLength !== undefined
                ? parsed.maxStringLength
                : MAX_SERIALIZE_STRING;
        const redactState = {
            __proto__: null,
            redactDefault: parsed.redactDefault !== false,
            redactExtra: parsed.redactExtra,
        };

        const collectedEntries = collectCauseEntries(error, maxDepth, redactState);
        let entries = collectedEntries;
        if (parsed.includeCauseData === false) {
            entries = [];
            if (collectedEntries.length > 0) arrayPush(entries, collectedEntries[0]);
        }
        if (entries.length === 0) {
            return formatSummary(
                error,
                maxString,
                parsed.redactDefault,
                parsed.redactExtra,
            );
        }

        const lines = [];
        let rootMessage = "";
        const messageRedacted = isRedactedKey(redactState, "message");
        const codeRedacted = isRedactedKey(redactState, "code");
        const helpUrlRedacted = isRedactedKey(redactState, "helpUrl");
        const causeRedacted = isRedactedKey(redactState, "cause");
        const nameRedacted = isRedactedKey(redactState, "name");
        const tagRedacted = isRedactedKey(redactState, "_tag");
        const stackRedacted = isRedactedKey(redactState, "stack");
        for (let i = 0; i < entries.length; i++) {
            const entry = entries[i];
            const item = entry.node;
            let entryText;
            if (item !== null && typeof item === "object") {
                const code = safeRead(item, "code");
                const name = safeRead(item, "name");
                const tag = safeRead(item, "_tag");
                const msg = safeRead(item, "message");
                const codePrefix =
                    typeof code === "string" && code.length > 0
                        ? codeRedacted
                            ? "[REDACTED] "
                            : "[" + code + "] "
                        : "";
                const label =
                    typeof name === "string" && name.length > 0
                        ? nameRedacted
                            ? "[REDACTED]"
                            : name
                        : typeof tag === "string" && tag.length > 0
                          ? tagRedacted
                              ? "[REDACTED]"
                              : tag
                          : "Error";
                if (typeof msg === "string") {
                    const escapedMsg = escapeControl(
                        chargeString(
                            { nodes: 0, bytes: 0, maxStringLength: maxString },
                            messageRedacted ? "[REDACTED]" : msg,
                        ),
                    );
                    if (entry.label === "root") rootMessage = escapedMsg;
                    if (escapedMsg.length > 0 && escapedMsg !== label && escapedMsg !== tag) {
                        entryText = codePrefix + label + ": " + escapedMsg;
                    } else {
                        entryText = codePrefix + label;
                    }
                } else {
                    entryText =
                        codePrefix +
                        formatSummary(
                            item,
                            maxString,
                            parsed.redactDefault,
                            parsed.redactExtra,
                        );
                    if (entry.label === "root") rootMessage = entryText;
                }
                if (
                    includeStack &&
                    !messageRedacted &&
                    !causeRedacted &&
                    !stackRedacted &&
                    !nameRedacted &&
                    !tagRedacted
                ) {
                    let stack = weakMapGet(baseStacks, item);
                    if (typeof stack !== "string") stack = safeRead(item, "stack");
                    if (typeof stack === "string" && stack.length > 0) {
                        if (cleanStack) stack = filterInternalStack(stack);
                        if (stack.length > 0) {
                            const boundedStack =
                                stack.length > MAX_CAUSE_STACK_BYTES
                                    ? strSlice(stack, 0, MAX_CAUSE_STACK_BYTES) +
                                      "...[truncated]"
                                    : stack;
                            entryText += "\n" + boundedStack;
                        }
                    }
                }
                const helpUrl = safeRead(item, "helpUrl");
                if (typeof helpUrl === "string" && helpUrl.length > 0) {
                    entryText +=
                        "\n  Help: " +
                        (helpUrlRedacted ? "[REDACTED]" : escapeControl(helpUrl));
                }
            } else {
                entryText = formatSummary(
                    item,
                    maxString,
                    parsed.redactDefault,
                    parsed.redactExtra,
                );
                if (entry.label === "root") rootMessage = entryText;
            }
            if (i === 0) {
                arrayPush(lines, entryText);
                continue;
            }
            if (
                !entry.redacted &&
                entry.label === "cause" &&
                entryText === rootMessage &&
                rootMessage.length > 0
            ) {
                continue;
            }
            let indent = "";
            for (let d = 1; d < entry.depth; d++) indent += "  ";
            let edge = "Caused by";
            if (entry.label === "suppressed") edge = "Suppressed";
            else if (entry.label === "parallel") edge = "Parallel";
            else if (entry.label === "reason") edge = "Reason";
            arrayPush(lines, indent + "  " + edge + ": " + entryText);
        }
        return arrayJoin(lines, "\n");
    }

    return freeze({
        CancelledError,
        Panic,
        TaggedError,
        TimeoutError,
        UnhandledError,
        VaelError,
        causeChain,
        findCause,
        formatError,
        hasCode,
        isPanic,
        isTaggedError,
        matchError,
        matchErrorPartial,
        panic,
    });
}
