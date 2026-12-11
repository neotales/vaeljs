    // -------------------------------------------------------------------------
    // node:util/types
    // -------------------------------------------------------------------------
    const objectToString = fnCallBind(Object.prototype.toString);
    const dateGetTime = fnCallBind(Date.prototype.getTime);
    const regExpSource = fnCallBind(getOwnPropertyDescriptor(RegExp.prototype, "source").get);
    const regExpFlags = fnCallBind(getOwnPropertyDescriptor(RegExp.prototype, "flags").get);
    const mapSize = fnCallBind(getOwnPropertyDescriptor(Map.prototype, "size").get);
    const setSize = fnCallBind(getOwnPropertyDescriptor(Set.prototype, "size").get);
    const weakMapHas = fnCallBind(WeakMap.prototype.has);
    const weakSetHas = fnCallBind(WeakSet.prototype.has);
    const promiseThen = fnCallBind(Promise.prototype.then);
    const boolValueOf = fnCallBind(Boolean.prototype.valueOf);
    const numValueOf = fnCallBind(Number.prototype.valueOf);
    const strValueOf = fnCallBind(String.prototype.valueOf);
    const symValueOf = fnCallBind(Symbol.prototype.valueOf);
    const bigIntValueOf = fnCallBind(BigInt.prototype.valueOf);

    const AsyncFunctionCtor = (async function () {}).constructor;
    const GeneratorFunctionCtor = (function* () {}).constructor;
    const AsyncGeneratorFunctionCtor = (async function* () {}).constructor;
    const GeneratorProto = getPrototypeOf((function* () {})());

    function checkTag(value, tag) {
        if (value === null || typeof value !== "object") return false;
        try {
            return taTagOf(value) === tag;
        } catch {
            return false;
        }
    }

    const utilTypesMod = Object.freeze({
        isAnyArrayBuffer(value) {
            return isRealArrayBuffer(value);
        },
        isArgumentsObject(value) {
            return value !== null && typeof value === "object" && objectToString(value) === "[object Arguments]";
        },
        isArrayBuffer(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                abByteLengthOf(value);
                return true;
            } catch {
                return false;
            }
        },
        isArrayBufferView(value) {
            return readViewSlice(value) !== null;
        },
        isAsyncFunction(value) {
            return typeof value === "function" && (value instanceof AsyncFunctionCtor || value instanceof AsyncGeneratorFunctionCtor);
        },
        isBigInt64Array(value) {
            return checkTag(value, "BigInt64Array");
        },
        isBigUint64Array(value) {
            return checkTag(value, "BigUint64Array");
        },
        isBooleanObject(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                boolValueOf(value);
                return true;
            } catch {
                return false;
            }
        },
        isBoxedPrimitive(value) {
            if (value === null || typeof value !== "object") return false;
            return utilTypesMod.isBooleanObject(value)
                || utilTypesMod.isNumberObject(value)
                || utilTypesMod.isStringObject(value)
                || utilTypesMod.isSymbolObject(value)
                || (() => {
                    try {
                        bigIntValueOf(value);
                        return true;
                    } catch {
                        return false;
                    }
                })();
        },
        isDataView(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                dvBufferOf(value);
                return true;
            } catch {
                return false;
            }
        },
        isDate(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                dateGetTime(value);
                return true;
            } catch {
                return false;
            }
        },
        isFloat32Array(value) {
            return checkTag(value, "Float32Array");
        },
        isFloat64Array(value) {
            return checkTag(value, "Float64Array");
        },
        isGeneratorFunction(value) {
            return typeof value === "function" && (value instanceof GeneratorFunctionCtor || value instanceof AsyncGeneratorFunctionCtor);
        },
        isGeneratorObject(value) {
            if (value === null || typeof value !== "object") return false;
            return getPrototypeOf(value) === GeneratorProto || objectToString(value) === "[object Generator]" || objectToString(value) === "[object AsyncGenerator]";
        },
        isInt8Array(value) {
            return checkTag(value, "Int8Array");
        },
        isInt16Array(value) {
            return checkTag(value, "Int16Array");
        },
        isInt32Array(value) {
            return checkTag(value, "Int32Array");
        },
        isMap(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                mapSize(value);
                return true;
            } catch {
                return false;
            }
        },
        isMapIterator(value) {
            return value !== null && typeof value === "object" && objectToString(value) === "[object Map Iterator]";
        },
        isModuleNamespaceObject(value) {
            return value !== null && typeof value === "object" && objectToString(value) === "[object Module]" && getPrototypeOf(value) === null;
        },
        isNativeError(value) {
            return value instanceof makeError || (value !== null && typeof value === "object" && objectToString(value) === "[object Error]");
        },
        isNumberObject(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                numValueOf(value);
                return true;
            } catch {
                return false;
            }
        },
        isPromise(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                promiseThen(value);
                return objectToString(value) === "[object Promise]" || value instanceof Promise;
            } catch {
                return false;
            }
        },
        isProxy(value) {
            if (typeof host.utilIsProxy === "function") {
                return Boolean(host.utilIsProxy(value));
            }
            return false;
        },
        isRegExp(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                regExpSource(value);
                regExpFlags(value);
                return true;
            } catch {
                return false;
            }
        },
        isSet(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                setSize(value);
                return true;
            } catch {
                return false;
            }
        },
        isSetIterator(value) {
            return value !== null && typeof value === "object" && objectToString(value) === "[object Set Iterator]";
        },
        isSharedArrayBuffer(value) {
            if (sabByteLengthOf === null || value === null || typeof value !== "object") return false;
            try {
                sabByteLengthOf(value);
                return true;
            } catch {
                return false;
            }
        },
        isStringObject(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                strValueOf(value);
                return true;
            } catch {
                return false;
            }
        },
        isSymbolObject(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                symValueOf(value);
                return true;
            } catch {
                return false;
            }
        },
        isTypedArray(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                return taTagOf(value) !== undefined;
            } catch {
                return false;
            }
        },
        isUint8Array(value) {
            return checkTag(value, "Uint8Array");
        },
        isUint8ClampedArray(value) {
            return checkTag(value, "Uint8ClampedArray");
        },
        isUint16Array(value) {
            return checkTag(value, "Uint16Array");
        },
        isUint32Array(value) {
            return checkTag(value, "Uint32Array");
        },
        isWeakMap(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                weakMapHas(value, {});
                return true;
            } catch {
                return false;
            }
        },
        isWeakSet(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                weakSetHas(value, {});
                return true;
            } catch {
                return false;
            }
        },
    });

    // -------------------------------------------------------------------------
    // Deep equality (shared by node:util and node:assert)
    // -------------------------------------------------------------------------
    function getEnumerableKeys(obj, strict) {
        const keys = objectKeys(obj);
        if (!strict) return keys;
        const syms = Object.getOwnPropertySymbols(obj);
        for (let i = 0; i < syms.length; i++) {
            const desc = getOwnPropertyDescriptor(obj, syms[i]);
            if (desc && desc.enumerable) keys.push(syms[i]);
        }
        return keys;
    }

    function boxedEqual(a, b) {
        if (utilTypesMod.isNumberObject(a)) {
            return utilTypesMod.isNumberObject(b) && Object.is(numValueOf(a), numValueOf(b));
        }
        if (utilTypesMod.isStringObject(a)) {
            return utilTypesMod.isStringObject(b) && strValueOf(a) === strValueOf(b);
        }
        if (utilTypesMod.isBooleanObject(a)) {
            return utilTypesMod.isBooleanObject(b) && boolValueOf(a) === boolValueOf(b);
        }
        if (utilTypesMod.isSymbolObject(a)) {
            return utilTypesMod.isSymbolObject(b) && symValueOf(a) === symValueOf(b);
        }
        try {
            const av = bigIntValueOf(a);
            const bv = bigIntValueOf(b);
            return av === bv;
        } catch {
            return false;
        }
    }

    function innerDeepEqual(val1, val2, strict, memos) {
        if (strict ? Object.is(val1, val2) : val1 === val2) {
            return true;
        }
        if (val1 === null || val2 === null || typeof val1 !== "object" || typeof val2 !== "object") {
            if (!strict) {
                return typeof val1 !== "object" && typeof val2 !== "object"
                    ? (val1 == val2 || (Number.isNaN(val1) && Number.isNaN(val2)))
                    : false;
            }
            return false;
        }

        if (strict && getPrototypeOf(val1) !== getPrototypeOf(val2)) {
            return false;
        }

        // Date
        if (utilTypesMod.isDate(val1) || utilTypesMod.isDate(val2)) {
            if (!utilTypesMod.isDate(val1) || !utilTypesMod.isDate(val2)) return false;
            const t1 = dateGetTime(val1);
            const t2 = dateGetTime(val2);
            if (!(strict ? Object.is(t1, t2) : (t1 === t2 || (Number.isNaN(t1) && Number.isNaN(t2))))) {
                return false;
            }
        }

        // RegExp
        if (utilTypesMod.isRegExp(val1) || utilTypesMod.isRegExp(val2)) {
            if (!utilTypesMod.isRegExp(val1) || !utilTypesMod.isRegExp(val2)) return false;
            if (regExpSource(val1) !== regExpSource(val2) || regExpFlags(val1) !== regExpFlags(val2)) {
                return false;
            }
        }

        // Error
        if (utilTypesMod.isNativeError(val1) || utilTypesMod.isNativeError(val2)) {
            if (!utilTypesMod.isNativeError(val1) || !utilTypesMod.isNativeError(val2)) return false;
            if (val1.message !== val2.message || val1.name !== val2.name) return false;
        }

        // Boxed primitives
        if (utilTypesMod.isBoxedPrimitive(val1) || utilTypesMod.isBoxedPrimitive(val2)) {
            if (!boxedEqual(val1, val2)) return false;
        }

        // ArrayBuffer / SharedArrayBuffer
        if (isRealArrayBuffer(val1) || isRealArrayBuffer(val2)) {
            if (!isRealArrayBuffer(val1) || !isRealArrayBuffer(val2)) return false;
            if (val1.byteLength !== val2.byteLength) return false;
            const b1 = new makeUint8Array(val1);
            const b2 = new makeUint8Array(val2);
            for (let i = 0; i < b1.length; i++) {
                if (b1[i] !== b2[i]) return false;
            }
        }

        // TypedArray / DataView
        const view1 = readViewSlice(val1);
        const view2 = readViewSlice(val2);
        if (view1 !== null || view2 !== null) {
            if (view1 === null || view2 === null) return false;
            if (strict && objectToString(val1) !== objectToString(val2)) return false;
            if (view1.length !== view2.length) return false;
            for (let i = 0; i < view1.length; i++) {
                if (view1[i] !== view2[i]) return false;
            }
            if (!strict) return true;
        }

        // Array check
        const arr1 = arrayIsArray(val1);
        const arr2 = arrayIsArray(val2);
        if (arr1 !== arr2) return false;
        if (arr1 && val1.length !== val2.length) return false;

        // Map check
        const map1 = utilTypesMod.isMap(val1);
        const map2 = utilTypesMod.isMap(val2);
        if (map1 !== map2) return false;
        if (map1 && val1.size !== val2.size) return false;

        // Set check
        const set1 = utilTypesMod.isSet(val1);
        const set2 = utilTypesMod.isSet(val2);
        if (set1 !== set2) return false;
        if (set1 && val1.size !== val2.size) return false;

        // Cyclic reference tracking
        let aMemos = memos.get(val1);
        if (aMemos === undefined) {
            aMemos = new Set();
            memos.set(val1, aMemos);
        } else if (aMemos.has(val2)) {
            return true;
        }
        aMemos.add(val2);

        try {
            if (arr1) {
                for (let i = 0; i < val1.length; i++) {
                    if (hasOwn(val1, i) !== hasOwn(val2, i)) return false;
                    if (hasOwn(val1, i) && !innerDeepEqual(val1[i], val2[i], strict, memos)) return false;
                }
            }

            const keys1 = getEnumerableKeys(val1, strict);
            const keys2 = getEnumerableKeys(val2, strict);
            if (keys1.length !== keys2.length) return false;
            for (let i = 0; i < keys1.length; i++) {
                const k = keys1[i];
                if (!hasOwn(val2, k)) return false;
                if (!innerDeepEqual(val1[k], val2[k], strict, memos)) return false;
            }

            if (set1) {
                const unmatched = Array.from(val2);
                for (const item of val1) {
                    let found = false;
                    for (let j = 0; j < unmatched.length; j++) {
                        if (innerDeepEqual(item, unmatched[j], strict, memos)) {
                            unmatched.splice(j, 1);
                            found = true;
                            break;
                        }
                    }
                    if (!found) return false;
                }
            }

            if (map1) {
                const unmatched = Array.from(val2.entries());
                for (const [k1, v1] of val1.entries()) {
                    let found = false;
                    for (let j = 0; j < unmatched.length; j++) {
                        const [k2, v2] = unmatched[j];
                        if (innerDeepEqual(k1, k2, strict, memos) && innerDeepEqual(v1, v2, strict, memos)) {
                            unmatched.splice(j, 1);
                            found = true;
                            break;
                        }
                    }
                    if (!found) return false;
                }
            }

            return true;
        } finally {
            aMemos.delete(val2);
        }
    }

    function isDeepStrictEqual(val1, val2) {
        return innerDeepEqual(val1, val2, true, new WeakMap());
    }

    function isDeepLooseEqual(val1, val2) {
        return innerDeepEqual(val1, val2, false, new WeakMap());
    }

    // -------------------------------------------------------------------------
    // node:util (inspect, format, promisify, callbackify, parseArgs, TextEncoder/Decoder)
    // -------------------------------------------------------------------------
    const inspectCustomSymbol = Symbol.for("nodejs.util.inspect.custom");
    const promisifyCustomSymbol = Symbol.for("nodejs.util.promisify.custom");

    function formatValue(val, opts, seen, depth) {
        if (val === null) return "null";
        if (val === undefined) return "undefined";
        const t = typeof val;
        if (t === "string") {
            const maxLen = opts.maxStringLength;
            const s = (typeof maxLen === "number" && maxLen >= 0 && val.length > maxLen)
                ? `${val.slice(0, maxLen)}... ${val.length - maxLen} more characters`
                : val;
            return `'${s.replace(/\\/g, "\\\\").replace(/'/g, "\\'").replace(/\n/g, "\\n").replace(/\r/g, "\\r").replace(/\t/g, "\\t")}'`;
        }
        if (t === "number") return Object.is(val, -0) ? "-0" : String(val);
        if (t === "boolean") return val ? "true" : "false";
        if (t === "bigint") return `${val}n`;
        if (t === "symbol") return val.toString();
        if (t === "function") {
            const name = val.name ? `: ${val.name}` : " (anonymous)";
            return `[Function${name}]`;
        }

        if (seen.has(val)) {
            return `[Circular *${seen.get(val)}]`;
        }

        if (opts.customInspect !== false && typeof val[inspectCustomSymbol] === "function") {
            const custom = val[inspectCustomSymbol](depth, opts, inspectFn);
            return typeof custom === "string" ? custom : formatValue(custom, opts, seen, depth);
        }

        if (utilTypesMod.isDate(val)) {
            const ms = dateGetTime(val);
            return Number.isNaN(ms) ? "Invalid Date" : val.toISOString();
        }
        if (utilTypesMod.isRegExp(val)) {
            return val.toString();
        }
        if (utilTypesMod.isNativeError(val)) {
            return val.stack || `${val.name}: ${val.message}`;
        }
        if (utilTypesMod.isPromise(val)) {
            return "Promise { <pending> }";
        }
        if (val instanceof Buffer) {
            const maxArr = opts.maxArrayLength ?? 50;
            const hexBytes = [];
            const limit = Math.min(val.length, maxArr);
            for (let i = 0; i < limit; i++) {
                hexBytes.push(val[i].toString(16).padStart(2, "0"));
            }
            const more = val.length > limit ? ` ... ${val.length - limit} more bytes` : "";
            return `<Buffer ${hexBytes.join(" ")}${more}>`;
        }

        const maxDepth = opts.depth === null ? Infinity : (opts.depth ?? 2);
        const ctorName = val.constructor && val.constructor.name ? val.constructor.name : "";

        if (depth >= maxDepth) {
            if (arrayIsArray(val)) return "[Array]";
            if (utilTypesMod.isMap(val)) return `Map(${val.size}) [Object]`;
            if (utilTypesMod.isSet(val)) return `Set(${val.size}) [Object]`;
            return ctorName && ctorName !== "Object" ? `[${ctorName}]` : "[Object]";
        }

        const id = seen.size + 1;
        seen.set(val, id);
        try {
            if (arrayIsArray(val)) {
                if (val.length === 0) return "[]";
                const maxArr = opts.maxArrayLength ?? 100;
                const limit = Math.min(val.length, maxArr);
                const items = [];
                for (let i = 0; i < limit; i++) {
                    items.push(hasOwn(val, i) ? formatValue(val[i], opts, seen, depth + 1) : "<1 empty item>");
                }
                if (val.length > limit) {
                    items.push(`... ${val.length - limit} more item${val.length - limit === 1 ? "" : "s"}`);
                }
                return `[ ${items.join(", ")} ]`;
            }

            if (utilTypesMod.isSet(val)) {
                if (val.size === 0) return "Set(0) {}";
                const items = [];
                for (const item of val) items.push(formatValue(item, opts, seen, depth + 1));
                return `Set(${val.size}) { ${items.join(", ")} }`;
            }

            if (utilTypesMod.isMap(val)) {
                if (val.size === 0) return "Map(0) {}";
                const items = [];
                for (const [k, v] of val.entries()) {
                    items.push(`${formatValue(k, opts, seen, depth + 1)} => ${formatValue(v, opts, seen, depth + 1)}`);
                }
                return `Map(${val.size}) { ${items.join(", ")} }`;
            }

            const keys = opts.showHidden ? Object.getOwnPropertyNames(val) : objectKeys(val);
            if (opts.sorted) {
                keys.sort(typeof opts.sorted === "function" ? opts.sorted : undefined);
            }
            const syms = Object.getOwnPropertySymbols(val).filter((s) => opts.showHidden || getOwnPropertyDescriptor(val, s).enumerable);
            const parts = [];
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                const keyStr = /^[a-zA-Z_$][a-zA-Z0-9_$]*$/.test(k) ? k : formatValue(k, opts, seen, depth + 1);
                parts.push(`${keyStr}: ${formatValue(val[k], opts, seen, depth + 1)}`);
            }
            for (let i = 0; i < syms.length; i++) {
                const s = syms[i];
                parts.push(`[${s.toString()}]: ${formatValue(val[s], opts, seen, depth + 1)}`);
            }
            const prefix = ctorName && ctorName !== "Object" ? `${ctorName} ` : "";
            return parts.length === 0 ? `${prefix}{}` : `${prefix}{ ${parts.join(", ")} }`;
        } finally {
            seen.delete(val);
        }
    }

    function inspectFn(object, showHiddenOrOpts, depth, color) {
        let opts;
        if (showHiddenOrOpts && typeof showHiddenOrOpts === "object") {
            opts = showHiddenOrOpts;
        } else {
            opts = {
                showHidden: Boolean(showHiddenOrOpts),
                depth: depth === undefined ? 2 : depth,
                colors: Boolean(color),
            };
        }
        return formatValue(object, opts, new Map(), 0);
    }
    inspectFn.custom = inspectCustomSymbol;

    function formatWithOptions(inspectOptions, f, ...args) {
        const opts = inspectOptions && typeof inspectOptions === "object" ? inspectOptions : {};
        if (typeof f !== "string") {
            const parts = [];
            if (arguments.length > 1) {
                parts.push(typeof f === "string" ? f : inspectFn(f, opts));
                for (let i = 0; i < args.length; i++) {
                    parts.push(typeof args[i] === "string" ? args[i] : inspectFn(args[i], opts));
                }
            }
            return parts.join(" ");
        }
        let i = 0;
        let out = "";
        let lastPos = 0;
        for (let pos = 0; pos < f.length; pos++) {
            if (f.charCodeAt(pos) === 37 && pos + 1 < f.length) {
                const spec = f.charCodeAt(pos + 1);
                if (spec === 37) {
                    out += f.slice(lastPos, pos) + "%";
                    pos++;
                    lastPos = pos + 1;
                    continue;
                }
                if (i >= args.length) continue;
                let replacement = null;
                switch (spec) {
                    case 115: // %s
                        replacement = String(args[i++]);
                        break;
                    case 100: { // %d
                        const v = args[i++];
                        if (typeof v === "bigint") {
                            replacement = `${v}n`;
                        } else if (typeof v === "symbol") {
                            replacement = "NaN";
                        } else {
                            const n = Number(v);
                            replacement = Object.is(n, -0) ? "-0" : String(n);
                        }
                        break;
                    }
                    case 105: { // %i
                        const v = args[i++];
                        if (typeof v === "bigint") {
                            replacement = `${v}n`;
                        } else if (typeof v === "symbol") {
                            replacement = "NaN";
                        } else {
                            replacement = String(parseInt(v, 10));
                        }
                        break;
                    }
                    case 102: { // %f
                        const v = args[i++];
                        if (typeof v === "symbol") {
                            replacement = "NaN";
                        } else {
                            const n = parseFloat(v);
                            replacement = Object.is(n, -0) ? "-0" : String(n);
                        }
                        break;
                    }
                    case 106: // %j
                        try {
                            replacement = JSON.stringify(args[i++]);
                        } catch {
                            replacement = "[Circular]";
                        }
                        break;
                    case 111: // %o
                        replacement = inspectFn(args[i++], { ...opts, showHidden: true, showProxy: true });
                        break;
                    case 79: // %O
                        replacement = inspectFn(args[i++], opts);
                        break;
                    case 99: // %c
                        i++;
                        replacement = "";
                        break;
                }
                if (replacement !== null) {
                    out += f.slice(lastPos, pos) + replacement;
                    pos++;
                    lastPos = pos + 1;
                }
            }
        }
        out += f.slice(lastPos);
        for (; i < args.length; i++) {
            const v = args[i];
            out += " " + (typeof v === "string" ? v : inspectFn(v, opts));
        }
        return out;
    }

    function formatFn(...args) {
        return formatWithOptions({}, ...args);
    }

    function promisifyFn(original) {
        if (typeof original !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"original\" argument must be of type function");
        }
        if (typeof original[promisifyCustomSymbol] === "function") {
            const customFn = original[promisifyCustomSymbol];
            if (typeof customFn !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "promisify.custom must be a function");
            }
            return customFn;
        }
        function fn(...args) {
            return new Promise((resolve, reject) => {
                args.push((err, ...values) => {
                    if (err) {
                        reject(err);
                    } else {
                        resolve(values[0]);
                    }
                });
                Reflect.apply(original, this, args);
            });
        }
        Object.setPrototypeOf(fn, getPrototypeOf(original));
        Object.defineProperty(fn, promisifyCustomSymbol, {
            value: fn,
            enumerable: false,
            writable: false,
            configurable: true,
        });
        return fn;
    }
    promisifyFn.custom = promisifyCustomSymbol;

    function callbackifyFn(original) {
        if (typeof original !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"original\" argument must be of type function");
        }
        function callbackified(...args) {
            const cb = args.pop();
            if (typeof cb !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The last argument must be of type function");
            }
            Promise.resolve()
                .then(() => Reflect.apply(original, this, args))
                .then(
                    (ret) => cb(null, ret),
                    (reason) => {
                        let err = reason;
                        if (!err) {
                            err = new makeError("Promise was rejected with a falsy value");
                            err.reason = reason;
                        }
                        cb(err);
                    },
                );
        }
        Object.setPrototypeOf(callbackified, getPrototypeOf(original));
        return callbackified;
    }

    function deprecateFn(fn, msg, code) {
        if (typeof fn !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"fn\" argument must be of type function");
        }
        let warned = false;
        function deprecated(...args) {
            if (!warned) {
                warned = true;
                if (typeof processMod !== "undefined" && processMod.stderr) {
                    const prefix = code ? `[${code}] ` : "";
                    processMod.stderr.write(`DeprecationWarning: ${prefix}${msg}\n`);
                }
            }
            return Reflect.apply(fn, this, args);
        }
        Object.setPrototypeOf(deprecated, getPrototypeOf(fn));
        return deprecated;
    }

    function inheritsFn(ctor, superCtor) {
        if (ctor === undefined || ctor === null) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"ctor\" argument must not be null or undefined");
        }
        if (superCtor === undefined || superCtor === null) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"superCtor\" argument must not be null or undefined");
        }
        if (superCtor.prototype === undefined) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"superCtor.prototype\" property must be defined");
        }
        Object.defineProperty(ctor, "super_", {
            value: superCtor,
            writable: true,
            configurable: true,
        });
        Object.setPrototypeOf(ctor.prototype, superCtor.prototype);
    }

    function parseArgsFn(config = {}) {
        if (config === null || typeof config !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "config must be an object");
        }
        const args = config.args !== undefined ? Array.from(config.args) : processMod.argv.slice(2);
        const options = config.options && typeof config.options === "object" ? config.options : {};
        const strict = config.strict !== undefined ? Boolean(config.strict) : true;
        const allowPositionals = config.allowPositionals !== undefined ? Boolean(config.allowPositionals) : !strict;
        const allowNegative = Boolean(config.allowNegative);
        const returnTokens = Boolean(config.tokens);

        const shortMap = new Map();
        for (const longName of objectKeys(options)) {
            const spec = options[longName];
            if (!spec || (spec.type !== "string" && spec.type !== "boolean")) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", `Invalid option type for '${longName}'`);
            }
            if (spec.short !== undefined) {
                shortMap.set(spec.short, longName);
            }
        }

        const values = objectCreate(null);
        const positionals = [];
        const tokens = [];

        function recordOption(name, rawName, index, value, inlineValue) {
            const spec = ownOpt(options, name);
            const multiple = spec && spec.multiple;
            if (multiple) {
                if (!arrayIsArray(values[name])) values[name] = [];
                values[name].push(value);
            } else {
                values[name] = value;
            }
            if (returnTokens) {
                tokens.push({ kind: "option", name, rawName, index, value, inlineValue });
            }
        }

        let afterTerminator = false;
        for (let i = 0; i < args.length; i++) {
            const arg = String(args[i]);
            if (afterTerminator) {
                if (!allowPositionals) {
                    throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_UNEXPECTED_POSITIONAL", `Unexpected argument '${arg}'`);
                }
                positionals.push(arg);
                if (returnTokens) tokens.push({ kind: "positional", value: arg, index: i });
                continue;
            }
            if (arg === "--") {
                afterTerminator = true;
                if (returnTokens) tokens.push({ kind: "option-terminator", index: i });
                continue;
            }
            if (arg.startsWith("--")) {
                const eqIdx = arg.indexOf("=");
                const rawName = eqIdx === -1 ? arg : arg.slice(0, eqIdx);
                let longName = rawName.slice(2);
                let negated = false;
                if (allowNegative && longName.startsWith("no-") && !hasOwn(options, longName)) {
                    const candidate = longName.slice(3);
                    if (hasOwn(options, candidate) && options[candidate].type === "boolean") {
                        longName = candidate;
                        negated = true;
                    }
                }
                const spec = hasOwn(options, longName) ? options[longName] : undefined;
                if (!spec && strict) {
                    throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_UNKNOWN_OPTION", `Unknown option '${rawName}'`);
                }
                if (spec && spec.type === "string") {
                    if (eqIdx !== -1) {
                        recordOption(longName, rawName, i, arg.slice(eqIdx + 1), true);
                    } else {
                        if (i + 1 >= args.length) {
                            throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_INVALID_OPTION_VALUE", `Option '${rawName}' argument missing`);
                        }
                        recordOption(longName, rawName, i, String(args[++i]), false);
                    }
                } else {
                    if (eqIdx !== -1 && strict) {
                        throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_INVALID_OPTION_VALUE", `Option '${rawName}' does not take an argument`);
                    }
                    recordOption(longName, rawName, i, negated ? false : true, eqIdx !== -1 ? true : undefined);
                }
                continue;
            }
            if (arg.startsWith("-") && arg.length > 1) {
                const shorts = arg.slice(1);
                for (let j = 0; j < shorts.length; j++) {
                    const ch = shorts[j];
                    const longName = shortMap.get(ch);
                    const spec = longName ? ownOpt(options, longName) : undefined;
                    if (!spec && strict) {
                        throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_UNKNOWN_OPTION", `Unknown option '-${ch}'`);
                    }
                    const name = longName || ch;
                    if (spec && spec.type === "string") {
                        if (j + 1 < shorts.length) {
                            recordOption(name, `-${ch}`, i, shorts.slice(j + 1), true);
                            break;
                        }
                        if (i + 1 >= args.length) {
                            throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_INVALID_OPTION_VALUE", `Option '-${ch}' argument missing`);
                        }
                        recordOption(name, `-${ch}`, i, String(args[++i]), false);
                        break;
                    }
                    recordOption(name, `-${ch}`, i, true, undefined);
                }
                continue;
            }
            if (!allowPositionals) {
                throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_UNEXPECTED_POSITIONAL", `Unexpected argument '${arg}'`);
            }
            positionals.push(arg);
            if (returnTokens) tokens.push({ kind: "positional", value: arg, index: i });
        }

        for (const longName of objectKeys(options)) {
            const spec = options[longName];
            if (spec.default !== undefined && values[longName] === undefined) {
                values[longName] = arrayIsArray(spec.default) ? spec.default.slice() : spec.default;
            }
        }

        const out = { values, positionals };
        if (returnTokens) out.tokens = tokens;
        return out;
    }

    const STYLE_CODES = {
        reset: [0, 0],
        bold: [1, 22],
        dim: [2, 22],
        italic: [3, 23],
        underline: [4, 24],
        blink: [5, 25],
        inverse: [7, 27],
        hidden: [8, 28],
        strikethrough: [9, 29],
        doubleunderline: [21, 24],
        black: [30, 39],
        red: [31, 39],
        green: [32, 39],
        yellow: [33, 39],
        blue: [34, 39],
        magenta: [35, 39],
        cyan: [36, 39],
        white: [37, 39],
        gray: [90, 39],
        grey: [90, 39],
        blackBright: [90, 39],
        redBright: [91, 39],
        greenBright: [92, 39],
        yellowBright: [93, 39],
        blueBright: [94, 39],
        magentaBright: [95, 39],
        cyanBright: [96, 39],
        whiteBright: [97, 39],
        bgBlack: [40, 49],
        bgRed: [41, 49],
        bgGreen: [42, 49],
        bgYellow: [43, 49],
        bgBlue: [44, 49],
        bgMagenta: [45, 49],
        bgCyan: [46, 49],
        bgWhite: [47, 49],
        bgGray: [100, 49],
        bgGrey: [100, 49],
        bgBlackBright: [100, 49],
        bgRedBright: [101, 49],
        bgGreenBright: [102, 49],
        bgYellowBright: [103, 49],
        bgBlueBright: [104, 49],
        bgMagentaBright: [105, 49],
        bgCyanBright: [106, 49],
        bgWhiteBright: [107, 49],
    };

    function styleTextFn(format, text, options) {
        assertString(text, "text");
        if (options && typeof options === "object" && options.validateStream !== false && options.stream) {
            if (!options.stream.isTTY) return text;
        }
        const formats = arrayIsArray(format) ? format : [format];
        let result = text;
        for (let i = formats.length - 1; i >= 0; i--) {
            const name = formats[i];
            const pair = hasOwn(STYLE_CODES, name) ? STYLE_CODES[name] : null;
            if (!pair) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", `Unknown style format: ${String(name)}`);
            }
            result = `\x1b[${pair[0]}m${result}\x1b[${pair[1]}m`;
        }
        return result;
    }

    function stripVTControlCharactersFn(str) {
        assertString(str, "str");
        // Strip CSI, OSC, and single-ESC ANSI/VT sequences.
        return str
            .replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, "")
            .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, "")
            .replace(/\x1b[@-Z\\-_]/g, "");
    }

    class TextEncoder {
        get encoding() {
            return "utf-8";
        }

        encode(input = "") {
            const str = input === undefined ? "" : String(input);
            const bytes = host.bufferDecode(str, "utf8");
            return new makeUint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        }

        encodeInto(source, destination) {
            const str = String(source);
            if (!(destination instanceof makeUint8Array)) {
                throw new makeTypeError("destination must be a Uint8Array");
            }
            let read = 0;
            let written = 0;
            while (read < str.length) {
                const cp = str.codePointAt(read);
                const charLen = cp > 0xffff ? 2 : 1;
                const byteNeed = cp <= 0x7f ? 1 : cp <= 0x7ff ? 2 : cp <= 0xffff ? 3 : 4;
                if (written + byteNeed > destination.length) {
                    break;
                }
                if (byteNeed === 1) {
                    destination[written++] = cp;
                } else if (byteNeed === 2) {
                    destination[written++] = 0xc0 | (cp >> 6);
                    destination[written++] = 0x80 | (cp & 0x3f);
                } else if (byteNeed === 3) {
                    destination[written++] = 0xe0 | (cp >> 12);
                    destination[written++] = 0x80 | ((cp >> 6) & 0x3f);
                    destination[written++] = 0x80 | (cp & 0x3f);
                } else {
                    destination[written++] = 0xf0 | (cp >> 18);
                    destination[written++] = 0x80 | ((cp >> 12) & 0x3f);
                    destination[written++] = 0x80 | ((cp >> 6) & 0x3f);
                    destination[written++] = 0x80 | (cp & 0x3f);
                }
                read += charLen;
            }
            return { read, written };
        }
    }

    function normalizeTextDecoderLabel(label) {
        const norm = String(label).trim().toLowerCase();
        switch (norm) {
            case "utf-8":
            case "utf8":
            case "unicode-1-1-utf-8":
                return "utf-8";
            case "utf-16le":
            case "utf-16":
            case "utf16le":
            case "ucs-2":
            case "ucs2":
                return "utf-16le";
            case "utf-16be":
                return "utf-16be";
            case "latin1":
            case "iso-8859-1":
            case "windows-1252":
            case "ascii":
                return "windows-1252";
            default:
                throw makeNodeError(makeRangeError, "ERR_ENCODING_NOT_SUPPORTED", `The "${label}" encoding is not supported`);
        }
    }

    class TextDecoder {
        constructor(label = "utf-8", options = {}) {
            this._encoding = normalizeTextDecoderLabel(label);
            const opts = options && typeof options === "object" ? options : {};
            this._fatal = Boolean(opts.fatal);
            this._ignoreBOM = Boolean(opts.ignoreBOM);
            this._bomSeen = false;
            this._pending = [];
        }

        get encoding() { return this._encoding; }
        get fatal() { return this._fatal; }
        get ignoreBOM() { return this._ignoreBOM; }

        decode(input, options) {
            const stream = Boolean(options && typeof options === "object" && options.stream);
            let bytes;
            if (input === undefined) {
                bytes = new makeUint8Array(0);
            } else {
                const view = readViewSlice(input);
                if (view !== null) {
                    bytes = view;
                } else if (isRealArrayBuffer(input)) {
                    bytes = new makeUint8Array(input);
                } else {
                    throw new makeTypeError("input must be an ArrayBuffer or ArrayBufferView");
                }
            }

            if (this._encoding === "windows-1252") {
                const out = host.bufferEncode(bytes, "latin1");
                if (!stream) this._pending = [];
                return out;
            }

            if (this._encoding === "utf-16le" || this._encoding === "utf-16be") {
                const isBE = this._encoding === "utf-16be";
                const combined = this._pending.length > 0
                    ? new makeUint8Array(this._pending.length + bytes.length)
                    : bytes;
                if (this._pending.length > 0) {
                    combined.set(this._pending, 0);
                    combined.set(bytes, this._pending.length);
                    this._pending = [];
                }
                let usable = combined.length;
                if (stream && (usable % 2) !== 0) {
                    this._pending = [combined[usable - 1]];
                    usable -= 1;
                }
                let out = "";
                for (let i = 0; i + 1 < usable; i += 2) {
                    const unit = isBE
                        ? ((combined[i] << 8) | combined[i + 1])
                        : (combined[i] | (combined[i + 1] << 8));
                    out += String.fromCharCode(unit);
                }
                if ((usable % 2) !== 0) {
                    if (this._fatal) {
                        throw makeNodeError(makeTypeError, "ERR_ENCODING_INVALID_ENCODED_DATA", "The encoded data was not valid for encoding utf-16");
                    }
                    out += "\ufffd";
                }
                if (!this._ignoreBOM && !this._bomSeen && out.length > 0) {
                    this._bomSeen = true;
                    if (out.charCodeAt(0) === 0xfeff) {
                        out = out.slice(1);
                    }
                }
                if (!stream) {
                    this._bomSeen = false;
                    this._pending = [];
                }
                return out;
            }

            // UTF-8 streaming decode
            const combined = this._pending.length > 0
                ? new makeUint8Array(this._pending.length + bytes.length)
                : bytes;
            if (this._pending.length > 0) {
                combined.set(this._pending, 0);
                combined.set(bytes, this._pending.length);
                this._pending = [];
            }

            let end = combined.length;
            if (stream && end > 0) {
                // Check for trailing incomplete UTF-8 multi-byte sequence.
                let trail = 0;
                while (trail < 3 && trail < end && (combined[end - 1 - trail] & 0xc0) === 0x80) {
                    trail++;
                }
                if (trail < end) {
                    const lead = combined[end - 1 - trail];
                    const expectedLen = (lead & 0xe0) === 0xc0 ? 2 : (lead & 0xf0) === 0xe0 ? 3 : (lead & 0xf8) === 0xf0 ? 4 : 1;
                    if (trail + 1 < expectedLen) {
                        const split = end - 1 - trail;
                        this._pending = Array.from(combined.subarray(split));
                        end = split;
                    }
                }
            }

            const slice = combined.subarray(0, end);
            if (this._fatal && !host.bufferIsUtf8(slice)) {
                throw makeNodeError(makeTypeError, "ERR_ENCODING_INVALID_ENCODED_DATA", "The encoded data was not valid for encoding utf-8");
            }
            let out = host.bufferEncode(slice, "utf8");
            if (!this._ignoreBOM && !this._bomSeen && out.length > 0) {
                this._bomSeen = true;
                if (out.charCodeAt(0) === 0xfeff) {
                    out = out.slice(1);
                }
            }
            if (!stream) {
                this._bomSeen = false;
                this._pending = [];
            }
            return out;
        }
    }

    const MAX_NODE_DEBUG_CHARS = 4096;
    const MAX_NODE_DEBUG_PARTS = 256;
    const MAX_NODE_DEBUG_PART_CHARS = 256;

    function isDebugSeparator(code) {
        return code === 44 || code <= 32;
    }

    // Linear `*` glob: split on `*` (consecutive stars collapse to empty segments),
    // match the prefix, scan middle segments forward with `indexOf`, then the suffix.
    // No `RegExp` — a pattern of many `*` must stay O(n + m), not catastrophic backtracking.
    function debugGlobMatches(pattern, text) {
        const segments = pattern.split("*");
        if (segments.length === 1) return pattern === text;
        const prefix = segments[0];
        const suffix = segments[segments.length - 1];
        if (text.length < prefix.length + suffix.length) return false;
        if (prefix.length > 0 && !text.startsWith(prefix)) return false;
        if (suffix.length > 0 && !text.endsWith(suffix)) return false;
        let pos = prefix.length;
        const endLimit = text.length - suffix.length;
        for (let i = 1; i < segments.length - 1; i++) {
            const seg = segments[i];
            if (seg.length === 0) continue;
            const idx = text.indexOf(seg, pos);
            if (idx < 0 || idx + seg.length > endLimit) return false;
            pos = idx + seg.length;
        }
        return pos <= endLimit;
    }

    function debugSectionEnabled(section) {
        const raw = processMod.env && processMod.env.NODE_DEBUG;
        if (typeof raw !== "string" || raw.length === 0) return false;
        const source = raw.length > MAX_NODE_DEBUG_CHARS ? raw.slice(0, MAX_NODE_DEBUG_CHARS) : raw;
        const parts = [];
        let start = 0;
        for (let i = 0; i <= source.length && parts.length < MAX_NODE_DEBUG_PARTS; i++) {
            const atEnd = i === source.length;
            if (atEnd || isDebugSeparator(source.charCodeAt(i))) {
                const partLen = i - start;
                if (partLen > 0 && partLen <= MAX_NODE_DEBUG_PART_CHARS) {
                    parts.push(source.slice(start, i).toUpperCase());
                }
                start = i + 1;
            }
        }
        if (parts.length === 0) return false;
        const target = String(section).toUpperCase();
        for (let i = 0; i < parts.length; i++) {
            if (debugGlobMatches(parts[i], target)) return true;
        }
        return false;
    }

    function debuglogFn(section, callback) {
        if (typeof section !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "section" argument must be of type string.${formatArgTypeReceived(section)}`,
            );
        }
        let initialized = false;
        let enabled = false;
        function init() {
            if (initialized) return;
            initialized = true;
            enabled = debugSectionEnabled(section);
        }
        function debug(...args) {
            init();
            if (typeof callback === "function") {
                const cb = callback;
                callback = undefined;
                cb(debug);
            }
            if (!enabled) return;
            const msg = formatFn(...args);
            const line = `${section.toUpperCase()} ${processMod.pid}: ${msg}\n`;
            processMod.stderr.write(line);
        }
        objectDefineProperty(debug, "enabled", {
            enumerable: true,
            configurable: true,
            get() {
                init();
                return enabled;
            },
        });
        return debug;
    }

    const abortedRegistry = NativeFinalizationRegistry
        ? new NativeFinalizationRegistry((held) => {
            const sig = weakRefDeref(held.signalRef);
            const fn = weakRefDeref(held.listenerRef);
            if (sig && fn && typeof sig.removeEventListener === "function") {
                try {
                    sig.removeEventListener("abort", fn);
                } catch {
                    // Ignore non-standard signal removeEventListener failures.
                }
            }
        })
        : null;

    function attachWeakAbortPromise(signal, resourceRef, held, token) {
        const signalRef = held.signalRef;
        const NativePromise = bootProtos.NativePromise;
        return new NativePromise((resolve, reject) => {
            function onAbort() {
                const sig = weakRefDeref(signalRef);
                if (sig && typeof sig.removeEventListener === "function") {
                    try {
                        sig.removeEventListener("abort", onAbort);
                    } catch {
                        // Ignore non-standard signal removeEventListener failures.
                    }
                }
                try {
                    finalizationUnregister(abortedRegistry, token);
                } catch {
                    // Ignore unregister errors.
                }
                if (weakRefDeref(resourceRef) !== undefined) {
                    resolve();
                }
            }
            held.listenerRef = new NativeWeakRef(onAbort);
            const onceOpts = objectCreate(null);
            onceOpts.once = true;
            try {
                signal.addEventListener("abort", onAbort, onceOpts);
            } catch (err) {
                if (typeof signal.removeEventListener === "function") {
                    try {
                        signal.removeEventListener("abort", onAbort);
                    } catch {
                        // Ignore cleanup error.
                    }
                }
                try {
                    finalizationUnregister(abortedRegistry, token);
                } catch {
                    // Ignore cleanup error.
                }
                reject(err);
            }
        });
    }

    function abortedFn(signal, resource) {
        if (
            signal === null
            || typeof signal !== "object"
            || typeof signal.aborted !== "boolean"
            || typeof signal.addEventListener !== "function"
        ) {
            return bootPromiseReject(
                makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "signal" argument must be an instance of AbortSignal.${formatArgTypeReceived(signal)}`,
                ),
            );
        }
        if (
            resource === null
            || (typeof resource !== "object" && typeof resource !== "function")
        ) {
            return bootPromiseReject(
                makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    `The "resource" argument must be of type object.${formatArgTypeReceived(resource)}`,
                ),
            );
        }
        if (signal.aborted) {
            return bootPromiseResolve();
        }
        if (!NativeWeakRef || !abortedRegistry) {
            return bootPromiseReject(
                makeNodeError(
                    makeError,
                    "ERR_UNSUPPORTED",
                    "util.aborted requires WeakRef and FinalizationRegistry support",
                ),
            );
        }
        const resourceRef = new NativeWeakRef(resource);
        const token = objectCreate(null);
        const held = objectCreate(null);
        held.signalRef = new NativeWeakRef(signal);
        held.listenerRef = null;
        try {
            finalizationRegister(abortedRegistry, resource, held, token);
        } finally {
            // Clear `resource` and keep all closures in `attachWeakAbortPromise`
            // so no shared closure context retains the target strongly.
            resource = null;
        }
        return attachWeakAbortPromise(signal, resourceRef, held, token);
    }

    function parseEnvFn(content) {
        if (typeof content !== "string") {
            throw makeNodeError(
                makeTypeError,
                "ERR_INVALID_ARG_TYPE",
                `The "content" argument must be of type string.${formatArgTypeReceived(content)}`,
            );
        }
        const out = objectCreate(null);
        let text = "";
        let segment = 0;
        for (let k = 0; k < content.length; k += 1) {
            if (bootStringCharCodeAt(content, k) === 13) {
                text += stringSlice(content, segment, k);
                segment = k + 1;
            }
        }
        text += stringSlice(content, segment);
        const len = text.length;
        let i = 0;
        let noMoreDq = false;
        let noMoreSq = false;
        let noMoreBt = false;
        while (i < len) {
            while (
                i < len
                && (bootStringCharCodeAt(text, i) === 32 || bootStringCharCodeAt(text, i) === 9 || bootStringCharCodeAt(text, i) === 10)
            ) {
                i++;
            }
            if (i >= len) break;
            if (bootStringCharCodeAt(text, i) === 35) {
                while (i < len && bootStringCharCodeAt(text, i) !== 10) i++;
                continue;
            }
            let lineEnd = stringIndexOf(text, "\n", i);
            if (lineEnd === -1) lineEnd = len;
            if (stringStartsWith(text, "export", i) && i + 6 < lineEnd
                && (bootStringCharCodeAt(text, i + 6) === 32 || bootStringCharCodeAt(text, i + 6) === 9)) {
                i += 6;
                while (i < lineEnd && (bootStringCharCodeAt(text, i) === 32 || bootStringCharCodeAt(text, i) === 9)) i++;
            }
            let eqIdx = -1;
            for (let k = i; k < lineEnd; k++) {
                if (bootStringCharCodeAt(text, k) === 61) {
                    eqIdx = k;
                    break;
                }
            }
            if (eqIdx === -1) {
                i = lineEnd + 1;
                continue;
            }
            const key = stringTrim(stringSlice(text, i, eqIdx));
            if (key.length === 0) {
                i = lineEnd + 1;
                continue;
            }
            let valStart = eqIdx + 1;
            while (valStart < lineEnd && (bootStringCharCodeAt(text, valStart) === 32 || bootStringCharCodeAt(text, valStart) === 9)) {
                valStart++;
            }
            if (valStart >= lineEnd) {
                defineDataProp(out, key, "");
                i = lineEnd + 1;
                continue;
            }
            const quoteCode = bootStringCharCodeAt(text, valStart);
            const quote = quoteCode === 34 ? "\"" : quoteCode === 39 ? "'" : quoteCode === 96 ? "`" : "";
            const canCheckQuote = (quote === "\"" && !noMoreDq)
                || (quote === "'" && !noMoreSq)
                || (quote === "`" && !noMoreBt);
            if (canCheckQuote) {
                const closeIdx = stringIndexOf(text, quote, valStart + 1);
                if (closeIdx !== -1) {
                    let raw = stringSlice(text, valStart + 1, closeIdx);
                    if (quote === "\"") {
                        let converted = "";
                        let from = 0;
                        let at = stringIndexOf(raw, "\\n", from);
                        while (at !== -1) {
                            converted += stringSlice(raw, from, at) + "\n";
                            from = at + 2;
                            at = stringIndexOf(raw, "\\n", from);
                        }
                        raw = converted + stringSlice(raw, from);
                    }
                    defineDataProp(out, key, raw);
                    const nextNl = stringIndexOf(text, "\n", closeIdx + 1);
                    i = nextNl === -1 ? len : nextNl + 1;
                    continue;
                }
                if (quote === "\"") noMoreDq = true;
                else if (quote === "'") noMoreSq = true;
                else noMoreBt = true;
            }
            let rawLine = stringSlice(text, valStart, lineEnd);
            const hashIdx = stringIndexOf(rawLine, "#");
            if (hashIdx !== -1) rawLine = stringSlice(rawLine, 0, hashIdx);
            defineDataProp(out, key, stringTrim(rawLine));
            i = lineEnd + 1;
        }
        return out;
    }

    const utilMod = Object.freeze({
        format: formatFn,
        formatWithOptions,
        inspect: inspectFn,
        promisify: promisifyFn,
        callbackify: callbackifyFn,
        deprecate: deprecateFn,
        inherits: inheritsFn,
        parseArgs: parseArgsFn,
        parseEnv: parseEnvFn,
        styleText: styleTextFn,
        stripVTControlCharacters: stripVTControlCharactersFn,
        TextEncoder,
        TextDecoder,
        isDeepStrictEqual,
        aborted: abortedFn,
        debuglog: debuglogFn,
        debug: debuglogFn,
        types: utilTypesMod,
    });
