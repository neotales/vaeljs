function installVaelError(host) {
    "use strict";

    const NativeError = Error;
    const NativeTypeError = TypeError;
    const NativeRangeError = RangeError;
    const NativeSuppressedError =
        typeof SuppressedError === "function" ? SuppressedError : null;
    const NativeAggregateError =
        typeof AggregateError === "function" ? AggregateError : null;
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
    const arrayBufferIsView = ArrayBuffer.isView;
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

    function safeInstanceOf(value, ctor) {
        if (ctor === null || ctor === undefined) return false;
        try {
            return value instanceof ctor;
        } catch {
            return false;
        }
    }

    function safeReadKey(obj, key) {
        try {
            return obj[key];
        } catch {
            return "[Throws]";
        }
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

    function formatSummary(value) {
        switch (typeof value) {
            case "string":
                return value;
            case "undefined":
                return "undefined";
            case "boolean":
            case "number":
            case "symbol":
                return toNativeString(value);
            case "bigint":
                return toNativeString(value) + "n";
            case "function":
                return value.name ? "[Function: " + value.name + "]" : "[Function]";
            case "object": {
                if (value === null) return "null";
                if (safeInstanceOf(value, NativeError)) {
                    const name = safeRead(value, "name");
                    const msg = safeRead(value, "message");
                    const n = typeof name === "string" && name ? name : "Error";
                    return typeof msg === "string" && msg ? n + ": " + msg : n;
                }
                try {
                    const bounded = serializeValue(
                        value,
                        new makeWeakSet(),
                        0,
                        { nodes: 0 },
                    );
                    const text = jsonStringify(bounded);
                    return text !== undefined ? text : "[Object]";
                } catch {
                    return "[Object]";
                }
            }
        }
    }

    function isConstructorOrSubclass(actualCtor, targetCtor) {
        let cur = actualCtor;
        while (typeof cur === "function") {
            if (cur === targetCtor) return true;
            cur = getPrototypeOf(cur);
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
            case "function":
                return value.name
                    ? "[Function: " + chargeString(state, value.name) + "]"
                    : "[Function]";
            case "object":
                break;
        }

        if (depth >= MAX_SERIALIZE_DEPTH) return "[MaxDepth]";
        if (weakSetHas(active, value)) return "[Circular]";

        weakSetAdd(active, value);
        try {
            if (isArray(value)) {
                chargeBudget(state, 2);
                const arr = blockInheritedToJSON([]);
                const length = typeof value.length === "number" ? value.length : 0;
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

            if (arrayBufferIsView(value) && typeof value.length === "number") {
                const out = blockInheritedToJSON({});
                const length = value.length;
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
                return out;
            }

            if (safeInstanceOf(value, NativeError)) {
                chargeBudget(state, 2);
                const out = blockInheritedToJSON({});
                const errName = safeRead(value, "name");
                const errMsg = safeRead(value, "message");
                defineOwnData(
                    out,
                    "name",
                    typeof errName === "string" ? chargeString(state, errName) : "Error",
                    true,
                    true,
                );
                if (hasOwn(value, "code")) {
                    defineOwnData(
                        out,
                        "code",
                        serializeValue(safeRead(value, "code"), active, depth + 1, state),
                        true,
                        true,
                    );
                }
                defineOwnData(
                    out,
                    "message",
                    typeof errMsg === "string" ? chargeString(state, errMsg) : "",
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
                    defineOwnData(
                        out,
                        storedKey,
                        serializeValue(safeReadKey(value, key), active, depth + 1, state),
                        true,
                        true,
                    );
                }
                if (hasOwn(value, "cause") && state.bytes < MAX_SERIALIZE_BYTES) {
                    defineOwnData(
                        out,
                        "cause",
                        serializeValue(safeRead(value, "cause"), active, depth + 1, state),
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
                defineOwnData(
                    out,
                    storedKey,
                    serializeValue(safeReadKey(value, key), active, depth + 1, state),
                    true,
                    true,
                );
            }
            return out;
        } finally {
            weakSetDelete(active, value);
        }
    }

    function serializeMeta(value, active, state) {
        if (typeof value === "string") return chargeString(state, value);
        return serializeValue(value, active, 1, state);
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

            if (safeInstanceOf(cur, NativeError)) {
                let curStack = weakMapGet(baseStacks, cur);
                if (typeof curStack !== "string") curStack = safeRead(cur, "stack");
                let entry;
                if (typeof curStack === "string" && curStack.length > 0) {
                    const boundedStack =
                        curStack.length > MAX_CAUSE_STACK_ENTRY
                            ? strSlice(curStack, 0, MAX_CAUSE_STACK_ENTRY) + "...[truncated]"
                            : curStack;
                    entry = "Caused by: " + boundedStack;
                } else {
                    entry = "Caused by: " + chargeString(
                        { nodes: 0, bytes: 0, maxStringLength: MAX_CAUSE_STACK_ENTRY },
                        formatSummary(cur),
                    );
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
                const summary = chargeString(
                    { nodes: 0, bytes: 0, maxStringLength: MAX_CAUSE_STACK_ENTRY },
                    formatSummary(cur),
                );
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
            if (new.target !== undefined && new.target !== VaelError) {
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
            defineOwnData(this, "name", initialName, false, false);

            const rawCode = options != null ? readOwn(options, "code") : undefined;
            const code = rawCode !== undefined ? toNativeString(rawCode) : "VAEL_ERROR";
            defineOwnData(this, "code", code, true, false);

            const rawHelpUrl = options != null ? readOwn(options, "helpUrl") : undefined;
            if (rawHelpUrl !== undefined) {
                defineOwnData(this, "helpUrl", toNativeString(rawHelpUrl), true, false);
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

        toJSON() {
            const active = new makeWeakSet();
            weakSetAdd(active, this);
            const state = { nodes: 1, bytes: 0 };
            try {
                // name, code, and message are reserved before optional metadata so
                // an oversized _tag cannot erase the fields a caller needs.
                const out = blockInheritedToJSON({});
                chargeBudget(state, 2);
                const name = safeRead(this, "name");
                if (noteKey(state, "name")) {
                    defineOwnData(
                        out,
                        "name",
                        chargeString(state, typeof name === "string" ? name : "VaelError"),
                        true,
                        true,
                    );
                }
                if (noteKey(state, "code")) {
                    defineOwnData(
                        out,
                        "code",
                        serializeMeta(safeRead(this, "code"), active, state),
                        true,
                        true,
                    );
                }
                const message = safeRead(this, "message");
                if (noteKey(state, "message")) {
                    defineOwnData(
                        out,
                        "message",
                        chargeString(state, typeof message === "string" ? message : ""),
                        true,
                        true,
                    );
                }
                if (hasOwn(this, "_tag") && noteKey(state, "_tag")) {
                    defineOwnData(
                        out,
                        "_tag",
                        serializeMeta(safeRead(this, "_tag"), active, state),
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
                            serializeMeta(helpUrl, active, state),
                            true,
                            true,
                        );
                    }
                }
                const keys = objectKeys(this);
                for (let i = 0; i < keys.length; i++) {
                    const key = keys[i];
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
                    if (state.nodes >= MAX_SERIALIZE_NODES) {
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
                    defineOwnData(
                        out,
                        storedKey,
                        serializeValue(safeReadKey(this, key), active, 1, state),
                        true,
                        true,
                    );
                }
                if (hasOwn(this, "cause") && noteKey(state, "cause")) {
                    defineOwnData(
                        out,
                        "cause",
                        serializeValue(this.cause, active, 1, state),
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
            const name = typeof this.name === "string" && this.name ? this.name : "Error";
            const code = typeof this.code === "string" && this.code ? this.code : "";
            const msg = typeof this.message === "string" ? this.message : "";
            const prefix = code && code !== name ? name + " [" + code + "]" : name;
            return msg ? prefix + ": " + msg : prefix;
        }
    }

    const RESERVED_TAGGED_KEYS = objectCreate(null);
    defineOwnData(RESERVED_TAGGED_KEYS, "__proto__", true, true, true);
    RESERVED_TAGGED_KEYS._tag = true;
    RESERVED_TAGGED_KEYS.name = true;
    RESERVED_TAGGED_KEYS.code = true;
    RESERVED_TAGGED_KEYS.message = true;
    RESERVED_TAGGED_KEYS.cause = true;
    RESERVED_TAGGED_KEYS.helpUrl = true;
    RESERVED_TAGGED_KEYS.stack = true;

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
                const opts = { __proto__: null, code };
                if (helpUrl !== undefined) {
                    opts.helpUrl = helpUrl;
                }
                if (hasCause) {
                    opts.cause = props.cause;
                }

                super(msg, opts);

                defineOwnData(this, "name", tag, false, false);
                defineOwnData(this, "_tag", tag, true, false, false);

                if (props != null) {
                    const keys = objectKeys(props);
                    for (let i = 0; i < keys.length; i++) {
                        const key = keys[i];
                        if (hasOwn(RESERVED_TAGGED_KEYS, key)) continue;
                        defineOwnData(this, key, props[key], true, false);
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
                return checkBrand(classBrand, this, value);
            },
            false,
            false,
            false,
        );
        defineOwnData(TaggedErrorClass, "tag", tag, true, false, false);
        defineOwnData(TaggedErrorClass, "name", tag, false, false);
        return TaggedErrorClass;
    }

    /**
     * Defect class representing programming bugs and invariant violations.
     * Deliberately not branded as a `TaggedError`, so typed `Result` error
     * boundaries (`gen`, `step`, `tryCatch`) propagate it rather than catching.
     */
    class Panic extends NativeError {
        constructor(message, options) {
            assertOptionalOptions(options, "Panic");
            const msg = message === undefined ? "Panic" : toNativeString(message);
            const hasCause = options != null && hasOwn(options, "cause");
            const cause = hasCause ? options.cause : undefined;
            super(msg, hasCause ? { __proto__: null, cause } : undefined);

            defineOwnData(this, "name", "Panic", false, false);
            defineOwnData(this, "_tag", "Panic", true, false, false);
            defineOwnData(this, "code", "VAEL_ERROR_PANIC", true, false, false);

            if (options != null && hasOwn(options, "suppressed") && options.suppressed !== undefined) {
                defineOwnData(this, "suppressed", options.suppressed, true, false);
            }

            if (typeof captureStackTrace === "function" && new.target !== undefined) {
                captureStackTrace(this, new.target);
            }
            if (hasCause && cause !== undefined) {
                appendCauseStack(this, cause);
            }
            setPrototypeOf(this, new.target.prototype);
            weakSetAdd(panicErrors, this);
            weakMapSet(instanceCtor, this, new.target);
        }

        toJSON() {
            const active = new makeWeakSet();
            weakSetAdd(active, this);
            const state = { nodes: 1, bytes: 0 };
            try {
                const out = {};
                defineOwnData(out, "name", "Panic", true, true);
                defineOwnData(out, "_tag", "Panic", true, true);
                defineOwnData(out, "code", "VAEL_ERROR_PANIC", true, true);
                defineOwnData(out, "message", this.message, true, true);
                if (hasOwn(this, "suppressed")) {
                    defineOwnData(
                        out,
                        "suppressed",
                        serializeValue(this.suppressed, active, 1, state),
                        true,
                        true,
                    );
                }
                if (hasOwn(this, "cause")) {
                    defineOwnData(
                        out,
                        "cause",
                        serializeValue(this.cause, active, 1, state),
                        true,
                        true,
                    );
                }
                return out;
            } finally {
                weakSetDelete(active, this);
            }
        }

        toString() {
            return this.message
                ? "Panic [VAEL_ERROR_PANIC]: " + this.message
                : "Panic [VAEL_ERROR_PANIC]";
        }
    }
    weakSetAdd(errorCtors, Panic);
    defineOwnData(
        Panic,
        "is",
        function is(value) {
            return checkBrand(panicErrors, this, value);
        },
        false,
        false,
        false,
    );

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
            const msg =
                message !== undefined
                    ? toNativeString(message)
                    : safeInstanceOf(cause, NativeError) &&
                        typeof cause.message === "string" &&
                        cause.message.length > 0
                      ? cause.message
                      : formatSummary(cause);
            super(msg, {
                __proto__: null,
                code: "VAEL_ERROR_UNHANDLED",
                cause,
            });
            defineOwnData(this, "name", "UnhandledError", false, false);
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
            return checkBrand(unhandledErrors, this, value);
        },
        false,
        false,
        false,
    );
    defineOwnData(UnhandledError, "tag", "UnhandledError", true, false, false);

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

            const opts = { __proto__: null, code: "VAEL_TIMEOUT" };
            if (hasOwn(options, "cause")) {
                opts.cause = options.cause;
            }
            super(msg, opts);

            defineOwnData(this, "name", "TimeoutError", false, false);
            defineOwnData(this, "_tag", "TimeoutError", true, false, false);
            defineOwnData(this, "timeoutMs", timeoutMs, true, false);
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
            return checkBrand(timeoutErrors, this, value);
        },
        false,
        false,
        false,
    );
    defineOwnData(TimeoutError, "tag", "TimeoutError", true, false, false);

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
            } else if (
                hasReason &&
                reason instanceof NativeError &&
                typeof reason.message === "string" &&
                reason.message.length > 0
            ) {
                msg = reason.message;
            } else if (typeof reason === "string" && reason.length > 0) {
                msg = reason;
            } else {
                msg = "Operation cancelled";
            }

            const opts = { __proto__: null, code: "VAEL_CANCELLED" };
            if (options != null && hasOwn(options, "cause")) {
                opts.cause = options.cause;
            }
            super(msg, opts);

            defineOwnData(this, "name", "CancelledError", false, false);
            defineOwnData(this, "_tag", "CancelledError", true, false, false);
            if (options != null && hasOwn(options, "reason")) {
                defineOwnData(this, "reason", options.reason, true, false);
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
            return checkBrand(cancelledErrors, this, value);
        },
        false,
        false,
        false,
    );
    defineOwnData(CancelledError, "tag", "CancelledError", true, false, false);

    /** Check whether `value` is an unforgeable branded `TaggedError` (and optional `tag`). */
    function isTaggedError(value, tag) {
        if (!weakSetHas(taggedErrors, value)) return false;
        if (tag !== undefined) {
            if (typeof tag !== "string") {
                throw new NativeTypeError("isTaggedError tag must be a string");
            }
            return value._tag === tag;
        }
        return true;
    }

    /** Check whether `value` is an error-like object carrying a string `code` (matching `code` if provided). */
    function hasCode(value, code) {
        if (code !== undefined && typeof code !== "string") {
            throw new NativeTypeError("hasCode code must be a string");
        }
        if (value === null || typeof value !== "object") return false;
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

    /**
     * Collect the breadth-first, depth-bounded, cycle-safe cause chain starting
     * at `error` (traversing `.cause`, `SuppressedError`/`.suppressed`, and
     * `AggregateError.errors`).
     */
    function causeChain(error, maxDepth = DEFAULT_CAUSE_DEPTH) {
        if (typeof maxDepth !== "number" || numberIsNaN(maxDepth)) {
            throw new NativeTypeError("causeChain maxDepth must be a number");
        }
        if (!numberIsInteger(maxDepth) || maxDepth < 0) {
            throw new NativeRangeError("causeChain maxDepth must be a non-negative integer");
        }
        if (error === undefined || error === null) {
            return [];
        }

        const out = [];
        const visited = new makeSet();
        const queue = [{ node: error, depth: 0 }];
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

            arrayPush(out, node);

            if (depth >= maxDepth || typeof node !== "object") continue;

            if (safeHasProp(node, "cause")) {
                const nextCause = safeRead(node, "cause");
                if (nextCause !== undefined && nextCause !== null) {
                    arrayPush(queue, { node: nextCause, depth: depth + 1 });
                }
            }

            const isSuppressedError =
                NativeSuppressedError !== null && safeInstanceOf(node, NativeSuppressedError);
            const isPanicNode = isPanic(node);
            if (isSuppressedError && safeHasProp(node, "error")) {
                const innerErr = safeRead(node, "error");
                if (innerErr !== undefined && innerErr !== null) {
                    arrayPush(queue, { node: innerErr, depth: depth + 1 });
                }
            }
            if (isSuppressedError || isPanicNode) {
                if (safeHasProp(node, "suppressed")) {
                    const suppressedVal = safeRead(node, "suppressed");
                    if (suppressedVal !== undefined && suppressedVal !== null) {
                        arrayPush(queue, { node: suppressedVal, depth: depth + 1 });
                    }
                }
            }

            const isAggregateErrorNode =
                NativeAggregateError !== null && safeInstanceOf(node, NativeAggregateError);
            if (isAggregateErrorNode) {
                const errorsArr = safeRead(node, "errors");
                if (isArray(errorsArr)) {
                    let added = 0;
                    const maxAdd = MAX_CAUSE_NODES * 2;
                    for (const key in errorsArr) {
                        if (!hasOwn(errorsArr, key)) continue;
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
                            arrayPush(queue, { node: subErr, depth: depth + 1 });
                            added += 1;
                        }
                        if (added >= maxAdd || queue.length >= maxAdd) break;
                    }
                }
            }
        }

        return out;
    }

    function isBrandedErrorClass(fn) {
        let cur = fn;
        while (typeof cur === "function") {
            if (weakSetHas(errorCtors, cur)) return true;
            cur = getPrototypeOf(cur);
        }
        return false;
    }

    function isErrorConstructor(fn) {
        if (fn === NativeError || isBrandedErrorClass(fn)) return true;
        const proto = safeRead(fn, "prototype");
        if (proto === null || typeof proto !== "object") return false;
        return proto instanceof NativeError || (hasOwn(fn, "is") && typeof fn.is === "function");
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
            const useIs =
                isBrandedErrorClass(matcher) ||
                (hasOwn(matcher, "is") &&
                    typeof matcher.is === "function" &&
                    (matcher === Panic ||
                        getPrototypeOf(matcher) === VaelError ||
                        matcher.prototype instanceof VaelError));
            for (let i = 0; i < chain.length; i++) {
                const item = chain[i];
                if (useIs ? matcher.is(item) : item instanceof matcher) {
                    return item;
                }
            }
            return undefined;
        }
        for (let i = 0; i < chain.length; i++) {
            const item = chain[i];
            if (matcher(item)) {
                return item;
            }
        }
        return undefined;
    }

    /** Format an error and its bounded cause chain into human-readable text. */
    function formatError(error, options) {
        assertOptionalOptions(options, "formatError");
        const includeStack =
            options != null ? Boolean(readOwn(options, "includeStack")) : false;
        const rawMaxDepth = options != null ? readOwn(options, "maxDepth") : undefined;
        const maxDepth = rawMaxDepth !== undefined ? rawMaxDepth : DEFAULT_CAUSE_DEPTH;

        const chain = causeChain(error, maxDepth);
        if (chain.length === 0) return formatSummary(error);

        const lines = [];
        for (let i = 0; i < chain.length; i++) {
            const item = chain[i];
            let entryText;
            if (item !== null && typeof item === "object") {
                const code = safeRead(item, "code");
                const name = safeRead(item, "name");
                const tag = safeRead(item, "_tag");
                const msg = safeRead(item, "message");
                const codePrefix =
                    typeof code === "string" && code.length > 0 ? "[" + code + "] " : "";
                const label =
                    typeof name === "string" && name.length > 0
                        ? name
                        : typeof tag === "string" && tag.length > 0
                          ? tag
                          : "Error";
                if (typeof msg === "string") {
                    entryText =
                        msg.length > 0 ? codePrefix + label + ": " + msg : codePrefix + label;
                } else {
                    entryText = codePrefix + formatSummary(item);
                }
                if (includeStack) {
                    const stack = safeRead(item, "stack");
                    if (typeof stack === "string" && stack.length > 0) {
                        entryText += "\n" + stack;
                    }
                }
            } else {
                entryText = formatSummary(item);
            }
            arrayPush(lines, i === 0 ? entryText : "  Caused by: " + entryText);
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
