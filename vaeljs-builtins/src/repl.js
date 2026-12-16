function installVaelRepl(host) {
    "use strict";

    if (host == null || typeof host !== "object") {
        throw new TypeError("vaeljs repl host must be an object");
    }

    const create = Object.create;
    const defineProperty = Object.defineProperty;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const getOwnPropertyNames = Object.getOwnPropertyNames;
    const getPrototypeOf = Object.getPrototypeOf;
    const freeze = Object.freeze;
    const setPrototypeOf = Object.setPrototypeOf;
    const hasOwn = Function.prototype.call.bind(Object.prototype.hasOwnProperty);
    const strSlice = Function.prototype.call.bind(String.prototype.slice);
    const strStartsWith = Function.prototype.call.bind(String.prototype.startsWith);
    const strIndexOf = Function.prototype.call.bind(String.prototype.indexOf);
    const strCharCodeAt = Function.prototype.call.bind(String.prototype.charCodeAt);
    const strCodePointAt = Function.prototype.call.bind(String.prototype.codePointAt);
    const numberToString = Function.prototype.call.bind(Number.prototype.toString);
    const reflectApply = Reflect.apply;
    const isArray = Array.isArray;
    const objectIs = Object.is;
    const NativeArray = Array;
    const NativeTypeError = TypeError;
    const NativeSyntaxError = SyntaxError;
    const NativeError = Error;
    const NativeSymbol = Symbol;
    const NativeString = String;
    const mathTrunc = Math.trunc;
    const mathMin = Math.min;
    const isExtensible = Object.isExtensible;
    function ownDescriptorField(desc, field) {
        if (desc === null || desc === undefined) return undefined;
        const inner = safeOwnDesc(desc, field);
        if (inner === undefined || !hasOwn(inner, "value")) return undefined;
        return inner.value;
    }
    const captureGetter = function (proto, name) {
        try {
            const desc = getOwnPropertyDescriptor(proto, name);
            const getter = ownDescriptorField(desc, "get");
            if (typeof getter === "function") {
                return getter;
            }
        } catch (_err) {
            // Optional engine intrinsic unavailable.
        }
        return null;
    };
    const regexpSourceGet = captureGetter(RegExp.prototype, "source");
    const regexpGlobalGet = captureGetter(RegExp.prototype, "global");
    const regexpIgnoreCaseGet = captureGetter(RegExp.prototype, "ignoreCase");
    const regexpMultilineGet = captureGetter(RegExp.prototype, "multiline");
    const regexpDotAllGet = captureGetter(RegExp.prototype, "dotAll");
    const regexpUnicodeGet = captureGetter(RegExp.prototype, "unicode");
    const regexpStickyGet = captureGetter(RegExp.prototype, "sticky");
    const regexpHasIndicesGet = captureGetter(RegExp.prototype, "hasIndices");
    const mapSizeGet = captureGetter(Map.prototype, "size");
    const setSizeGet = captureGetter(Set.prototype, "size");
    const mapEntriesMethod = Function.prototype.call.bind(Map.prototype.entries);
    const setValuesMethod = Function.prototype.call.bind(Set.prototype.values);
    const mapIteratorNext = getPrototypeOf(new Map().entries()).next;
    const setIteratorNext = getPrototypeOf(new Set().values()).next;
    const dateValueOfRaw = Date.prototype.valueOf;
    const dateToISOStringRaw = Date.prototype.toISOString;
    const arrayBufferIsView = typeof ArrayBuffer === "function" &&
            typeof ArrayBuffer.isView === "function"
        ? ArrayBuffer.isView
        : null;
    const typedArrayPrototype = typeof Uint8Array === "function"
        ? getPrototypeOf(Uint8Array.prototype)
        : null;
    const typedArrayLengthGet = captureGetter(typedArrayPrototype, "length");
    const typedArrayByteLengthGet = captureGetter(typedArrayPrototype, "byteLength");
    const stringValueOfRaw = String.prototype.valueOf;
    const symbolDescriptionGet = typeof Symbol === "function"
        ? captureGetter(Symbol.prototype, "description")
        : null;
    const BIGINT_MAGNITUDE_LIMIT = 1n << 4096n;

    const hostIsProxy = typeof host.isProxy === "function" ? host.isProxy : function () { return false; };
    const hostIsPromise = typeof host.isPromise === "function" ? host.isPromise : function () { return false; };
    const hostIsError = typeof host.isError === "function" ? host.isError : function () { return false; };
    const hostIsModuleNamespace = typeof host.isModuleNamespace === "function"
        ? host.isModuleNamespace
        : function (value) {
            if (value === null || (typeof value !== "object" && typeof value !== "function")) {
                return false;
            }
            if (hostIsProxy(value)) return false;
            try {
                return getPrototypeOf(value) === null && isExtensible(value) === false;
            } catch (_err) {
                return false;
            }
        };
    const hostGetEnv = typeof host.getEnv === "function" ? host.getEnv : function () { return undefined; };
    const realGlobal = host.global !== undefined ? host.global : globalThis;

    const fmtModule = host.fmt || null;
    const inspectFn = fmtModule != null && typeof fmtModule.inspect === "function"
        ? fmtModule.inspect
        : null;
    const ansiModule = host.ansi || null;

    const MARKER = "__VAEL_REPL_STYLE_MARKER__";
    function validateStyle(name, expectedOpen, expectedClose) {
        if (ansiModule == null || typeof ansiModule[name] !== "function") {
            return null;
        }
        try {
            const out = ansiModule[name](MARKER);
            if (typeof out !== "string") return null;
            const index = strIndexOf(out, MARKER);
            if (index <= 0) return null;
            const open = strSlice(out, 0, index);
            const close = strSlice(out, index + MARKER.length);
            if (open !== expectedOpen || close !== expectedClose) return null;
            return { open: open, close: close };
        } catch (_err) {
            return null;
        }
    }
    const stylePairs = create(null);
    stylePairs.green = validateStyle("green", "\x1b[32m", "\x1b[39m");
    stylePairs.yellow = validateStyle("yellow", "\x1b[33m", "\x1b[39m");
    stylePairs.magenta = validateStyle("magenta", "\x1b[35m", "\x1b[39m");
    stylePairs.gray = validateStyle("gray", "\x1b[90m", "\x1b[39m");

    const envStyle = create(null);
    envStyle.green = stylePairs.green;
    envStyle.yellow = stylePairs.yellow;
    envStyle.magenta = stylePairs.magenta;
    envStyle.gray = stylePairs.gray;

    function colorEnabled(interactive) {
        if (!interactive) return false;
        try {
            const noColor = hostGetEnv("NO_COLOR");
            if (noColor !== undefined && noColor !== null) return false;
            const term = hostGetEnv("TERM");
            if (term === "dumb") return false;
            const force = hostGetEnv("FORCE_COLOR");
            if (force === "0" || force === "false") return false;
        } catch (_err) {
            return false;
        }
        return true;
    }

    function applyStyle(role, text, interactive) {
        if (!colorEnabled(interactive)) return text;
        const pair = envStyle[role];
        if (pair == null) return text;
        return pair.open + text + pair.close;
    }

    function stripEscapes(text) {
        let out = "";
        let i = 0;
        const length = text.length;
        while (i < length) {
            const code = strCharCodeAt(text, i);
            if (code === 0x1b) {
                i += 1;
                if (i >= length) break;
                const next = strCharCodeAt(text, i);
                if (next === 0x5b) {
                    // CSI: consume until final byte 0x40..0x7e or length cap.
                    i += 1;
                    let consumed = 0;
                    while (i < length && consumed < 64) {
                        const c = strCharCodeAt(text, i);
                        i += 1;
                        consumed += 1;
                        if (c >= 0x40 && c <= 0x7e) break;
                    }
                    continue;
                }
                if (next === 0x5d) {
                    // OSC: consume until BEL or ST.
                    i += 1;
                    while (i < length) {
                        const c = strCharCodeAt(text, i);
                        if (c === 0x07) {
                            i += 1;
                            break;
                        }
                        if (c === 0x1b && i + 1 < length && strCharCodeAt(text, i + 1) === 0x5c) {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                if (next === 0x50 || next === 0x5e || next === 0x5f) {
                    i += 1;
                    while (i < length) {
                        const c = strCharCodeAt(text, i);
                        if (c === 0x1b && i + 1 < length && strCharCodeAt(text, i + 1) === 0x5c) {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                i += 1;
                continue;
            }
            out += text[i];
            i += 1;
        }
        return out;
    }

    function escapeControls(text) {
        let out = "";
        for (let i = 0; i < text.length; i += 1) {
            const code = strCharCodeAt(text, i);
            if (code === 0x0a) {
                out += "\n";
                continue;
            }
            if (code < 0x20 || code === 0x7f) {
                let hex = numberToString(code, 16);
                while (hex.length < 2) hex = "0" + hex;
                out += "\\x" + hex;
                continue;
            }
            if (code >= 0x80 && code <= 0x9f) {
                let hex = numberToString(code, 16);
                while (hex.length < 4) hex = "0" + hex;
                out += "\\u" + hex;
                continue;
            }
            out += text[i];
        }
        return out;
    }

    function sanitizeText(text) {
        return escapeControls(stripEscapes(text));
    }

    function utf8CodePointBytes(cp) {
        if (cp < 0x80) return 1;
        if (cp < 0x800) return 2;
        if (cp < 0x10000) return 3;
        return 4;
    }

    function utf8Length(text) {
        let bytes = 0;
        let i = 0;
        while (i < text.length) {
            const code = strCharCodeAt(text, i);
            let cp = code;
            let width = 1;
            if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
                const low = strCharCodeAt(text, i + 1);
                if (low >= 0xdc00 && low <= 0xdfff) {
                    cp = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                    width = 2;
                }
            }
            bytes += utf8CodePointBytes(cp);
            i += width;
        }
        return bytes;
    }

    function truncateUtf8(text, limit, marker) {
        const total = utf8Length(text);
        if (total <= limit) return text;
        const markerBytes = utf8Length(marker);
        const budget = limit - markerBytes;
        if (budget <= 0) return marker;
        let out = "";
        let used = 0;
        let i = 0;
        while (i < text.length) {
            const code = strCharCodeAt(text, i);
            let cp = code;
            let width = 1;
            if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
                const low = strCharCodeAt(text, i + 1);
                if (low >= 0xdc00 && low <= 0xdfff) {
                    cp = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                    width = 2;
                }
            }
            const bytes = utf8CodePointBytes(cp);
            if (used + bytes > budget) break;
            out += strSlice(text, i, i + width);
            used += bytes;
            i += width;
        }
        return out + marker;
    }

    function clampColumns(columns) {
        if (typeof columns !== "number" || columns !== columns) return 80;
        if (columns < 40) return 40;
        if (columns > 120) return 120;
        return mathTrunc(columns);
    }

    function inspectOptions(columns) {
        const opts = create(null);
        opts.colors = false;
        opts.getters = false;
        opts.depth = 4;
        opts.iterableLimit = 50;
        opts.strAbbreviateSize = 4096;
        opts.escapeSequences = true;
        opts.breakLength = clampColumns(columns);
        return opts;
    }

    function createList() {
        const list = create(null);
        list.length = 0;
        return list;
    }

    function listPush(list, value) {
        defineProperty(list, numberToString(list.length), {
            __proto__: null,
            value: value,
            writable: true,
            enumerable: true,
            configurable: true,
        });
        list.length += 1;
    }

    function toResultArray(list) {
        const result = new NativeArray();
        setPrototypeOf(result, null);
        for (let i = 0; i < list.length; i += 1) {
            defineProperty(result, numberToString(i), {
                __proto__: null,
                value: list[i],
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }
        return result;
    }

    function typeLabel(value) {
        if (value === null) return "null";
        if (typeof value === "object" && hostIsProxy(value)) return "[Proxy]";
        if (typeof value === "function" && hostIsProxy(value)) return "[Proxy]";
        if (isArray(value)) return "[Array]";
        const t = typeof value;
        if (t === "function") return "[Function]";
        if (t === "string") return "[String]";
        if (t === "object") return "[object]";
        return "[" + t + "]";
    }

    function fallbackInspect(value) {
        const t = typeof value;
        if (value === undefined) return "undefined";
        if (value === null) return "null";
        if (hostIsProxy(value)) return "[Proxy]";
        if (t === "string") {
            return "[String]";
        }
        if (t === "bigint") return formatBigIntSafe(value);
        if (t === "symbol") return formatSymbolSafe(value);
        if (t === "number" || t === "boolean") {
            try {
                return NativeString(value);
            } catch (_err) {
                return "[" + t + "]";
            }
        }
        return typeLabel(value);
    }

    function inspectPlain(value, columns) {
        return safeInspect(value, columns);
    }

    function valueRole(value) {
        const t = typeof value;
        if (t === "string") return "green";
        if (t === "number" || t === "bigint" || t === "boolean") return "yellow";
        if (t === "undefined") return "gray";
        return "plain";
    }

    function formatValue(value, columns) {
        let text = inspectPlain(value, columns);
        text = sanitizeText(text);
        text = truncateUtf8(text, 64 * 1024, "\u2026[truncated]");
        return { text: text, role: valueRole(value) };
    }

    function safeOwnDataString(object, key, maxLen) {
        try {
            const desc = getOwnPropertyDescriptor(object, key);
            if (desc != null && hasOwn(desc, "value") && typeof desc.value === "string") {
                const value = desc.value;
                if (maxLen !== undefined && value.length > maxLen) {
                    return strSlice(value, 0, maxLen);
                }
                return value;
            }
        } catch (_err) {
            return undefined;
        }
        return undefined;
    }

    function safeInheritedDataString(object, key, maxLen) {
        let cursor = object;
        let hops = 0;
        while (cursor !== null && cursor !== undefined && hops < 8) {
            if (hostIsProxy(cursor)) return undefined;
            const value = safeOwnDataString(cursor, key, maxLen);
            if (value !== undefined) return value;
            try {
                cursor = getPrototypeOf(cursor);
            } catch (_err) {
                return undefined;
            }
            hops += 1;
        }
        return undefined;
    }

    function formatReason(reason, columns) {
        if (reason !== null && (typeof reason === "object" || typeof reason === "function") &&
            hostIsProxy(reason)) {
            return { text: "[Proxy]", message: "[Proxy]" };
        }
        const t = typeof reason;
        if (reason === null) return { text: "null", message: "null" };
        if (t === "undefined") return { text: "undefined", message: "undefined" };
        if (t === "string" || t === "number" || t === "bigint" || t === "boolean" || t === "symbol") {
            let text = inspectPlain(reason, columns);
            text = truncateUtf8(sanitizeText(text), 8 * 1024, "\u2026[truncated]");
            return { text: text, message: text };
        }
        if (t === "object" || t === "function") {
            let isError = false;
            try {
                isError = hostIsError(reason) === true;
            } catch (_err) {
                isError = false;
            }
            if (isError) {
                const ownName = safeInheritedDataString(reason, "name", 128);
                const name = ownName !== undefined && ownName.length > 0 ? ownName : "Error";
                const message = safeOwnDataString(reason, "message", 8 * 1024);
                let text = name;
                if (message !== undefined && message.length > 0) {
                    text = name + ": " + message;
                }
                text = truncateUtf8(sanitizeText(text), 8 * 1024, "\u2026[truncated]");
                return { text: text, message: text };
            }
            const label = typeLabel(reason);
            return { text: label, message: label };
        }
        return { text: "[unknown]", message: "[unknown]" };
    }

    // ---------------------------------------------------------------------
    // Bounded, trap-free, descriptor-only REPL formatter
    // ---------------------------------------------------------------------

    const SAFE_INSPECT_MAX_NODES = 1024;
    const SAFE_INSPECT_MAX_OUTPUT = 32 * 1024;

    function emitBudget(state, text) {
        if (state.remaining <= 0) {
            state.truncated = true;
            return "";
        }
        if (text.length > state.remaining) {
            state.truncated = true;
            const clipped = strSlice(text, 0, state.remaining);
            state.remaining = 0;
            return clipped;
        }
        state.remaining -= text.length;
        return text;
    }

    function readOwnData(desc, fallback) {
        if (desc != null && hasOwn(desc, "value")) return desc.value;
        return fallback;
    }

    function callGetterSafe(getter, receiver) {
        if (getter === null) return undefined;
        try {
            return reflectApply(getter, receiver, []);
        } catch (_err) {
            return undefined;
        }
    }

    function isBrand(getter, value) {
        if (getter === null) return false;
        try {
            reflectApply(getter, value, []);
            return true;
        } catch (_err) {
            return false;
        }
    }

    function isTypedArrayValue(value) {
        if (arrayBufferIsView === null || value === null || typeof value !== "object") {
            return false;
        }
        let view = false;
        try {
            view = arrayBufferIsView(value);
        } catch (_err) {
            return false;
        }
        if (!view) return false;
        return isBrand(typedArrayByteLengthGet, value);
    }

    function boxedStringValue(value) {
        if (value === null || typeof value !== "object") return undefined;
        try {
            return reflectApply(stringValueOfRaw, value, []);
        } catch (_err) {
            return undefined;
        }
    }

    function quoteStringSafe(value, limit) {
        let clipped = value;
        let abbreviated = false;
        if (value.length > limit) {
            clipped = strSlice(value, 0, limit);
            abbreviated = true;
        }
        let out = "'";
        let i = 0;
        while (i < clipped.length) {
            const code = strCharCodeAt(clipped, i);
            let width = 1;
            let cp = code;
            if (code >= 0xd800 && code <= 0xdbff && i + 1 < clipped.length) {
                const low = strCharCodeAt(clipped, i + 1);
                if (low >= 0xdc00 && low <= 0xdfff) {
                    cp = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                    width = 2;
                }
            }
            const ch = strSlice(clipped, i, i + width);
            i += width;
            if (ch === "'") {
                out += "\\'";
            } else if (ch === "\\") {
                out += "\\\\";
            } else if (ch === "\b") {
                out += "\\b";
            } else if (ch === "\f") {
                out += "\\f";
            } else if (ch === "\n") {
                out += "\\n";
            } else if (ch === "\r") {
                out += "\\r";
            } else if (ch === "\t") {
                out += "\\t";
            } else if (ch === "\v") {
                out += "\\v";
            } else if (cp < 0x20 || cp === 0x7f) {
                let hex = numberToString(cp, 16);
                while (hex.length < 2) hex = "0" + hex;
                out += "\\x" + hex;
            } else {
                out += ch;
            }
        }
        if (abbreviated) out += "...";
        return out + "'";
    }

    function formatNumberSafe(value) {
        if (value !== value) return "NaN";
        if (value === Infinity) return "Infinity";
        if (value === -Infinity) return "-Infinity";
        if (objectIs(value, -0)) return "-0";
        return numberToString(value);
    }

    function formatBigIntSafe(value) {
        if (value > BIGINT_MAGNITUDE_LIMIT || value < -BIGINT_MAGNITUDE_LIMIT) {
            return "[BigInt (oversized)]";
        }
        try {
            return NativeString(value) + "n";
        } catch (_err) {
            return "[BigInt]";
        }
    }

    function formatSymbolSafe(value) {
        let description;
        if (symbolDescriptionGet !== null) {
            description = callGetterSafe(symbolDescriptionGet, value);
        }
        if (typeof description !== "string") {
            return "Symbol()";
        }
        let text = description;
        if (text.length > 128) {
            text = strSlice(text, 0, 128) + "...";
        }
        return "Symbol(" + text + ")";
    }

    function formatKeySafe(key) {
        if (typeof key === "symbol") {
            return "[" + formatSymbolSafe(key) + "]";
        }
        const text = NativeString(key);
        if (text.length > 256) {
            return quoteStringSafe(text, 256);
        }
        return isIdentifierName(text) ? text : quoteStringSafe(text, 256);
    }

    function safeConstructorName(value) {
        let cursor = value;
        let hops = 0;
        while (cursor !== null && cursor !== undefined && hops < 4) {
            if (hostIsProxy(cursor)) return "";
            const ctorDesc = safeOwnDesc(cursor, "constructor");
            if (ctorDesc !== undefined) {
                if (!hasOwn(ctorDesc, "value") || typeof ctorDesc.value !== "function") {
                    return "";
                }
                const ctor = ctorDesc.value;
                if (hostIsProxy(ctor)) return "";
                const nameDesc = safeOwnDesc(ctor, "name");
                if (nameDesc !== undefined && hasOwn(nameDesc, "value") &&
                    typeof nameDesc.value === "string" && nameDesc.value.length <= 128) {
                    return nameDesc.value;
                }
                return "";
            }
            try {
                cursor = getPrototypeOf(cursor);
            } catch (_err) {
                return "";
            }
            hops += 1;
        }
        return "";
    }

    function safeOwnDesc(object, key) {
        try {
            return getOwnPropertyDescriptor(object, key);
        } catch (_err) {
            return undefined;
        }
    }

    function renderIndexedSafe(value, length, remainingDepth, level, state, ancestors, opts) {
        const capped = mathTrunc(length);
        if (capped === 0) return emitBudget(state, "[]");
        const limit = opts.iterableLimit;
        const max = mathMin(capped, limit);
        let out = emitBudget(state, "[ ");
        let empty = 0;
        let first = true;
        for (let index = 0; index < max; index += 1) {
            if (state.remaining <= 0) break;
            const desc = safeOwnDesc(value, numberToString(index));
            if (desc === undefined) {
                empty += 1;
                continue;
            }
            if (empty > 0) {
                if (!first) out += emitBudget(state, ", ");
                first = false;
                out += emitBudget(
                    state,
                    "<" + empty + " empty item" + (empty === 1 ? "" : "s") + ">",
                );
                empty = 0;
            }
            if (!first) out += emitBudget(state, ", ");
            first = false;
            if (!hasOwn(desc, "value")) {
                const getter = ownDescriptorField(desc, "get");
                const setter = ownDescriptorField(desc, "set");
                let rendered;
                if (getter && setter) rendered = "[Getter/Setter]";
                else if (getter) rendered = "[Getter]";
                else rendered = "[Setter]";
                out += emitBudget(state, rendered);
            } else {
                out += renderSafe(
                    readOwnData(desc, undefined),
                    remainingDepth - 1,
                    level + 1,
                    state,
                    ancestors,
                    opts,
                );
            }
        }
        if (empty > 0) {
            if (!first) out += emitBudget(state, ", ");
            out += emitBudget(
                state,
                "<" + empty + " empty item" + (empty === 1 ? "" : "s") + ">",
            );
        }
        if (capped > limit) {
            out += emitBudget(state, ", ... " + (capped - limit) + " more item(s)");
        }
        out += emitBudget(state, " ]");
        return out;
    }

    function renderArraySafe(value, remainingDepth, level, state, ancestors, opts) {
        const lengthDesc = safeOwnDesc(value, "length");
        const length = readOwnData(lengthDesc, 0);
        if (typeof length !== "number" || length < 0 || length !== length) {
            return emitBudget(state, "[Array]");
        }
        return renderIndexedSafe(value, length, remainingDepth, level, state, ancestors, opts);
    }

    function iterateCollectionSafe(nextFn, iterator, state, limit, renderItem) {
        let out = "";
        let count = 0;
        while (state.remaining > 0 && count < limit) {
            let result;
            try {
                result = reflectApply(nextFn, iterator, []);
            } catch (_err) {
                break;
            }
            if (result == null || typeof result !== "object") break;
            const doneDesc = safeOwnDesc(result, "done");
            const done = readOwnData(doneDesc, true);
            if (done === true) break;
            const valueDesc = safeOwnDesc(result, "value");
            if (valueDesc === undefined || !hasOwn(valueDesc, "value")) break;
            if (count > 0) out += emitBudget(state, ", ");
            out += renderItem(valueDesc.value, count);
            count += 1;
        }
        return out;
    }

    function renderSafe(value, remainingDepth, level, state, ancestors, opts) {
        if (state.remaining <= 0) {
            state.truncated = true;
            return "";
        }
        state.nodes += 1;
        if (state.nodes > SAFE_INSPECT_MAX_NODES) {
            state.truncated = true;
            return emitBudget(state, "\u2026");
        }
        const t = typeof value;
        if (value === undefined) return emitBudget(state, "undefined");
        if (value === null) return emitBudget(state, "null");
        if (t === "string") return emitBudget(state, quoteStringSafe(value, opts.strAbbreviateSize));
        if (t === "number") return emitBudget(state, formatNumberSafe(value));
        if (t === "bigint") return emitBudget(state, formatBigIntSafe(value));
        if (t === "boolean") return emitBudget(state, value ? "true" : "false");
        if (t === "symbol") return emitBudget(state, formatSymbolSafe(value));
        if (t === "function") {
            if (hostIsProxy(value)) return emitBudget(state, "[Proxy]");
            const name = safeOwnDataString(value, "name", 128);
            if (name !== undefined && name.length > 0) {
                return emitBudget(state, "[Function: " + name + "]");
            }
            return emitBudget(state, "[Function]");
        }
        if (t !== "object") return emitBudget(state, "[unknown]");
        if (hostIsProxy(value)) return emitBudget(state, "[Proxy]");
        if (remainingDepth < 0) return emitBudget(state, typeLabel(value));
        for (let i = 0; i < ancestors.length; i += 1) {
            if (ancestors[i] === value) return emitBudget(state, "[Circular]");
        }
        listPush(ancestors, value);
        try {
            let isError = false;
            try {
                isError = hostIsError(value) === true;
            } catch (_err) {
                isError = false;
            }
            if (isError) {
                const ownName = safeInheritedDataString(value, "name", 128);
                const name = ownName !== undefined && ownName.length > 0 ? ownName : "Error";
                const message = safeOwnDataString(value, "message", opts.strAbbreviateSize);
                const text = message !== undefined && message.length > 0
                    ? name + ": " + message
                    : name;
                return emitBudget(state, text);
            }
            if (isBrand(setSizeGet, value)) {
                const size = callGetterSafe(setSizeGet, value);
                const total = typeof size === "number" ? size : 0;
                let out = emitBudget(state, "Set(" + total + ")");
                if (state.remaining <= 0) return out;
                out += emitBudget(state, " { ");
                const iterator = setValuesMethod(value);
                out += iterateCollectionSafe(
                    setIteratorNext,
                    iterator,
                    state,
                    opts.iterableLimit,
                    (item) => renderSafe(item, remainingDepth - 1, level + 1, state, ancestors, opts),
                );
                if (total > opts.iterableLimit) {
                    out += emitBudget(state, ", ... " + (total - opts.iterableLimit) + " more item(s)");
                }
                out += emitBudget(state, " }");
                return out;
            }
            if (isBrand(mapSizeGet, value)) {
                const size = callGetterSafe(mapSizeGet, value);
                const total = typeof size === "number" ? size : 0;
                let out = emitBudget(state, "Map(" + total + ")");
                if (state.remaining <= 0) return out;
                out += emitBudget(state, " { ");
                const iterator = mapEntriesMethod(value);
                out += iterateCollectionSafe(mapIteratorNext, iterator, state, opts.iterableLimit, (entry) => {
                    if (state.remaining <= 0) return "";
                    if (isArray(entry)) {
                        const keyDesc = safeOwnDesc(entry, "0");
                        const valDesc = safeOwnDesc(entry, "1");
                        const keyText = keyDesc !== undefined && hasOwn(keyDesc, "value")
                            ? renderSafe(
                                keyDesc.value,
                                remainingDepth - 1,
                                level + 1,
                                state,
                                ancestors,
                                opts,
                            )
                            : "";
                        const sep = emitBudget(state, " => ");
                        const valText = valDesc !== undefined && hasOwn(valDesc, "value")
                            ? renderSafe(
                                valDesc.value,
                                remainingDepth - 1,
                                level + 1,
                                state,
                                ancestors,
                                opts,
                            )
                            : "";
                        return keyText + sep + valText;
                    }
                    return renderSafe(entry, remainingDepth - 1, level + 1, state, ancestors, opts);
                });
                if (total > opts.iterableLimit) {
                    out += emitBudget(state, ", ... " + (total - opts.iterableLimit) + " more item(s)");
                }
                out += emitBudget(state, " }");
                return out;
            }
            if (isBrand(dateValueOfRaw, value)) {
                const dateText = dateToISOStringSafe(value);
                return emitBudget(state, dateText);
            }
            if (isBrand(regexpSourceGet, value)) {
                const source = callGetterSafe(regexpSourceGet, value);
                let flags = "";
                if (callGetterSafe(regexpGlobalGet, value) === true) flags += "g";
                if (callGetterSafe(regexpIgnoreCaseGet, value) === true) flags += "i";
                if (callGetterSafe(regexpMultilineGet, value) === true) flags += "m";
                if (callGetterSafe(regexpDotAllGet, value) === true) flags += "s";
                if (callGetterSafe(regexpUnicodeGet, value) === true) flags += "u";
                if (callGetterSafe(regexpStickyGet, value) === true) flags += "y";
                if (callGetterSafe(regexpHasIndicesGet, value) === true) flags += "d";
                return emitBudget(state, "/" + NativeString(source) + "/" + flags);
            }
            if (isArray(value)) {
                return renderArraySafe(value, remainingDepth, level, state, ancestors, opts);
            }
            if (isTypedArrayValue(value)) {
                const total = callGetterSafe(typedArrayLengthGet, value);
                const length = typeof total === "number" && total >= 0 ? total : 0;
                const ctor = safeConstructorName(value);
                const prefix = (ctor !== "" ? ctor : "TypedArray") + "(" + length + ") ";
                let out = emitBudget(state, prefix);
                if (state.remaining <= 0) return out;
                out += renderIndexedSafe(
                    value,
                    length,
                    remainingDepth,
                    level,
                    state,
                    ancestors,
                    opts,
                );
                return out;
            }
            if (arrayBufferIsView !== null) {
                let view = false;
                try {
                    view = arrayBufferIsView(value);
                } catch (_err) {
                    view = false;
                }
                if (view) return emitBudget(state, "[TypedArray]");
            }
            const boxedText = boxedStringValue(value);
            if (boxedText !== undefined) {
                return emitBudget(state, quoteStringSafe(boxedText, opts.strAbbreviateSize));
            }
            let keys;
            try {
                keys = getOwnPropertyNames(value);
            } catch (_err) {
                return emitBudget(state, "[Object]");
            }
            let out = "";
            let count = 0;
            let matchedAny = false;
            let truncatedKeys = false;
            const keyCount = keys.length;
            for (let i = 0; i < keyCount; i += 1) {
                if (state.remaining <= 0) {
                    truncatedKeys = true;
                    break;
                }
                if (i >= 4096) {
                    truncatedKeys = true;
                    break;
                }
                const key = keys[i];
                if (typeof key !== "string") continue;
                const desc = safeOwnDesc(value, key);
                if (desc === undefined || ownDescriptorField(desc, "enumerable") !== true) {
                    continue;
                }
                if (count >= opts.iterableLimit) {
                    truncatedKeys = true;
                    break;
                }
                matchedAny = true;
                if (count > 0) out += ", ";
                out += emitBudget(state, formatKeySafe(key));
                out += emitBudget(state, ": ");
                if (!hasOwn(desc, "value")) {
                    const getter = ownDescriptorField(desc, "get");
                    const setter = ownDescriptorField(desc, "set");
                    if (getter && setter) out += emitBudget(state, "[Getter/Setter]");
                    else if (getter) out += emitBudget(state, "[Getter]");
                    else out += emitBudget(state, "[Setter]");
                } else {
                    out += renderSafe(
                        readOwnData(desc, undefined),
                        remainingDepth - 1,
                        level + 1,
                        state,
                        ancestors,
                        opts,
                    );
                }
                count += 1;
            }
            if (truncatedKeys) {
                if (matchedAny) out += ", ";
                out += emitBudget(state, "... more item(s)");
            }
            const ctor = safeConstructorName(value);
            const prefix = ctor !== "" && ctor !== "Object" ? ctor + " " : "";
            if (!matchedAny) return emitBudget(state, prefix + "{}");
            return emitBudget(state, prefix + "{ ") + out + emitBudget(state, " }");
        } finally {
            ancestors.length -= 1;
        }
    }

    function dateToISOStringSafe(value) {
        const time = callGetterSafe(dateValueOfRaw, value);
        if (typeof time === "number" && time === time) {
            try {
                // The captured Date.prototype.toISOString method validates the
                // internal slot and never reads guest properties.
                return reflectApply(dateToISOStringRaw, value, []);
            } catch (_err) {
                return "Invalid Date";
            }
        }
        return "Invalid Date";
    }

    function safeInspect(value, columns) {
        const opts = inspectOptions(columns);
        const state = create(null);
        state.remaining = SAFE_INSPECT_MAX_OUTPUT;
        state.nodes = 0;
        state.truncated = false;
        const ancestors = createList();
        let text;
        try {
            text = renderSafe(value, opts.depth, 0, state, ancestors, opts);
        } catch (_err) {
            return "[unrenderable]";
        }
        if (state.truncated && state.remaining > 16) {
            return text + strSlice("\u2026[truncated]", 0, state.remaining);
        }
        return text;
    }
    // Automatic slots _ and _error with private backing storage.
    const autoSlots = create(null);
    autoSlots["_"] = { value: undefined, automatic: true };
    autoSlots["_error"] = { value: undefined, automatic: true };
    const cellCompletable = create(null);

    function defineAutoSlot(name) {
        const slot = autoSlots[name];
        cellCompletable[name] = true;
        function getter() {
            return slot.value;
        }
        function setter(fresh) {
            slot.value = fresh;
            slot.automatic = false;
        }
        const desc = create(null);
        desc.get = getter;
        desc.set = setter;
        desc.enumerable = false;
        desc.configurable = true;
        defineProperty(E, name, desc);
    }

    const E = create(null);
    defineAutoSlot("_");
    defineAutoSlot("_error");

    function setAutomaticSlot(name, value) {
        const slot = autoSlots[name];
        if (slot == null || !slot.automatic) return;
        const desc = getOwnPropertyDescriptor(E, name);
        if (desc == null) return;
        if (!hasOwn(desc, "get") || ownDescriptorField(desc, "configurable") !== true) return;
        slot.value = value;
    }

    function publishCell(name, getter, setter, completable) {
        if (hasOwn(autoSlots, name)) {
            // Explicit declaration replaces the automatic slot.
            autoSlots[name].automatic = false;
        }
        cellCompletable[name] = completable !== false;
        const desc = create(null);
        desc.get = getter;
        if (setter !== undefined) desc.set = setter;
        desc.enumerable = false;
        desc.configurable = false;
        defineProperty(E, name, desc);
    }

    function requireNamespace(mod) {
        if (!hostIsModuleNamespace(mod)) {
            throw new NativeSyntaxError("dynamic import did not yield a module namespace");
        }
    }

    function requireExport(mod, name) {
        requireNamespace(mod);
        let present = false;
        try {
            present = hasOwn(mod, name);
        } catch (_err) {
            present = false;
        }
        if (!present) {
            throw new NativeSyntaxError(
                "The requested module does not provide an export named '" + NativeString(name) + "'",
            );
        }
    }

    const BOX_KIND = "_vael_repl_box_kind";
    const BOX_OK = "_vael_repl_box_ok";
    const BOX_FAIL = "_vael_repl_box_fail";
    const RECORD_TAG = NativeSymbol("vael.repl.record");

    function successRecord(value, bindings) {
        const record = create(null);
        record[RECORD_TAG] = RECORD_TAG;
        record.value = value;
        record.bindings = bindings;
        return record;
    }

    const H = create(null);
    H.success = function success(value, bindings) {
        return successRecord(value, bindings);
    };
    H.requireExport = function (mod, name) {
        requireExport(mod, name);
    };
    H.requireNamespace = function (mod) {
        requireNamespace(mod);
    };
    freeze(H);

    function makeBox(kind, fields) {
        const box = create(null);
        box[BOX_KIND] = kind;
        if (fields != null) {
            const keys = getOwnPropertyNames(fields);
            for (let i = 0; i < keys.length; i += 1) {
                const key = keys[i];
                box[key] = fields[key];
            }
        }
        return box;
    }

    function isBranded(value, kind) {
        if (value == null || typeof value !== "object") return false;
        const desc = getOwnPropertyDescriptor(value, BOX_KIND);
        return desc != null && hasOwn(desc, "value") && desc.value === kind;
    }

    async function invoke(factory) {
        let record;
        try {
            record = await factory(E, H);
        } catch (reason) {
            return makeBox(BOX_FAIL, { reason: reason });
        }
        if (record == null || typeof record !== "object") {
            return makeBox(BOX_FAIL, {
                reason: new NativeError("internal: turn factory returned an invalid record"),
            });
        }
        const tagDesc = getOwnPropertyDescriptor(record, RECORD_TAG);
        if (tagDesc == null || !hasOwn(tagDesc, "value") || tagDesc.value !== RECORD_TAG) {
            return makeBox(BOX_FAIL, {
                reason: new NativeError("internal: turn factory returned an unbranded record"),
            });
        }
        try {
            let value = record.value;
            if (hostIsPromise(value)) {
                value = await value;
            }
            return makeBox(BOX_OK, {
                value: value,
                bindings: record.bindings,
            });
        } catch (reason) {
            return makeBox(BOX_FAIL, { reason: reason });
        }
    }

    function validateExpected(actualNames, expectedNames) {
        if (actualNames == null || expectedNames == null) return false;
        if (typeof actualNames.length !== "number" || typeof expectedNames.length !== "number") {
            return false;
        }
        if (actualNames.length !== expectedNames.length) return false;
        for (let i = 0; i < actualNames.length; i += 1) {
            if (typeof actualNames[i] !== "string" || actualNames[i] !== expectedNames[i]) {
                return false;
            }
        }
        return true;
    }

    function commitSuccess(box, expectedNames, columns, interactive) {
        if (!isBranded(box, BOX_OK)) {
            throw new NativeError("internal: invalid success box");
        }
        const bindings = box.bindings;
        if (!isArray(bindings)) {
            throw new NativeError("internal: success bindings are not an array");
        }
        if (bindings.length > 1024) {
            throw new NativeError("internal: too many bindings");
        }
        if (!isArray(expectedNames)) {
            throw new NativeError("internal: expected binding names must be an array");
        }
        const names = createList();
        const getters = createList();
        const setters = createList();
        const completables = createList();
        for (let i = 0; i < bindings.length; i += 1) {
            const entry = bindings[i];
            if (!isArray(entry) || entry.length !== 4) {
                throw new NativeError("internal: malformed binding descriptor");
            }
            const name = entry[0];
            const getter = entry[1];
            const setter = entry[2];
            const completable = entry[3];
            if (typeof name !== "string" || typeof getter !== "function") {
                throw new NativeError("internal: malformed binding entry");
            }
            if (setter !== undefined && typeof setter !== "function") {
                throw new NativeError("internal: malformed binding setter");
            }
            if (typeof completable !== "boolean") {
                throw new NativeError("internal: malformed binding completable flag");
            }
            listPush(names, name);
            listPush(getters, getter);
            listPush(setters, setter);
            listPush(completables, completable);
        }
        if (!validateExpected(names, expectedNames)) {
            throw new NativeError("internal: plan binding layout does not match");
        }
        // Format before mutating the cell table so a failed or interrupted
        // render cannot leave published cells out of sync with the planner.
        const formatted = formatValue(box.value, columns);
        const styled = applyStyle(formatted.role, formatted.text, interactive === true);
        for (let i = 0; i < names.length; i += 1) {
            publishCell(names[i], getters[i], setters[i], completables[i]);
        }
        setAutomaticSlot("_", box.value);
        const out = create(null);
        out.kind = "value";
        out.text = formatted.text;
        out.styled = styled;
        out.role = formatted.role;
        return out;
    }

    function commitFailure(box, columns, interactive) {
        if (!isBranded(box, BOX_FAIL)) {
            throw new NativeError("internal: invalid failure box");
        }
        const reason = box.reason;
        const formatted = formatReason(reason, columns);
        const styled = applyStyle("magenta", formatted.text, interactive === true);
        setAutomaticSlot("_error", reason);
        const out = create(null);
        out.kind = "thrown";
        out.text = formatted.text;
        out.styled = styled;
        out.message = formatted.message;
        out.role = "magenta";
        return out;
    }

    function utf8Compare(a, b) {
        let i = 0;
        let j = 0;
        while (i < a.length && j < b.length) {
            const ca = strCodePointAt(a, i);
            const cb = strCodePointAt(b, j);
            if (ca !== cb) return ca < cb ? -1 : 1;
            i += ca > 0xffff ? 2 : 1;
            j += cb > 0xffff ? 2 : 1;
        }
        if (i < a.length) return 1;
        if (j < b.length) return -1;
        return 0;
    }

    function isAsciiDigit(code) {
        return code >= 0x30 && code <= 0x39;
    }

    function isIdentifierStartCode(code) {
        return code === 0x24 || code === 0x5f
            || (code >= 0x41 && code <= 0x5a)
            || (code >= 0x61 && code <= 0x7a)
            || code >= 0x80;
    }

    function isIdentifierPartCode(code) {
        return isIdentifierStartCode(code) || isAsciiDigit(code);
    }

    function isIdentifierName(name) {
        if (name.length === 0) return false;
        if (!isIdentifierStartCode(strCharCodeAt(name, 0))) return false;
        for (let i = 1; i < name.length; i += 1) {
            if (!isIdentifierPartCode(strCharCodeAt(name, i))) return false;
        }
        return true;
    }

    function isIndexKey(name) {
        if (name.length === 0) return false;
        if (name.length > 1 && strCharCodeAt(name, 0) === 0x30) return false;
        for (let i = 0; i < name.length; i += 1) {
            if (!isAsciiDigit(strCharCodeAt(name, i))) return false;
        }
        return true;
    }

    function utf8LengthAtMost(text, limit) {
        return utf8Length(text) <= limit;
    }

    const MAX_COMPLETION_KEYS = 4096;
    const MAX_COMPLETION_SCAN = 8192;
    const MAX_COMPLETION_RESULTS = 128;

    function sortList(list) {
        for (let i = 1; i < list.length; i += 1) {
            const item = list[i];
            let j = i - 1;
            while (j >= 0 && utf8Compare(list[j], item) > 0) {
                list[j + 1] = list[j];
                j -= 1;
            }
            list[j + 1] = item;
        }
    }

    function insertBoundedSorted(list, value, limit) {
        let index = list.length;
        while (index > 0 && utf8Compare(value, list[index - 1]) < 0) {
            index -= 1;
        }
        if (index >= limit) return;
        const newLength = list.length < limit ? list.length + 1 : limit;
        for (let i = newLength - 1; i > index; i -= 1) {
            list[i] = list[i - 1];
        }
        list[index] = value;
        list.length = newLength;
    }

    const COMMANDS = createList();
    for (const command of ["break", "clear", "editor", "exit", "help", "load", "modules", "save"]) {
        listPush(COMMANDS, command);
    }

    const moduleSpecifiers = createList();
    if (isArray(host.modules)) {
        const rawModules = host.modules;
        const seen = create(null);
        const maxModules = rawModules.length > MAX_COMPLETION_KEYS ? MAX_COMPLETION_KEYS : rawModules.length;
        for (let i = 0; i < maxModules; i += 1) {
            const spec = rawModules[i];
            if (typeof spec !== "string") continue;
            if (!strStartsWith(spec, "vael:") && !strStartsWith(spec, "node:")) continue;
            if (spec.length > 256 || !utf8LengthAtMost(spec, 256)) continue;
            if (seen[spec] === true) continue;
            seen[spec] = true;
            listPush(moduleSpecifiers, spec);
        }
        sortList(moduleSpecifiers);
    }

    function filterPrefixList(candidates, prefix) {
        const matched = createList();
        const seen = create(null);
        const scan = candidates.length > MAX_COMPLETION_SCAN ? MAX_COMPLETION_SCAN : candidates.length;
        for (let i = 0; i < scan; i += 1) {
            const name = candidates[i];
            if (typeof name !== "string") continue;
            if (name.length === 0 || name.length > 256) continue;
            if (!utf8LengthAtMost(name, 256)) continue;
            if (seen[name] === true) continue;
            seen[name] = true;
            if (prefix.length > 0 && !strStartsWith(name, prefix)) continue;
            insertBoundedSorted(matched, name, MAX_COMPLETION_RESULTS);
        }
        return toResultArray(matched);
    }

    function commandCandidates(prefix) {
        return filterPrefixList(COMMANDS, prefix);
    }

    function moduleCandidates(prefix) {
        return filterPrefixList(moduleSpecifiers, prefix);
    }

    function nameCandidates(prefix) {
        const candidates = createList();
        // Session bindings from the private cell table, including _ and _error.
        const envNames = getOwnPropertyNames(E);
        const envLimit = envNames.length > MAX_COMPLETION_KEYS ? MAX_COMPLETION_KEYS : envNames.length;
        for (let i = 0; i < envLimit; i += 1) {
            const name = envNames[i];
            if (typeof name !== "string") continue;
            if (name.length === 0 || name.length > 256) continue;
            if (!utf8LengthAtMost(name, 256)) continue;
            if (!isIdentifierName(name)) continue;
            listPush(candidates, name);
            if (candidates.length >= MAX_COMPLETION_SCAN) break;
        }
        // Own string keys of the captured real global. Listing keys never reads
        // getters or traps.
        let globalNames;
        try {
            globalNames = getOwnPropertyNames(realGlobal);
        } catch (_err) {
            globalNames = null;
        }
        if (globalNames != null) {
            const globalLimit = globalNames.length > MAX_COMPLETION_KEYS
                ? MAX_COMPLETION_KEYS
                : globalNames.length;
            for (let i = 0; i < globalLimit; i += 1) {
                const name = globalNames[i];
                if (typeof name !== "string") continue;
                if (name.length === 0 || name.length > 256) continue;
                if (!utf8LengthAtMost(name, 256)) continue;
                if (strStartsWith(name, "__")) continue;
                if (name === "Deno") continue;
                if (!isIdentifierName(name)) continue;
                listPush(candidates, name);
                if (candidates.length >= MAX_COMPLETION_SCAN) break;
            }
        }
        return filterPrefixList(candidates, prefix);
    }

    function isSafeReceiver(value) {
        return value !== null && value !== undefined;
    }

    function boxPrimitive(value) {
        const t = typeof value;
        if (t === "object" || t === "function") return value;
        // Skip primitive boxing, especially strings whose boxed indexed keys
        // would be unbounded.
        return null;
    }

    const ACCESSOR_STOP = Symbol("vael.repl.accessor_stop");
    const PROXY_STOP = Symbol("vael.repl.proxy_stop");

    function resolveProperty(receiver, key) {
        let current = boxPrimitive(receiver);
        if (!isSafeReceiver(current)) return PROXY_STOP;
        const seenProtos = createList();
        let prototypeHops = 0;
        while (current !== null && current !== undefined) {
            if (hostIsProxy(current)) return PROXY_STOP;
            let desc;
            try {
                desc = getOwnPropertyDescriptor(current, key);
            } catch (_err) {
                return PROXY_STOP;
            }
            if (desc != null) {
                if (!hasOwn(desc, "value")) return ACCESSOR_STOP;
                return readOwnData(desc, undefined);
            }
            if (prototypeHops >= 4) return undefined;
            let proto;
            try {
                proto = getPrototypeOf(current);
            } catch (_err) {
                return PROXY_STOP;
            }
            if (proto === null || proto === undefined) return undefined;
            if (hostIsProxy(proto)) return PROXY_STOP;
            let seen = false;
            for (let i = 0; i < seenProtos.length; i += 1) {
                if (seenProtos[i] === proto) {
                    seen = true;
                    break;
                }
            }
            if (seen) return undefined;
            listPush(seenProtos, proto);
            prototypeHops += 1;
            current = proto;
        }
        return undefined;
    }

    function resolveRoot(root) {
        if (typeof root !== "string" || root.length === 0 || root.length > 256) {
            return PROXY_STOP;
        }
        if (!isIdentifierName(root)) return PROXY_STOP;
        let desc;
        try {
            desc = getOwnPropertyDescriptor(E, root);
        } catch (_err) {
            desc = undefined;
        }
        if (desc != null) {
            if (cellCompletable[root] !== true) return PROXY_STOP;
            try {
                if (hasOwn(desc, "value")) return readOwnData(desc, undefined);
                const getter = ownDescriptorField(desc, "get");
                if (typeof getter === "function") {
                    return reflectApply(getter, E, []);
                }
            } catch (_err) {
                return PROXY_STOP;
            }
            return undefined;
        }
        let globalDesc;
        try {
            globalDesc = getOwnPropertyDescriptor(realGlobal, root);
        } catch (_err) {
            return PROXY_STOP;
        }
        if (globalDesc == null) return undefined;
        if (!hasOwn(globalDesc, "value")) return ACCESSOR_STOP;
        return readOwnData(globalDesc, undefined);
    }

    function hasUnboundedOwnKeys(value) {
        if (isTypedArrayValue(value)) return true;
        if (boxedStringValue(value) !== undefined) return true;
        if (isArray(value)) {
            const lengthDesc = safeOwnDesc(value, "length");
            const length = readOwnData(lengthDesc, 0);
            if (typeof length !== "number" || length > 4096) return true;
        }
        return false;
    }

    function enumeratePropertyNames(receiver, prefix) {
        let current = boxPrimitive(receiver);
        if (!isSafeReceiver(current)) return toResultArray(createList());
        if (typeof current === "string") return toResultArray(createList());
        if (hostIsProxy(current)) return toResultArray(createList());
        const candidates = createList();
        const seenKeys = create(null);
        const seenProtos = createList();
        let prototypeHops = 0;
        while (current !== null && current !== undefined) {
            if (hostIsProxy(current)) return toResultArray(createList());
            if (!hasUnboundedOwnKeys(current)) {
                let keys;
                try {
                    keys = getOwnPropertyNames(current);
                } catch (_err) {
                    return toResultArray(createList());
                }
                const limit = keys.length > MAX_COMPLETION_KEYS ? MAX_COMPLETION_KEYS : keys.length;
                for (let i = 0; i < limit; i += 1) {
                    const key = keys[i];
                    if (typeof key !== "string") continue;
                    if (key.length === 0 || key.length > 256) continue;
                    if (!utf8LengthAtMost(key, 256)) continue;
                    if (isIndexKey(key)) continue;
                    if (!isIdentifierName(key)) continue;
                    if (seenKeys[key] === true) continue;
                    seenKeys[key] = true;
                    if (prefix.length > 0 && !strStartsWith(key, prefix)) continue;
                    listPush(candidates, key);
                    if (candidates.length >= MAX_COMPLETION_SCAN) break;
                }
            }
            if (prototypeHops >= 4) break;
            let proto;
            try {
                proto = getPrototypeOf(current);
            } catch (_err) {
                break;
            }
            if (proto === null || proto === undefined) break;
            if (hostIsProxy(proto)) return toResultArray(createList());
            let cycle = false;
            for (let i = 0; i < seenProtos.length; i += 1) {
                if (seenProtos[i] === proto) {
                    cycle = true;
                    break;
                }
            }
            if (cycle) return filterPrefixList(candidates, prefix);
            listPush(seenProtos, proto);
            prototypeHops += 1;
            current = proto;
        }
        return filterPrefixList(candidates, prefix);
    }

    function splitSegments(segmentsJoined) {
        if (typeof segmentsJoined !== "string" || segmentsJoined.length === 0) {
            return createList();
        }
        const parts = createList();
        let start = 0;
        for (;;) {
            const next = strIndexOf(segmentsJoined, "\u0000", start);
            if (next < 0) {
                listPush(parts, strSlice(segmentsJoined, start));
                break;
            }
            listPush(parts, strSlice(segmentsJoined, start, next));
            start = next + 1;
        }
        return parts;
    }

    function propertyCandidates(root, segmentsJoined, prefix) {
        try {
            if (typeof root !== "string" || typeof prefix !== "string") {
                return toResultArray(createList());
            }
            if (root.length === 0 || root.length > 256) return toResultArray(createList());
            if (typeof segmentsJoined !== "string" || segmentsJoined.length > MAX_COMPLETION_KEYS) {
                return toResultArray(createList());
            }
            const segments = splitSegments(segmentsJoined);
            if (segments.length > 8) return toResultArray(createList());
            for (let i = 0; i < segments.length; i += 1) {
                if (typeof segments[i] !== "string" || segments[i].length === 0 ||
                    segments[i].length > 256) {
                    return toResultArray(createList());
                }
            }
            let receiver = resolveRoot(root);
            if (receiver === PROXY_STOP || receiver === ACCESSOR_STOP) {
                return toResultArray(createList());
            }
            if (!isSafeReceiver(receiver)) return toResultArray(createList());
            if (hostIsProxy(receiver)) return toResultArray(createList());
            for (let i = 0; i < segments.length; i += 1) {
                const next = resolveProperty(receiver, segments[i]);
                if (next === PROXY_STOP || next === ACCESSOR_STOP) {
                    return toResultArray(createList());
                }
                if (!isSafeReceiver(next)) return toResultArray(createList());
                receiver = next;
            }
            if (hostIsProxy(receiver)) return toResultArray(createList());
            return enumeratePropertyNames(receiver, prefix);
        } catch (_err) {
            return toResultArray(createList());
        }
    }

    function complete(kind, prefix, root, segmentsJoined) {
        try {
            if (typeof kind !== "string" || typeof prefix !== "string") {
                return toResultArray(createList());
            }
            if (prefix.length > 256 || !utf8LengthAtMost(prefix, 256)) {
                return toResultArray(createList());
            }
            if (kind === "command") return commandCandidates(prefix);
            if (kind === "module") return moduleCandidates(prefix);
            if (kind === "name") return nameCandidates(prefix);
            if (kind === "property") {
                return propertyCandidates(root, segmentsJoined, prefix);
            }
            return toResultArray(createList());
        } catch (_err) {
            return toResultArray(createList());
        }
    }

    function render(value, columns, interactive) {
        const formatted = formatValue(value, columns);
        const out = create(null);
        out.kind = "value";
        out.text = formatted.text;
        out.styled = applyStyle(formatted.role, formatted.text, interactive === true);
        out.role = formatted.role;
        return out;
    }

    function renderError(reason, columns, interactive) {
        const formatted = formatReason(reason, columns);
        const out = create(null);
        out.kind = "thrown";
        out.text = formatted.text;
        out.styled = applyStyle("magenta", formatted.text, interactive === true);
        out.message = formatted.message;
        out.role = "magenta";
        return out;
    }

    const api = create(null);
    api["E"] = E;
    api["H"] = H;
    api["invoke"] = invoke;
    api["commitSuccess"] = commitSuccess;
    api["commitFailure"] = commitFailure;
    api["complete"] = complete;
    api["render"] = render;
    api["renderError"] = renderError;
    api["palette"] = freeze(envStyle);
    return freeze(api);
}
