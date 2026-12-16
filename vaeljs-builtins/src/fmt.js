function installVaelFmt(host) {
    "use strict";

    const NativeError = Error;
    const NativeRangeError = RangeError;
    const NativeTypeError = TypeError;
    const create = Object.create;
    const freeze = Object.freeze;
    const objectKeys = Object.keys;
    const getPrototypeOf = Object.getPrototypeOf;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const hasOwn = Function.prototype.call.bind(Object.prototype.hasOwnProperty);
    const fnCall = Function.prototype.call.bind(Function.prototype.call);
    const objectIs = Object.is;
    const ownKeys = Reflect.ownKeys;
    const isArray = Array.isArray;
    const arrayPush = Function.prototype.call.bind(Array.prototype.push);
    const arrayPop = Function.prototype.call.bind(Array.prototype.pop);
    const arrayJoin = Function.prototype.call.bind(Array.prototype.join);
    const arraySlice = Function.prototype.call.bind(Array.prototype.slice);
    const arraySort = Function.prototype.call.bind(Array.prototype.sort);
    const toNativeBoolean = Boolean;
    const toNativeNumber = Number;
    const toNativeString = String;
    const numberIsNaN = Number.isNaN;
    const numberIsFinite = Number.isFinite;
    const numberIsInteger = Number.isInteger;
    const numberIsSafeInteger = Number.isSafeInteger;
    const numberParseInt = Number.parseInt;
    const numberToString = Function.prototype.call.bind(Number.prototype.toString);
    const numberToExponential = Function.prototype.call.bind(Number.prototype.toExponential);
    const numberToPrecision = Function.prototype.call.bind(Number.prototype.toPrecision);
    const numberToFixed = Function.prototype.call.bind(Number.prototype.toFixed);
    const numberToLocaleString = Function.prototype.call.bind(Number.prototype.toLocaleString);
    const mathMin = Math.min;
    const mathAbs = Math.abs;
    const mathRound = Math.round;
    const mathFloor = Math.floor;
    const mathTrunc = Math.trunc;
    const mathPow = Math.pow;
    const mathLog = Math.log;
    const mathLog10 = Math.log10;
    const charCodeAt = Function.prototype.call.bind(String.prototype.charCodeAt);
    const codePointAt = Function.prototype.call.bind(String.prototype.codePointAt);
    const fromCodePoint = String.fromCodePoint;
    const strSlice = Function.prototype.call.bind(String.prototype.slice);
    const strIndexOf = Function.prototype.call.bind(String.prototype.indexOf);
    const strStartsWith = Function.prototype.call.bind(String.prototype.startsWith);
    const strPadStart = Function.prototype.call.bind(String.prototype.padStart);
    const strPadEnd = Function.prototype.call.bind(String.prototype.padEnd);
    const strRepeat = Function.prototype.call.bind(String.prototype.repeat);
    const strToUpperCase = Function.prototype.call.bind(String.prototype.toUpperCase);
    const strLocaleCompare = Function.prototype.call.bind(String.prototype.localeCompare);
    const regexpExec = Function.prototype.call.bind(RegExp.prototype.exec);
    const regexpToString = Function.prototype.call.bind(RegExp.prototype.toString);
    const NativeRegExp = RegExp;
    const objectToString = Function.prototype.call.bind(Object.prototype.toString);
    const jsonStringify = JSON.stringify;
    const makeWeakSet = WeakSet;
    const weakSetAdd = Function.prototype.call.bind(WeakSet.prototype.add);
    const weakSetHas = Function.prototype.call.bind(WeakSet.prototype.has);
    const weakSetDelete = Function.prototype.call.bind(WeakSet.prototype.delete);
    const mapSizeGet = Function.prototype.call.bind(
        getOwnPropertyDescriptor(Map.prototype, "size").get,
    );
    const mapForEach = Function.prototype.call.bind(Map.prototype.forEach);
    const setSizeGet = Function.prototype.call.bind(
        getOwnPropertyDescriptor(Set.prototype, "size").get,
    );
    const setForEach = Function.prototype.call.bind(Set.prototype.forEach);
    const dateValueOf = Function.prototype.call.bind(Date.prototype.valueOf);
    const dateToISOString = Function.prototype.call.bind(Date.prototype.toISOString);

    if (host !== undefined && host !== null && typeof host !== "object") {
        throw new NativeTypeError("vael:fmt host must be an object when provided");
    }
    const rawWriteStdout = host == null ? undefined : host.writeStdout;
    if (rawWriteStdout !== undefined && typeof rawWriteStdout !== "function") {
        throw new NativeTypeError("vael:fmt host.writeStdout must be a function");
    }
    const rawGetEnv = host == null ? undefined : host.getEnv;
    if (rawGetEnv !== undefined && typeof rawGetEnv !== "function") {
        throw new NativeTypeError("vael:fmt host.getEnv must be a function");
    }

    const writeStdout = rawWriteStdout === undefined ? () => {} : rawWriteStdout;
    const getEnv = rawGetEnv === undefined ? () => undefined : rawGetEnv;

    function readEnv(name) {
        const value = getEnv(name);
        return typeof value === "string" ? value : undefined;
    }

    const envNoColor = readEnv("NO_COLOR");
    const envColor = readEnv("COLOR");
    let noColorFlag =
        (envNoColor !== undefined && envNoColor !== "") ||
        envColor === "0" ||
        envColor === "false";

    function setNoColor(noColor) {
        if (typeof noColor !== "boolean") {
            throw new NativeTypeError("noColor must be a boolean");
        }
        noColorFlag = noColor;
    }

    function ownOpt(opts, key) {
        return hasOwn(opts, key) ? opts[key] : undefined;
    }

    function assertOptionsObject(options) {
        if (options === undefined) return create(null);
        if (typeof options !== "object" || options === null || isArray(options)) {
            throw new NativeTypeError("options must be a plain object");
        }
        return options;
    }

    function getSafeConstructorName(target) {
        let cursor = target;
        while (cursor !== null && cursor !== undefined) {
            const desc = getOwnPropertyDescriptor(cursor, "constructor");
            if (desc !== undefined) {
                if (desc.get || desc.set) {
                    return "";
                }
                const ctor = desc.value;
                if (typeof ctor === "function") {
                    const nameDesc = getOwnPropertyDescriptor(ctor, "name");
                    if (
                        nameDesc &&
                        !nameDesc.get &&
                        !nameDesc.set &&
                        typeof nameDesc.value === "string"
                    ) {
                        return nameDesc.value;
                    }
                }
                return "";
            }
            cursor = getPrototypeOf(cursor);
        }
        return "";
    }

    // -------------------------------------------------------------------------
    // stripAnsiCode
    // -------------------------------------------------------------------------

    function newAnsiScanState() {
        return { oscFrom: -1, dcsFrom: -1 };
    }

    function matchAnsiAt(str, idx, scanState) {
        const len = str.length;
        const first = charCodeAt(str, idx);
        if (first === 0x9b) {
            let j = idx + 1;
            while (j < len && charCodeAt(str, j) >= 0x30 && charCodeAt(str, j) <= 0x3f) j++;
            while (j < len && charCodeAt(str, j) >= 0x20 && charCodeAt(str, j) <= 0x2f) j++;
            if (j < len && charCodeAt(str, j) >= 0x40 && charCodeAt(str, j) <= 0x7e) {
                return j + 1 - idx;
            }
            return 0;
        }
        if (first !== 0x1b || idx + 1 >= len) return 0;

        const next = charCodeAt(str, idx + 1);
        if (next === 0x5b) {
            let j = idx + 2;
            while (j < len && charCodeAt(str, j) >= 0x30 && charCodeAt(str, j) <= 0x3f) j++;
            while (j < len && charCodeAt(str, j) >= 0x20 && charCodeAt(str, j) <= 0x2f) j++;
            if (j < len && charCodeAt(str, j) >= 0x40 && charCodeAt(str, j) <= 0x7e) {
                return j + 1 - idx;
            }
            return 0;
        }
        if (next === 0x5d) {
            if (scanState !== undefined && scanState.oscFrom !== -1 && idx >= scanState.oscFrom) {
                return 0;
            }
            let j = idx + 2;
            while (j < len) {
                const c = charCodeAt(str, j);
                if (c === 0x07 || c === 0x9c) return j + 1 - idx;
                if (c === 0x1b && j + 1 < len && charCodeAt(str, j + 1) === 0x5c) return j + 2 - idx;
                j++;
            }
            if (scanState !== undefined && scanState.oscFrom === -1) scanState.oscFrom = idx;
            return 0;
        }
        if (next === 0x50 || next === 0x58 || next === 0x5e || next === 0x5f) {
            if (scanState !== undefined && scanState.dcsFrom !== -1 && idx >= scanState.dcsFrom) {
                return 0;
            }
            let j = idx + 2;
            while (j < len) {
                const c = charCodeAt(str, j);
                if (c === 0x9c) return j + 1 - idx;
                if (c === 0x1b && j + 1 < len && charCodeAt(str, j + 1) === 0x5c) return j + 2 - idx;
                j++;
            }
            if (scanState !== undefined && scanState.dcsFrom === -1) scanState.dcsFrom = idx;
            return 0;
        }
        if (next >= 0x20 && next <= 0x2f) {
            let j = idx + 2;
            while (j < len && charCodeAt(str, j) >= 0x20 && charCodeAt(str, j) <= 0x2f) j++;
            if (j < len && charCodeAt(str, j) >= 0x30 && charCodeAt(str, j) <= 0x7e) {
                return j + 1 - idx;
            }
            return 0;
        }
        if (next >= 0x30 && next <= 0x7e) {
            return 2;
        }
        return 0;
    }

    function stripAnsiCode(input) {
        if (typeof input !== "string") {
            throw new NativeTypeError("input must be a string");
        }
        let out = "";
        let last = 0;
        const scanState = newAnsiScanState();
        for (let i = 0; i < input.length; ) {
            const c = charCodeAt(input, i);
            if (c === 0x1b || c === 0x9b) {
                const seqLen = matchAnsiAt(input, i, scanState);
                if (seqLen > 0) {
                    if (i > last) out += strSlice(input, last, i);
                    i += seqLen;
                    last = i;
                    continue;
                }
            }
            i++;
        }
        if (last === 0) return input;
        if (last < input.length) out += strSlice(input, last, input.length);
        return out;
    }

    // -------------------------------------------------------------------------
    // inspect
    // -------------------------------------------------------------------------

    const IDENTIFIER_REGEXP = /^[A-Za-z_$][\w$]*$/;
    const INSPECT_DEFAULT_DEPTH = 4;
    const INSPECT_MAX_DEPTH = 64;
    const INSPECT_PRINTF_DEPTH = 32;
    const INSPECT_MAX_NODES = 100000;
    const INSPECT_MAX_CHARS = 2 * 1024 * 1024;
    const INSPECT_MAX_ITERABLE_LIMIT = 10000;
    const INSPECT_SHARED_REF_NODE_THRESHOLD = 256;
    const INSPECT_TRUNCATED_MARKER = "... (truncated)";
    const MAX_FORMAT_WIDTH = 100000;

    function colorize(text, openCode, closeCode, enabled) {
        return enabled ? "\x1b[" + openCode + "m" + text + "\x1b[" + closeCode + "m" : text;
    }

    function quoteString(value, limit, escapeSequences) {
        if (limit !== undefined && value.length > limit) {
            value = strSlice(value, 0, limit) + "...";
        }
        let result = "";
        for (let i = 0; i < value.length; ) {
            const cp = codePointAt(value, i);
            const charLen = cp > 0xffff ? 2 : 1;
            const ch = strSlice(value, i, i + charLen);
            i += charLen;

            if (ch !== "'" && ch !== "\\" && (!escapeSequences || cp >= 32)) {
                result += ch;
                continue;
            }

            switch (ch) {
                case "'":
                    result += "\\'";
                    break;
                case "\\":
                    result += "\\\\";
                    break;
                case "\b":
                    result += "\\b";
                    break;
                case "\f":
                    result += "\\f";
                    break;
                case "\n":
                    result += "\\n";
                    break;
                case "\r":
                    result += "\\r";
                    break;
                case "\t":
                    result += "\\t";
                    break;
                case "\v":
                    result += "\\v";
                    break;
                default:
                    result += "\\x" + strPadStart(numberToString(cp, 16), 2, "0");
                    break;
            }
        }
        return "'" + result + "'";
    }

    function formatKey(propKey) {
        if (typeof propKey === "symbol") {
            return "[" + toNativeString(propKey) + "]";
        }
        const text = toNativeString(propKey);
        return regexpExec(IDENTIFIER_REGEXP, text) !== null
            ? text
            : quoteString(text, undefined, true);
    }

    function isMapValue(val) {
        try {
            mapSizeGet(val);
            return true;
        } catch {
            return false;
        }
    }

    function isSetValue(val) {
        try {
            setSizeGet(val);
            return true;
        } catch {
            return false;
        }
    }

    function isDateValue(val) {
        try {
            dateValueOf(val);
            return true;
        } catch {
            return false;
        }
    }

    function isRegExpValue(val) {
        return val instanceof NativeRegExp || objectToString(val) === "[object RegExp]";
    }

    function isErrorValue(val) {
        return val instanceof NativeError || objectToString(val) === "[object Error]";
    }

    function inspect(value, options) {
        const opts = assertOptionsObject(options);
        const active = new makeWeakSet();
        const seen = new makeWeakSet();
        const rawDepth = ownOpt(opts, "depth");
        let depth = INSPECT_DEFAULT_DEPTH;
        if (rawDepth !== undefined) {
            const requestedDepth = toNativeNumber(rawDepth);
            if (numberIsNaN(requestedDepth)) {
                depth = INSPECT_DEFAULT_DEPTH;
            } else if (requestedDepth === Infinity) {
                depth = INSPECT_MAX_DEPTH;
            } else if (requestedDepth < 0) {
                depth = 0;
            } else {
                depth = mathMin(mathFloor(requestedDepth), INSPECT_MAX_DEPTH);
            }
        }
        const rawLimit = ownOpt(opts, "iterableLimit");
        let limit = 100;
        if (rawLimit !== undefined) {
            const requestedLimit = toNativeNumber(rawLimit);
            if (numberIsNaN(requestedLimit) || requestedLimit < 0) {
                limit = 0;
            } else if (!numberIsFinite(requestedLimit)) {
                limit = INSPECT_MAX_ITERABLE_LIMIT;
            } else {
                limit = mathMin(mathFloor(requestedLimit), INSPECT_MAX_ITERABLE_LIMIT);
            }
        }
        let nodeCount = 0;
        let charCount = 0;
        let truncated = false;

        function truncatedMarker() {
            return colorize(INSPECT_TRUNCATED_MARKER, 90, 39, useColors);
        }
        const rawBreakLength = ownOpt(opts, "breakLength");
        const breakLength = rawBreakLength === undefined ? 80 : rawBreakLength;
        const rawEscapeSequences = ownOpt(opts, "escapeSequences");
        const escapeSequences = rawEscapeSequences === undefined ? true : rawEscapeSequences;
        const useColors = toNativeBoolean(ownOpt(opts, "colors"));
        const compact = ownOpt(opts, "compact");
        const trailingComma = toNativeBoolean(ownOpt(opts, "trailingComma"));
        const strAbbreviateSize = ownOpt(opts, "strAbbreviateSize");
        const showHidden = toNativeBoolean(ownOpt(opts, "showHidden"));
        const sorted = toNativeBoolean(ownOpt(opts, "sorted"));
        const getters = toNativeBoolean(ownOpt(opts, "getters"));
        const indent = "  ";

        function collection(open, close, entries, level) {
            if (entries.length === 0) return open + close;
            const inline = open + " " + arrayJoin(entries, ", ") + " " + close;
            const multiline =
                compact === false || (compact !== true && inline.length > breakLength);
            if (!multiline) return inline;
            const padding = strRepeat(indent, level + 1);
            const suffix = trailingComma ? "," : "";
            return (
                open +
                "\n" +
                padding +
                arrayJoin(entries, ",\n" + padding) +
                suffix +
                "\n" +
                strRepeat(indent, level) +
                close
            );
        }

        function render(current, remaining, level) {
            if (truncated) return "";
            nodeCount++;
            if (nodeCount > INSPECT_MAX_NODES) {
                truncated = true;
                return truncatedMarker();
            }
            const result = renderNode(current, remaining, level);
            charCount += result.length;
            if (charCount > INSPECT_MAX_CHARS) {
                truncated = true;
            }
            return result;
        }

        function renderNode(current, remaining, level) {
            switch (typeof current) {
                case "undefined":
                    return colorize("undefined", 90, 39, useColors);
                case "string": {
                    const remainingChars = INSPECT_MAX_CHARS - charCount;
                    if (remainingChars <= 0) {
                        truncated = true;
                        return "";
                    }
                    let limit = strAbbreviateSize;
                    if (
                        limit === undefined ||
                        typeof limit !== "number" ||
                        !numberIsFinite(limit) ||
                        limit < 0 ||
                        limit > remainingChars
                    ) {
                        limit = remainingChars;
                    }
                    return colorize(
                        quoteString(current, limit, escapeSequences),
                        32,
                        39,
                        useColors,
                    );
                }
                case "boolean":
                    return colorize(toNativeString(current), 33, 39, useColors);
                case "number": {
                    let numText;
                    if (numberIsNaN(current)) numText = "NaN";
                    else if (current === Infinity) numText = "Infinity";
                    else if (current === -Infinity) numText = "-Infinity";
                    else if (objectIs(current, -0)) numText = "-0";
                    else numText = toNativeString(current);
                    return colorize(numText, 33, 39, useColors);
                }
                case "bigint":
                    return colorize(toNativeString(current) + "n", 33, 39, useColors);
                case "symbol":
                    return colorize(toNativeString(current), 32, 39, useColors);
                case "function":
                    return colorize(
                        current.name ? "[Function: " + current.name + "]" : "[Function]",
                        36,
                        39,
                        useColors,
                    );
                case "object":
                    break;
            }

            if (current === null) return colorize("null", 1, 22, useColors);
            if (weakSetHas(active, current)) return colorize("[Circular]", 36, 39, useColors);
            if (
                weakSetHas(seen, current) &&
                nodeCount > INSPECT_SHARED_REF_NODE_THRESHOLD
            ) {
                return colorize("[Ref]", 36, 39, useColors);
            }
            if (remaining < 0) {
                if (isArray(current)) return colorize("[Array]", 36, 39, useColors);
                if (isMapValue(current)) return colorize("[Map]", 36, 39, useColors);
                if (isSetValue(current)) return colorize("[Set]", 36, 39, useColors);
                return colorize("[Object]", 36, 39, useColors);
            }

            weakSetAdd(active, current);
            weakSetAdd(seen, current);
            try {
                if (isDateValue(current)) {
                    const ms = dateValueOf(current);
                    const dateStr = numberIsNaN(ms) ? "Invalid Date" : dateToISOString(current);
                    return colorize(dateStr, 35, 39, useColors);
                }
                if (isRegExpValue(current)) {
                    return colorize(regexpToString(current), 31, 39, useColors);
                }
                if (isErrorValue(current)) {
                    return current.name + ": " + current.message;
                }

                if (isArray(current)) {
                    const entries = [];
                    const length = current.length;
                    const max = mathMin(length, limit);
                    const ownIndices = [];
                    const keys = ownKeys(current);
                    for (let k = 0; k < keys.length; k++) {
                        const key = keys[k];
                        if (typeof key !== "string" || key.length === 0) continue;
                        const parsedIndex = toNativeNumber(key);
                        if (
                            numberIsInteger(parsedIndex) &&
                            parsedIndex >= 0 &&
                            parsedIndex < length &&
                            parsedIndex < 4294967295 &&
                            numberToString(parsedIndex) === key
                        ) {
                            arrayPush(ownIndices, parsedIndex);
                        }
                    }
                    arraySort(ownIndices, (left, right) => left - right);
                    let empty = 0;
                    let cursor = 0;
                    let keyIndex = 0;
                    while (cursor < max) {
                        if (truncated) {
                            arrayPush(entries, truncatedMarker());
                            break;
                        }
                        if (keyIndex >= ownIndices.length || ownIndices[keyIndex] >= max) {
                            empty += max - cursor;
                            cursor = max;
                            break;
                        }
                        const nextIndex = ownIndices[keyIndex++];
                        if (nextIndex > cursor) {
                            empty += nextIndex - cursor;
                            cursor = nextIndex;
                        }
                        if (empty) {
                            arrayPush(
                                entries,
                                colorize(
                                    "<" +
                                        empty +
                                        " empty item" +
                                        (empty === 1 ? "" : "s") +
                                        ">",
                                    90,
                                    39,
                                    useColors,
                                ),
                            );
                            empty = 0;
                        }
                        arrayPush(entries, render(current[cursor], remaining - 1, level + 1));
                        cursor++;
                    }
                    if (empty) {
                        arrayPush(
                            entries,
                            colorize(
                                "<" +
                                    empty +
                                    " empty item" +
                                    (empty === 1 ? "" : "s") +
                                    ">",
                                90,
                                39,
                                useColors,
                            ),
                        );
                    }
                    if (length > limit) {
                        arrayPush(
                            entries,
                            "... " + (length - limit) + " more item(s)",
                        );
                    }
                    return collection("[", "]", entries, level);
                }

                if (isMapValue(current)) {
                    const entries = [];
                    const totalSize = mapSizeGet(current);
                    let count = 0;
                    mapForEach(current, (mapValue, mapKey) => {
                        if (count < limit && !truncated) {
                            arrayPush(
                                entries,
                                render(mapKey, remaining - 1, level + 1) +
                                    " => " +
                                    render(mapValue, remaining - 1, level + 1),
                            );
                        }
                        count++;
                    });
                    if (truncated) {
                        arrayPush(entries, truncatedMarker());
                    } else if (totalSize > limit) {
                        arrayPush(entries, "... " + (totalSize - limit) + " more item(s)");
                    }
                    return "Map(" + totalSize + ") " + collection("{", "}", entries, level);
                }

                if (isSetValue(current)) {
                    const entries = [];
                    const totalSize = setSizeGet(current);
                    let count = 0;
                    setForEach(current, (item) => {
                        if (count < limit && !truncated) {
                            arrayPush(entries, render(item, remaining - 1, level + 1));
                        }
                        count++;
                    });
                    if (truncated) {
                        arrayPush(entries, truncatedMarker());
                    } else if (totalSize > limit) {
                        arrayPush(entries, "... " + (totalSize - limit) + " more item(s)");
                    }
                    return "Set(" + totalSize + ") " + collection("{", "}", entries, level);
                }

                let properties = showHidden ? ownKeys(current) : objectKeys(current);
                if (sorted) {
                    properties = arraySort(arraySlice(properties), (left, right) =>
                        strLocaleCompare(toNativeString(left), toNativeString(right)),
                    );
                }

                const entries = [];
                const propLimit = mathMin(properties.length, limit);
                for (let i = 0; i < propLimit; i++) {
                    if (truncated) {
                        arrayPush(entries, truncatedMarker());
                        break;
                    }
                    const property = properties[i];
                    const descriptor = getOwnPropertyDescriptor(current, property);
                    let propertyValue;
                    if (!descriptor) {
                        propertyValue = colorize("undefined", 90, 39, useColors);
                    } else if (descriptor.get || descriptor.set) {
                        if (getters && descriptor.get) {
                            try {
                                propertyValue = render(
                                    fnCall(descriptor.get, current),
                                    remaining - 1,
                                    level + 1,
                                );
                            } catch {
                                propertyValue = colorize("[Getter: threw]", 36, 39, useColors);
                            }
                        } else {
                            const getterText =
                                descriptor.get && descriptor.set
                                    ? "[Getter/Setter]"
                                    : descriptor.get
                                      ? "[Getter]"
                                      : "[Setter]";
                            propertyValue = colorize(getterText, 36, 39, useColors);
                        }
                    } else {
                        propertyValue = render(descriptor.value, remaining - 1, level + 1);
                    }
                    arrayPush(entries, formatKey(property) + ": " + propertyValue);
                }
                if (!truncated && properties.length > limit) {
                    arrayPush(
                        entries,
                        "... " + (properties.length - limit) + " more item(s)",
                    );
                }
                const ctorName = getSafeConstructorName(current);
                const prefix = ctorName && ctorName !== "Object" ? ctorName + " " : "";
                return prefix + collection("{", "}", entries, level);
            } finally {
                weakSetDelete(active, current);
            }
        }

        let out = render(value, depth, 0);
        if (out.length > INSPECT_MAX_CHARS) {
            out =
                strSlice(out, 0, INSPECT_MAX_CHARS - INSPECT_TRUNCATED_MARKER.length) +
                INSPECT_TRUNCATED_MARKER;
        }
        return out;
    }

    // -------------------------------------------------------------------------
    // printf / sprintf / print / echo / echof / errorf
    // -------------------------------------------------------------------------

    const STATE_PASSTHROUGH = 0;
    const STATE_PERCENT = 1;
    const STATE_POSITIONAL = 2;
    const STATE_PRECISION = 3;
    const STATE_WIDTH = 4;

    const WORP_WIDTH = 0;
    const WORP_PRECISION = 1;

    // group 1: sign
    const F_MANTISSA = 2;
    const F_FRACTIONAL = 3;
    const F_ESIGN = 4;
    const F_EXPONENT = 5;

    const UNICODE_REPLACEMENT_CHARACTER = "\ufffd";
    const DEFAULT_PRECISION = 6;
    const FLOAT_REGEXP = /(-?)(\d)\.?(\d*)e([+-])(\d+)/;

    function createFlags() {
        return {
            plus: undefined,
            dash: undefined,
            sharp: undefined,
            space: undefined,
            zero: undefined,
            lessthan: undefined,
            width: -1,
            precision: -1,
        };
    }

    function splitOnce(str, sep) {
        const idx = strIndexOf(str, sep);
        if (idx === -1) return [str, ""];
        return [strSlice(str, 0, idx), strSlice(str, idx + sep.length)];
    }

    function removeFirstDot(str) {
        const idx = strIndexOf(str, ".");
        if (idx === -1) return str;
        return strSlice(str, 0, idx) + strSlice(str, idx + 1);
    }

    function trimTrailingDotZeros(str) {
        let end = str.length;
        while (end > 0 && charCodeAt(str, end - 1) === 48) {
            end--;
        }
        if (end > 0 && charCodeAt(str, end - 1) === 46) {
            end--;
        }
        return end === str.length ? str : strSlice(str, 0, end);
    }

    function trimExpTrailingDotZeros(str, upcase) {
        const eIdx = strIndexOf(str, "e");
        if (eIdx === -1) return str;
        const head = trimTrailingDotZeros(strSlice(str, 0, eIdx));
        return head + (upcase ? "E" : "e") + strSlice(str, eIdx + 1);
    }

    function Printf(format, args) {
        this.format = format;
        this.args = args;
        this.haveSeen = [];
        this.haveSeen.length = args.length;
        for (let k = 0; k < args.length; k++) {
            this.haveSeen[k] = false;
        }
        this.i = 0;
        this.state = STATE_PASSTHROUGH;
        this.verb = "";
        this.buf = "";
        this.argNum = 0;
        this.flags = createFlags();
        this.tmpError = undefined;
    }

    Printf.prototype.doPrintf = function doPrintf() {
        for (; this.i < this.format.length; ++this.i) {
            const c = this.format[this.i];
            switch (this.state) {
                case STATE_PASSTHROUGH:
                    if (c === "%") {
                        this.state = STATE_PERCENT;
                    } else {
                        this.buf += c;
                    }
                    break;
                case STATE_PERCENT:
                    if (c === "%") {
                        this.buf += c;
                        this.state = STATE_PASSTHROUGH;
                    } else {
                        this.handleFormat();
                    }
                    break;
                default:
                    throw new NativeError("State " + this.state + " should be unreachable");
            }
        }

        let extras = false;
        let err = "%!(EXTRA";
        for (let i = 0; i !== this.haveSeen.length; ++i) {
            if (!this.haveSeen[i]) {
                extras = true;
                err += " '" + inspect(this.args[i]) + "'";
            }
        }
        err += ")";
        if (extras) {
            this.buf += err;
        }
        return this.buf;
    };

    Printf.prototype.handleFormat = function handleFormat() {
        this.flags = createFlags();
        const flags = this.flags;
        for (; this.i < this.format.length; ++this.i) {
            const c = this.format[this.i];
            switch (this.state) {
                case STATE_PERCENT:
                    switch (c) {
                        case "[":
                            this.handlePositional();
                            this.state = STATE_POSITIONAL;
                            break;
                        case "+":
                            flags.plus = true;
                            break;
                        case "<":
                            flags.lessthan = true;
                            break;
                        case "-":
                            flags.dash = true;
                            flags.zero = false;
                            break;
                        case "#":
                            flags.sharp = true;
                            break;
                        case " ":
                            flags.space = true;
                            break;
                        case "0":
                            flags.zero = !flags.dash;
                            break;
                        default:
                            if (("1" <= c && c <= "9") || c === "." || c === "*") {
                                if (c === ".") {
                                    this.flags.precision = 0;
                                    this.state = STATE_PRECISION;
                                    this.i++;
                                } else {
                                    this.state = STATE_WIDTH;
                                }
                                this.handleWidthAndPrecision(flags);
                            } else {
                                this.handleVerb();
                                return;
                            }
                    }
                    break;
                case STATE_POSITIONAL:
                    if (c === "*") {
                        const worp = this.flags.precision === -1 ? WORP_WIDTH : WORP_PRECISION;
                        this.handleWidthOrPrecisionRef(worp);
                        this.state = STATE_PERCENT;
                        break;
                    } else {
                        this.handleVerb();
                        return;
                    }
                default:
                    throw new NativeError("State " + this.state + " should be unreachable");
            }
        }
    };

    Printf.prototype.handleWidthOrPrecisionRef = function handleWidthOrPrecisionRef(wOrP) {
        if (this.argNum >= this.args.length) {
            return;
        }
        const arg = this.args[this.argNum];
        this.haveSeen[this.argNum] = true;
        const tmp = wOrP === WORP_WIDTH ? "WIDTH" : "PREC";
        if (typeof arg === "number" && numberIsFinite(arg) && numberIsInteger(arg)) {
            if (wOrP === WORP_WIDTH) {
                if (arg < 0) {
                    this.flags.dash = true;
                    this.flags.zero = false;
                    this.flags.width = -arg;
                } else {
                    this.flags.width = arg;
                }
                if (this.flags.width > MAX_FORMAT_WIDTH) {
                    this.tmpError = "%!(BAD WIDTH '" + toNativeString(arg) + "')";
                }
            } else if (arg < 0) {
                this.tmpError = "%!(BAD PREC '" + toNativeString(arg) + "')";
            } else {
                this.flags.precision = arg;
                if (arg > MAX_FORMAT_WIDTH) {
                    this.tmpError = "%!(BAD PREC '" + toNativeString(arg) + "')";
                }
            }
        } else {
            this.tmpError = "%!(BAD " + tmp + " '" + toNativeString(arg) + "')";
        }
        this.argNum++;
    };

    Printf.prototype.handleWidthAndPrecision = function handleWidthAndPrecision(flags) {
        const fmt = this.format;
        for (; this.i !== fmt.length; ++this.i) {
            const c = fmt[this.i];
            switch (this.state) {
                case STATE_WIDTH:
                    switch (c) {
                        case ".":
                            this.flags.precision = 0;
                            this.state = STATE_PRECISION;
                            break;
                        case "*":
                            this.handleWidthOrPrecisionRef(WORP_WIDTH);
                            break;
                        default: {
                            const val = numberParseInt(c, 10);
                            if (numberIsNaN(val)) {
                                this.i--;
                                this.state = STATE_PERCENT;
                                return;
                            }
                            const current = flags.width === -1 ? 0 : flags.width;
                            const next =
                                current > MAX_FORMAT_WIDTH ? current : current * 10 + val;
                            if (next > MAX_FORMAT_WIDTH) {
                                flags.width = MAX_FORMAT_WIDTH + 1;
                                if (!this.tmpError) this.tmpError = "%!(BAD WIDTH)";
                            } else {
                                flags.width = next;
                            }
                        }
                    }
                    break;
                case STATE_PRECISION: {
                    if (c === "*") {
                        this.handleWidthOrPrecisionRef(WORP_PRECISION);
                        break;
                    }
                    const val = numberParseInt(c, 10);
                    if (numberIsNaN(val)) {
                        this.i--;
                        this.state = STATE_PERCENT;
                        return;
                    }
                    const next =
                        flags.precision > MAX_FORMAT_WIDTH
                            ? flags.precision
                            : flags.precision * 10 + val;
                    if (next > MAX_FORMAT_WIDTH) {
                        flags.precision = MAX_FORMAT_WIDTH + 1;
                        if (!this.tmpError) this.tmpError = "%!(BAD PREC)";
                    } else {
                        flags.precision = next;
                    }
                    break;
                }
                default:
                    throw new NativeError("State " + this.state + " should be unreachable");
            }
        }
    };

    Printf.prototype.handlePositional = function handlePositional() {
        if (this.format[this.i] !== "[") {
            throw new NativeError("Should be unreachable");
        }
        let positional = 0;
        const format = this.format;
        this.i++;
        let err = false;
        for (; this.i !== format.length; ++this.i) {
            if (format[this.i] === "]") {
                break;
            }
            positional *= 10;
            const val = numberParseInt(format[this.i], 10);
            if (numberIsNaN(val)) {
                this.tmpError = "%!(BAD INDEX)";
                err = true;
            }
            positional += val;
        }
        if (positional < 1 || positional - 1 >= this.args.length) {
            this.tmpError = "%!(BAD INDEX)";
            err = true;
        }
        this.argNum = err ? this.argNum : positional - 1;
    };

    Printf.prototype.handleLessThan = function handleLessThan() {
        const arg = this.args[this.argNum];
        if (!isArray(arg)) {
            throw new NativeError("Cannot handle less than '<' flag: 'arg' is not an array");
        }
        let str = "[ ";
        for (let i = 0; i !== arg.length; ++i) {
            if (i !== 0) str += ", ";
            str += this.formatVerb(arg[i]);
        }
        return str + " ]";
    };

    Printf.prototype.handleVerb = function handleVerb() {
        const verb = this.format[this.i];
        this.verb = verb || this.verb;
        if (this.tmpError) {
            this.buf += this.tmpError;
            this.tmpError = undefined;
            if (this.argNum < this.haveSeen.length) {
                this.haveSeen[this.argNum] = true;
            }
        } else if (this.args.length <= this.argNum) {
            this.buf += "%!(MISSING '" + verb + "')";
        } else {
            const arg = this.args[this.argNum];
            this.haveSeen[this.argNum] = true;
            if (this.flags.lessthan) {
                this.buf += this.handleLessThan();
            } else {
                this.buf += this.formatVerb(arg);
            }
        }
        this.argNum++;
        this.state = STATE_PASSTHROUGH;
    };

    Printf.prototype.formatVerb = function formatVerb(arg) {
        switch (this.verb) {
            case "t":
                return this.pad(toNativeString(toNativeBoolean(arg)));
            case "b":
                return this.fmtNumber(arg, 2);
            case "c":
                return this.fmtNumberCodePoint(arg);
            case "d":
                return this.fmtNumber(arg, 10);
            case "o":
                return this.fmtNumber(arg, 8);
            case "x":
                return this.fmtHex(arg, false);
            case "X":
                return this.fmtHex(arg, true);
            case "e":
                return this.fmtFloatE(arg, false);
            case "E":
                return this.fmtFloatE(arg, true);
            case "f":
            case "F":
                return this.fmtFloatF(arg);
            case "g":
                return this.fmtFloatG(arg, false);
            case "G":
                return this.fmtFloatG(arg, true);
            case "s":
                return this.fmtString(arg);
            case "T":
                return this.fmtString(typeof arg);
            case "v":
                return this.fmtV(arg);
            case "j":
                return this.fmtJ(arg);
            case "i":
                return this.fmtI(arg, false);
            case "I":
                return this.fmtI(arg, true);
            default:
                return "%!(BAD VERB '" + this.verb + "')";
        }
    };

    Printf.prototype.pad = function pad(s) {
        const padding = this.flags.zero ? "0" : " ";
        if (this.flags.width <= 0) return s;
        if (this.flags.dash) {
            return strPadEnd(s, this.flags.width, padding);
        }
        return strPadStart(s, this.flags.width, padding);
    };

    Printf.prototype.padNum = function padNum(nStr, neg) {
        let sign;
        if (neg) {
            sign = "-";
        } else if (this.flags.plus || this.flags.space) {
            sign = this.flags.plus ? "+" : " ";
        } else {
            sign = "";
        }
        const zero = this.flags.zero;
        if (!zero) {
            nStr = sign + nStr;
        }
        const pad = zero ? "0" : " ";
        const len = zero ? this.flags.width - sign.length : this.flags.width;

        if (len > 0) {
            if (this.flags.dash) {
                nStr = strPadEnd(nStr, len, pad);
            } else {
                nStr = strPadStart(nStr, len, pad);
            }
        }
        if (zero) {
            nStr = sign + nStr;
        }
        return nStr;
    };

    Printf.prototype.fmtNumber = function fmtNumber(n, radix, upcase) {
        let num = numberToString(mathAbs(n), radix);
        const prec = this.flags.precision;
        if (prec !== -1) {
            this.flags.zero = false;
            num = n === 0 && prec === 0 ? "" : strPadStart(num, prec, "0");
        }
        let prefix = "";
        if (this.flags.sharp) {
            switch (radix) {
                case 2:
                    prefix += "0b";
                    break;
                case 8:
                    prefix += strStartsWith(num, "0") ? "" : "0";
                    break;
                case 16:
                    prefix += "0x";
                    break;
                default:
                    throw new NativeError(
                        "Cannot handle the radix " + radix + ": only 2, 8, 16 are supported",
                    );
            }
        }
        num = num.length === 0 ? num : prefix + num;
        if (upcase) {
            num = strToUpperCase(num);
        }
        return this.padNum(num, n < 0);
    };

    Printf.prototype.fmtNumberCodePoint = function fmtNumberCodePoint(n) {
        let s = "";
        try {
            s = fromCodePoint(n);
        } catch {
            s = UNICODE_REPLACEMENT_CHARACTER;
        }
        return this.pad(s);
    };

    Printf.prototype.fmtFloatSpecial = function fmtFloatSpecial(n) {
        if (numberIsNaN(n)) {
            this.flags.zero = false;
            return this.padNum("NaN", false);
        }
        if (n === Infinity) {
            this.flags.zero = false;
            this.flags.plus = true;
            return this.padNum("Inf", false);
        }
        if (n === -Infinity) {
            this.flags.zero = false;
            return this.padNum("Inf", true);
        }
        return "";
    };

    Printf.prototype.roundFractionToPrecision = function roundFractionToPrecision(
        fractional,
        precision,
    ) {
        if (precision < 0) precision = 0;
        let round = false;
        if (fractional.length > precision) {
            fractional = "1" + fractional;
            let tmp = numberParseInt(strSlice(fractional, 0, precision + 2), 10) / 10;
            tmp = mathRound(tmp);
            fractional = toNativeString(mathFloor(tmp));
            round = fractional[0] === "2";
            fractional = strSlice(fractional, 1);
        } else {
            fractional = strPadEnd(fractional, precision, "0");
        }
        return [fractional, round];
    };

    Printf.prototype.fmtFloatE = function fmtFloatE(n, upcase) {
        const special = this.fmtFloatSpecial(n);
        if (special !== "") return special;

        const m = regexpExec(FLOAT_REGEXP, numberToExponential(n));
        if (!m) {
            throw new NativeError("Should be unreachable");
        }
        const precision =
            this.flags.precision !== -1 ? this.flags.precision : DEFAULT_PRECISION;
        const rounded = this.roundFractionToPrecision(m[F_FRACTIONAL] || "", precision);
        const fractional = rounded[0];
        const rounding = rounded[1];

        let e = m[F_EXPONENT];
        let esign = m[F_ESIGN];
        let mantissa = numberParseInt(m[F_MANTISSA], 10);
        if (rounding) {
            mantissa += 1;
            if (10 <= mantissa) {
                mantissa = 1;
                const r = numberParseInt(esign + e, 10) + 1;
                e = toNativeString(mathAbs(r));
                esign = r < 0 ? "-" : "+";
            }
        }
        e = e.length === 1 ? "0" + e : e;
        const val = mantissa + "." + fractional + (upcase ? "E" : "e") + esign + e;
        return this.padNum(val, n < 0);
    };

    Printf.prototype.fmtFloatF = function fmtFloatF(n) {
        const special = this.fmtFloatSpecial(n);
        if (special !== "") return special;

        function expandNumber(value) {
            if (numberIsSafeInteger(value)) {
                return numberToString(value) + ".";
            }
            const t = splitOnce(numberToExponential(value), "e");
            let m = removeFirstDot(t[0]);
            const e = numberParseInt(t[1], 10);
            if (e < 0) {
                let nStr = "0.";
                for (let i = 0; i !== mathAbs(e) - 1; ++i) {
                    nStr += "0";
                }
                return nStr + m;
            }
            const splIdx = e + 1;
            while (m.length < splIdx) {
                m += "0";
            }
            return strSlice(m, 0, splIdx) + "." + strSlice(m, splIdx);
        }

        const val = expandNumber(mathAbs(n));
        const parts = splitOnce(val, ".");
        let dig = parts[0];
        let fractional = parts[1];

        const precision =
            this.flags.precision !== -1 ? this.flags.precision : DEFAULT_PRECISION;
        const rounded = this.roundFractionToPrecision(fractional, precision);
        fractional = rounded[0];
        if (rounded[1]) {
            dig = toNativeString(numberParseInt(dig, 10) + 1);
        }
        return this.padNum(dig + "." + fractional, n < 0);
    };

    Printf.prototype.fmtFloatG = function fmtFloatG(n, upcase) {
        const special = this.fmtFloatSpecial(n);
        if (special !== "") return special;

        let P = this.flags.precision !== -1 ? this.flags.precision : DEFAULT_PRECISION;
        P = P === 0 ? 1 : P;

        const m = regexpExec(FLOAT_REGEXP, numberToExponential(n));
        if (!m) {
            throw new NativeError("Should be unreachable");
        }

        const X = numberParseInt(m[F_EXPONENT], 10) * (m[F_ESIGN] === "-" ? -1 : 1);
        let nStr = "";
        if (P > X && X >= -4) {
            this.flags.precision = P - (X + 1);
            nStr = this.fmtFloatF(n);
            if (!this.flags.sharp) {
                nStr = trimTrailingDotZeros(nStr);
            }
        } else {
            this.flags.precision = P - 1;
            nStr = this.fmtFloatE(n, false);
            if (!this.flags.sharp) {
                nStr = trimExpTrailingDotZeros(nStr, upcase);
            } else if (upcase) {
                const eIdx = strIndexOf(nStr, "e");
                if (eIdx !== -1) {
                    nStr = strSlice(nStr, 0, eIdx) + "E" + strSlice(nStr, eIdx + 1);
                }
            }
        }
        return nStr;
    };

    Printf.prototype.fmtString = function fmtString(s) {
        let str = typeof s === "string" ? s : toNativeString(s);
        if (this.flags.precision !== -1) {
            str = strSlice(str, 0, this.flags.precision);
        }
        const sac = stripAnsiCode(str);
        if (sac.length !== str.length) {
            this.flags.width += str.length - sac.length;
        }
        return this.pad(str);
    };

    Printf.prototype.fmtHex = function fmtHex(val, upper) {
        switch (typeof val) {
            case "number":
                return this.fmtNumber(val, 16, upper);
            case "string": {
                const sharp = this.flags.sharp && val.length !== 0;
                let hex = sharp ? "0x" : "";
                const prec = this.flags.precision;
                const end = prec !== -1 ? mathMin(prec, val.length) : val.length;
                for (let i = 0; i !== end; ++i) {
                    if (i !== 0 && this.flags.space) {
                        hex += sharp ? " 0x" : " ";
                    }
                    const c = numberToString(charCodeAt(val, i) & 0xff, 16);
                    hex += c.length === 1 ? "0" + c : c;
                }
                if (upper) {
                    hex = strToUpperCase(hex);
                }
                return this.pad(hex);
            }
            default:
                throw new NativeError(
                    "Cannot format hex, only number and string are supported for hex formatting: " +
                        typeof val +
                        " is given",
                );
        }
    };

    Printf.prototype.fmtV = function fmtV(val) {
        if (this.flags.sharp) {
            const options = create(null);
            if (this.flags.precision !== -1) {
                options.depth = this.flags.precision;
            }
            return this.pad(inspect(val, options));
        }
        const p = this.flags.precision;
        const text = toNativeString(val);
        return p === -1 ? text : strSlice(text, 0, p);
    };

    Printf.prototype.fmtJ = function fmtJ(val) {
        return jsonStringify(val);
    };

    Printf.prototype.fmtI = function fmtI(val, compact) {
        const options = create(null);
        options.colors = !noColorFlag;
        options.compact = compact;
        options.depth = INSPECT_PRINTF_DEPTH;
        options.iterableLimit = Infinity;
        return inspect(val, options);
    };

    function sprintf(format) {
        if (typeof format !== "string") {
            throw new NativeTypeError("format must be a string");
        }
        const args = arraySlice(arguments, 1);
        const formatter = new Printf(format, args);
        return formatter.doPrintf();
    }

    function printf(format) {
        if (typeof format !== "string") {
            throw new NativeTypeError("format must be a string");
        }
        const args = arraySlice(arguments, 1);
        const formatter = new Printf(format, args);
        writeStdout(formatter.doPrintf());
    }

    function echof(format) {
        if (typeof format !== "string") {
            throw new NativeTypeError("format must be a string");
        }
        const args = arraySlice(arguments, 1);
        const formatter = new Printf(format, args);
        writeStdout(formatter.doPrintf() + "\n");
    }

    function print() {
        if (arguments.length === 0) return;
        let out = "";
        for (let i = 0; i < arguments.length; i++) {
            out += toNativeString(arguments[i]);
        }
        writeStdout(out);
    }

    function echo() {
        if (arguments.length === 0) {
            writeStdout("\n");
            return;
        }
        let out = "";
        for (let i = 0; i < arguments.length; i++) {
            if (i !== 0) out += " ";
            out += toNativeString(arguments[i]);
        }
        writeStdout(out + "\n");
    }

    function errorf(format) {
        if (typeof format !== "string") {
            throw new NativeTypeError("format must be a string");
        }
        const args = arraySlice(arguments, 1);
        const formatter = new Printf(format, args);
        return new NativeError(formatter.doPrintf());
    }

    // -------------------------------------------------------------------------
    // bytes
    // -------------------------------------------------------------------------

    const LOCALE_SUPPORTS_FRACTION_DIGITS =
        numberToLocaleString(1, "en-US", { minimumFractionDigits: 2 }) === "1.00";

    function formatFixedFraction(num, options) {
        const min =
            options.minimumFractionDigits === undefined ? 0 : options.minimumFractionDigits;
        const max =
            options.maximumFractionDigits === undefined
                ? min > 3
                    ? min
                    : 3
                : options.maximumFractionDigits;
        if (
            !numberIsInteger(min) ||
            !numberIsInteger(max) ||
            min < 0 ||
            min > 20 ||
            max < 0 ||
            max > 20 ||
            min > max
        ) {
            throw new NativeRangeError("Invalid fraction digits option");
        }
        let str = numberToFixed(num, max);
        if (max > min) {
            const dot = strIndexOf(str, ".");
            if (dot !== -1) {
                let end = str.length;
                const keepEnd = dot + 1 + min;
                while (end > keepEnd && str[end - 1] === "0") {
                    end--;
                }
                if (end === dot + 1) {
                    end = dot;
                }
                if (end < str.length) {
                    str = strSlice(str, 0, end);
                }
            }
        }
        return str;
    }

    function getBytesLocaleOptions(min, max) {
        if (max === undefined && min === undefined) return undefined;
        const out = create(null);
        if (max !== undefined) out.maximumFractionDigits = max;
        if (min !== undefined) out.minimumFractionDigits = min;
        return out;
    }

    function formatBytesLocale(num, locale, options) {
        if (typeof locale === "string" || isArray(locale)) {
            if (options === undefined || LOCALE_SUPPORTS_FRACTION_DIGITS) {
                return numberToLocaleString(num, locale, options);
            }
            return formatFixedFraction(num, options);
        }
        if (locale === true) {
            if (options === undefined || LOCALE_SUPPORTS_FRACTION_DIGITS) {
                return numberToLocaleString(num, undefined, options);
            }
            return formatFixedFraction(num, options);
        }
        if (options !== undefined) {
            return formatFixedFraction(num, options);
        }
        return numberToString(num);
    }

    function formatBytes(num, options) {
        if (!numberIsFinite(num)) {
            throw new NativeTypeError("Expected a finite number, got " + typeof num + ": " + num);
        }
        const opts = assertOptionsObject(options);
        const bits = toNativeBoolean(ownOpt(opts, "bits"));
        const signed = toNativeBoolean(ownOpt(opts, "signed"));
        const binary = toNativeBoolean(ownOpt(opts, "binary"));
        const locale = ownOpt(opts, "locale");
        const minFrac = ownOpt(opts, "minimumFractionDigits");
        const maxFrac = ownOpt(opts, "maximumFractionDigits");

        const units = (bits ? "b" : "B") + "kMGTPEZY";
        if (signed && num === 0) return " 0 " + units[0];

        const prefix = num < 0 ? "-" : signed ? "+" : "";
        let value = mathAbs(num);
        const localeOptions = getBytesLocaleOptions(minFrac, maxFrac);

        if (value < 1) {
            return prefix + formatBytesLocale(value, locale, localeOptions) + " " + units[0];
        }

        const exponent = mathMin(
            mathFloor(binary ? mathLog(value) / mathLog(1024) : mathLog10(value) / 3),
            units.length - 1,
        );
        value /= mathPow(binary ? 1024 : 1000, exponent);
        if (!localeOptions) {
            value = toNativeNumber(numberToPrecision(value, 3));
        }

        let unit = units[exponent];
        if (exponent > 0) {
            unit += binary ? "i" : "";
            unit += bits ? "bit" : "B";
        }

        return prefix + formatBytesLocale(value, locale, localeOptions) + " " + unit;
    }

    // -------------------------------------------------------------------------
    // duration
    // -------------------------------------------------------------------------

    const DURATION_NARROW_UNITS = create(null);
    DURATION_NARROW_UNITS.days = "d";
    DURATION_NARROW_UNITS.hours = "h";
    DURATION_NARROW_UNITS.minutes = "m";
    DURATION_NARROW_UNITS.seconds = "s";
    DURATION_NARROW_UNITS.milliseconds = "ms";
    DURATION_NARROW_UNITS.microseconds = "µs";
    DURATION_NARROW_UNITS.nanoseconds = "ns";
    freeze(DURATION_NARROW_UNITS);

    const DURATION_FULL_UNITS = create(null);
    DURATION_FULL_UNITS.days = "day";
    DURATION_FULL_UNITS.hours = "hour";
    DURATION_FULL_UNITS.minutes = "minute";
    DURATION_FULL_UNITS.seconds = "second";
    DURATION_FULL_UNITS.milliseconds = "millisecond";
    DURATION_FULL_UNITS.microseconds = "microsecond";
    DURATION_FULL_UNITS.nanoseconds = "nanosecond";
    freeze(DURATION_FULL_UNITS);

    function durationToParts(milliseconds) {
        const value = mathAbs(milliseconds);
        const whole = mathTrunc(value);
        const frac = value - whole;
        let microseconds = 0;
        let nanoseconds = 0;
        if (frac > 0) {
            const fraction = strSlice(numberToFixed(frac, 7), -7, -1);
            microseconds = toNativeNumber(strSlice(fraction, 0, 3));
            nanoseconds = toNativeNumber(strSlice(fraction, 3, 6));
        }
        return [
            { unit: "days", value: mathTrunc(value / 86400000) },
            { unit: "hours", value: mathTrunc(value / 3600000) % 24 },
            { unit: "minutes", value: mathTrunc(value / 60000) % 60 },
            { unit: "seconds", value: mathTrunc(value / 1000) % 60 },
            { unit: "milliseconds", value: whole % 1000 },
            { unit: "microseconds", value: microseconds },
            { unit: "nanoseconds", value: nanoseconds },
        ];
    }

    function formatDuration(milliseconds, options) {
        if (typeof milliseconds !== "number") {
            throw new NativeTypeError("milliseconds must be a number");
        }
        if (!numberIsFinite(milliseconds)) {
            throw new NativeRangeError("milliseconds must be a finite number");
        }
        const opts = assertOptionsObject(options);
        const rawStyle = ownOpt(opts, "style");
        const style = rawStyle === undefined ? "narrow" : rawStyle;
        const rawIgnoreZero = ownOpt(opts, "ignoreZero");
        const ignoreZero = rawIgnoreZero === undefined ? false : rawIgnoreZero;
        const parts = durationToParts(milliseconds);

        switch (style) {
            case "narrow": {
                const items = [];
                for (let i = 0; i < parts.length; i++) {
                    const part = parts[i];
                    if (!ignoreZero || part.value) {
                        arrayPush(items, part.value + DURATION_NARROW_UNITS[part.unit]);
                    }
                }
                return arrayJoin(items, " ");
            }
            case "full": {
                const items = [];
                for (let i = 0; i < parts.length; i++) {
                    const part = parts[i];
                    if (!ignoreZero || part.value) {
                        arrayPush(
                            items,
                            part.value +
                                " " +
                                DURATION_FULL_UNITS[part.unit] +
                                (part.value === 1 ? "" : "s"),
                        );
                    }
                }
                return arrayJoin(items, ", ");
            }
            case "digital": {
                const result = [];
                for (let i = 0; i < parts.length; i++) {
                    const part = parts[i];
                    const width =
                        part.unit === "milliseconds" ||
                        part.unit === "microseconds" ||
                        part.unit === "nanoseconds"
                            ? 3
                            : 2;
                    arrayPush(result, strPadStart(toNativeString(part.value), width, "0"));
                }
                if (ignoreZero) {
                    while (result.length > 0 && !toNativeNumber(result[result.length - 1])) {
                        arrayPop(result);
                    }
                }
                return arrayJoin(result, ":");
            }
            default:
                throw new NativeTypeError('style must be "narrow", "full", or "digital"!');
        }
    }

    // -------------------------------------------------------------------------
    // Frozen module objects
    // -------------------------------------------------------------------------

    const fnEcho = freeze(echo);
    const fnEchof = freeze(echof);
    const fnErrorf = freeze(errorf);
    const fnInspect = freeze(inspect);
    const fnPrint = freeze(print);
    const fnPrintf = freeze(printf);
    const fnSetNoColor = freeze(setNoColor);
    const fnSprintf = freeze(sprintf);
    const fnStripAnsiCode = freeze(stripAnsiCode);
    const fnFormatBytes = freeze(formatBytes);
    const fnFormatDuration = freeze(formatDuration);

    const fmtMod = create(null);
    fmtMod.echo = fnEcho;
    fmtMod.echof = fnEchof;
    fmtMod.errorf = fnErrorf;
    fmtMod.inspect = fnInspect;
    fmtMod.print = fnPrint;
    fmtMod.printf = fnPrintf;
    fmtMod.setNoColor = fnSetNoColor;
    fmtMod.sprintf = fnSprintf;
    fmtMod.stripAnsiCode = fnStripAnsiCode;

    const printfMod = create(null);
    printfMod.echo = fnEcho;
    printfMod.echof = fnEchof;
    printfMod.errorf = fnErrorf;
    printfMod.print = fnPrint;
    printfMod.printf = fnPrintf;
    printfMod.setNoColor = fnSetNoColor;
    printfMod.sprintf = fnSprintf;

    const inspectMod = create(null);
    inspectMod.inspect = fnInspect;

    const stripAnsiCodeMod = create(null);
    stripAnsiCodeMod.stripAnsiCode = fnStripAnsiCode;

    const bytesMod = create(null);
    bytesMod.format = fnFormatBytes;

    const durationMod = create(null);
    durationMod.format = fnFormatDuration;

    const bundle = create(null);
    bundle["vael:fmt"] = freeze(fmtMod);
    bundle["vael:fmt/printf"] = freeze(printfMod);
    bundle["vael:fmt/inspect"] = freeze(inspectMod);
    bundle["vael:fmt/strip-ansi-code"] = freeze(stripAnsiCodeMod);
    bundle["vael:fmt/bytes"] = freeze(bytesMod);
    bundle["vael:fmt/duration"] = freeze(durationMod);

    return freeze(bundle);
}
