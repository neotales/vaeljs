function installVaelConsole(host) {
    "use strict";

    // Shared `console` formatter and method installer for both V8 (`vaeljs`) and
    // QuickJS (`vaeljs-lite`).
    //
    // `log`, `debug`, and `info` write to stdout (`isError = false`); `warn`
    // and `error` write to stderr (`isError = true`). One call shares a single
    // work budget (`nodes`, `keysInspected`, `chars`) across every argument.
    // Only own data descriptors of non-proxy objects are read. Proxies are
    // formatted as `[Proxy]` without invoking traps. Accessors are labeled
    // `[Getter]`, `[Setter]`, or `[Getter/Setter]` and never invoked.
    //
    // Top-level string arguments keep `\n` and `\t` and escape other terminal
    // controls. Nested strings, keys, error text, URL text, symbol descriptions,
    // regexp source, and function names escape newlines and controls. See
    // `vael:console` for the exact contract.
    const makeTypeError = TypeError;
    const objectCreate = Object.create;
    const getPrototypeOf = Object.getPrototypeOf;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const defineProperty = Object.defineProperty;
    const arrayIsArray = Array.isArray;
    const hasOwn =
        typeof Object.hasOwn === "function"
            ? Object.hasOwn
            : Function.prototype.call.bind(Object.prototype.hasOwnProperty);
    const mathMin = Math.min;
    const toNativeString = String;
    const stringFromCharCode = String.fromCharCode;
    const reflectApply = Reflect.apply;
    const functionToString = Function.prototype.toString;
    const numberToString = Function.prototype.call.bind(Number.prototype.toString);
    const symbolToStringTag = Symbol.toStringTag;
    const uncurry = (fn) => Function.prototype.call.bind(fn);
    const fromHost = (name, fallback) =>
        host && typeof host[name] === "function" ? host[name] : fallback;

    const stringCharCodeAt = fromHost("stringCharCodeAt", uncurry(String.prototype.charCodeAt));
    const stringSlice = fromHost("stringSlice", uncurry(String.prototype.slice));
    const stringIndexOf = fromHost("stringIndexOf", uncurry(String.prototype.indexOf));
    const stringToUpperCase = fromHost(
        "stringToUpperCase",
        uncurry(String.prototype.toUpperCase),
    );
    const arrayJoin = fromHost("arrayJoin", uncurry(Array.prototype.join));
    const hostIsProxy = fromHost("isProxy", () => false);
    const hostIsError = fromHost("isError", () => false);
    const hostRegExpParts = fromHost("getRegExpParts", () => null);
    const hostOwnKeysBounded = fromHost("ownKeysBounded", null);

    const NativeMap = Map;
    const NativeSet = Set;
    const NativeDate = Date;
    const NativeArrayBuffer = ArrayBuffer;
    const NativeDataView = DataView;
    const mapSizeOf = uncurry(getOwnPropertyDescriptor(NativeMap.prototype, "size").get);
    const mapEntries = uncurry(NativeMap.prototype.entries);
    const mapIteratorNext = uncurry(getPrototypeOf(new NativeMap().entries()).next);
    const setSizeOf = uncurry(getOwnPropertyDescriptor(NativeSet.prototype, "size").get);
    const setValues = uncurry(NativeSet.prototype.values);
    const setIteratorNext = uncurry(getPrototypeOf(new NativeSet().values()).next);
    const dateGetTime = uncurry(NativeDate.prototype.getTime);
    const dateToISOString = uncurry(NativeDate.prototype.toISOString);
    const arrayBufferByteLengthOf = uncurry(
        getOwnPropertyDescriptor(NativeArrayBuffer.prototype, "byteLength").get,
    );
    const dataViewByteLengthOf = uncurry(
        getOwnPropertyDescriptor(NativeDataView.prototype, "byteLength").get,
    );
    const dataViewByteOffsetOf = uncurry(
        getOwnPropertyDescriptor(NativeDataView.prototype, "byteOffset").get,
    );
    const arrayBufferIsView =
        typeof NativeArrayBuffer.isView === "function" ? NativeArrayBuffer.isView : () => false;
    const typedArrayPrototype = getPrototypeOf(Uint8Array.prototype);
    const typedArrayLengthOf = uncurry(
        getOwnPropertyDescriptor(typedArrayPrototype, "length").get,
    );
    const typedArrayTagOf = uncurry(
        getOwnPropertyDescriptor(typedArrayPrototype, symbolToStringTag).get,
    );

    const MAX_DEPTH = 4;
    const MAX_ITEMS = 100;
    const MAX_STRING_LENGTH = 10000;
    const MAX_NODES = 2000;
    const MAX_KEYS = 2000;
    const MAX_CHARS = 32768;
    const MAX_TOTAL_CHARS = 65536;

    if (
        !host ||
        typeof host.print !== "function" ||
        !host.target ||
        typeof host.target !== "object"
    ) {
        throw new makeTypeError(
            "vael:console host requires a print function and target object",
        );
    }

    const print = host.print;
    const target = host.target;

    const listNew = () => {
        const list = objectCreate(null);
        list.length = 0;
        return list;
    };
    const listPush = (list, value) => {
        defineProperty(list, list.length, {
            __proto__: null,
            value,
            writable: true,
            enumerable: true,
            configurable: true,
        });
        list.length += 1;
    };
    const listPop = (list) => {
        if (list.length === 0) return undefined;
        list.length -= 1;
        const value = list[list.length];
        delete list[list.length];
        return value;
    };
    const listAt = (list, index) => list[index];

    const charAt = (text, index) => {
        const code = stringCharCodeAt(text, index);
        if (code !== code) return "";
        return stringFromCharCode(code);
    };

    const isBidi = (code) =>
        code === 0x061c ||
        code === 0x200e ||
        code === 0x200f ||
        (code >= 0x202a && code <= 0x202e) ||
        (code >= 0x2066 && code <= 0x2069);

    const isDangerousControl = (code) =>
        code === 0x1b ||
        code === 0x7f ||
        code === 0x2028 ||
        code === 0x2029 ||
        code < 0x20 ||
        (code >= 0x80 && code <= 0x9f) ||
        isBidi(code);

    const hexEscape = (code) => {
        // `numberToString` is already uncurried; the radix is an argument, not
        // the receiver of `Reflect.apply`.
        const hex = stringToUpperCase(numberToString(code, 16));
        if (code <= 0xff) return "\\x" + (hex.length === 1 ? "0" + hex : hex);
        const padded = hex.length < 4 ? stringSlice("0000", hex.length) + hex : hex;
        return "\\u" + padded;
    };

    const appendEscaped = (out, code, keepNewlineTab) => {
        // Quoted nested strings escape `\` and `'`. Top-level unquoted
        // arguments (`keepNewlineTab`) emit both verbatim.
        if (!keepNewlineTab && code === 92) return out + "\\\\";
        if (!keepNewlineTab && code === 39) return out + "\\'";
        if (code === 10) return keepNewlineTab ? out + "\n" : out + "\\n";
        if (code === 13) return out + "\\r";
        if (code === 9) return keepNewlineTab ? out + "\t" : out + "\\t";
        if (isDangerousControl(code) || isBidi(code)) return out + hexEscape(code);
        return out + stringFromCharCode(code);
    };

    const escapeText = (text, keepNewlineTab) => {
        let out = "";
        const length = text.length;
        for (let index = 0; index < length; index += 1) {
            out = appendEscaped(out, stringCharCodeAt(text, index), keepNewlineTab);
            if (out.length > MAX_STRING_LENGTH + 64) break;
        }
        return out;
    };

    const typedArrayTag = (value) => {
        if (!arrayBufferIsView(value)) return undefined;
        try {
            return typedArrayTagOf(value);
        } catch {
            return undefined;
        }
    };

    const safeString = (value) => {
        if (typeof value === "function") {
            try {
                return reflectApply(functionToString, value, []);
            } catch {
                // Fall through to the generic conversion.
            }
        }
        try {
            return toNativeString(value);
        } catch {
            return "[unprintable]";
        }
    };

    const isProxy = (value) => {
        try {
            return hostIsProxy(value) === true;
        } catch {
            return false;
        }
    };

    /**
     * Own enumerable string keys, capped by the host. Proxies and enumeration
     * failures return null so no trap or prototype walk runs in JavaScript.
     */
    const boundedOwnKeys = (value, maxKeys) => {
        if (typeof hostOwnKeysBounded !== "function") return null;
        try {
            const listed = hostOwnKeysBounded(value, maxKeys);
            if (listed === null || listed === undefined) return null;
            const keys = listed[0];
            if (!arrayIsArray(keys)) return null;
            return {
                __proto__: null,
                keys,
                truncated: listed[1] === true || keys.length > maxKeys,
            };
        } catch {
            return null;
        }
    };

    const chargeLabel = (ctx, label) => {
        if (ctx.chars >= MAX_CHARS) return false;
        if (ctx.chars + label.length > MAX_CHARS) {
            ctx.chars = MAX_CHARS;
            return false;
        }
        ctx.chars += label.length;
        return true;
    };

    const dataProperty = (value, key) => {
        let current = value;
        let remaining = 8;
        while (current !== null && current !== undefined && remaining > 0) {
            remaining -= 1;
            if (isProxy(current)) {
                return { __proto__: null, found: false, accessor: false, value: undefined };
            }
            let descriptor;
            try {
                descriptor = getOwnPropertyDescriptor(current, key);
            } catch {
                return { __proto__: null, found: false, accessor: false, value: undefined };
            }
            if (descriptor !== undefined) {
                // Own-property checks only. `descriptor.get` would consult
                // `Object.prototype.get` when the descriptor has no own getter.
                const hasGet = hasOwn(descriptor, "get") && typeof descriptor.get === "function";
                const hasSet = hasOwn(descriptor, "set") && typeof descriptor.set === "function";
                if (hasGet || hasSet || !hasOwn(descriptor, "value")) {
                    return {
                        __proto__: null,
                        found: true,
                        accessor: true,
                        setter: hasSet && !hasGet,
                        both: hasGet && hasSet,
                        value: undefined,
                    };
                }
                return {
                    __proto__: null,
                    found: true,
                    accessor: false,
                    setter: false,
                    both: false,
                    value: descriptor.value,
                };
            }
            // Never call [[GetPrototypeOf]] on a Proxy. The current object was
            // already rejected above; the next object is checked before the
            // following iteration would walk it.
            if (isProxy(current)) break;
            let next;
            try {
                next = getPrototypeOf(current);
            } catch {
                break;
            }
            if (next !== null && next !== undefined && isProxy(next)) {
                return { __proto__: null, found: false, accessor: false, value: undefined };
            }
            current = next;
        }
        return { __proto__: null, found: false, accessor: false, value: undefined };
    };

    const accessorLabel = (descriptor) => {
        if (descriptor.both) return "[Getter/Setter]";
        if (descriptor.setter) return "[Setter]";
        return "[Getter]";
    };

    const budgetExhausted = (ctx) =>
        ctx.nodes >= MAX_NODES || ctx.chars >= MAX_CHARS || ctx.keysInspected >= MAX_KEYS;

    const charge = (ctx, text) => {
        if (typeof text !== "string") text = safeString(text);
        if (ctx.chars >= MAX_CHARS) return "…";
        const remaining = MAX_CHARS - ctx.chars;
        if (text.length <= remaining) {
            ctx.chars += text.length;
            return text;
        }
        ctx.chars = MAX_CHARS;
        return stringSlice(text, 0, remaining) + "…";
    };

    const capString = (text) => {
        if (text.length <= MAX_STRING_LENGTH) return text;
        return (
            stringSlice(text, 0, MAX_STRING_LENGTH) +
            `... (${text.length - MAX_STRING_LENGTH} more characters)`
        );
    };

    const quoteNested = (text) => `'${escapeText(capString(text), false)}'`;

    const isErrorValue = (value) => {
        try {
            return hostIsError(value) === true;
        } catch {
            return false;
        }
    };

    const brandOf = (getter, value) => {
        try {
            return getter(value);
        } catch {
            return undefined;
        }
    };

    const formatProperty = (value, key, ctx) => {
        if (budgetExhausted(ctx)) return "…";
        ctx.keysInspected += 1;
        const descriptor = dataProperty(value, key);
        if (!descriptor.found) return undefined;
        const label = escapeText(capString(toNativeString(key)), false);
        if (ctx.chars + label.length > MAX_CHARS) return "…";
        if (descriptor.accessor) return `${label}: ${accessorLabel(descriptor)}`;
        return `${label}: ${formatValue(descriptor.value, ctx)}`;
    };

    const formatValue = (value, ctx) => {
        if (budgetExhausted(ctx)) return "…";
        ctx.nodes += 1;

        if (value === null) return "null";
        if (value === undefined) return "undefined";
        const kind = typeof value;
        if (kind === "string") {
            const bounded = capString(value);
            if (ctx.depth === 0) return charge(ctx, escapeText(bounded, true));
            return charge(ctx, quoteNested(value));
        }
        if (kind === "bigint") return charge(ctx, toNativeString(value) + "n");
        if (kind === "number") {
            const text = value === 0 && 1 / value < 0 ? "-0" : toNativeString(value);
            return charge(ctx, text);
        }
        if (kind === "boolean") return charge(ctx, value ? "true" : "false");
        if (kind === "symbol") {
            const text = escapeText(capString(safeString(value)), false);
            return charge(ctx, text);
        }
        if (kind === "object" || kind === "function") {
            if (isProxy(value)) return "[Proxy]";
        }
        if (kind === "function") {
            const text = escapeText(capString(safeString(value)), false);
            return charge(ctx, text);
        }

        const seenLength = ctx.seen.length;
        for (let index = 0; index < seenLength; index += 1) {
            if (listAt(ctx.seen, index) === value) return "[Circular]";
        }
        if (ctx.depth >= MAX_DEPTH) {
            let isArray = false;
            try {
                isArray = arrayIsArray(value);
            } catch {
                isArray = false;
            }
            return isArray ? "[Array]" : "[Object]";
        }

        const tag = typedArrayTag(value);
        if (tag !== undefined) {
            const length = (brandOf(typedArrayLengthOf, value) ?? 0) >>> 0;
            const count = mathMin(length, 10);
            const elements = listNew();
            for (let index = 0; index < count; index += 1) {
                if (budgetExhausted(ctx)) {
                    listPush(elements, "…");
                    break;
                }
                let element;
                try {
                    element = value[index];
                } catch {
                    element = undefined;
                }
                if (typeof element === "bigint") listPush(elements, toNativeString(element) + "n");
                else listPush(elements, toNativeString(element));
            }
            return charge(ctx, `${tag}(${length}) [${arrayJoin(elements, ", ")}]`);
        }

        if (arrayBufferIsView(value)) {
            const dataViewLength = brandOf(dataViewByteLengthOf, value);
            if (dataViewLength !== undefined) {
                const offset = brandOf(dataViewByteOffsetOf, value) ?? 0;
                return charge(ctx, `DataView(${dataViewLength}) at ${offset}`);
            }
        }

        let mapSize;
        try {
            mapSize = mapSizeOf(value);
        } catch {
            mapSize = undefined;
        }
        if (mapSize !== undefined) {
            const parts = listNew();
            let count = 0;
            const iterator = mapEntries(value);
            while (count < MAX_ITEMS && !budgetExhausted(ctx)) {
                const step = mapIteratorNext(iterator);
                if (step.done) break;
                const entry = step.value;
                count += 1;
                ctx.depth += 1;
                const k = formatValue(entry[0], ctx);
                const v = formatValue(entry[1], ctx);
                ctx.depth -= 1;
                listPush(parts, `${k} => ${v}`);
            }
            const truncated = count < mapSize;
            let text = `Map(${mapSize}) {${parts.length ? " " + arrayJoin(parts, ", ") : ""}`;
            if (truncated) text += (parts.length ? ", " : " ") + "…";
            text += parts.length || truncated ? " }" : "}";
            return charge(ctx, text);
        }

        let setSize;
        try {
            setSize = setSizeOf(value);
        } catch {
            setSize = undefined;
        }
        if (setSize !== undefined) {
            const parts = listNew();
            let count = 0;
            const iterator = setValues(value);
            while (count < MAX_ITEMS && !budgetExhausted(ctx)) {
                const step = setIteratorNext(iterator);
                if (step.done) break;
                count += 1;
                ctx.depth += 1;
                listPush(parts, formatValue(step.value, ctx));
                ctx.depth -= 1;
            }
            const truncated = count < setSize;
            let text = `Set(${setSize}) {${parts.length ? " " + arrayJoin(parts, ", ") : ""}`;
            if (truncated) text += (parts.length ? ", " : " ") + "…";
            text += parts.length || truncated ? " }" : "}";
            return charge(ctx, text);
        }

        const time = brandOf(dateGetTime, value);
        if (time !== undefined) {
            if (time !== time) return charge(ctx, "Invalid Date");
            return charge(ctx, escapeText(brandOf(dateToISOString, value) || "Invalid Date", false));
        }

        let regexpParts = null;
        try {
            regexpParts = hostRegExpParts(value);
        } catch {
            regexpParts = null;
        }
        if (regexpParts !== null && regexpParts !== undefined) {
            const source = escapeText(capString(toNativeString(regexpParts[0])), false);
            const flags = escapeText(toNativeString(regexpParts[1] ?? ""), false);
            return charge(ctx, capString(`/${source}/${flags}`));
        }

        const bufferLength = brandOf(arrayBufferByteLengthOf, value);
        if (bufferLength !== undefined) {
            return charge(ctx, `ArrayBuffer(${bufferLength})`);
        }

        if (isErrorValue(value)) {
            const nameProperty = dataProperty(value, "name");
            const messageProperty = dataProperty(value, "message");
            const stackProperty = dataProperty(value, "stack");
            const name =
                !nameProperty.accessor &&
                typeof nameProperty.value === "string" &&
                nameProperty.value.length > 0
                    ? escapeText(capString(nameProperty.value), false)
                    : "Error";
            const message =
                !messageProperty.accessor && typeof messageProperty.value === "string"
                    ? escapeText(capString(messageProperty.value), false)
                    : "";
            let text = message.length > 0 ? `${name}: ${message}` : name;
            const stack = stackProperty.accessor ? undefined : stackProperty.value;
            if (typeof stack === "string" && stack.length > 0) {
                const escapedStack = escapeText(capString(stack), false);
                if (stringIndexOf(escapedStack, name) === 0) text = escapedStack;
                else text = `${text}\\n${escapedStack}`;
            }
            const listed = boundedOwnKeys(value, 10);
            if (listed !== null) {
                const props = listNew();
                const limit = mathMin(listed.keys.length, 10);
                let truncated = listed.truncated;
                for (let index = 0; index < limit; index += 1) {
                    if (budgetExhausted(ctx)) {
                        truncated = true;
                        break;
                    }
                    const key = listAt(listed.keys, index);
                    if (key === "name" || key === "message" || key === "stack" || key === "cause") {
                        continue;
                    }
                    const label = escapeText(capString(toNativeString(key)), false);
                    if (!chargeLabel(ctx, label)) {
                        truncated = true;
                        break;
                    }
                    ctx.keysInspected += 1;
                    const descriptor = dataProperty(value, key);
                    if (!descriptor.found) continue;
                    const rendered = descriptor.accessor
                        ? accessorLabel(descriptor)
                        : formatValue(descriptor.value, ctx);
                    listPush(props, `${label}: ${rendered}`);
                }
                if (truncated) listPush(props, "…");
                if (props.length > 0) text += ` { ${arrayJoin(props, ", ")} }`;
            }
            return charge(ctx, capString(text));
        }

        let isArray = false;
        try {
            isArray = arrayIsArray(value);
        } catch {
            isArray = false;
        }
        if (!isArray) {
            const tagDescriptor = dataProperty(value, symbolToStringTag);
            const urlTag =
                tagDescriptor.found && !tagDescriptor.accessor && tagDescriptor.value === "URL";
            if (urlTag) {
                const hrefDescriptor = dataProperty(value, "href");
                if (!hrefDescriptor.accessor && typeof hrefDescriptor.value === "string") {
                    return charge(ctx, escapeText(capString(hrefDescriptor.value), false));
                }
                return charge(ctx, "[URL]");
            }
        }

        listPush(ctx.seen, value);
        ctx.depth += 1;
        try {
            if (isArray) {
                const lengthDescriptor = dataProperty(value, "length");
                let length = 0;
                if (
                    lengthDescriptor.found &&
                    !lengthDescriptor.accessor &&
                    typeof lengthDescriptor.value === "number"
                ) {
                    length = lengthDescriptor.value >>> 0;
                }
                const limit = mathMin(length, MAX_ITEMS);
                const parts = listNew();
                for (let index = 0; index < limit; index += 1) {
                    if (budgetExhausted(ctx)) {
                        listPush(parts, "…");
                        break;
                    }
                    ctx.keysInspected += 1;
                    const descriptor = dataProperty(value, index);
                    if (!descriptor.found) listPush(parts, "null");
                    else if (descriptor.accessor) listPush(parts, accessorLabel(descriptor));
                    else listPush(parts, formatValue(descriptor.value, ctx));
                }
                if (length > limit) listPush(parts, `… ${length - limit} more items`);
                return charge(ctx, `[${arrayJoin(parts, ", ")}]`);
            }

            const listed = boundedOwnKeys(value, MAX_ITEMS);
            if (listed === null) return "[Uninspectable]";
            const parts = listNew();
            const limit = mathMin(listed.keys.length, MAX_ITEMS);
            let truncated = listed.truncated || listed.keys.length > MAX_ITEMS;
            if (!chargeLabel(ctx, "{")) return "…";
            for (let index = 0; index < limit; index += 1) {
                if (budgetExhausted(ctx)) {
                    truncated = true;
                    break;
                }
                const key = listAt(listed.keys, index);
                const label = escapeText(capString(toNativeString(key)), false);
                const prefix = (parts.length > 0 ? ", " : " ") + label + ": ";
                if (!chargeLabel(ctx, prefix)) {
                    truncated = true;
                    break;
                }
                ctx.keysInspected += 1;
                const descriptor = dataProperty(value, key);
                if (!descriptor.found) continue;
                const rendered = descriptor.accessor
                    ? accessorLabel(descriptor)
                    : formatValue(descriptor.value, ctx);
                listPush(parts, `${label}: ${rendered}`);
            }
            if (truncated) listPush(parts, "…");
            const body = parts.length ? `{ ${arrayJoin(parts, ", ")} }` : "{}";
            if (parts.length === 0 && !truncated) return body;
            return body;
        } catch {
            return "[Uninspectable]";
        } finally {
            listPop(ctx.seen);
            ctx.depth -= 1;
        }
    };

    const writer = (isError) => (...args) => {
        const ctx = {
            nodes: 0,
            keysInspected: 0,
            chars: 0,
            depth: 0,
            seen: listNew(),
        };
        let output = "";
        for (let index = 0; index < args.length; index += 1) {
            if (index > 0) output += " ";
            if (output.length >= MAX_TOTAL_CHARS || budgetExhausted(ctx)) {
                output += "…";
                break;
            }
            let formatted;
            try {
                ctx.depth = 0;
                formatted = formatValue(args[index], ctx);
            } catch {
                formatted = "[unprintable]";
            }
            if (output.length + formatted.length > MAX_TOTAL_CHARS) {
                output += stringSlice(formatted, 0, MAX_TOTAL_CHARS - output.length) + "…";
                break;
            }
            output += formatted;
        }
        output += "\n";
        print(output, isError);
    };

    const named = (name, fn) => {
        try {
            defineProperty(fn, "name", {
                __proto__: null,
                value: name,
                configurable: true,
            });
        } catch {
            // A name is diagnostic metadata only.
        }
        return fn;
    };

    target.log = named("log", writer(false));
    target.debug = named("debug", writer(false));
    target.info = named("info", writer(false));
    target.warn = named("warn", writer(true));
    target.error = named("error", writer(true));
    return target;
}
