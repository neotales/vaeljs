function installVaelConsole(host) {
    "use strict";

    // Shared `console` formatter and method installer for both V8 (`vaeljs`) and
    // QuickJS (`vaeljs-lite`).
    //
    // `log`, `debug`, and `info` write to stdout (`isError = false`); `warn`
    // and `error` write to stderr (`isError = true`). Formatting is bounded in
    // depth, item count, string length, and total characters so hostile or
    // very large values cannot amplify memory or stall the runtime.
    const makeTypeError = TypeError;
    const NativeError = Error;
    const NativeMap = Map;
    const NativeSet = Set;
    const getPrototypeOf = Object.getPrototypeOf;
    const getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const hasOwn =
        typeof Object.hasOwn === "function"
            ? Object.hasOwn
            : Function.prototype.call.bind(Object.prototype.hasOwnProperty);
    const mathMin = Math.min;
    const toNativeString = String;
    const objectToString = Function.prototype.call.bind(Object.prototype.toString);
    const stringSlice = Function.prototype.call.bind(String.prototype.slice);
    const stringIndexOf = Function.prototype.call.bind(String.prototype.indexOf);

    const mapSizeOf = Function.prototype.call.bind(
        getOwnPropertyDescriptor(NativeMap.prototype, "size").get,
    );
    const mapEntries = Function.prototype.call.bind(NativeMap.prototype.entries);
    const mapIteratorNext = Function.prototype.call.bind(
        getPrototypeOf(new NativeMap().entries()).next,
    );
    const setSizeOf = Function.prototype.call.bind(
        getOwnPropertyDescriptor(NativeSet.prototype, "size").get,
    );
    const setValues = Function.prototype.call.bind(NativeSet.prototype.values);
    const setIteratorNext = Function.prototype.call.bind(
        getPrototypeOf(new NativeSet().values()).next,
    );

    const typedArrayPrototype = getPrototypeOf(Uint8Array.prototype);
    const typedArrayLengthOf = Function.prototype.call.bind(
        getOwnPropertyDescriptor(typedArrayPrototype, "length").get,
    );
    const typedArrayTagOf = Function.prototype.call.bind(
        getOwnPropertyDescriptor(typedArrayPrototype, Symbol.toStringTag).get,
    );

    const MAX_DEPTH = 4;
    const MAX_ITEMS = 100;
    const MAX_STRING_LENGTH = 10000;
    const MAX_NODES = 2000;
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

    const typedArrayTag = (value) => {
        try {
            return typedArrayTagOf(value);
        } catch {
            return undefined;
        }
    };

    const safeString = (value) => {
        try {
            return toNativeString(value);
        } catch {
            try {
                return objectToString(value);
            } catch {
                return "[unprintable]";
            }
        }
    };

    const safeRead = (value, key) => {
        try {
            return value[key];
        } catch {
            return undefined;
        }
    };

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

    const escapeString = (text) => {
        let out = "";
        for (let i = 0; i < text.length; i += 1) {
            const code = text.charCodeAt(i);
            if (code === 92) out += "\\\\";
            else if (code === 39) out += "\\'";
            else if (code === 10) out += "\\n";
            else if (code === 13) out += "\\r";
            else if (code === 9) out += "\\t";
            else if (code < 0x20 || (code >= 0x7f && code <= 0x9f)) {
                const hex = code.toString(16).toUpperCase();
                out += code <= 0xff ? "\\x" + (hex.length === 1 ? "0" + hex : hex) : "\\u" + hex;
            } else {
                out += text[i];
            }
        }
        return out;
    };

    const isErrorValue = (value) => {
        try {
            return value instanceof NativeError;
        } catch {
            return false;
        }
    };

    const formatValue = (value, ctx) => {
        if (ctx.nodes >= MAX_NODES || ctx.chars >= MAX_CHARS) return "…";
        ctx.nodes += 1;

        if (value === null) return "null";
        if (value === undefined) return "undefined";
        const kind = typeof value;
        if (kind === "string") {
            const bounded = capString(value);
            if (ctx.depth === 0) return charge(ctx, bounded);
            return charge(ctx, `'${escapeString(bounded)}'`);
        }
        if (kind === "bigint") return charge(ctx, toNativeString(value) + "n");
        if (kind === "number") return charge(ctx, toNativeString(value));
        if (kind === "boolean") return charge(ctx, value ? "true" : "false");
        if (kind === "symbol" || kind === "function") {
            return charge(ctx, capString(safeString(value)));
        }

        for (let i = 0; i < ctx.seen.length; i += 1) {
            if (ctx.seen[i] === value) return "[Circular]";
        }
        if (ctx.depth >= MAX_DEPTH) {
            try {
                if (Array.isArray(value)) return "[Array]";
            } catch {
                // ignore hostile proxy
            }
            return "[Object]";
        }

        const tag = typedArrayTag(value);
        if (tag !== undefined) {
            let length;
            try {
                length = typedArrayLengthOf(value);
            } catch {
                length = 0;
            }
            const count = mathMin(length, 10);
            let elements = "";
            for (let index = 0; index < count; index += 1) {
                if (index > 0) elements += ", ";
                elements += safeRead(value, index);
            }
            return charge(ctx, `${tag}(${length}) [${elements}]`);
        }

        // Real Map/Set brand checks through captured intrinsic getters.
        let mapSize;
        try {
            mapSize = mapSizeOf(value);
        } catch {
            mapSize = undefined;
        }
        if (mapSize !== undefined) {
            const parts = [];
            let count = 0;
            const iterator = mapEntries(value);
            while (
                count < MAX_ITEMS &&
                ctx.chars < MAX_CHARS &&
                ctx.nodes < MAX_NODES
            ) {
                const step = mapIteratorNext(iterator);
                if (step.done) break;
                const entry = step.value;
                count += 1;
                ctx.depth += 1;
                const k = formatValue(entry[0], ctx);
                const v = formatValue(entry[1], ctx);
                ctx.depth -= 1;
                parts.push(`${k} => ${v}`);
            }
            const truncated = count < mapSize;
            let text = `Map(${mapSize}) {${parts.length ? " " + parts.join(", ") : ""}`;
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
            const parts = [];
            let count = 0;
            const iterator = setValues(value);
            while (
                count < MAX_ITEMS &&
                ctx.chars < MAX_CHARS &&
                ctx.nodes < MAX_NODES
            ) {
                const step = setIteratorNext(iterator);
                if (step.done) break;
                count += 1;
                ctx.depth += 1;
                parts.push(formatValue(step.value, ctx));
                ctx.depth -= 1;
            }
            const truncated = count < setSize;
            let text = `Set(${setSize}) {${parts.length ? " " + parts.join(", ") : ""}`;
            if (truncated) text += (parts.length ? ", " : " ") + "…";
            text += parts.length || truncated ? " }" : "}";
            return charge(ctx, text);
        }

        if (isErrorValue(value)) {
            const name = safeRead(value, "name");
            const message = safeRead(value, "message");
            const label = typeof name === "string" && name.length > 0 ? name : "Error";
            const msg = typeof message === "string" ? message : "";
            let text = msg.length > 0 ? `${label}: ${msg}` : label;
            const stack = safeRead(value, "stack");
            if (typeof stack === "string" && stack.length > 0) {
                if (stringIndexOf(stack, label) === 0) text = stack;
                else text = `${text}\n${stack}`;
            }
            const ownKeys = [];
            try {
                for (const key in value) {
                    if (!hasOwn(value, key)) continue;
                    if (key === "name" || key === "message" || key === "stack" || key === "cause") {
                        continue;
                    }
                    ownKeys.push(key);
                    if (ownKeys.length >= 10) break;
                }
            } catch {
                // hostile error-like proxy
            }
            if (ownKeys.length > 0) {
                ctx.depth += 1;
                ctx.seen.push(value);
                const props = ownKeys.map((key) => {
                    const v = safeRead(value, key);
                    return `${key}: ${formatValue(v, ctx)}`;
                });
                ctx.seen.pop();
                ctx.depth -= 1;
                text += ` { ${props.join(", ")} }`;
            }
            return charge(ctx, capString(text));
        }

        let isArray = false;
        try {
            isArray = Array.isArray(value);
        } catch {
            isArray = false;
        }
        ctx.seen.push(value);
        ctx.depth += 1;
        try {
            if (isArray) {
                let length = 0;
                try {
                    length = value.length;
                } catch {
                    length = 0;
                }
                const limit = mathMin(length, MAX_ITEMS);
                const parts = [];
                for (let i = 0; i < limit; i += 1) {
                    if (ctx.chars >= MAX_CHARS || ctx.nodes >= MAX_NODES) {
                        parts.push("…");
                        break;
                    }
                    let present = false;
                    try {
                        present = hasOwn(value, i);
                    } catch {
                        present = false;
                    }
                    parts.push(present ? formatValue(safeRead(value, i), ctx) : "null");
                }
                if (length > limit) parts.push(`… ${length - limit} more items`);
                return charge(ctx, `[${parts.join(", ")}]`);
            }

            let isRegExp = false;
            try {
                const source = safeRead(value, "source");
                isRegExp =
                    objectToString(value) === "[object RegExp]" &&
                    typeof source === "string";
            } catch {
                isRegExp = false;
            }
            if (isRegExp) {
                const source = safeRead(value, "source");
                const flags = safeRead(value, "flags");
                return charge(ctx, capString(`/${source}/${flags || ""}`));
            }

            const parts = [];
            let count = 0;
            try {
                for (const key in value) {
                    if (!hasOwn(value, key)) continue;
                    if (count >= MAX_ITEMS || ctx.chars >= MAX_CHARS || ctx.nodes >= MAX_NODES) {
                        parts.push("…");
                        break;
                    }
                    count += 1;
                    const v = safeRead(value, key);
                    parts.push(`${escapeString(capString(toNativeString(key)))}: ${formatValue(v, ctx)}`);
                }
            } catch {
                return "[Uninspectable]";
            }
            return charge(ctx, parts.length ? `{ ${parts.join(", ")} }` : "{}");
        } finally {
            ctx.seen.pop();
            ctx.depth -= 1;
        }
    };

    const format = (value) => {
        const ctx = { nodes: 0, chars: 0, depth: 0, seen: [] };
        try {
            return formatValue(value, ctx);
        } catch {
            return "[unprintable]";
        }
    };

    const writer = (isError) => (...args) => {
        let output = "";
        for (let index = 0; index < args.length; index += 1) {
            if (index > 0) output += " ";
            if (output.length >= MAX_TOTAL_CHARS) {
                output += "…";
                break;
            }
            const formatted = format(args[index]);
            if (output.length + formatted.length > MAX_TOTAL_CHARS) {
                output += stringSlice(formatted, 0, MAX_TOTAL_CHARS - output.length) + "…";
                break;
            }
            output += formatted;
        }
        output += "\n";
        print(output, isError);
    };

    target.log = writer(false);
    target.debug = writer(false);
    target.info = writer(false);
    target.warn = writer(true);
    target.error = writer(true);
    return target;
}
