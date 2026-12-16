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
    const arrayPush = Function.prototype.call.bind(Array.prototype.push);
    const arrayJoin = Function.prototype.call.bind(Array.prototype.join);
    const arraySort = Function.prototype.call.bind(Array.prototype.sort);
    const arraySlice = Function.prototype.call.bind(Array.prototype.slice);
    const strSlice = Function.prototype.call.bind(String.prototype.slice);
    const strStartsWith = Function.prototype.call.bind(String.prototype.startsWith);
    const strIndexOf = Function.prototype.call.bind(String.prototype.indexOf);
    const strCharCodeAt = Function.prototype.call.bind(String.prototype.charCodeAt);
    const strCodePointAt = Function.prototype.call.bind(String.prototype.codePointAt);
    const strSplit = Function.prototype.call.bind(String.prototype.split);
    const numberToString = Function.prototype.call.bind(Number.prototype.toString);
    const reflectApply = Reflect.apply;
    const isArray = Array.isArray;
    const objectIs = Object.is;
    const NativeObject = Object;
    const NativeTypeError = TypeError;
    const NativeSyntaxError = SyntaxError;
    const NativeError = Error;
    const NativeSymbol = Symbol;
    const NativeString = String;
    const mathTrunc = Math.trunc;

    const hostIsProxy = typeof host.isProxy === "function" ? host.isProxy : function () { return false; };
    const hostIsPromise = typeof host.isPromise === "function" ? host.isPromise : function () { return false; };
    const hostIsError = typeof host.isError === "function" ? host.isError : function () { return false; };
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

    function typeLabel(value) {
        if (value === null) return "null";
        if (isArray(value)) return "[Array]";
        const t = typeof value;
        if (t === "function") return "[Function]";
        if (t === "string") return "[String]";
        if (t === "object") return hostIsProxy(value) ? "[Proxy]" : "[object]";
        return "[" + t + "]";
    }

    function fallbackInspect(value) {
        const t = typeof value;
        if (value === undefined) return "undefined";
        if (value === null) return "null";
        if (t === "string") {
            return "[String]";
        }
        if (t === "number" || t === "bigint" || t === "boolean") {
            try {
                return NativeString(value);
            } catch (_err) {
                return "[" + t + "]";
            }
        }
        return typeLabel(value);
    }

    function inspectPlain(value, columns) {
        if (inspectFn != null) {
            try {
                const text = inspectFn(value, inspectOptions(columns));
                if (typeof text === "string") return text;
            } catch (_err) {
                // fall through to the bounded fallback
            }
        }
        return fallbackInspect(value);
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

    function safeOwnDataString(object, key) {
        try {
            const desc = getOwnPropertyDescriptor(object, key);
            if (desc != null && hasOwn(desc, "value") && typeof desc.value === "string") {
                return desc.value;
            }
        } catch (_err) {
            return undefined;
        }
        return undefined;
    }

    function formatReason(reason, columns) {
        if (hostIsProxy(reason)) {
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
                const ownName = safeOwnDataString(reason, "name");
                const name = ownName !== undefined && ownName.length > 0 ? ownName : "Error";
                const message = safeOwnDataString(reason, "message");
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

    // Automatic slots _ and _error with private backing storage.
    const autoSlots = create(null);
    autoSlots["_"] = { value: undefined, automatic: true };
    autoSlots["_error"] = { value: undefined, automatic: true };

    function defineAutoSlot(name) {
        const slot = autoSlots[name];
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
        if (!hasOwn(desc, "get") || desc.configurable !== true) return;
        slot.value = value;
    }

    function publishCell(name, getter, setter) {
        if (hasOwn(autoSlots, name)) {
            // Explicit declaration replaces the automatic slot.
            autoSlots[name].automatic = false;
        }
        const desc = create(null);
        desc.get = getter;
        if (setter !== undefined) desc.set = setter;
        desc.enumerable = false;
        desc.configurable = false;
        defineProperty(E, name, desc);
    }

    function requireExport(mod, name) {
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
        if (!isArray(actualNames) || !isArray(expectedNames)) return false;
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
        const names = [];
        const getters = [];
        const setters = [];
        for (let i = 0; i < bindings.length; i += 1) {
            const entry = bindings[i];
            if (!isArray(entry) || (entry.length !== 2 && entry.length !== 3)) {
                throw new NativeError("internal: malformed binding descriptor");
            }
            const name = entry[0];
            const getter = entry[1];
            const setter = entry.length === 3 ? entry[2] : undefined;
            if (typeof name !== "string" || typeof getter !== "function") {
                throw new NativeError("internal: malformed binding entry");
            }
            if (setter !== undefined && typeof setter !== "function") {
                throw new NativeError("internal: malformed binding setter");
            }
            arrayPush(names, name);
            arrayPush(getters, getter);
            arrayPush(setters, setter);
        }
        if (!validateExpected(names, expectedNames)) {
            throw new NativeError("internal: plan binding layout does not match");
        }
        // Publish in one non-reentrant step. All validation above happened
        // before mutating the table.
        for (let i = 0; i < names.length; i += 1) {
            publishCell(names[i], getters[i], setters[i]);
        }
        setAutomaticSlot("_", box.value);
        const formatted = formatValue(box.value, columns);
        const styled = applyStyle(formatted.role, formatted.text, interactive === true);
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
        setAutomaticSlot("_error", reason);
        const formatted = formatReason(reason, columns);
        const styled = applyStyle("magenta", formatted.text, interactive === true);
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

    const COMMANDS = ["break", "clear", "editor", "exit", "help", "load", "modules", "save"];

    const moduleSpecifiers = [];
    if (isArray(host.modules)) {
        const rawModules = host.modules;
        const seen = create(null);
        for (let i = 0; i < rawModules.length; i += 1) {
            const spec = rawModules[i];
            if (typeof spec !== "string") continue;
            if (!strStartsWith(spec, "vael:") && !strStartsWith(spec, "node:")) continue;
            if (seen[spec] === true) continue;
            seen[spec] = true;
            arrayPush(moduleSpecifiers, spec);
        }
        arraySort(moduleSpecifiers, utf8Compare);
    }

    function filterPrefixList(candidates, prefix) {
        const matched = [];
        const seen = create(null);
        for (let i = 0; i < candidates.length; i += 1) {
            const name = candidates[i];
            if (typeof name !== "string") continue;
            if (name.length === 0 || name.length > 256) continue;
            if (!utf8LengthAtMost(name, 256)) continue;
            if (seen[name] === true) continue;
            if (prefix.length > 0 && !strStartsWith(name, prefix)) continue;
            seen[name] = true;
            arrayPush(matched, name);
        }
        arraySort(matched, utf8Compare);
        return arraySlice(matched, 0, 128);
    }

    function commandCandidates(prefix) {
        return filterPrefixList(COMMANDS, prefix);
    }

    function moduleCandidates(prefix) {
        return filterPrefixList(moduleSpecifiers, prefix);
    }

    function nameCandidates(prefix) {
        const candidates = [];
        // Session bindings from the private cell table, including _ and _error.
        const envNames = getOwnPropertyNames(E);
        for (let i = 0; i < envNames.length; i += 1) {
            if (isIdentifierName(envNames[i])) arrayPush(candidates, envNames[i]);
        }
        // Own string keys of the captured real global. Listing keys never reads
        // getters or traps.
        let globalNames;
        try {
            globalNames = getOwnPropertyNames(realGlobal);
        } catch (_err) {
            globalNames = [];
        }
        for (let i = 0; i < globalNames.length; i += 1) {
            const name = globalNames[i];
            if (name.length === 0 || name.length > 256) continue;
            if (strStartsWith(name, "__")) continue;
            if (name === "Deno") continue;
            if (!isIdentifierName(name)) continue;
            arrayPush(candidates, name);
        }
        return filterPrefixList(candidates, prefix);
    }

    function isSafeReceiver(value) {
        return value !== null && value !== undefined;
    }

    function boxPrimitive(value) {
        const t = typeof value;
        if (t === "string" || t === "number" || t === "boolean" || t === "bigint" || t === "symbol") {
            try {
                return NativeObject(value);
            } catch (_err) {
                return null;
            }
        }
        return value;
    }

    const ACCESSOR_STOP = Symbol("vael.repl.accessor_stop");
    const PROXY_STOP = Symbol("vael.repl.proxy_stop");

    function resolveProperty(receiver, key) {
        let current = boxPrimitive(receiver);
        if (!isSafeReceiver(current)) return PROXY_STOP;
        const seenProtos = [];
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
                return desc.value;
            }
            if (prototypeHops >= 4) return undefined;
            let proto;
            try {
                proto = getPrototypeOf(current);
            } catch (_err) {
                return PROXY_STOP;
            }
            if (proto === null || proto === undefined) return undefined;
            for (let i = 0; i < seenProtos.length; i += 1) {
                if (seenProtos[i] === proto) return undefined;
            }
            arrayPush(seenProtos, proto);
            prototypeHops += 1;
            current = proto;
        }
        return undefined;
    }

    function resolveRoot(root) {
        if (!isIdentifierName(root)) return PROXY_STOP;
        let desc;
        try {
            desc = getOwnPropertyDescriptor(E, root);
        } catch (_err) {
            desc = undefined;
        }
        if (desc != null) {
            try {
                if (hasOwn(desc, "value")) return desc.value;
                if (typeof desc.get === "function") {
                    return reflectApply(desc.get, E, []);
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
        return globalDesc.value;
    }

    function enumeratePropertyNames(receiver, prefix) {
        let current = boxPrimitive(receiver);
        if (!isSafeReceiver(current)) return [];
        if (isArray(current)) {
            try {
                const length = current.length;
                if (typeof length === "number" && length > 4096) return [];
            } catch (_err) {
                return [];
            }
        }
        const candidates = [];
        const seenKeys = create(null);
        const seenProtos = [];
        let prototypeHops = 0;
        while (current !== null && current !== undefined) {
            if (hostIsProxy(current)) return [];
            let keys;
            try {
                keys = getOwnPropertyNames(current);
            } catch (_err) {
                return [];
            }
            const limit = keys.length > 4096 ? 4096 : keys.length;
            for (let i = 0; i < limit; i += 1) {
                const key = keys[i];
                if (typeof key !== "string") continue;
                if (seenKeys[key] === true) continue;
                if (isIndexKey(key)) continue;
                if (!isIdentifierName(key)) continue;
                if (key.length > 256) continue;
                if (!utf8LengthAtMost(key, 256)) continue;
                seenKeys[key] = true;
                if (prefix.length > 0 && !strStartsWith(key, prefix)) continue;
                arrayPush(candidates, key);
            }
            if (prototypeHops >= 4) break;
            let proto;
            try {
                proto = getPrototypeOf(current);
            } catch (_err) {
                break;
            }
            if (proto === null || proto === undefined) break;
            for (let i = 0; i < seenProtos.length; i += 1) {
                if (seenProtos[i] === proto) return filterPrefixList(candidates, prefix);
            }
            arrayPush(seenProtos, proto);
            prototypeHops += 1;
            current = proto;
        }
        return filterPrefixList(candidates, prefix);
    }

    function splitSegments(segmentsJoined) {
        if (typeof segmentsJoined !== "string" || segmentsJoined.length === 0) return [];
        const parts = strSplit(segmentsJoined, "\u0000");
        return parts;
    }

    function propertyCandidates(root, segmentsJoined, prefix) {
        try {
            const segments = splitSegments(segmentsJoined);
            if (segments.length > 8) return [];
            if (typeof root !== "string" || typeof prefix !== "string") return [];
            let receiver = resolveRoot(root);
            if (receiver === PROXY_STOP || receiver === ACCESSOR_STOP) return [];
            if (!isSafeReceiver(receiver)) return [];
            if (hostIsProxy(receiver)) return [];
            for (let i = 0; i < segments.length; i += 1) {
                const next = resolveProperty(receiver, segments[i]);
                if (next === PROXY_STOP || next === ACCESSOR_STOP) return [];
                if (!isSafeReceiver(next)) return [];
                receiver = next;
            }
            if (hostIsProxy(receiver)) return [];
            return enumeratePropertyNames(receiver, prefix);
        } catch (_err) {
            return [];
        }
    }

    function complete(kind, prefix, root, segmentsJoined) {
        try {
            if (typeof kind !== "string" || typeof prefix !== "string") return [];
            if (prefix.length > 256) return [];
            if (kind === "command") return commandCandidates(prefix);
            if (kind === "module") return moduleCandidates(prefix);
            if (kind === "name") return nameCandidates(prefix);
            if (kind === "property") return propertyCandidates(root, segmentsJoined, prefix);
            return [];
        } catch (_err) {
            return [];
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
