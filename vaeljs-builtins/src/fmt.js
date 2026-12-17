function installVaelFmt(host) {
    "use strict";

    const hostIntrinsics =
        host !== null &&
        host !== undefined &&
        typeof host === "object" &&
        host.intrinsics !== null &&
        typeof host.intrinsics === "object"
            ? host.intrinsics
            : null;
    function bindCall(fn) {
        return Function.prototype.call.bind(fn);
    }
    const hostHasOwn =
        hostIntrinsics !== null &&
        typeof hostIntrinsics.hasOwn === "function"
            ? hostIntrinsics.hasOwn
            : null;
    // An own entry captured as `undefined` (for example a getter absent on the
    // engine) must stay undefined instead of lazily re-reading a mutable
    // prototype at install time. Fallbacks are thunks for the same reason.
    function pick(name, fallback) {
        if (hostIntrinsics !== null) {
            const present =
                hostHasOwn !== null
                    ? hostHasOwn(hostIntrinsics, name)
                    : Object.prototype.hasOwnProperty.call(hostIntrinsics, name);
            if (present) return hostIntrinsics[name];
        }
        return fallback();
    }
    const NativeError = pick("NativeError", () => Error);
    const NativeRangeError = pick("NativeRangeError", () => RangeError);
    const NativeTypeError = pick("NativeTypeError", () => TypeError);
    const create = pick("create", () => Object.create);
    const freeze = pick("freeze", () => Object.freeze);
    const defineProperty = pick("defineProperty", () => Object.defineProperty);
    const objectKeys = pick("objectKeys", () => Object.keys);
    const getPrototypeOf = pick("getPrototypeOf", () => Object.getPrototypeOf);
    const getOwnPropertyDescriptor = pick(
        "getOwnPropertyDescriptor",
        () => Object.getOwnPropertyDescriptor,
    );
    const hasOwn = pick("hasOwn", () => bindCall(Object.prototype.hasOwnProperty));
    const fnCall = pick("fnCall", () => bindCall(Function.prototype.call));
    const objectIs = pick("objectIs", () => Object.is);
    const ownKeys = pick("ownKeys", () => Reflect.ownKeys);
    const isArray = pick("isArray", () => Array.isArray);
    const arrayJoin = pick("arrayJoin", () => bindCall(Array.prototype.join));
    const arraySlice = pick("arraySlice", () => bindCall(Array.prototype.slice));
    const arraySort = pick("arraySort", () => bindCall(Array.prototype.sort));
    // Null-prototype integer-indexed lists avoid Array.prototype numeric
    // setters while keeping captured generic Array.prototype.join working.
    function newList() {
        const list = create(null);
        list.length = 0;
        return list;
    }
    function listPush(list, value) {
        const index = list.length;
        list[index] = value;
        list.length = index + 1;
    }
    function listPop(list) {
        const length = list.length;
        if (length === 0) return undefined;
        const index = length - 1;
        const value = list[index];
        delete list[index];
        list.length = index;
        return value;
    }
    const toNativeBoolean = pick("toNativeBoolean", () => Boolean);
    const toNativeNumber = pick("toNativeNumber", () => Number);
    const toNativeString = pick("toNativeString", () => String);
    const numberIsNaN = pick("numberIsNaN", () => Number.isNaN);
    const numberIsFinite = pick("numberIsFinite", () => Number.isFinite);
    const numberIsInteger = pick("numberIsInteger", () => Number.isInteger);
    const numberIsSafeInteger = pick("numberIsSafeInteger", () => Number.isSafeInteger);
    const numberParseInt = pick("numberParseInt", () => Number.parseInt);
    const numberToString = pick("numberToString", () => bindCall(Number.prototype.toString));
    const numberToExponential = pick(
        "numberToExponential",
        () => bindCall(Number.prototype.toExponential),
    );
    const numberToPrecision = pick(
        "numberToPrecision",
        () => bindCall(Number.prototype.toPrecision),
    );
    const numberToFixed = pick("numberToFixed", () => bindCall(Number.prototype.toFixed));
    const numberToLocaleString = pick(
        "numberToLocaleString",
        () => bindCall(Number.prototype.toLocaleString),
    );
    const numberValueOf = pick("numberValueOf", () => bindCall(Number.prototype.valueOf));
    const stringValueOf = pick("stringValueOf", () => bindCall(String.prototype.valueOf));
    const booleanValueOf = pick("booleanValueOf", () => bindCall(Boolean.prototype.valueOf));
    const NativeBigInt = pick(
        "NativeBigInt",
        () => (typeof BigInt === "function" ? BigInt : undefined),
    );
    const bigintValueOf = pick(
        "bigintValueOf",
        () => (NativeBigInt === undefined ? undefined : bindCall(NativeBigInt.prototype.valueOf)),
    );
    const bigintToString = pick(
        "bigintToString",
        () => (NativeBigInt === undefined ? undefined : bindCall(NativeBigInt.prototype.toString)),
    );
    const mathMin = pick("mathMin", () => Math.min);
    const mathMax = pick("mathMax", () => Math.max);
    const mathAbs = pick("mathAbs", () => Math.abs);
    const mathRound = pick("mathRound", () => Math.round);
    const mathFloor = pick("mathFloor", () => Math.floor);
    const mathTrunc = pick("mathTrunc", () => Math.trunc);
    const mathPow = pick("mathPow", () => Math.pow);
    const mathLog = pick("mathLog", () => Math.log);
    const mathLog10 = pick("mathLog10", () => Math.log10);
    const charCodeAt = pick("charCodeAt", () => bindCall(String.prototype.charCodeAt));
    const codePointAt = pick("codePointAt", () => bindCall(String.prototype.codePointAt));
    const fromCodePoint = pick("fromCodePoint", () => String.fromCodePoint);
    const strSlice = pick("strSlice", () => bindCall(String.prototype.slice));
    const strIndexOf = pick("strIndexOf", () => bindCall(String.prototype.indexOf));
    const strStartsWith = pick("strStartsWith", () => bindCall(String.prototype.startsWith));
    const strPadStart = pick("strPadStart", () => bindCall(String.prototype.padStart));
    const strPadEnd = pick("strPadEnd", () => bindCall(String.prototype.padEnd));
    const strRepeat = pick("strRepeat", () => bindCall(String.prototype.repeat));
    const strToUpperCase = pick("strToUpperCase", () => bindCall(String.prototype.toUpperCase));
    const strToLowerCase = pick("strToLowerCase", () => bindCall(String.prototype.toLowerCase));
    const regexpExec = pick("regexpExec", () => bindCall(RegExp.prototype.exec));
    const NativeRegExp = pick("NativeRegExp", () => RegExp);
    const NativeDate = pick("NativeDate", () => Date);
    const NativeMap = pick("NativeMap", () => Map);
    const NativeSet = pick("NativeSet", () => Set);
    function captureRegExpGetter(name) {
        const descriptor = getOwnPropertyDescriptor(NativeRegExp.prototype, name);
        if (descriptor === undefined || !hasOwn(descriptor, "get")) return undefined;
        const getter = descriptor.get;
        return typeof getter === "function" ? bindCall(getter) : undefined;
    }
    const regexpSourceGet = pick("regexpSourceGet", () => captureRegExpGetter("source"));
    const regexpHasIndicesGet = pick(
        "regexpHasIndicesGet",
        () => captureRegExpGetter("hasIndices"),
    );
    const regexpGlobalGet = pick("regexpGlobalGet", () => captureRegExpGetter("global"));
    const regexpIgnoreCaseGet = pick(
        "regexpIgnoreCaseGet",
        () => captureRegExpGetter("ignoreCase"),
    );
    const regexpMultilineGet = pick(
        "regexpMultilineGet",
        () => captureRegExpGetter("multiline"),
    );
    const regexpDotAllGet = pick("regexpDotAllGet", () => captureRegExpGetter("dotAll"));
    const regexpUnicodeGet = pick("regexpUnicodeGet", () => captureRegExpGetter("unicode"));
    const regexpUnicodeSetsGet = pick(
        "regexpUnicodeSetsGet",
        () => captureRegExpGetter("unicodeSets"),
    );
    const regexpStickyGet = pick("regexpStickyGet", () => captureRegExpGetter("sticky"));
    const errorIsError = pick("errorIsError", () => {
        if (typeof NativeError.isError !== "function") return null;
        const predicate = NativeError.isError;
        return (value) => fnCall(predicate, NativeError, value);
    });
    const symbolDescriptionGet = pick("symbolDescriptionGet", () => {
        const SymbolCtor = typeof Symbol === "function" ? Symbol : undefined;
        if (SymbolCtor === undefined) return undefined;
        const descriptor = getOwnPropertyDescriptor(SymbolCtor.prototype, "description");
        if (descriptor === undefined || !hasOwn(descriptor, "get")) return undefined;
        const getter = descriptor.get;
        return typeof getter === "function" ? bindCall(getter) : undefined;
    });
    const makeWeakSet = pick("makeWeakSet", () => WeakSet);
    const weakSetAdd = pick("weakSetAdd", () => bindCall(WeakSet.prototype.add));
    const weakSetHas = pick("weakSetHas", () => bindCall(WeakSet.prototype.has));
    const weakSetDelete = pick("weakSetDelete", () => bindCall(WeakSet.prototype.delete));
    const mapSizeGet = pick("mapSizeGet", () => {
        const descriptor = getOwnPropertyDescriptor(Map.prototype, "size");
        return bindCall(descriptor.get);
    });
    const setSizeGet = pick("setSizeGet", () => {
        const descriptor = getOwnPropertyDescriptor(Set.prototype, "size");
        return bindCall(descriptor.get);
    });
    const dateValueOf = pick("dateValueOf", () => bindCall(Date.prototype.valueOf));
    const dateToISOString = pick("dateToISOString", () => bindCall(Date.prototype.toISOString));
    const mapEntries = pick("mapEntries", () => bindCall(Map.prototype.entries));
    const setValues = pick("setValues", () => bindCall(Set.prototype.values));
    function bindIteratorNext(proto) {
        let cursor = proto;
        let hops = 0;
        while (cursor !== null && cursor !== undefined && hops < 64) {
            const descriptor = getOwnPropertyDescriptor(cursor, "next");
            if (descriptor !== undefined && hasOwn(descriptor, "value")) {
                const next = descriptor.value;
                if (typeof next === "function") return bindCall(next);
            }
            cursor = getPrototypeOf(cursor);
            hops++;
        }
        throw new NativeError("iterator next method not found");
    }
    const mapIteratorNext = pick(
        "mapIteratorNext",
        () => bindIteratorNext(getPrototypeOf(new Map().entries())),
    );
    const setIteratorNext = pick(
        "setIteratorNext",
        () => bindIteratorNext(getPrototypeOf(new Set().values())),
    );
    const arrayBufferIsView = pick("arrayBufferIsView", () => ArrayBuffer.isView);
    const typedArrayLengthGet = pick("typedArrayLengthGet", () => {
        const proto = getPrototypeOf(Uint8Array.prototype);
        const descriptor = getOwnPropertyDescriptor(proto, "length");
        return bindCall(descriptor.get);
    });
    const typedArrayTagGet = pick("typedArrayTagGet", () => {
        const proto = getPrototypeOf(Uint8Array.prototype);
        const descriptor = getOwnPropertyDescriptor(proto, Symbol.toStringTag);
        return bindCall(descriptor.get);
    });
    const compareCodeUnits = (left, right) => {
        const leftText = toNativeString(left);
        const rightText = toNativeString(right);
        const limit = mathMin(leftText.length, rightText.length);
        for (let i = 0; i < limit; i++) {
            const a = charCodeAt(leftText, i);
            const b = charCodeAt(rightText, i);
            if (a !== b) return a < b ? -1 : 1;
        }
        return leftText.length < rightText.length ? -1 : leftText.length > rightText.length ? 1 : 0;
    };
    const common = createAnsiCommon(charCodeAt, codePointAt, strSlice);
    const matchAnsiAt = common.matchAnsiAt;
    const unterminatedDropLength = common.unterminatedDropLength;
    const isAnsiOpenerCode = common.isAnsiOpenerCode;
    const commonStrip = common.strip;
    const nextCluster = common.nextCluster;
    const newSgrState = common.newSgrState;
    const updateSgrState = common.updateSgrState;
    const hasActiveSgr = common.hasActiveSgr;
    const newOsc8State = common.newOsc8State;
    const updateOsc8State = common.updateOsc8State;

    if (host !== undefined && host !== null && typeof host !== "object") {
        throw new NativeTypeError("vael:fmt host must be an object when provided");
    }
    const rawWriteStdout = host == null ? undefined : host.writeStdout;
    if (rawWriteStdout !== undefined && typeof rawWriteStdout !== "function") {
        throw new NativeTypeError("vael:fmt host.writeStdout must be a function");
    }
    const rawWriteStderr = host == null ? undefined : host.writeStderr;
    if (rawWriteStderr !== undefined && typeof rawWriteStderr !== "function") {
        throw new NativeTypeError("vael:fmt host.writeStderr must be a function");
    }
    const rawGetEnv = host == null ? undefined : host.getEnv;
    if (rawGetEnv !== undefined && typeof rawGetEnv !== "function") {
        throw new NativeTypeError("vael:fmt host.getEnv must be a function");
    }
    const rawIsStdoutTty = host == null ? undefined : host.isStdoutTty;
    if (rawIsStdoutTty !== undefined && typeof rawIsStdoutTty !== "function") {
        throw new NativeTypeError("vael:fmt host.isStdoutTty must be a function");
    }

    function writeFailure(code) {
        const error = new NativeError("failed to write to output stream: " + code);
        defineOwnFlag(error, "code", code);
        return error;
    }
    function defineOwnFlag(object, key, value) {
        defineProperty(object, key, {
            __proto__: null,
            value: value,
            writable: true,
            enumerable: true,
            configurable: true,
        });
    }
    function checkedWriter(raw) {
        if (raw === undefined) return () => {};
        return (text) => {
            const result = raw(text);
            if (typeof result === "string" && result.length > 0) {
                throw writeFailure(result);
            }
        };
    }
    const writeStdout = checkedWriter(rawWriteStdout);
    const writeStderr = checkedWriter(rawWriteStderr);
    const getEnv = rawGetEnv === undefined ? () => undefined : rawGetEnv;
    const isStdoutTty = rawIsStdoutTty === undefined ? () => false : rawIsStdoutTty;

    function readEnv(name) {
        const value = getEnv(name);
        return typeof value === "string" ? value : undefined;
    }

    let noColorOverride = undefined;

    function setNoColor(noColor) {
        if (typeof noColor !== "boolean") {
            throw new NativeTypeError("noColor must be a boolean");
        }
        noColorOverride = noColor;
    }

    function detectColorEnabled() {
        if (noColorOverride !== undefined) return !noColorOverride;
        const forceColor = readEnv("FORCE_COLOR");
        if (forceColor !== undefined && forceColor !== "") {
            const lowerForce = strToLowerCase(forceColor);
            if (forceColor === "0" || lowerForce === "false") return false;
            return true;
        }
        const noColor = readEnv("NO_COLOR");
        if (noColor !== undefined && noColor !== "") return false;
        const color = readEnv("COLOR");
        if (color === "0" || color === "false") return false;
        const term = readEnv("TERM");
        if (term !== undefined && strToLowerCase(term) === "dumb") return false;
        const clicolor = readEnv("CLICOLOR");
        if (clicolor === "0") return false;
        const clicolorForce = readEnv("CLICOLOR_FORCE");
        if (clicolorForce !== undefined && clicolorForce !== "" && clicolorForce !== "0") {
            return true;
        }
        if (!isStdoutTty()) return false;
        const colorterm = readEnv("COLORTERM");
        if (colorterm !== undefined) {
            const lower = strToLowerCase(colorterm);
            if (lower === "truecolor" || lower === "24bit") return true;
        }
        const wt = readEnv("WT_SESSION");
        if (wt !== undefined && wt !== "") return true;
        return true;
    }

    function descriptorOwn(descriptor, key) {
        return hasOwn(descriptor, key) ? descriptor[key] : undefined;
    }

    function readDescriptor(descriptor, receiver) {
        if (descriptor === undefined) return { kind: "missing" };
        const getter = descriptorOwn(descriptor, "get");
        const setter = descriptorOwn(descriptor, "set");
        if (getter !== undefined || setter !== undefined) {
            return { kind: "accessor", get: getter, set: setter, descriptor };
        }
        return { kind: "value", value: descriptorOwn(descriptor, "value") };
    }

    function ownOpt(opts, key) {
        const descriptor = getOwnPropertyDescriptor(opts, key);
        if (descriptor === undefined) return undefined;
        if (
            hasOwn(descriptor, "get") ||
            hasOwn(descriptor, "set")
        ) {
            const getter = hasOwn(descriptor, "get") ? descriptor.get : undefined;
            if (typeof getter !== "function") return undefined;
            return fnCall(getter, opts);
        }
        return hasOwn(descriptor, "value") ? descriptor.value : undefined;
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
        let hops = 0;
        while (cursor !== null && cursor !== undefined && hops < 64) {
            let desc;
            try {
                desc = getOwnPropertyDescriptor(cursor, "constructor");
            } catch {
                return "";
            }
            if (desc !== undefined) {
                if (
                    descriptorOwn(desc, "get") !== undefined ||
                    descriptorOwn(desc, "set") !== undefined
                ) {
                    return "";
                }
                const ctor = descriptorOwn(desc, "value");
                if (typeof ctor === "function") {
                    let nameDesc;
                    try {
                        nameDesc = getOwnPropertyDescriptor(ctor, "name");
                    } catch {
                        return "";
                    }
                    if (
                        nameDesc !== undefined &&
                        descriptorOwn(nameDesc, "get") === undefined &&
                        descriptorOwn(nameDesc, "set") === undefined
                    ) {
                        const nameValue = descriptorOwn(nameDesc, "value");
                        if (typeof nameValue === "string") return nameValue;
                    }
                }
                return "";
            }
            try {
                cursor = getPrototypeOf(cursor);
            } catch {
                return "";
            }
            hops++;
        }
        return "";
    }

    // -------------------------------------------------------------------------
    // stripAnsiCode
    // -------------------------------------------------------------------------

    function stripAnsiCode(input) {
        if (typeof input !== "string") {
            throw new NativeTypeError("input must be a string");
        }
        return commonStrip(input);
    }

    const ANSI_RESET = "\x1b[0m";
    const OSC8_CLOSE = "\x1b]8;;\x1b\\";

    function sliceAnsiVisible(input, maxCodePoints, remaining) {
        // Keep complete ANSI sequences while limiting visible code points; drop
        // unterminated introducers and aborted control-string prefixes as the
        // sanitizer does. Close any active SGR and OSC 8 state before returning
        // so styles never bleed past a clipped %s token. When `remaining` is
        // supplied, fail before the accumulated ANSI prefix can exceed it.
        const outputLimit = remaining === undefined ? MAX_PRINTF_OUTPUT_CHARS : remaining;
        let out = "";
        let visible = 0;
        const scanState = common.newScanState();
        const activeSgr = newSgrState();
        const osc8 = newOsc8State();
        function appendOut(piece) {
            if (out.length + piece.length > outputLimit) {
                throw new NativeRangeError("formatted output exceeds the maximum length");
            }
            out += piece;
        }
        for (let i = 0; i < input.length; ) {
            const c = charCodeAt(input, i);
            if (isAnsiOpenerCode(c)) {
                const matched = matchAnsiAt(input, i, scanState);
                if (matched !== 0) {
                    if (matched < 0) {
                        // Drop an aborted control-string prefix so it can never
                        // be completed by a later terminator.
                        i += -matched;
                        continue;
                    }
                    const seqLen = matched;
                    if (out.length + seqLen > outputLimit) {
                        throw new NativeRangeError("formatted output exceeds the maximum length");
                    }
                    const seq = strSlice(input, i, i + seqLen);
                    appendOut(seq);
                    updateSgrState(activeSgr, seq);
                    updateOsc8State(osc8, seq);
                    i += seqLen;
                    continue;
                }
                i += unterminatedDropLength(input, i, c);
                continue;
            }
            if (visible < maxCodePoints) {
                const cp = codePointAt(input, i);
                const cpLen = cp > 0xffff ? 2 : 1;
                if (out.length + cpLen > outputLimit) {
                    throw new NativeRangeError("formatted output exceeds the maximum length");
                }
                appendOut(strSlice(input, i, i + cpLen));
                visible++;
                i += cpLen;
                continue;
            }
            // Past the visible limit, still consume any immediately following
            // complete escape sequences (for example a trailing reset).
            const next = charCodeAt(input, i);
            if (!isAnsiOpenerCode(next)) break;
            const matched = matchAnsiAt(input, i, scanState);
            if (matched === 0) break;
            if (matched < 0) {
                i += -matched;
                continue;
            }
            const seqLen = matched;
            if (out.length + seqLen > outputLimit) {
                throw new NativeRangeError("formatted output exceeds the maximum length");
            }
            const seq = strSlice(input, i, i + seqLen);
            appendOut(seq);
            updateSgrState(activeSgr, seq);
            updateOsc8State(osc8, seq);
            i += seqLen;
        }
        if (osc8.open) appendOut(OSC8_CLOSE);
        if (hasActiveSgr(activeSgr)) appendOut(ANSI_RESET);
        return out;
    }

    // -------------------------------------------------------------------------
    // inspect
    // -------------------------------------------------------------------------

    const IDENTIFIER_REGEXP = /^[A-Za-z_$][\w$]*$/;
    const INSPECT_DEFAULT_DEPTH = 4;
    // Kept deliberately shallow: debug QuickJS has a small C stack, and the
    // recursive inspector must not overflow on `depth: Infinity`.
    const INSPECT_MAX_DEPTH = 32;
    const INSPECT_PRINTF_DEPTH = 24;
    const INSPECT_MAX_NODES = 100000;
    const INSPECT_MAX_CHARS = 2 * 1024 * 1024;
    const INSPECT_MAX_ITERABLE_LIMIT = 10000;
    const MAX_SORTED_INSPECT_KEYS = 4096;
    const INSPECT_SHARED_REF_NODE_THRESHOLD = 256;
    const INSPECT_TRUNCATED_MARKER = "... (truncated)";
    const INSPECT_MAX_BIGINT_DIGITS = 4096;
    const INSPECT_BIGINT_LIMIT =
        NativeBigInt === undefined
            ? undefined
            : NativeBigInt("1" + strRepeat("0", INSPECT_MAX_BIGINT_DIGITS));
    const INSPECT_BIGINT_NEG_LIMIT =
        INSPECT_BIGINT_LIMIT === undefined ? undefined : -INSPECT_BIGINT_LIMIT;
    const MAX_SYMBOL_SORT_KEY_CHARS = 256;
    const MAX_FORMAT_WIDTH = 100000;
    const MAX_PRINTF_ARRAY_ITEMS = 10000;
    const PRINTF_ARRAY_MARKER_RESERVE = 48;
    const MAX_PRINTF_OUTPUT_CHARS = 4 * 1024 * 1024;
    const MAX_BOUNDED_JSON_CHARS = MAX_PRINTF_OUTPUT_CHARS;

    // Exact pre-conversion digit fit checks. `magnitude` must be non-negative.
    // These compare against the exact threshold BigInt without converting the
    // magnitude to a string, so an oversized BigInt is rejected before the
    // expensive and potentially allocation-amplifying `toString(radix)`.
    function bigintLessThanShift(magnitude, bits) {
        const one = NativeBigInt(1);
        if (bits <= 0) return magnitude < one;
        const probeBits = mathMin(bits, 4096);
        let probe;
        try {
            probe = one << NativeBigInt(probeBits);
        } catch {
            return true;
        }
        if (magnitude < probe) return true;
        if (probeBits === bits) return false;
        try {
            const threshold = one << NativeBigInt(bits);
            return magnitude < threshold;
        } catch {
            // The threshold exceeds this engine's BigInt limit; every
            // representable magnitude is below it.
            return true;
        }
    }

    function bigintLessThanPower(base, exponent, magnitude) {
        const one = NativeBigInt(1);
        if (exponent <= 0) return magnitude < one;
        let result = one;
        let factor = base;
        let e = exponent;
        while (e > 0) {
            if (e % 2 === 1) {
                if (result > magnitude) return true;
                result = result * factor;
                if (result > magnitude) return true;
            }
            e = mathFloor(e / 2);
            if (e === 0) break;
            if (factor > magnitude) {
                factor = magnitude + one;
            } else {
                factor = factor * factor;
                if (factor > magnitude) factor = magnitude + one;
            }
        }
        return magnitude < result;
    }

    function bigintFitsDigits(magnitude, radix, remaining) {
        if (remaining <= 0) return false;
        if (NativeBigInt === undefined) return false;
        if (radix === 2) return bigintLessThanShift(magnitude, remaining);
        if (radix === 8) return bigintLessThanShift(magnitude, remaining * 3);
        if (radix === 16) return bigintLessThanShift(magnitude, remaining * 4);
        if (radix !== 10) return false;
        // 2^(3d) = 8^d < 10^d < 16^d = 2^(4d), so these powers of two bound
        // most values in O(size) shifts before the exact 10^d comparison.
        if (bigintLessThanShift(magnitude, remaining * 3)) return true;
        if (!bigintLessThanShift(magnitude, remaining * 4)) return false;
        return bigintLessThanPower(NativeBigInt(10), remaining, magnitude);
    }

    // Shared integer formatting rules for BigInt values. Returns the signed
    // prefix/digits text without width padding, or null when the exact
    // sign + prefix + precision padded representation cannot fit `remaining`.
    // Direct verbs turn null into RangeError; limited array formatting turns
    // it into truncation without converting an oversized magnitude.
    function formatBigIntIntegerText(negative, magnitude, radix, upcase, flags, remaining) {
        const isZero = magnitude === NativeBigInt(0);
        const signLen = negative || flags.plus || flags.space ? 1 : 0;
        const prec = flags.precision;
        if (flags.width > remaining) return null;
        // Sharp octal does not need the extra "0" prefix when precision
        // already zero-pads the digits, so do not reserve a prefix slot for
        // that case; the final length check below still enforces exact fit.
        const maxPrefixLen = flags.sharp
            ? radix === 2 || radix === 16
                ? 2
                : radix === 8 && prec !== -1 && prec > 0
                  ? 0
                  : 1
            : 0;
        if (prec !== -1) {
            flags.zero = false;
            if (prec > remaining) return null;
        }
        let num = "";
        if (!(isZero && prec === 0)) {
            const digitBudget = remaining - signLen - maxPrefixLen;
            if (prec !== -1 && prec > digitBudget) return null;
            if (digitBudget <= 0) return null;
            if (!bigintFitsDigits(magnitude, radix, digitBudget)) return null;
            num = bigintToString(magnitude, radix);
            if (num.length > digitBudget) return null;
            if (prec !== -1 && num.length < prec) {
                num = strPadStart(num, prec, "0");
            }
        }
        let prefix = "";
        if (flags.sharp) {
            if (radix === 2) prefix = "0b";
            else if (radix === 8) {
                prefix = strStartsWith(num, "0") ? "" : "0";
            } else if (radix === 16) prefix = "0x";
            else throw new NativeError("Cannot handle the radix " + radix);
        }
        let text = num.length === 0 ? num : prefix + num;
        if (upcase) text = strToUpperCase(text);
        if (text.length + signLen > remaining) return null;
        return text;
    }

    // Shared integer formatting rules for Number values. Mirrors the exact
    // prefix/precision/zero-suppression checks used by BigInt formatting so
    // direct and limited array formatting truncate identically.
    function formatNumberIntegerText(n, radix, upcase, flags, remaining) {
        if (flags.width > remaining) return null;
        const signLen = n < 0 || flags.plus || flags.space ? 1 : 0;
        const prec = flags.precision;
        if (prec !== -1) {
            flags.zero = false;
            if (prec > remaining) return null;
        }
        let num = numberToString(mathAbs(n), radix);
        if (prec !== -1) {
            num = n === 0 && prec === 0 ? "" : strPadStart(num, prec, "0");
        }
        let prefix = "";
        if (flags.sharp) {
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
        if (num.length + signLen > remaining) return null;
        if (upcase) num = strToUpperCase(num);
        return num;
    }

    function colorize(text, openCode, closeCode, enabled) {
        return enabled ? "\x1b[" + openCode + "m" + text + "\x1b[" + closeCode + "m" : text;
    }

    function quoteString(value, limit, escapeSequences, maxChars, overflow) {
        if (limit !== undefined && value.length > limit) {
            value = strSlice(value, 0, limit) + "...";
        }
        const contentBudget =
            maxChars === undefined ? Infinity : maxChars > 2 ? maxChars - 2 : 0;
        const pieces = newList();
        let resultLen = 0;
        function isPlainSafe(cp) {
            if (cp === 0x27 || cp === 0x5c) return false;
            if (!escapeSequences) return true;
            return !(cp < 32 || cp === 0x7f || (cp >= 0x80 && cp <= 0x9f));
        }
        for (let i = 0; i < value.length; ) {
            const cp = codePointAt(value, i);
            const charLen = cp > 0xffff ? 2 : 1;
            let piece;
            if (isPlainSafe(cp)) {
                let runEnd = i + charLen;
                while (runEnd < value.length) {
                    const nextCp = codePointAt(value, runEnd);
                    if (!isPlainSafe(nextCp)) break;
                    runEnd += nextCp > 0xffff ? 2 : 1;
                }
                piece = strSlice(value, i, runEnd);
                i = runEnd;
            } else {
                const ch = strSlice(value, i, i + charLen);
                i += charLen;
                switch (ch) {
                    case "'":
                        piece = "\\'";
                        break;
                    case "\\":
                        piece = "\\\\";
                        break;
                    case "\b":
                        piece = "\\b";
                        break;
                    case "\f":
                        piece = "\\f";
                        break;
                    case "\n":
                        piece = "\\n";
                        break;
                    case "\r":
                        piece = "\\r";
                        break;
                    case "\t":
                        piece = "\\t";
                        break;
                    case "\v":
                        piece = "\\v";
                        break;
                    default:
                        piece = "\\x" + strPadStart(numberToString(cp, 16), 2, "0");
                        break;
                }
            }
            if (resultLen + piece.length > contentBudget) {
                if (overflow !== undefined) overflow.value = true;
                break;
            }
            listPush(pieces, piece);
            resultLen += piece.length;
        }
        return "'" + arrayJoin(pieces, "") + "'";
    }

    function symbolLabel(symbol, maxChars, overflow) {
        if (maxChars !== undefined && maxChars <= 0) {
            if (overflow !== undefined) overflow.value = true;
            return "";
        }
        if (symbolDescriptionGet === undefined) {
            const raw = toNativeString(symbol);
            if (maxChars === undefined || raw.length <= maxChars) return raw;
            if (overflow !== undefined) overflow.value = true;
            return strSlice(raw, 0, maxChars);
        }
        const desc = symbolDescriptionGet(symbol);
        if (desc === undefined) {
            const base = "Symbol()";
            if (maxChars === undefined || base.length <= maxChars) return base;
            if (overflow !== undefined) overflow.value = true;
            return strSlice(base, 0, maxChars);
        }
        const prefix = "Symbol(";
        const suffix = ")";
        if (maxChars === undefined) return prefix + desc + suffix;
        if (prefix.length + desc.length + suffix.length <= maxChars) {
            return prefix + desc + suffix;
        }
        if (overflow !== undefined) overflow.value = true;
        if (maxChars <= prefix.length) return strSlice(prefix, 0, maxChars);
        const descBudget = maxChars - prefix.length - suffix.length;
        if (descBudget <= 0) return strSlice(prefix, 0, maxChars);
        return prefix + strSlice(desc, 0, descBudget) + suffix;
    }

    function clipWithBudget(text, budget) {
        if (budget === undefined) return text;
        if (budget <= 0) return "";
        return text.length > budget ? strSlice(text, 0, budget) : text;
    }

    // Returns the first `maxChars` characters of `String(symbol)` without
    // building an unbounded label from a huge symbol description.
    function symbolRawPrefix(symbol, maxChars) {
        const prefix = "Symbol(";
        const limit = maxChars === undefined ? Infinity : mathMax(0, maxChars);
        if (symbolDescriptionGet === undefined) {
            return clipWithBudget(toNativeString(symbol), limit);
        }
        const desc = symbolDescriptionGet(symbol);
        if (desc === undefined) {
            return clipWithBudget(prefix + ")", limit);
        }
        if (limit <= prefix.length) return strSlice(prefix, 0, limit);
        const available = limit - prefix.length;
        if (desc.length + 1 <= available) return prefix + desc + ")";
        return prefix + strSlice(desc, 0, available);
    }

    function bigintDecimalText(value, budget) {
        const negative = value < 0;
        const magnitude = negative ? -value : value;
        const digitBudget = budget - (negative ? 1 : 0);
        if (digitBudget <= 0 || !bigintFitsDigits(magnitude, 10, digitBudget)) {
            return undefined;
        }
        const text = toNativeString(value);
        return text.length > budget ? undefined : text;
    }

    function boundedCoerceText(value, budget) {
        const limit = budget === undefined ? Infinity : mathMax(0, budget);
        if (limit <= 0) return "";
        if (typeof value === "string") return clipWithBudget(value, limit);
        if (typeof value === "bigint") {
            const text = bigintDecimalText(value, limit);
            if (text === undefined) {
                return clipWithBudget("<bigint too large>", limit);
            }
            return text;
        }
        if (typeof value === "symbol") {
            return symbolLabel(value, limit, undefined);
        }
        return clipWithBudget(toNativeString(value), limit);
    }

    function symbolSortKey(symbol) {
        if (symbolDescriptionGet === undefined) return "";
        const desc = symbolDescriptionGet(symbol);
        if (desc === undefined) return "";
        return desc.length > MAX_SYMBOL_SORT_KEY_CHARS
            ? strSlice(desc, 0, MAX_SYMBOL_SORT_KEY_CHARS)
            : desc;
    }

    function formatSortKey(propKey) {
        if (typeof propKey === "symbol") return "Symbol(" + symbolSortKey(propKey) + ")";
        return typeof propKey === "string" ? propKey : "";
    }

    function formatKey(propKey, maxChars, overflow) {
        if (typeof propKey === "symbol") {
            if (maxChars === undefined) {
                return "[" + symbolLabel(propKey, undefined, undefined) + "]";
            }
            if (maxChars <= 0) {
                if (overflow !== undefined) overflow.value = true;
                return "";
            }
            if (maxChars === 1) {
                if (overflow !== undefined) overflow.value = true;
                return "[";
            }
            return "[" + symbolLabel(propKey, maxChars - 2, overflow) + "]";
        }
        const text = toNativeString(propKey);
        if (
            (maxChars === undefined || text.length <= maxChars) &&
            regexpExec(IDENTIFIER_REGEXP, text) !== null
        ) {
            return text;
        }
        return quoteString(text, undefined, true, maxChars, overflow);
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
        // Brand-check through the captured internal-slot getter. Never fall
        // back to RegExp.prototype.toString, which reads overridable `.source`
        // and `.flags` properties.
        if (typeof regexpSourceGet !== "function") return false;
        try {
            regexpSourceGet(val);
            return true;
        } catch {
            return false;
        }
    }

    function renderRegExpValue(val) {
        let flags = "";
        if (typeof regexpHasIndicesGet === "function" && regexpHasIndicesGet(val)) flags += "d";
        if (typeof regexpGlobalGet === "function" && regexpGlobalGet(val)) flags += "g";
        if (typeof regexpIgnoreCaseGet === "function" && regexpIgnoreCaseGet(val)) flags += "i";
        if (typeof regexpMultilineGet === "function" && regexpMultilineGet(val)) flags += "m";
        if (typeof regexpDotAllGet === "function" && regexpDotAllGet(val)) flags += "s";
        if (typeof regexpUnicodeGet === "function" && regexpUnicodeGet(val)) flags += "u";
        if (typeof regexpUnicodeSetsGet === "function" && regexpUnicodeSetsGet(val)) flags += "v";
        if (typeof regexpStickyGet === "function" && regexpStickyGet(val)) flags += "y";
        return "/" + regexpSourceGet(val) + "/" + flags;
    }

    function isErrorValue(val) {
        // Without Error.isError there is no unforgeable brand check in JS, so
        // treat the object as an ordinary object instead of walking the
        // forgeable prototype chain.
        if (typeof errorIsError !== "function") return false;
        try {
            return errorIsError(val) === true;
        } catch {
            return false;
        }
    }

    function typedArrayNameOf(val) {
        let view = false;
        try {
            view = arrayBufferIsView(val);
        } catch {
            return undefined;
        }
        if (!view) return undefined;
        try {
            const tag = typedArrayTagGet(val);
            return typeof tag === "string" ? tag : undefined;
        } catch {
            return undefined;
        }
    }

    function readFieldDescriptor(object, key) {
        let cursor = object;
        let hops = 0;
        while (cursor !== null && cursor !== undefined && hops < 64) {
            let desc;
            try {
                desc = getOwnPropertyDescriptor(cursor, key);
            } catch {
                return { kind: "threw" };
            }
            if (desc !== undefined) {
                const getter = descriptorOwn(desc, "get");
                const setter = descriptorOwn(desc, "set");
                if (getter !== undefined || setter !== undefined) {
                    return {
                        kind: "accessor",
                        getter: typeof getter === "function" ? getter : undefined,
                        setter: typeof setter === "function" ? setter : undefined,
                    };
                }
                return { kind: "value", value: descriptorOwn(desc, "value") };
            }
            try {
                cursor = getPrototypeOf(cursor);
            } catch {
                return { kind: "threw" };
            }
            hops++;
        }
        return { kind: "missing" };
    }

    function readInspectNumberOption(opts, name, fallback, allowInfinity) {
        const raw = ownOpt(opts, name);
        if (raw === undefined) return fallback;
        if (typeof raw !== "number") {
            throw new NativeTypeError(name + " must be a number");
        }
        if (numberIsNaN(raw) || raw < 0) {
            throw new NativeRangeError(name + " must be a non-negative number");
        }
        if (!numberIsFinite(raw)) {
            if (!allowInfinity || raw !== Infinity) {
                throw new NativeRangeError(name + " must be finite");
            }
            return Infinity;
        }
        if (!numberIsInteger(raw)) {
            throw new NativeRangeError(name + " must be an integer");
        }
        return raw;
    }

    function readInspectBooleanOption(opts, name, fallback) {
        const raw = ownOpt(opts, name);
        if (raw === undefined) return fallback;
        if (typeof raw !== "boolean") {
            throw new NativeTypeError(name + " must be a boolean");
        }
        return raw;
    }

    /**
     * Render a value for diagnostics.
     *
     * Rendered output, recursion, and rendered node/entry counts are bounded
     * (`iterableLimit`, depth, and internal node/character budgets), and array
     * and typed-array indexing uses bounded index scans. Discovering a plain
     * object's own keys necessarily uses `Object.keys`/`Reflect.ownKeys`, the
     * only non-prototype-walking key primitives in JS, so plain-object own-key
     * discovery is O(number of own keys) even though rendered entries are
     * truncated early.
     */
    function inspect(value, options) {
        const opts = assertOptionsObject(options);
        const active = new makeWeakSet();
        const seen = new makeWeakSet();
        const rawDepthValue = readInspectNumberOption(opts, "depth", INSPECT_DEFAULT_DEPTH, true);
        const depth =
            rawDepthValue === Infinity
                ? INSPECT_MAX_DEPTH
                : mathMin(mathFloor(rawDepthValue), INSPECT_MAX_DEPTH);
        const rawLimitValue = readInspectNumberOption(opts, "iterableLimit", 100, true);
        const limit =
            rawLimitValue === Infinity
                ? INSPECT_MAX_ITERABLE_LIMIT
                : mathMin(mathFloor(rawLimitValue), INSPECT_MAX_ITERABLE_LIMIT);
        const rawMaxChars = readInspectNumberOption(opts, "maxChars", INSPECT_MAX_CHARS, false);
        const maxChars = mathMin(INSPECT_MAX_CHARS, rawMaxChars);
        let nodeCount = 0;
        let charCount = 0;
        let truncated = false;
        const quoteOverflow = { value: false };

        const rawBreakLength = readInspectNumberOption(opts, "breakLength", 80, false);
        const breakLength = mathFloor(rawBreakLength);
        const escapeSequences = readInspectBooleanOption(opts, "escapeSequences", true);
        const useColors = readInspectBooleanOption(opts, "colors", false);
        const rawCompact = ownOpt(opts, "compact");
        if (rawCompact !== undefined && typeof rawCompact !== "boolean") {
            throw new NativeTypeError("compact must be a boolean");
        }
        const compact = rawCompact;
        const trailingComma = readInspectBooleanOption(opts, "trailingComma", false);
        const rawAbbreviate = ownOpt(opts, "strAbbreviateSize");
        let strAbbreviateSize = undefined;
        if (rawAbbreviate !== undefined) {
            strAbbreviateSize = readInspectNumberOption(opts, "strAbbreviateSize", undefined, false);
        }
        const showHidden = readInspectBooleanOption(opts, "showHidden", false);
        const sorted = readInspectBooleanOption(opts, "sorted", false);
        const getters = readInspectBooleanOption(opts, "getters", false);
        if (ownOpt(opts, "showProxy") !== undefined) {
            // Accepted for forward compatibility; proxy internals are not exposed.
            readInspectBooleanOption(opts, "showProxy", false);
        }
        function truncatedMarker() {
            return colorize(INSPECT_TRUNCATED_MARKER, 90, 39, useColors);
        }
        const indent = "  ";

        function budgetRemaining() {
            return maxChars - charCount;
        }

        function chargeRaw(count) {
            if (count <= 0) return;
            charCount += count;
            if (charCount > maxChars) {
                charCount = maxChars;
                truncated = true;
            }
        }

        function chargeText(text) {
            if (truncated) return "";
            const remaining = maxChars - charCount;
            if (remaining <= 0) {
                truncated = true;
                return "";
            }
            if (text.length > remaining) {
                charCount = maxChars;
                truncated = true;
                return strSlice(text, 0, remaining);
            }
            charCount += text.length;
            return text;
        }

        // Charges `prefix + parts.join("") + suffix` against the remaining
        // output budget without ever concatenating an oversized piece first.
        function chargeBounded(parts, prefix, suffix) {
            if (truncated) return "";
            const overhead = prefix.length + suffix.length;
            const remaining = maxChars - charCount;
            if (remaining <= overhead) {
                truncated = true;
                return "";
            }
            const contentBudget = remaining - overhead;
            let content = "";
            let used = 0;
            let cut = false;
            for (let p = 0; p < parts.length; p++) {
                const piece = parts[p];
                if (piece.length === 0) continue;
                const left = contentBudget - used;
                if (piece.length <= left) {
                    content += piece;
                    used += piece.length;
                } else {
                    if (left > 0) content += strSlice(piece, 0, left);
                    used = contentBudget;
                    cut = true;
                    break;
                }
            }
            if (cut) {
                charCount = maxChars;
                truncated = true;
            } else {
                charCount += overhead + used;
            }
            return prefix + content + suffix;
        }

        function chargeColorized(parts, openCode, closeCode) {
            const prefix = useColors ? "\x1b[" + openCode + "m" : "";
            const suffix = useColors ? "\x1b[" + closeCode + "m" : "";
            return chargeBounded(parts, prefix, suffix);
        }

        function collection(open, close, entries, level) {
            if (entries.length === 0) return chargeText(open + close);
            let entriesLen = 0;
            for (let i = 0; i < entries.length; i++) entriesLen += entries[i].length;
            const inlineLen =
                open.length + close.length + 2 + entriesLen + (entries.length - 1) * 2;
            const multiline =
                compact === false || (compact !== true && inlineLen > breakLength);
            const padding = multiline ? strRepeat(indent, level + 1) : "";
            const suffix = multiline && trailingComma ? "," : "";
            const closingIndent = multiline ? strRepeat(indent, level) : "";
            const structural = multiline
                ? open.length +
                  close.length +
                  1 +
                  padding.length +
                  (entries.length - 1) * (2 + padding.length) +
                  suffix.length +
                  1 +
                  closingIndent.length
                : open.length + close.length + 2 + (entries.length - 1) * 2;
            if (structural > budgetRemaining()) {
                charCount = maxChars;
                truncated = true;
                return truncatedMarker();
            }
            chargeRaw(structural);
            if (!multiline) {
                return open + " " + arrayJoin(entries, ", ") + " " + close;
            }
            return (
                open +
                "\n" +
                padding +
                arrayJoin(entries, ",\n" + padding) +
                suffix +
                "\n" +
                closingIndent +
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
            return renderNode(current, remaining, level);
        }

        function renderNode(current, remaining, level) {
            switch (typeof current) {
                case "undefined":
                    return chargeText(colorize("undefined", 90, 39, useColors));
                case "string": {
                    const remainingChars = budgetRemaining();
                    if (remainingChars <= 1) {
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
                    quoteOverflow.value = false;
                    const quoted = quoteString(
                        current,
                        limit,
                        escapeSequences,
                        remainingChars,
                        quoteOverflow,
                    );
                    const wrapped = colorize(quoted, 32, 39, useColors);
                    const charged = chargeText(wrapped);
                    if (quoteOverflow.value) truncated = true;
                    return charged;
                }
                case "boolean":
                    return chargeText(colorize(toNativeString(current), 33, 39, useColors));
                case "number": {
                    let numText;
                    if (numberIsNaN(current)) numText = "NaN";
                    else if (current === Infinity) numText = "Infinity";
                    else if (current === -Infinity) numText = "-Infinity";
                    else if (objectIs(current, -0)) numText = "-0";
                    else numText = toNativeString(current);
                    return chargeText(colorize(numText, 33, 39, useColors));
                }
                case "bigint": {
                    if (
                        INSPECT_BIGINT_LIMIT !== undefined &&
                        (current >= INSPECT_BIGINT_LIMIT ||
                            current <= INSPECT_BIGINT_NEG_LIMIT)
                    ) {
                        truncated = true;
                        return truncatedMarker();
                    }
                    return chargeText(
                        colorize(toNativeString(current) + "n", 33, 39, useColors),
                    );
                }
                case "symbol": {
                    quoteOverflow.value = false;
                    const label = symbolLabel(current, budgetRemaining(), quoteOverflow);
                    const rendered = chargeColorized([label], 32, 39);
                    if (quoteOverflow.value) truncated = true;
                    return rendered;
                }
                case "function": {
                    const nameField = readFieldDescriptor(current, "name");
                    const fnName = nameField.kind === "value" ? nameField.value : undefined;
                    if (typeof fnName === "string" && fnName.length > 0) {
                        return chargeColorized(["[Function: ", fnName, "]"], 36, 39);
                    }
                    return chargeColorized(["[Function]"], 36, 39);
                }
                case "object":
                    break;
            }

            if (current === null) return chargeText(colorize("null", 1, 22, useColors));
            if (weakSetHas(active, current)) {
                return chargeText(colorize("[Circular]", 36, 39, useColors));
            }
            if (
                weakSetHas(seen, current) &&
                nodeCount > INSPECT_SHARED_REF_NODE_THRESHOLD
            ) {
                return chargeText(colorize("[Ref]", 36, 39, useColors));
            }
            if (remaining < 0) {
                if (isArray(current)) {
                    return chargeText(colorize("[Array]", 36, 39, useColors));
                }
                if (isMapValue(current)) {
                    return chargeText(colorize("[Map]", 36, 39, useColors));
                }
                if (isSetValue(current)) {
                    return chargeText(colorize("[Set]", 36, 39, useColors));
                }
                return chargeText(colorize("[Object]", 36, 39, useColors));
            }

            weakSetAdd(active, current);
            weakSetAdd(seen, current);
            try {
                if (isDateValue(current)) {
                    const ms = dateValueOf(current);
                    const dateStr = numberIsNaN(ms) ? "Invalid Date" : dateToISOString(current);
                    return chargeText(colorize(dateStr, 35, 39, useColors));
                }
                if (isRegExpValue(current)) {
                    return chargeText(
                        colorize(renderRegExpValue(current), 31, 39, useColors),
                    );
                }
                if (isErrorValue(current)) {
                    const nameField = readFieldDescriptor(current, "name");
                    const messageField = readFieldDescriptor(current, "message");
                    let out = "";
                    function renderErrorField(field) {
                        if (field.kind === "missing") return "";
                        if (field.kind === "threw") {
                            return chargeText(colorize("[Thrown]", 36, 39, useColors));
                        }
                        if (field.kind === "accessor") {
                            if (getters && field.getter) {
                                try {
                                    return render(
                                        fnCall(field.getter, current),
                                        remaining - 1,
                                        level + 1,
                                    );
                                } catch {
                                    return chargeText(
                                        colorize("[Getter: threw]", 36, 39, useColors),
                                    );
                                }
                            }
                            const getterText =
                                field.getter && field.setter
                                    ? "[Getter/Setter]"
                                    : field.getter
                                      ? "[Getter]"
                                      : "[Setter]";
                            return chargeText(colorize(getterText, 36, 39, useColors));
                        }
                        if (typeof field.value === "string") {
                            return chargeText(field.value);
                        }
                        return render(field.value, remaining - 1, level + 1);
                    }
                    out += renderErrorField(nameField);
                    if (!truncated) out += chargeText(": ");
                    if (!truncated) out += renderErrorField(messageField);
                    return out;
                }

                const typedName = typedArrayNameOf(current);
                if (typedName !== undefined) {
                    const entries = newList();
                    const length = typedArrayLengthGet(current);
                    const max = mathMin(length, limit);
                    for (let index = 0; index < max; index++) {
                        if (truncated) {
                            listPush(entries, truncatedMarker());
                            break;
                        }
                        listPush(entries, render(current[index], remaining - 1, level + 1));
                    }
                    if (!truncated && length > limit) {
                        listPush(
                            entries,
                            chargeText("... " + (length - limit) + " more item(s)"),
                        );
                    }
                    const label = typedName + "(" + length + ") ";
                    chargeRaw(label.length);
                    return label + collection("[", "]", entries, level);
                }

                if (isArray(current)) {
                    const entries = newList();
                    const length = current.length;
                    const max = mathMin(length, limit);
                    let empty = 0;
                    for (let index = 0; index < max; index++) {
                        if (truncated) {
                            listPush(entries, truncatedMarker());
                            break;
                        }
                        if (!hasOwn(current, index)) {
                            empty++;
                            continue;
                        }
                        const descriptor = readDescriptor(
                            getOwnPropertyDescriptor(current, index),
                            current,
                        );
                        if (descriptor.kind === "missing") {
                            empty++;
                            continue;
                        }
                        if (empty) {
                            listPush(
                                entries,
                                chargeText(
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
                                ),
                            );
                            empty = 0;
                        }
                        if (descriptor.kind === "accessor") {
                            const getter = descriptor.get;
                            const setter = descriptor.set;
                            if (getters && typeof getter === "function") {
                                try {
                                    let value;
                                    try {
                                        value = fnCall(getter, current);
                                    } catch {
                                        listPush(
                                            entries,
                                            chargeText(
                                                colorize("[Getter: threw]", 36, 39, useColors),
                                            ),
                                        );
                                        continue;
                                    }
                                    listPush(
                                        entries,
                                        render(value, remaining - 1, level + 1),
                                    );
                                } catch {
                                    listPush(
                                        entries,
                                        chargeText(
                                            colorize("[Getter: threw]", 36, 39, useColors),
                                        ),
                                    );
                                }
                            } else {
                                const getterText =
                                    typeof getter === "function" && typeof setter === "function"
                                        ? "[Getter/Setter]"
                                        : typeof getter === "function"
                                          ? "[Getter]"
                                          : "[Setter]";
                                listPush(
                                    entries,
                                    chargeText(colorize(getterText, 36, 39, useColors)),
                                );
                            }
                            continue;
                        }
                        listPush(
                            entries,
                            render(descriptor.value, remaining - 1, level + 1),
                        );
                    }
                    if (empty && !truncated) {
                        listPush(
                            entries,
                            chargeText(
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
                            ),
                        );
                    }
                    if (length > limit && !truncated) {
                        listPush(
                            entries,
                            chargeText("... " + (length - limit) + " more item(s)"),
                        );
                    }
                    return collection("[", "]", entries, level);
                }

                if (isMapValue(current)) {
                    const entries = newList();
                    const totalSize = mapSizeGet(current);
                    let count = 0;
                    const iterator = mapEntries(current);
                    while (count < limit && !truncated) {
                        const step = mapIteratorNext(iterator);
                        if (step.done) break;
                        const pair = step.value;
                        const keyText = render(pair[0], remaining - 1, level + 1);
                        const valueText = render(pair[1], remaining - 1, level + 1);
                        if (!truncated) chargeRaw(3);
                        listPush(entries, keyText + " => " + valueText);
                        count++;
                    }
                    if (truncated) {
                        listPush(entries, truncatedMarker());
                    } else if (totalSize > limit) {
                        listPush(
                            entries,
                            chargeText("... " + (totalSize - limit) + " more item(s)"),
                        );
                    }
                    const label = "Map(" + totalSize + ") ";
                    chargeRaw(label.length);
                    return label + collection("{", "}", entries, level);
                }

                if (isSetValue(current)) {
                    const entries = newList();
                    const totalSize = setSizeGet(current);
                    let count = 0;
                    const iterator = setValues(current);
                    while (count < limit && !truncated) {
                        const step = setIteratorNext(iterator);
                        if (step.done) break;
                        listPush(
                            entries,
                            render(step.value, remaining - 1, level + 1),
                        );
                        count++;
                    }
                    if (truncated) {
                        listPush(entries, truncatedMarker());
                    } else if (totalSize > limit) {
                        listPush(
                            entries,
                            chargeText("... " + (totalSize - limit) + " more item(s)"),
                        );
                    }
                    const label = "Set(" + totalSize + ") ";
                    chargeRaw(label.length);
                    return label + collection("{", "}", entries, level);
                }

                // Own-key discovery is O(own keys): JS has no bounded
                // own-key primitive, and walking prototypes to enumerate keys
                // would be forgeable. Rendered properties are still bounded by
                // `limit`, MAX_SORTED_INSPECT_KEYS, and the node/char budgets.
                let properties;
                let propertyTotal;
                if (sorted) {
                    properties = newList();
                    const all = showHidden ? ownKeys(current) : objectKeys(current);
                    const cap = mathMin(all.length, MAX_SORTED_INSPECT_KEYS);
                    for (let i = 0; i < cap; i++) listPush(properties, all[i]);
                    propertyTotal = all.length > cap ? -1 : properties.length;
                    properties = arraySort(properties, (left, right) => {
                        const leftSymbol = typeof left === "symbol";
                        const rightSymbol = typeof right === "symbol";
                        if (leftSymbol && rightSymbol) {
                            return compareCodeUnits(
                                symbolSortKey(left),
                                symbolSortKey(right),
                            );
                        }
                        if (leftSymbol) return 1;
                        if (rightSymbol) return -1;
                        return compareCodeUnits(left, right);
                    });
                } else if (showHidden) {
                    properties = ownKeys(current);
                    propertyTotal = properties.length;
                } else {
                    const all = objectKeys(current);
                    properties = newList();
                    const cap = mathMin(all.length, limit);
                    for (let i = 0; i < cap; i++) listPush(properties, all[i]);
                    propertyTotal = all.length > cap ? -1 : properties.length;
                }

                const entries = newList();
                const propLimit = mathMin(properties.length, limit);
                for (let i = 0; i < propLimit; i++) {
                    if (truncated) {
                        listPush(entries, truncatedMarker());
                        break;
                    }
                    const property = properties[i];
                    const remainingForProp = budgetRemaining();
                    if (remainingForProp <= 0) {
                        truncated = true;
                        listPush(entries, truncatedMarker());
                        break;
                    }
                    quoteOverflow.value = false;
                    const keyText = formatKey(property, remainingForProp, quoteOverflow);
                    const chargedKey = chargeText(keyText);
                    if (quoteOverflow.value || truncated) {
                        if (chargedKey !== "") listPush(entries, chargedKey);
                        truncated = true;
                        listPush(entries, truncatedMarker());
                        break;
                    }
                    const descriptor = getOwnPropertyDescriptor(current, property);
                    const field = readDescriptor(descriptor, current);
                    let propertyValue;
                    if (field.kind === "missing") {
                        propertyValue = chargeText(
                            colorize("undefined", 90, 39, useColors),
                        );
                    } else if (field.kind === "accessor") {
                        if (getters && typeof field.get === "function") {
                            try {
                                propertyValue = render(
                                    fnCall(field.get, current),
                                    remaining - 1,
                                    level + 1,
                                );
                            } catch {
                                propertyValue = chargeText(
                                    colorize("[Getter: threw]", 36, 39, useColors),
                                );
                            }
                        } else {
                            const getterText =
                                typeof field.get === "function" &&
                                typeof field.set === "function"
                                    ? "[Getter/Setter]"
                                    : typeof field.get === "function"
                                      ? "[Getter]"
                                      : "[Setter]";
                            propertyValue = chargeText(
                                colorize(getterText, 36, 39, useColors),
                            );
                        }
                    } else {
                        propertyValue = render(field.value, remaining - 1, level + 1);
                    }
                    if (!truncated) chargeRaw(2);
                    listPush(entries, chargedKey + ": " + propertyValue);
                }
                if (!truncated && propertyTotal === -1) {
                    listPush(entries, chargeText("... more item(s)"));
                } else if (!truncated && propertyTotal > limit) {
                    listPush(
                        entries,
                        chargeText("... " + (propertyTotal - limit) + " more item(s)"),
                    );
                }
                const ctorName = getSafeConstructorName(current);
                const prefix =
                    ctorName && ctorName !== "Object" && !truncated
                        ? chargeBounded([ctorName, " "], "", "")
                        : "";
                return prefix + collection("{", "}", entries, level);
            } finally {
                weakSetDelete(active, current);
            }
        }

        let out;
        try {
            out = render(value, depth, 0);
        } catch (error) {
            if (typeof error === "string") {
                const prefix = "[Thrown: ";
                const suffix = "]";
                const capacity = budgetRemaining() - prefix.length - suffix.length;
                if (capacity <= 0) {
                    truncated = true;
                    out = colorize("[Thrown]", 31, 39, useColors);
                } else {
                    let detail = error;
                    if (detail.length > capacity) {
                        detail = strSlice(detail, 0, capacity);
                        truncated = true;
                    }
                    out = colorize(prefix + detail + suffix, 31, 39, useColors);
                }
            } else {
                // Never read `.message`, coerce, or otherwise re-enter user code
                // from an exception handler: the thrown value may be hostile.
                out = colorize("[Thrown]", 31, 39, useColors);
            }
        }
        const marker = INSPECT_TRUNCATED_MARKER;
        if (maxChars <= 0) return "";
        if (truncated && strIndexOf(out, marker) === -1) {
            if (maxChars <= marker.length) {
                out = strSlice(marker, 0, maxChars);
            } else {
                const limit = maxChars - marker.length;
                out =
                    (out.length > limit ? strSlice(out, 0, limit) : out) +
                    marker;
            }
        } else if (out.length > maxChars) {
            if (maxChars <= marker.length) {
                out = strSlice(out, 0, maxChars);
            } else {
                out =
                    strSlice(out, 0, maxChars - marker.length) +
                    marker;
            }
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
        this.haveSeen = create(null);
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
        this.verbTruncated = false;
    }

    Printf.prototype.failOutputLimit = function failOutputLimit() {
        throw new NativeRangeError("formatted output exceeds the maximum length");
    };

    Printf.prototype.append = function append(text) {
        if (text.length === 0) return;
        if (this.buf.length + text.length > MAX_PRINTF_OUTPUT_CHARS) {
            throw new NativeRangeError("formatted output exceeds the maximum length");
        }
        this.buf += text;
    };

    Printf.prototype.doPrintf = function doPrintf() {
        const format = this.format;
        const length = format.length;
        while (this.i < length) {
            if (this.state === STATE_PASSTHROUGH) {
                const next = strIndexOf(format, "%", this.i);
                if (next === -1) {
                    this.append(strSlice(format, this.i));
                    this.i = length;
                    break;
                }
                if (next > this.i) {
                    this.append(strSlice(format, this.i, next));
                }
                this.i = next + 1;
                if (this.i < length && format[this.i] === "%") {
                    this.append("%");
                    this.i++;
                } else {
                    this.state = STATE_PERCENT;
                }
                continue;
            }
            const c = format[this.i];
            if (this.state === STATE_PERCENT) {
                if (c === "%") {
                    this.append("%");
                    this.state = STATE_PASSTHROUGH;
                    this.i++;
                } else {
                    this.handleFormat();
                    this.i++;
                }
                continue;
            }
            throw new NativeError("State " + this.state + " should be unreachable");
        }
        if (this.state !== STATE_PASSTHROUGH) {
            this.append("%!(NOVERB)");
            this.state = STATE_PASSTHROUGH;
        }

        let extras = false;
        let err = "%!(EXTRA";
        for (let i = 0; i !== this.haveSeen.length; ++i) {
            if (!this.haveSeen[i]) {
                extras = true;
                err += " '" + inspect(this.args[i]) + "'";
                if (err.length > MAX_PRINTF_OUTPUT_CHARS) {
                    throw new NativeRangeError("formatted output exceeds the maximum length");
                }
            }
        }
        err += ")";
        if (extras) {
            this.append(err);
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

    Printf.prototype.badWidthOrPrecision = function badWidthOrPrecision(kind, arg) {
        const remaining = MAX_PRINTF_OUTPUT_CHARS - this.buf.length;
        const prefix = "%!(BAD " + kind + " '";
        const suffix = "')";
        const overhead = prefix.length + suffix.length;
        if (remaining < overhead) this.failOutputLimit();
        if (remaining === overhead) return prefix + suffix;
        return prefix + boundedCoerceText(arg, remaining - overhead) + suffix;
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
                    this.tmpError = this.badWidthOrPrecision("WIDTH", arg);
                }
            } else if (arg < 0) {
                this.tmpError = this.badWidthOrPrecision("PREC", arg);
            } else {
                this.flags.precision = arg;
                if (arg > MAX_FORMAT_WIDTH) {
                    this.tmpError = this.badWidthOrPrecision("PREC", arg);
                }
            }
        } else {
            this.tmpError = this.badWidthOrPrecision(tmp, arg);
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

    Printf.prototype.handleLessThan = function handleLessThan(remaining) {
        const arg = this.args[this.argNum];
        if (!isArray(arg)) {
            throw new NativeError("Cannot handle less than '<' flag: 'arg' is not an array");
        }
        if (remaining <= 0) this.failOutputLimit();
        const length = arg.length;
        const denseLimit = mathMin(length, MAX_PRINTF_ARRAY_ITEMS);
        const scanPopulated = length > MAX_PRINTF_ARRAY_ITEMS;
        const itemBudget = mathMin(
            MAX_FORMAT_WIDTH - PRINTF_ARRAY_MARKER_RESERVE,
            mathMax(0, remaining - 8),
        );
        let str = "[ ";
        let appended = 0;
        let truncated = false;
        let stoppedAt = denseLimit;
        for (let i = 0; i < denseLimit; ++i) {
            const descriptor = getOwnPropertyDescriptor(arg, i);
            if (descriptor === undefined) continue;
            if (hasOwn(descriptor, "get") || hasOwn(descriptor, "set")) continue;
            if (scanPopulated && !hasOwn(descriptor, "value")) continue;
            const value = hasOwn(descriptor, "value") ? descriptor.value : undefined;
            const separator = appended === 0 ? "" : ", ";
            const space = itemBudget - str.length - separator.length;
            if (space <= 0) {
                truncated = true;
                stoppedAt = i;
                break;
            }
            this.verbTruncated = false;
            const item = this.formatVerbLimited(
                value,
                mathMin(space, remaining),
                remaining,
            );
            if (this.verbTruncated || str.length + separator.length + item.length > itemBudget) {
                truncated = true;
                stoppedAt = i;
                break;
            }
            str += separator;
            str += item;
            appended++;
        }
        if (!truncated && length > denseLimit) {
            truncated = true;
            stoppedAt = denseLimit;
        }
        if (truncated) {
            if (appended !== 0) str += ", ";
            str += "... " + (length - stoppedAt) + " more item(s)";
        }
        return str + " ]";
    };

    Printf.prototype.handleVerb = function handleVerb() {
        const verb = this.format[this.i];
        this.verb = verb || this.verb;
        if (verb === "%") {
            this.append("%");
            this.tmpError = undefined;
            this.state = STATE_PASSTHROUGH;
            return;
        }
        if (this.tmpError) {
            this.append(this.tmpError);
            this.tmpError = undefined;
            if (this.argNum < this.haveSeen.length) {
                this.haveSeen[this.argNum] = true;
            }
        } else if (this.args.length <= this.argNum) {
            this.append("%!(MISSING '" + verb + "')");
        } else {
            const arg = this.args[this.argNum];
            this.haveSeen[this.argNum] = true;
            const remaining = MAX_PRINTF_OUTPUT_CHARS - this.buf.length;
            if (this.flags.lessthan) {
                this.append(this.handleLessThan(remaining));
            } else {
                this.append(this.formatVerb(arg, remaining));
            }
        }
        this.argNum++;
        this.state = STATE_PASSTHROUGH;
    };

    Printf.prototype.formatVerbLimited = function formatVerbLimited(arg, maxChars, remaining) {
        const budget = mathMin(maxChars, remaining);
        if (budget <= 0) {
            this.verbTruncated = true;
            return "";
        }
        switch (this.verb) {
            case "s":
            case "T":
                return this.fmtStringLimited(
                    this.verb === "T" ? typeof arg : arg,
                    maxChars,
                    remaining,
                );
            case "v":
                return this.fmtVLimited(arg, maxChars, remaining);
            case "i":
                return this.fmtILimited(arg, false, maxChars, remaining);
            case "I":
                return this.fmtILimited(arg, true, maxChars, remaining);
            case "j":
                return this.fmtJLimited(arg, maxChars, remaining);
            case "x":
                return this.fmtHexLimited(arg, false, maxChars, remaining);
            case "X":
                return this.fmtHexLimited(arg, true, maxChars, remaining);
            case "d":
            case "b":
            case "o": {
                if (this.flags.width > budget) {
                    this.verbTruncated = true;
                    return "";
                }
                if (this.flags.precision !== -1 && this.flags.precision > budget) {
                    this.verbTruncated = true;
                    return "";
                }
                const radix = this.verb === "b" ? 2 : this.verb === "o" ? 8 : 10;
                if (typeof arg === "bigint") {
                    const negative = arg < 0;
                    const magnitude = negative ? -arg : arg;
                    const digits = formatBigIntIntegerText(
                        negative,
                        magnitude,
                        radix,
                        false,
                        this.flags,
                        budget,
                    );
                    if (digits === null) {
                        this.verbTruncated = true;
                        return "";
                    }
                    const padded = this.padNum(digits, negative, budget);
                    if (
                        padded.length > maxChars ||
                        padded.length > remaining ||
                        padded.length > budget
                    ) {
                        this.verbTruncated = true;
                        return "";
                    }
                    return padded;
                }
                if (typeof arg === "number" && numberIsFinite(arg) && numberIsInteger(arg)) {
                    const digits = formatNumberIntegerText(
                        arg,
                        radix,
                        false,
                        this.flags,
                        budget,
                    );
                    if (digits === null) {
                        this.verbTruncated = true;
                        return "";
                    }
                    const padded = this.padNum(digits, arg < 0, budget);
                    if (
                        padded.length > maxChars ||
                        padded.length > remaining ||
                        padded.length > budget
                    ) {
                        this.verbTruncated = true;
                        return "";
                    }
                    return padded;
                }
                const text = this.formatVerb(arg, budget);
                if (
                    text.length > maxChars ||
                    text.length > remaining ||
                    text.length > budget
                ) {
                    this.verbTruncated = true;
                    return "";
                }
                return text;
            }
            case "e":
            case "E":
            case "f":
            case "F":
            case "g":
            case "G": {
                if (this.flags.width > budget) {
                    this.verbTruncated = true;
                    return "";
                }
                if (this.flags.precision !== -1 && this.flags.precision > budget) {
                    this.verbTruncated = true;
                    return "";
                }
                const text = this.formatVerb(arg, budget);
                if (text.length > maxChars || text.length > remaining) {
                    this.verbTruncated = true;
                    return "";
                }
                return text;
            }
            default: {
                const text = this.formatVerb(arg, budget);
                if (text.length > maxChars || text.length > remaining) {
                    this.verbTruncated = true;
                    return "";
                }
                return text;
            }
        }
    };

    function goTypeName(value) {
        const kind = typeof value;
        if (kind === "number") return numberIsInteger(value) ? "int" : "float64";
        if (kind === "boolean") return "bool";
        if (kind === "bigint") return "bigint";
        if (kind === "string") return "string";
        if (kind === "symbol") return "symbol";
        if (value === null) return "null";
        if (value === undefined) return "undefined";
        return kind;
    }

    function goValueText(value, budget) {
        if (budget !== undefined && budget <= 0) return "";
        try {
            if (typeof value === "bigint") {
                const negative = value < 0;
                const magnitude = negative ? -value : value;
                if (budget !== undefined) {
                    const digitBudget = budget - (negative ? 2 : 1);
                    if (
                        digitBudget <= 0 ||
                        !bigintFitsDigits(magnitude, 10, digitBudget)
                    ) {
                        return clipWithBudget("<bigint too large>", budget);
                    }
                }
                return clipWithBudget(toNativeString(value) + "n", budget);
            }
            if (typeof value === "symbol") {
                return symbolLabel(value, budget, undefined);
            }
            if (typeof value === "number" && numberIsNaN(value)) {
                return clipWithBudget("NaN", budget);
            }
            if (typeof value === "string") {
                return clipWithBudget(value, budget);
            }
            return clipWithBudget(toNativeString(value), budget);
        } catch {
            return "?";
        }
    }

    function goVerbMarker(verb, value, remaining) {
        const typeName = goTypeName(value);
        const prefix = "%!" + verb + "(" + typeName + "=";
        const suffix = ")";
        const markerLength = prefix.length + suffix.length;
        if (remaining !== undefined && remaining <= markerLength) {
            return prefix + suffix;
        }
        const valueBudget =
            remaining === undefined ? undefined : remaining - markerLength;
        return prefix + goValueText(value, valueBudget) + suffix;
    }

    Printf.prototype.formatVerb = function formatVerb(arg, remaining) {
        switch (this.verb) {
            case "t":
                return this.pad(toNativeString(toNativeBoolean(arg)), remaining);
            case "b":
                return this.fmtNumber(arg, 2, false, remaining);
            case "c":
                return this.fmtNumberCodePoint(arg, remaining);
            case "d":
                return this.fmtNumber(arg, 10, false, remaining);
            case "o":
                return this.fmtNumber(arg, 8, false, remaining);
            case "x":
                return this.fmtHex(arg, false, remaining);
            case "X":
                return this.fmtHex(arg, true, remaining);
            case "e":
                return this.fmtFloatE(arg, false, remaining);
            case "E":
                return this.fmtFloatE(arg, true, remaining);
            case "f":
            case "F":
                return this.fmtFloatF(arg, remaining);
            case "g":
                return this.fmtFloatG(arg, false, remaining);
            case "G":
                return this.fmtFloatG(arg, true, remaining);
            case "s":
                return this.fmtString(arg, remaining);
            case "T":
                return this.fmtString(typeof arg, remaining);
            case "v":
                return this.fmtV(arg, remaining);
            case "j":
                return this.fmtJ(arg, remaining);
            case "i":
                return this.fmtI(arg, false, remaining);
            case "I":
                return this.fmtI(arg, true, remaining);
            default:
                return "%!(BAD VERB '" + this.verb + "')";
        }
    };

    Printf.prototype.pad = function pad(s, remaining, width) {
        const padWidth = width === undefined ? this.flags.width : width;
        const padding = this.flags.zero ? "0" : " ";
        if (padWidth <= 0) return s;
        if (padWidth > remaining) this.failOutputLimit();
        if (this.flags.dash) {
            return strPadEnd(s, padWidth, padding);
        }
        return strPadStart(s, padWidth, padding);
    };

    Printf.prototype.padNum = function padNum(nStr, neg, remaining) {
        let sign;
        if (neg) {
            sign = "-";
        } else if (this.flags.plus || this.flags.space) {
            sign = this.flags.plus ? "+" : " ";
        } else {
            sign = "";
        }
        const zero = this.flags.zero;
        const pad = zero ? "0" : " ";
        const len = zero ? this.flags.width - sign.length : this.flags.width;
        if (this.flags.width > remaining || len > remaining) this.failOutputLimit();
        let text = zero ? nStr : sign + nStr;
        if (text.length > remaining) this.failOutputLimit();

        if (len > 0) {
            if (this.flags.dash) {
                text = strPadEnd(text, len, pad);
            } else {
                text = strPadStart(text, len, pad);
            }
        }
        if (zero) {
            if (text.length + sign.length > remaining) this.failOutputLimit();
            text = sign + text;
        }
        return text;
    };

    Printf.prototype.fmtNumber = function fmtNumber(n, radix, upcase, remaining) {
        const verb = this.verb === "X" ? "X" : this.verb;
        if (typeof n === "bigint") {
            const negative = n < 0;
            const magnitude = negative ? -n : n;
            const text = formatBigIntIntegerText(
                negative,
                magnitude,
                radix,
                upcase,
                this.flags,
                remaining,
            );
            if (text === null) this.failOutputLimit();
            return this.padNum(text, negative, remaining);
        }
        if (typeof n !== "number" || !numberIsFinite(n) || !numberIsInteger(n)) {
            return goVerbMarker(verb, n, remaining);
        }
        const text = formatNumberIntegerText(
            n,
            radix,
            upcase,
            this.flags,
            remaining,
        );
        if (text === null) this.failOutputLimit();
        return this.padNum(text, n < 0, remaining);
    };

    Printf.prototype.fmtNumberCodePoint = function fmtNumberCodePoint(n, remaining) {
        if (
            typeof n !== "number" ||
            !numberIsInteger(n) ||
            n < 0 ||
            n > 0x10ffff ||
            (n >= 0xd800 && n <= 0xdfff)
        ) {
            return goVerbMarker("c", n, remaining);
        }
        return this.pad(fromCodePoint(n), remaining);
    };

    Printf.prototype.fmtFloatSpecial = function fmtFloatSpecial(n, remaining) {
        if (numberIsNaN(n)) {
            this.flags.zero = false;
            return this.padNum("NaN", false, remaining);
        }
        if (n === Infinity) {
            this.flags.zero = false;
            this.flags.plus = true;
            return this.padNum("Inf", false, remaining);
        }
        if (n === -Infinity) {
            this.flags.zero = false;
            return this.padNum("Inf", true, remaining);
        }
        return "";
    };

    Printf.prototype.roundFractionToPrecision = function roundFractionToPrecision(
        fractional,
        precision,
        remaining,
    ) {
        if (precision < 0) precision = 0;
        if (precision > remaining) this.failOutputLimit();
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

    Printf.prototype.fmtFloatE = function fmtFloatE(n, upcase, remaining) {
        if (typeof n !== "number") return goVerbMarker(upcase ? "E" : "e", n, remaining);
        const special = this.fmtFloatSpecial(n, remaining);
        if (special !== "") return special;

        const m = regexpExec(FLOAT_REGEXP, numberToExponential(n));
        if (!m) {
            throw new NativeError("Should be unreachable");
        }
        const precision =
            this.flags.precision !== -1 ? this.flags.precision : DEFAULT_PRECISION;
        const rounded = this.roundFractionToPrecision(
            m[F_FRACTIONAL] || "",
            precision,
            remaining,
        );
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
        if (val.length > remaining) this.failOutputLimit();
        return this.padNum(val, n < 0, remaining);
    };

    Printf.prototype.fmtFloatF = function fmtFloatF(n, remaining) {
        if (typeof n !== "number") return goVerbMarker("f", n, remaining);
        const special = this.fmtFloatSpecial(n, remaining);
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
        const rounded = this.roundFractionToPrecision(fractional, precision, remaining);
        fractional = rounded[0];
        if (rounded[1]) {
            dig = toNativeString(numberParseInt(dig, 10) + 1);
        }
        const text = dig + "." + fractional;
        if (text.length > remaining) this.failOutputLimit();
        return this.padNum(text, n < 0, remaining);
    };

    Printf.prototype.fmtFloatG = function fmtFloatG(n, upcase, remaining) {
        if (typeof n !== "number") return goVerbMarker(upcase ? "G" : "g", n, remaining);
        const special = this.fmtFloatSpecial(n, remaining);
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
            nStr = this.fmtFloatF(n, remaining);
            if (!this.flags.sharp) {
                nStr = trimTrailingDotZeros(nStr);
            }
        } else {
            this.flags.precision = P - 1;
            nStr = this.fmtFloatE(n, false, remaining);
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

    Printf.prototype.fmtString = function fmtString(s, remaining) {
        if (remaining <= 0) this.failOutputLimit();
        const precision = this.flags.precision;
        let str;
        if (typeof s === "string") {
            str = s;
        } else if (typeof s === "bigint") {
            str = bigintDecimalText(s, remaining);
            if (str === undefined) this.failOutputLimit();
        } else if (typeof s === "symbol") {
            const limit = precision !== -1 ? precision * 2 : remaining + 1;
            str = symbolRawPrefix(s, limit);
            if (precision === -1 && str.length > remaining) this.failOutputLimit();
        } else {
            str = toNativeString(s);
            if (precision === -1 && str.length > remaining) this.failOutputLimit();
        }
        if (precision !== -1) {
            str = sliceAnsiVisible(str, precision, remaining);
            if (str.length > remaining) this.failOutputLimit();
        } else if (str.length > remaining) {
            this.failOutputLimit();
        }
        const visible = stripAnsiCode(str);
        if (visible.length !== str.length) {
            this.flags.width += str.length - visible.length;
        }
        return this.pad(str, remaining);
    };

    Printf.prototype.fmtStringLimited = function fmtStringLimited(s, maxChars, remaining) {
        const budget = mathMin(maxChars, remaining);
        if (budget <= 0) {
            this.verbTruncated = true;
            return "";
        }
        const precision = this.flags.precision;
        let str;
        if (typeof s === "string") {
            str = s;
        } else if (typeof s === "bigint") {
            str = bigintDecimalText(s, budget);
            if (str === undefined) {
                this.verbTruncated = true;
                return "";
            }
        } else if (typeof s === "symbol") {
            const limit = precision !== -1 ? precision * 2 : budget + 1;
            str = symbolRawPrefix(s, limit);
            if (precision === -1 && str.length > budget) {
                this.verbTruncated = true;
                return "";
            }
        } else {
            str = toNativeString(s);
            if (precision === -1 && str.length > budget) {
                this.verbTruncated = true;
                return "";
            }
        }
        if (precision !== -1) {
            try {
                str = sliceAnsiVisible(str, precision, budget);
            } catch (error) {
                if (error instanceof NativeRangeError) {
                    this.verbTruncated = true;
                    return "";
                }
                throw error;
            }
        }
        if (
            str.length > maxChars ||
            str.length > remaining ||
            str.length > budget ||
            this.flags.width > maxChars ||
            this.flags.width > remaining ||
            this.flags.width > budget
        ) {
            this.verbTruncated = true;
            return "";
        }
        const visible = stripAnsiCode(str);
        const adjustedWidth = this.flags.width + (str.length - visible.length);
        if (
            adjustedWidth > maxChars ||
            adjustedWidth > remaining ||
            adjustedWidth > budget
        ) {
            this.verbTruncated = true;
            return "";
        }
        return this.pad(str, budget, adjustedWidth);
    };

    Printf.prototype.fmtHex = function fmtHex(val, upper, remaining) {
        switch (typeof val) {
            case "number":
            case "bigint":
                return this.fmtNumber(val, 16, upper, remaining);
            case "string": {
                const sharp = this.flags.sharp && val.length !== 0;
                const prefixLen = sharp ? 2 : 0;
                const prec = this.flags.precision;
                const end = prec !== -1 ? mathMin(prec, val.length) : val.length;
                const sepLen = this.flags.space ? (sharp ? 3 : 1) : 0;
                const encodedLen =
                    prefixLen + end * 2 + (end > 1 ? (end - 1) * sepLen : 0);
                if (encodedLen > remaining || this.flags.width > remaining) {
                    this.failOutputLimit();
                }
                let hex = sharp ? "0x" : "";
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
                return this.pad(hex, remaining);
            }
            default:
                return goVerbMarker(upper ? "X" : "x", val, remaining);
        }
    };

    Printf.prototype.fmtHexLimited = function fmtHexLimited(val, upper, maxChars, remaining) {
        const budget = mathMin(maxChars, remaining);
        if (budget <= 0) {
            this.verbTruncated = true;
            return "";
        }
        switch (typeof val) {
            case "number":
            case "bigint": {
                if (this.flags.width > budget) {
                    this.verbTruncated = true;
                    return "";
                }
                if (this.flags.precision !== -1 && this.flags.precision > budget) {
                    this.verbTruncated = true;
                    return "";
                }
                if (typeof val === "bigint") {
                    const negative = val < 0;
                    const magnitude = negative ? -val : val;
                    const digits = formatBigIntIntegerText(
                        negative,
                        magnitude,
                        16,
                        upper,
                        this.flags,
                        budget,
                    );
                    if (digits === null) {
                        this.verbTruncated = true;
                        return "";
                    }
                    const padded = this.padNum(digits, negative, budget);
                    if (
                        padded.length > maxChars ||
                        padded.length > remaining ||
                        padded.length > budget
                    ) {
                        this.verbTruncated = true;
                        return "";
                    }
                    return padded;
                }
                if (numberIsFinite(val) && numberIsInteger(val)) {
                    const digits = formatNumberIntegerText(
                        val,
                        16,
                        upper,
                        this.flags,
                        budget,
                    );
                    if (digits === null) {
                        this.verbTruncated = true;
                        return "";
                    }
                    const padded = this.padNum(digits, val < 0, budget);
                    if (
                        padded.length > maxChars ||
                        padded.length > remaining ||
                        padded.length > budget
                    ) {
                        this.verbTruncated = true;
                        return "";
                    }
                    return padded;
                }
                const marker = goVerbMarker(upper ? "X" : "x", val, budget);
                if (
                    marker.length > maxChars ||
                    marker.length > remaining ||
                    marker.length > budget
                ) {
                    this.verbTruncated = true;
                    return "";
                }
                return marker;
            }
            case "string": {
                const sharp = this.flags.sharp && val.length !== 0;
                const prefixLen = sharp ? 2 : 0;
                const prec = this.flags.precision;
                const end = prec !== -1 ? mathMin(prec, val.length) : val.length;
                const sepLen = this.flags.space ? (sharp ? 3 : 1) : 0;
                const encodedLen =
                    prefixLen + end * 2 + (end > 1 ? (end - 1) * sepLen : 0);
                if (encodedLen > budget || this.flags.width > budget) {
                    this.verbTruncated = true;
                    return "";
                }
                let hex = sharp ? "0x" : "";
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
                return this.pad(hex, budget);
            }
            default: {
                const text = this.fmtHex(val, upper, budget);
                if (
                    text.length > maxChars ||
                    text.length > remaining ||
                    text.length > budget
                ) {
                    this.verbTruncated = true;
                    return "";
                }
                return text;
            }
        }
    };

    Printf.prototype.fmtV = function fmtV(val, remaining) {
        if (remaining <= 0) this.failOutputLimit();
        if (this.flags.sharp) {
            const options = create(null);
            if (this.flags.precision !== -1) {
                options.depth = this.flags.precision;
            }
            options.maxChars = remaining;
            const text = inspect(val, options);
            if (text.length > remaining) this.failOutputLimit();
            return this.pad(text, remaining);
        }
        const p = this.flags.precision;
        let text;
        if (typeof val === "string") {
            text = val;
        } else if (typeof val === "bigint") {
            text = bigintDecimalText(val, remaining);
            if (text === undefined) this.failOutputLimit();
        } else if (typeof val === "symbol") {
            text = symbolRawPrefix(val, p !== -1 ? p : remaining + 1);
        } else {
            text = toNativeString(val);
            if (p === -1 && text.length > remaining) this.failOutputLimit();
        }
        if (p !== -1) text = strSlice(text, 0, p);
        if (text.length > remaining) this.failOutputLimit();
        return this.pad(text, remaining);
    };

    Printf.prototype.fmtVLimited = function fmtVLimited(val, maxChars, remaining) {
        const budget = mathMin(maxChars, remaining);
        if (budget <= 0) {
            this.verbTruncated = true;
            return "";
        }
        if (this.flags.sharp) {
            const options = create(null);
            if (this.flags.precision !== -1) {
                options.depth = this.flags.precision;
            }
            options.maxChars = budget;
            const text = inspect(val, options);
            if (text.length > budget || this.flags.width > budget) {
                this.verbTruncated = true;
                return "";
            }
            return this.pad(text, budget);
        }
        const p = this.flags.precision;
        let text;
        if (typeof val === "string") {
            text = val;
        } else if (typeof val === "bigint") {
            text = bigintDecimalText(val, budget);
            if (text === undefined) {
                this.verbTruncated = true;
                return "";
            }
        } else if (typeof val === "symbol") {
            text = symbolRawPrefix(val, p !== -1 ? p : budget + 1);
        } else {
            text = toNativeString(val);
            if (p === -1 && text.length > budget) {
                this.verbTruncated = true;
                return "";
            }
        }
        if (p !== -1) text = strSlice(text, 0, p);
        if (text.length > budget || this.flags.width > budget) {
            this.verbTruncated = true;
            return "";
        }
        return this.pad(text, budget);
    };

    const MAX_BOUNDED_JSON_DEPTH = 32;
    const MAX_JSON_PROP_VISITS = 4096;
    const JSON_VALUE_APPENDED = 0;
    const JSON_VALUE_SKIPPED = 1;
    const JSON_VALUE_TRUNCATED = 2;
    const JSON_VALUE_NOT_BOXED = 3;

    function jsonResolveValue(value, key) {
        if (
            value !== null &&
            (typeof value === "object" ||
                typeof value === "function" ||
                typeof value === "bigint")
        ) {
            const toJSON = value.toJSON;
            if (typeof toJSON === "function") {
                return fnCall(toJSON, value, key);
            }
        }
        return value;
    }

    function jsonIsOmittable(value) {
        const kind = typeof value;
        return value === undefined || kind === "function" || kind === "symbol";
    }

    function jsonAppend(state, text) {
        if (text.length > state.remaining) return false;
        if (text.length !== 0) {
            listPush(state.parts, text);
            state.remaining -= text.length;
        }
        return true;
    }

    // Rendered JSON output and visited properties are bounded. Discovering
    // the keys of a plain object still costs O(own keys) because `Object.keys`
    // is the only non-prototype-walking key primitive JS provides; the visit
    // budget truncates rendering after MAX_JSON_PROP_VISITS entries. Arrays
    // use a bounded index loop as well.
    function jsonChargeVisit(state) {
        if (state.propVisits >= MAX_JSON_PROP_VISITS) return false;
        state.propVisits++;
        return true;
    }

    function jsonAppendString(state, value) {
        if (value.length + 2 > state.remaining) return false;
        if (!jsonAppend(state, '"')) return false;
        let segmentStart = 0;
        for (let i = 0; i < value.length; ++i) {
            const code = charCodeAt(value, i);
            let escaped;
            if (code === 0x22) escaped = '\\"';
            else if (code === 0x5c) escaped = "\\\\";
            else if (code === 0x08) escaped = "\\b";
            else if (code === 0x0c) escaped = "\\f";
            else if (code === 0x0a) escaped = "\\n";
            else if (code === 0x0d) escaped = "\\r";
            else if (code === 0x09) escaped = "\\t";
            else if (code < 0x20) {
                escaped = "\\u00" + (code < 0x10 ? "0" : "") + numberToString(code, 16);
            } else if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < value.length ? charCodeAt(value, i + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    i++;
                    continue;
                }
                escaped = "\\u" + numberToString(code, 16);
            } else if (code >= 0xdc00 && code <= 0xdfff) {
                escaped = "\\u" + numberToString(code, 16);
            } else {
                continue;
            }
            if (i > segmentStart && !jsonAppend(state, strSlice(value, segmentStart, i))) {
                return false;
            }
            if (!jsonAppend(state, escaped)) return false;
            segmentStart = i + 1;
        }
        if (
            segmentStart < value.length &&
            !jsonAppend(state, strSlice(value, segmentStart, value.length))
        ) {
            return false;
        }
        return jsonAppend(state, '"');
    }

    function jsonAppendNumber(state, value) {
        const text = numberIsFinite(value)
            ? objectIs(value, -0)
                ? "0"
                : toNativeString(value)
            : "null";
        return jsonAppend(state, text) ? JSON_VALUE_APPENDED : JSON_VALUE_TRUNCATED;
    }

    function jsonBrandValueOf(valueOf, value) {
        if (valueOf === undefined) return undefined;
        try {
            return valueOf(value);
        } catch {
            return undefined;
        }
    }

    function jsonAppendUnboxed(state, value) {
        const unboxedNumber = jsonBrandValueOf(numberValueOf, value);
        if (unboxedNumber !== undefined) {
            // ECMA-262 SerializeJSONProperty step 4: boxed Number values are
            // coerced with ToNumber, invoking any custom valueOf/toString.
            const coercedNumber = +value;
            return jsonAppendNumber(state, coercedNumber);
        }
        const unboxedString = jsonBrandValueOf(stringValueOf, value);
        if (unboxedString !== undefined) {
            // ECMA-262 SerializeJSONProperty step 4: boxed String values are
            // coerced with ToString, invoking any custom toString/valueOf.
            const coercedString = toNativeString(value);
            return jsonAppendString(state, coercedString)
                ? JSON_VALUE_APPENDED
                : JSON_VALUE_TRUNCATED;
        }
        const unboxedBoolean = jsonBrandValueOf(booleanValueOf, value);
        if (unboxedBoolean !== undefined) {
            return jsonAppend(state, unboxedBoolean ? "true" : "false")
                ? JSON_VALUE_APPENDED
                : JSON_VALUE_TRUNCATED;
        }
        if (jsonBrandValueOf(bigintValueOf, value) !== undefined) {
            throw new NativeTypeError("Do not know how to serialize a BigInt");
        }
        return JSON_VALUE_NOT_BOXED;
    }

    function jsonAppendResolved(state, value, depth) {
        if (jsonIsOmittable(value)) return JSON_VALUE_SKIPPED;
        const kind = typeof value;
        if (kind === "string") {
            return jsonAppendString(state, value)
                ? JSON_VALUE_APPENDED
                : JSON_VALUE_TRUNCATED;
        }
        if (kind === "number") return jsonAppendNumber(state, value);
        if (kind === "boolean") {
            return jsonAppend(state, value ? "true" : "false")
                ? JSON_VALUE_APPENDED
                : JSON_VALUE_TRUNCATED;
        }
        if (kind === "bigint") {
            throw new NativeTypeError("Do not know how to serialize a BigInt");
        }
        if (value === null) {
            return jsonAppend(state, "null") ? JSON_VALUE_APPENDED : JSON_VALUE_TRUNCATED;
        }
        if (isArray(value)) {
            if (depth >= MAX_BOUNDED_JSON_DEPTH) return JSON_VALUE_TRUNCATED;
            if (weakSetHas(state.active, value)) {
                throw new NativeTypeError("Converting circular structure to JSON");
            }
            weakSetAdd(state.active, value);
            try {
                if (!jsonAppend(state, "[")) return JSON_VALUE_TRUNCATED;
                const length = value.length;
                for (let i = 0; i < length; ++i) {
                    if (!jsonChargeVisit(state)) return JSON_VALUE_TRUNCATED;
                    if (i > 0 && !jsonAppend(state, ",")) return JSON_VALUE_TRUNCATED;
                    const resolved = jsonResolveValue(value[i], toNativeString(i));
                    const status = jsonAppendResolved(state, resolved, depth + 1);
                    if (status === JSON_VALUE_TRUNCATED) return JSON_VALUE_TRUNCATED;
                    if (status === JSON_VALUE_SKIPPED) {
                        if (!jsonAppend(state, "null")) return JSON_VALUE_TRUNCATED;
                    }
                }
                return jsonAppend(state, "]")
                    ? JSON_VALUE_APPENDED
                    : JSON_VALUE_TRUNCATED;
            } finally {
                weakSetDelete(state.active, value);
            }
        }
        const boxedStatus = jsonAppendUnboxed(state, value);
        if (boxedStatus !== JSON_VALUE_NOT_BOXED) return boxedStatus;
        if (depth >= MAX_BOUNDED_JSON_DEPTH) return JSON_VALUE_TRUNCATED;
        if (weakSetHas(state.active, value)) {
            throw new NativeTypeError("Converting circular structure to JSON");
        }
        weakSetAdd(state.active, value);
        try {
            if (!jsonAppend(state, "{")) return JSON_VALUE_TRUNCATED;
            let appended = 0;
            // O(own keys) discovery; rendered entries are bounded by the
            // visit/remaining-character budgets below.
            const keys = objectKeys(value);
            for (let keyIndex = 0; keyIndex < keys.length; keyIndex++) {
                if (!jsonChargeVisit(state)) return JSON_VALUE_TRUNCATED;
                const propKey = keys[keyIndex];
                const propValue = jsonResolveValue(value[propKey], propKey);
                if (jsonIsOmittable(propValue)) continue;
                if (appended !== 0 && !jsonAppend(state, ",")) {
                    return JSON_VALUE_TRUNCATED;
                }
                if (!jsonAppendString(state, propKey)) return JSON_VALUE_TRUNCATED;
                if (!jsonAppend(state, ":")) return JSON_VALUE_TRUNCATED;
                const status = jsonAppendResolved(state, propValue, depth + 1);
                if (status !== JSON_VALUE_APPENDED) return JSON_VALUE_TRUNCATED;
                appended++;
            }
            return jsonAppend(state, "}") ? JSON_VALUE_APPENDED : JSON_VALUE_TRUNCATED;
        } finally {
            weakSetDelete(state.active, value);
        }
    }

    Printf.prototype.fmtJLimited = function fmtJLimited(val, maxChars, remaining) {
        const budget = mathMin(maxChars, remaining);
        if (budget <= 0) {
            this.verbTruncated = true;
            return "";
        }
        const resolved = jsonResolveValue(val, "");
        if (jsonIsOmittable(resolved)) {
            if (budget < 9) {
                this.verbTruncated = true;
                return "";
            }
            return "undefined";
        }
        const state = {
            parts: newList(),
            remaining: budget,
            active: new makeWeakSet(),
            propVisits: 0,
        };
        if (jsonAppendResolved(state, resolved, 0) !== JSON_VALUE_APPENDED) {
            this.verbTruncated = true;
            return "";
        }
        return arrayJoin(state.parts, "");
    };

    Printf.prototype.fmtJ = function fmtJ(val, remaining) {
        if (remaining <= 0) this.failOutputLimit();
        let raw;
        try {
            const resolved = jsonResolveValue(val, "");
            if (jsonIsOmittable(resolved)) {
                raw = "undefined";
            } else {
                const state = {
                    parts: newList(),
                    remaining: mathMin(MAX_BOUNDED_JSON_CHARS, remaining),
                    active: new makeWeakSet(),
                    propVisits: 0,
                };
                if (jsonAppendResolved(state, resolved, 0) !== JSON_VALUE_APPENDED) {
                    return "%!j(truncated)";
                }
                raw = arrayJoin(state.parts, "");
            }
        } catch (error) {
            let reason = "error";
            let message = "";
            try {
                message = toNativeString(error && error.message);
            } catch {
                message = "";
            }
            const lower = strToLowerCase(message);
            if (strIndexOf(lower, "circular") !== -1) reason = "circular";
            else if (strIndexOf(lower, "bigint") !== -1) reason = "bigint";
            return "%!j(" + reason + ")";
        }
        return this.pad(raw, remaining);
    };

    Printf.prototype.fmtI = function fmtI(val, compact, remaining) {
        if (remaining <= 0) this.failOutputLimit();
        const options = create(null);
        options.colors = detectColorEnabled();
        options.compact = compact;
        options.depth = INSPECT_PRINTF_DEPTH;
        options.iterableLimit = Infinity;
        options.maxChars = remaining;
        const text = inspect(val, options);
        if (text.length > remaining) this.failOutputLimit();
        return text;
    };

    Printf.prototype.fmtILimited = function fmtILimited(val, compact, maxChars, remaining) {
        const budget = mathMin(maxChars, remaining);
        if (budget <= 0) {
            this.verbTruncated = true;
            return "";
        }
        const options = create(null);
        options.colors = detectColorEnabled();
        options.compact = compact;
        options.depth = INSPECT_PRINTF_DEPTH;
        options.iterableLimit = Infinity;
        options.maxChars = budget;
        const text = inspect(val, options);
        if (text.length > budget) {
            this.verbTruncated = true;
            return "";
        }
        return text;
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

    function joinArgsRaw(args) {
        let out = "";
        for (let i = 0; i < args.length; i++) {
            out += toNativeString(args[i]);
        }
        return out;
    }

    function joinArgsSpaced(args) {
        let out = "";
        for (let i = 0; i < args.length; i++) {
            if (i !== 0) out += " ";
            out += toNativeString(args[i]);
        }
        return out;
    }

    function print() {
        if (arguments.length === 0) return;
        writeStdout(joinArgsRaw(arguments));
    }

    function write() {
        if (arguments.length === 0) return;
        writeStdout(joinArgsRaw(arguments));
    }

    function echo() {
        if (arguments.length === 0) {
            writeStdout("\n");
            return;
        }
        writeStdout(joinArgsSpaced(arguments) + "\n");
    }

    function writeLine() {
        if (arguments.length === 0) {
            writeStdout("\n");
            return;
        }
        writeStdout(joinArgsSpaced(arguments) + "\n");
    }

    function eprint() {
        if (arguments.length === 0) return;
        writeStderr(joinArgsRaw(arguments));
    }

    function eprintf(format) {
        if (typeof format !== "string") {
            throw new NativeTypeError("format must be a string");
        }
        const args = arraySlice(arguments, 1);
        const formatter = new Printf(format, args);
        writeStderr(formatter.doPrintf());
    }

    function callerError(message, factory) {
        const error = new NativeError(message);
        if (typeof NativeError.captureStackTrace === "function") {
            NativeError.captureStackTrace(error, factory);
        } else {
            try {
                const raw = error.stack;
                if (typeof raw === "string") {
                    const lines = raw.split("\n");
                    const kept = newList();
                    for (let i = 0; i < lines.length; i++) {
                        if (i > 0 && strIndexOf(lines[i], "errorf") !== -1) continue;
                        listPush(kept, lines[i]);
                    }
                    error.stack = arrayJoin(kept, "\n");
                }
            } catch {
                // Keep the engine's original stack when it is not writable.
            }
        }
        return error;
    }

    function errorf(format) {
        if (typeof format !== "string") {
            throw new NativeTypeError("format must be a string");
        }
        const args = arraySlice(arguments, 1);
        const formatter = new Printf(format, args);
        return callerError(formatter.doPrintf(), errorf);
    }

    function eerrorf(format) {
        if (typeof format !== "string") {
            throw new NativeTypeError("format must be a string");
        }
        const args = arraySlice(arguments, 1);
        const formatter = new Printf(format, args);
        return callerError(formatter.doPrintf(), eerrorf);
    }

    // -------------------------------------------------------------------------
    // bytes
    // -------------------------------------------------------------------------

    const LOCALE_SUPPORTS_FRACTION_DIGITS =
        numberToLocaleString(1, "en-US", { minimumFractionDigits: 2 }) === "1.00";
    const LOCALE_SUPPORTS_SEPARATORS =
        numberToLocaleString(1000.5, "de-DE") === "1.000,5";
    const LOCALE_TAG_REGEXP = /^[A-Za-z]{2,8}(?:-[A-Za-z0-9]{1,8})*$/;

    function validateLocaleTag(tag) {
        if (typeof tag !== "string") {
            throw new NativeTypeError("locale must be a string or string array");
        }
        if (regexpExec(LOCALE_TAG_REGEXP, tag) === null) {
            throw new NativeRangeError("Invalid language tag: " + tag);
        }
    }

    function validateLocaleArgument(locale) {
        if (typeof locale === "string") {
            validateLocaleTag(locale);
            return;
        }
        if (isArray(locale)) {
            if (locale.length === 0) {
                throw new NativeRangeError("Invalid language tag: empty locale list");
            }
            for (let i = 0; i < locale.length; i++) validateLocaleTag(locale[i]);
        }
    }

    function decimalSeparatorFor(locale) {
        let tag = "";
        if (typeof locale === "string") tag = locale;
        else if (isArray(locale) && locale.length > 0) tag = locale[0];
        let language = strToLowerCase(tag);
        for (let i = 0; i < language.length; i++) {
            if (charCodeAt(language, i) === 0x2d) language = strSlice(language, 0, i);
        }
        if (
            language === "de" || language === "fr" || language === "es" ||
            language === "it" || language === "pt" || language === "nl" ||
            language === "ru" || language === "pl" || language === "sv" ||
            language === "no" || language === "da" || language === "fi" ||
            language === "tr" || language === "id" || language === "vi" ||
            language === "cs" || language === "sk" || language === "hu" ||
            language === "ro" || language === "bg" || language === "uk" ||
            language === "el" || language === "he" || language === "ar"
        ) {
            return ",";
        }
        return ".";
    }

    function replaceDecimalSeparator(text, separator) {
        if (separator === ".") return text;
        const dot = strIndexOf(text, ".");
        if (dot === -1) return text;
        return strSlice(text, 0, dot) + separator + strSlice(text, dot + 1);
    }

    function formatFixedFraction(num, options, decimalSeparator) {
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
        return replaceDecimalSeparator(str, decimalSeparator || ".");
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
            validateLocaleArgument(locale);
            if (LOCALE_SUPPORTS_SEPARATORS) {
                return numberToLocaleString(num, locale, options);
            }
            return formatFixedFraction(
                num,
                options === undefined ? create(null) : options,
                decimalSeparatorFor(locale),
            );
        }
        if (locale === true) {
            if (LOCALE_SUPPORTS_SEPARATORS) {
                return numberToLocaleString(num, undefined, options);
            }
            return formatFixedFraction(
                num,
                options === undefined ? create(null) : options,
                ".",
            );
        }
        if (options !== undefined) {
            return formatFixedFraction(num, options, ".");
        }
        return numberToString(num);
    }

    function formatSmallValue(value) {
        if (value === 0) return "0";
        const exponent = mathFloor(mathLog10(value));
        const decimals = mathMax(0, mathMin(20, -exponent + 2));
        let text = numberToFixed(value, decimals);
        const dot = strIndexOf(text, ".");
        if (dot !== -1) {
            let end = text.length;
            while (end > dot + 1 && charCodeAt(text, end - 1) === 48) end--;
            if (end === dot + 1) end = dot;
            if (end < text.length) text = strSlice(text, 0, end);
        }
        return text;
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
        if (typeof locale === "string" || isArray(locale)) {
            validateLocaleArgument(locale);
        }
        const minFrac = ownOpt(opts, "minimumFractionDigits");
        const maxFrac = ownOpt(opts, "maximumFractionDigits");

        const units = (bits ? "b" : "B") + "kMGTPEZY";
        if (signed && num === 0) return " 0 " + units[0];

        const prefix = num < 0 ? "-" : signed ? "+" : "";
        let value = mathAbs(num);
        const localeOptions = getBytesLocaleOptions(minFrac, maxFrac);
        const base = binary ? 1024 : 1000;

        if (value < 1) {
            let text;
            if (locale === undefined && localeOptions === undefined) {
                text = formatSmallValue(value);
            } else {
                text = formatBytesLocale(value, locale, localeOptions);
            }
            return prefix + text + " " + units[0];
        }

        let exponent = mathMin(
            mathFloor(mathLog(value) / (binary ? mathLog(1024) : mathLog(1000))),
            units.length - 1,
        );
        value /= mathPow(base, exponent);
        if (!localeOptions) {
            value = toNativeNumber(numberToPrecision(value, 3));
            if (value >= base && exponent < units.length - 1) {
                exponent += 1;
                value /= base;
            }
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
        const totalNanoseconds = mathRound(value * 1e6);
        if (numberIsSafeInteger(totalNanoseconds)) {
            let rest = totalNanoseconds;
            const nanoseconds = rest % 1000;
            rest = (rest - nanoseconds) / 1000;
            const microseconds = rest % 1000;
            rest = (rest - microseconds) / 1000;
            const millis = rest % 1000;
            rest = (rest - millis) / 1000;
            const seconds = rest % 60;
            rest = (rest - seconds) / 60;
            const minutes = rest % 60;
            rest = (rest - minutes) / 60;
            const hours = rest % 24;
            const days = (rest - hours) / 24;
            return [
                { unit: "days", value: days },
                { unit: "hours", value: hours },
                { unit: "minutes", value: minutes },
                { unit: "seconds", value: seconds },
                { unit: "milliseconds", value: millis },
                { unit: "microseconds", value: microseconds },
                { unit: "nanoseconds", value: nanoseconds },
            ];
        }
        const whole = mathTrunc(value);
        const frac = value - whole;
        let microseconds = 0;
        let nanoseconds = 0;
        if (frac > 0) {
            const fraction = numberToFixed(frac, 7);
            microseconds = toNativeNumber(strSlice(fraction, 2, 5));
            nanoseconds = toNativeNumber(strSlice(fraction, 5, 8));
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
                const items = newList();
                for (let i = 0; i < parts.length; i++) {
                    const part = parts[i];
                    if (!ignoreZero || part.value) {
                        listPush(items, part.value + DURATION_NARROW_UNITS[part.unit]);
                    }
                }
                return arrayJoin(items, " ");
            }
            case "full": {
                const items = newList();
                for (let i = 0; i < parts.length; i++) {
                    const part = parts[i];
                    if (!ignoreZero || part.value) {
                        listPush(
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
                const result = newList();
                for (let i = 0; i < parts.length; i++) {
                    const part = parts[i];
                    const width =
                        part.unit === "milliseconds" ||
                        part.unit === "microseconds" ||
                        part.unit === "nanoseconds"
                            ? 3
                            : 2;
                    listPush(result, strPadStart(toNativeString(part.value), width, "0"));
                }
                if (ignoreZero) {
                    while (
                        result.length > 1 &&
                        !toNativeNumber(result[result.length - 1])
                    ) {
                        listPop(result);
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
    const fnEerrorf = freeze(eerrorf);
    const fnEprint = freeze(eprint);
    const fnEprintf = freeze(eprintf);
    const fnErrorf = freeze(errorf);
    const fnInspect = freeze(inspect);
    const fnPrint = freeze(print);
    const fnPrintf = freeze(printf);
    const fnSetNoColor = freeze(setNoColor);
    const fnSprintf = freeze(sprintf);
    const fnStripAnsiCode = freeze(stripAnsiCode);
    const fnWrite = freeze(write);
    const fnWriteLine = freeze(writeLine);
    const fnFormatBytes = freeze(formatBytes);
    const fnFormatDuration = freeze(formatDuration);

    const fmtMod = create(null);
    fmtMod.echo = fnEcho;
    fmtMod.echof = fnEchof;
    fmtMod.eerrorf = fnEerrorf;
    fmtMod.eprint = fnEprint;
    fmtMod.eprintf = fnEprintf;
    fmtMod.errorf = fnErrorf;
    fmtMod.formatBytes = fnFormatBytes;
    fmtMod.formatDuration = fnFormatDuration;
    fmtMod.inspect = fnInspect;
    fmtMod.print = fnPrint;
    fmtMod.printf = fnPrintf;
    fmtMod.setNoColor = fnSetNoColor;
    fmtMod.sprintf = fnSprintf;
    fmtMod.stripAnsiCode = fnStripAnsiCode;
    fmtMod.write = fnWrite;
    fmtMod.writeLine = fnWriteLine;

    const printfMod = create(null);
    printfMod.echo = fnEcho;
    printfMod.echof = fnEchof;
    printfMod.eerrorf = fnEerrorf;
    printfMod.eprint = fnEprint;
    printfMod.eprintf = fnEprintf;
    printfMod.errorf = fnErrorf;
    printfMod.print = fnPrint;
    printfMod.printf = fnPrintf;
    printfMod.setNoColor = fnSetNoColor;
    printfMod.sprintf = fnSprintf;
    printfMod.write = fnWrite;
    printfMod.writeLine = fnWriteLine;

    const inspectMod = create(null);
    inspectMod.inspect = fnInspect;
    inspectMod.setNoColor = fnSetNoColor;

    const stripAnsiCodeMod = create(null);
    stripAnsiCodeMod.stripAnsiCode = fnStripAnsiCode;

    const bytesMod = create(null);
    bytesMod.format = fnFormatBytes;
    bytesMod.formatBytes = fnFormatBytes;

    const durationMod = create(null);
    durationMod.format = fnFormatDuration;
    durationMod.formatDuration = fnFormatDuration;

    const bundle = create(null);
    bundle["vael:fmt"] = freeze(fmtMod);
    bundle["vael:fmt/printf"] = freeze(printfMod);
    bundle["vael:fmt/inspect"] = freeze(inspectMod);
    bundle["vael:fmt/strip-ansi-code"] = freeze(stripAnsiCodeMod);
    bundle["vael:fmt/bytes"] = freeze(bytesMod);
    bundle["vael:fmt/duration"] = freeze(durationMod);

    return freeze(bundle);
}
