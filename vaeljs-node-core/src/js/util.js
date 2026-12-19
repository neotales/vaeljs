    // -------------------------------------------------------------------------
    // node:util/types
    // -------------------------------------------------------------------------
    const objectToString = fnCallBind(Object.prototype.toString);
    const dateGetTime = fnCallBind(Date.prototype.getTime);
    const regExpSource = fnCallBind(getOwnPropertyDescriptor(RegExp.prototype, "source").get);
    const deepArrayPush = fnCallBind(Array.prototype.push);
    // Bootstrap-captured intrinsics used on comparison and inspection paths.
    const utilObjectIs = Object.is;
    const utilObjectGetOwnPropertyNames = Object.getOwnPropertyNames;
    const utilObjectGetOwnPropertySymbols = Object.getOwnPropertySymbols;
    const utilObjectSetPrototypeOf = Object.setPrototypeOf;
    const utilMathMin = Math.min;
    const utilPromiseCtor = Promise;
    const utilSymbolToStringTag = Symbol.toStringTag;
    const utilObjectPrototype = Object.prototype;
    // Null-prototype descriptor builder: every `objectDefineProperty` call
    // in this file routes through a descriptor created with
    // `objectCreate(null)`, so a tampered `Object.prototype` accessor
    // (`get`/`set`/`value`/...) can never intercept descriptor reads
    // during definition (Audit M-3).
    function nullProtoDescriptor(fields) {
        const desc = objectCreate(null);
        const keys = objectKeys(fields);
        for (let i = 0; i < keys.length; i++) desc[keys[i]] = fields[keys[i]];
        return desc;
    }
    function nullProtoDescriptorCopy(desc) {
        const copy = objectCreate(null);
        if (hasOwn(desc, "value")) copy.value = desc.value;
        if (hasOwn(desc, "writable")) copy.writable = desc.writable;
        if (hasOwn(desc, "enumerable")) copy.enumerable = desc.enumerable;
        if (hasOwn(desc, "configurable")) copy.configurable = desc.configurable;
        if (hasOwn(desc, "get")) copy.get = desc.get;
        if (hasOwn(desc, "set")) copy.set = desc.set;
        return copy;
    }
    // Species-free promise adoption (R3/R4): for a genuine promise the
    // native `host.utilAttachPromiseReaction` op attaches reactions
    // directly (V8 `Promise::then2` / QuickJS `JS_PromiseThen`), creating
    // a base-%Promise% capability without reading `constructor` or
    // `Promise[Symbol.species]` and without mutating the caller's promise
    // (frozen or otherwise). A plain `await` is NOT species-free for a
    // frozen `Promise` subclass instance: `PromiseResolve(%Promise%, p)`
    // sees `p.constructor !== %Promise%`, falls back to `p.then(...)`,
    // and `SpeciesConstructor` then consults `Promise[Symbol.species]`
    // (which may throw). When no native attach op is available, an
    // already-settled genuine promise is read directly via
    // `host.utilPromiseState`/`utilPromiseResult` (zero JS calls); the
    // `await` path below remains only for thenables and non-promise
    // results (and as a last-resort fallback).
    async function adoptPromiseResult(result, onFulfilled, onRejected) {
        let isGenuinePromise = false;
        try {
            isGenuinePromise = typeof host.utilIsPromise === "function" && host.utilIsPromise(result);
        } catch {
            isGenuinePromise = false;
        }
        if (isGenuinePromise) {
            if (typeof host.utilAttachPromiseReaction === "function") {
                try {
                    if (host.utilAttachPromiseReaction(result, onFulfilled, onRejected)) return;
                } catch {
                    // Fall through to the settled/fast paths below.
                }
            }
            if (typeof host.utilPromiseState === "function" && typeof host.utilPromiseResult === "function") {
                try {
                    const state = host.utilPromiseState(result);
                    if (state === "fulfilled") {
                        onFulfilled(host.utilPromiseResult(result));
                        return;
                    }
                    if (state === "rejected") {
                        onRejected(host.utilPromiseResult(result));
                        return;
                    }
                } catch {
                    // Fall through to the `await` path below.
                }
            }
        }
        let value;
        try {
            value = await result;
        } catch (err) {
            onRejected(err);
            return;
        }
        onFulfilled(value);
    }
    // `callbackify` callback delivery (R5): the user callback is invoked
    // from a bootstrap-captured microtask — the same scheduling path
    // `process.nextTick` uses (`scheduleMicrotask` in `node_compat.js`),
    // minus its call-time global `queueMicrotask` read, which guest code
    // could poison. The boot capture (`bootQueueMicrotask`, taken before
    // any guest code runs) cannot be hijacked that way, and neither can
    // poisoning `process.nextTick` itself. Delivering `cb` from the
    // microtask (rather than directly inside the promise reaction)
    // keeps the reaction handler from ever throwing: a synchronous
    // throw from `cb` therefore surfaces as an uncaught exception —
    // matching Node `util.callbackify` — instead of being silently
    // swallowed by the native reaction's marked-handled derived
    // promise (`host.utilAttachPromiseReaction`). The async-context
    // wrap mirrors `scheduleMicrotask`/`process.nextTick`.
    const utilBootQueueMicrotask = typeof bootQueueMicrotask === "function" ? bootQueueMicrotask : null;
    function scheduleCallbackifyCallback(invoke) {
        if (utilBootQueueMicrotask !== null) {
            const wrapped = wrapAsyncCallback ? wrapAsyncCallback(invoke) : invoke;
            utilBootQueueMicrotask(wrapped);
        } else {
            scheduleMicrotask(invoke);
        }
    }
    // Null-prototype `{ once: true }` listener options: a tampered
    // `Object.prototype.once` accessor/value can never intercept the read.
    function nullProtoOnceOptions() {
        const opts = objectCreate(null);
        defineDataProp(opts, "once", true);
        return opts;
    }

    // Individual flag getters read [[OriginalFlags]]. RegExp.prototype.flags
    // reads this.global and the other instance properties, so a user getter
    // would run even when inspect is asked not to invoke getters.
    function bindRegExpFlagGetter(name) {
        const desc = getOwnPropertyDescriptor(RegExp.prototype, name);
        const get = desc && desc.get;
        return typeof get === "function" ? fnCallBind(get) : null;
    }

    const regExpHasIndices = bindRegExpFlagGetter("hasIndices");
    const regExpGlobal = bindRegExpFlagGetter("global");
    const regExpIgnoreCase = bindRegExpFlagGetter("ignoreCase");
    const regExpMultiline = bindRegExpFlagGetter("multiline");
    const regExpDotAll = bindRegExpFlagGetter("dotAll");
    const regExpUnicode = bindRegExpFlagGetter("unicode");
    const regExpUnicodeSets = bindRegExpFlagGetter("unicodeSets");
    const regExpSticky = bindRegExpFlagGetter("sticky");

    function readRegExpInternalFlags(value) {
        let flags = "";
        if (regExpHasIndices && regExpHasIndices(value)) flags += "d";
        if (regExpGlobal && regExpGlobal(value)) flags += "g";
        if (regExpIgnoreCase && regExpIgnoreCase(value)) flags += "i";
        if (regExpMultiline && regExpMultiline(value)) flags += "m";
        if (regExpDotAll && regExpDotAll(value)) flags += "s";
        if (regExpUnicode && regExpUnicode(value)) flags += "u";
        if (regExpUnicodeSets && regExpUnicodeSets(value)) flags += "v";
        if (regExpSticky && regExpSticky(value)) flags += "y";
        return flags;
    }
    const mapSize = fnCallBind(getOwnPropertyDescriptor(Map.prototype, "size").get);
    const mapForEach = fnCallBind(Map.prototype.forEach);
    const setSize = fnCallBind(getOwnPropertyDescriptor(Set.prototype, "size").get);
    const setForEach = fnCallBind(Set.prototype.forEach);
    const weakMapHas = fnCallBind(WeakMap.prototype.has);
    const weakSetHas = fnCallBind(WeakSet.prototype.has);
    const promiseThen = fnCallBind(Promise.prototype.then);
    const boolValueOf = fnCallBind(Boolean.prototype.valueOf);
    const numValueOf = fnCallBind(Number.prototype.valueOf);
    const strValueOf = fnCallBind(String.prototype.valueOf);
    const symValueOf = fnCallBind(Symbol.prototype.valueOf);
    const bigIntValueOf = fnCallBind(BigInt.prototype.valueOf);
    const functionToString = fnCallBind(Function.prototype.toString);
    const dateToISOString = fnCallBind(Date.prototype.toISOString);
    const symbolToString = fnCallBind(Symbol.prototype.toString);
    const errorIsError = typeof Error.isError === "function" ? Error.isError : null;
    // Boot-captured intrinsics for the inspect/format paths (NUTIL-05 /
    // NCONS-04): resolving these at call time would let a tampered
    // `Array.prototype.join`, `String.prototype.charCodeAt`, or
    // `Number.prototype.toString` intercept every diagnostic call.
    const inspectArrayJoin = bootProtos.arrayJoinIntrinsic;
    const inspectArrayPush = deepArrayPush;
    const inspectCharCodeAt = bootStringCharCodeAt;
    const inspectStringSlice = stringSlice;
    const inspectNumToString = fnCallBind(Number.prototype.toString);
    const inspectArrayValuesFn = Array.prototype.values;
    const inspectRegExpTest = bootProtos.regExpTest;
    const inspectParseFloat = bootNumberParseFloat;

    const HEX_UPPER_DIGITS = "0123456789ABCDEF";
    const HEX_LOWER_DIGITS = "0123456789abcdef";
    function hexFromTable(code, width, table) {
        let n = code;
        let hex = "";
        if (n === 0) hex = stringSlice(table, 0, 1);
        while (n > 0) {
            const rem = n - mathFloor(n / 16) * 16;
            hex = stringSlice(table, rem, rem + 1) + hex;
            n = mathFloor(n / 16);
        }
        while (hex.length < width) hex = "0" + hex;
        return hex;
    }
    function hexUpper(code, width) {
        return hexFromTable(code, width, HEX_UPPER_DIGITS);
    }

    function hexLower(code, width) {
        return hexFromTable(code, width, HEX_LOWER_DIGITS);
    }

    // True when any object in the prototype chain carries an own
    // `Symbol.toStringTag` descriptor. Genuine `arguments` objects have
    // none anywhere in their chain, so a forged tag (own or inherited)
    // is detected rather than honoured (NUTIL-03).
    function hasToStringTagInChain(value) {
        let cur = value;
        let guard = 0;
        while (cur !== null && guard < 64) {
            guard += 1;
            let desc;
            try {
                desc = getOwnPropertyDescriptor(cur, utilSymbolToStringTag);
            } catch {
                return true;
            }
            if (desc !== undefined) return true;
            try {
                cur = getPrototypeOf(cur);
            } catch {
                return true;
            }
        }
        // Chain longer than the walk budget: fail closed (treat as
        // tagged) so callers reject instead of falling through to
        // `Object.prototype.toString`, which would run a deep getter.
        return cur !== null;
    }

    const AsyncFunctionCtor = (async function () {}).constructor;
    const GeneratorFunctionCtor = (function* () {}).constructor;
    const AsyncGeneratorFunctionCtor = (async function* () {}).constructor;
    const GeneratorProto = getPrototypeOf(getPrototypeOf((function* () {})()));
    const AsyncGeneratorProto = getPrototypeOf(getPrototypeOf((async function* () {})()));

    function safeFunctionSource(value) {
        try {
            return functionToString(value);
        } catch {
            return "";
        }
    }

    function isSourceWhitespace(ch) {
        return ch === " " || ch === "\t" || ch === "\n" || ch === "\r" || ch === "\f" || ch === "\v";
    }

    function asyncParenHasArrow(afterParen) {
        let depth = 0;
        for (let i = 0; i < afterParen.length; i++) {
            const ch = afterParen[i];
            if (ch === "(") {
                depth++;
            } else if (ch === ")") {
                depth--;
                if (depth === 0) {
                    let j = i + 1;
                    while (j < afterParen.length && isSourceWhitespace(afterParen[j])) j++;
                    return afterParen[j] === "=" && afterParen[j + 1] === ">";
                }
            }
        }
        return false;
    }

    function isAsyncMethodOrArrowSource(src) {
        if (!bootProtos.regExpTest(/^async/, src)) return false;
        const rest = stringSlice(src, 5);
        if (rest.length === 0) return false;
        if (!isSourceWhitespace(rest[0]) && rest[0] !== "(") return false;
        let index = 0;
        if (isSourceWhitespace(rest[0])) {
            while (index < rest.length && isSourceWhitespace(rest[index])) index++;
        }
        const tail = stringSlice(rest, index);
        if (tail.length === 0) return false;
        const first = tail[0];
        if (first === "(") return asyncParenHasArrow(tail);
        if (first === "[") return true;
        if (first === "#" || first === '"' || first === "'" || (first >= "0" && first <= "9")) return true;
        if (bootProtos.regExpTest(/^[A-Za-z_$]/, tail)) return true;
        return false;
    }

    function functionSourceBrand(value) {
        const raw = safeFunctionSource(value);
        if (raw.length === 0) return "none";
        const src = stringTrim(raw);
        if (bootProtos.regExpTest(/^async\s+function\s*\*/, src)) return "asyncGenerator";
        if (bootProtos.regExpTest(/^function\s*\*/, src)) return "generator";
        if (bootProtos.regExpTest(/^async\s+function\b/, src)) return "async";
        if (bootProtos.regExpTest(/^async\s*\*/, src)) return "asyncGenerator";
        if (bootProtos.regExpTest(/^\*/, src)) return "generator";
        if (isAsyncMethodOrArrowSource(src)) return "async";
        return "plain";
    }

    function functionProtoBrand(value) {
        let proto;
        try {
            proto = getPrototypeOf(value);
        } catch {
            return "none";
        }
        let depth = 0;
        while (proto !== null && depth < 16) {
            if (proto === AsyncGeneratorFunctionCtor.prototype) return "asyncGenerator";
            if (proto === GeneratorFunctionCtor.prototype) return "generator";
            if (proto === AsyncFunctionCtor.prototype) return "async";
            if (proto === Function.prototype) return "none";
            try {
                proto = getPrototypeOf(proto);
            } catch {
                return "none";
            }
            depth++;
        }
        return "none";
    }

    function matchesFunctionBrand(value, sourceBrand, protoBrand) {
        if (typeof value !== "function") return false;
        if (isProxyInspectValue(value)) return false;
        const source = functionSourceBrand(value);
        if (bootProtos.arrayIndexOfIntrinsic(sourceBrand, source) === -1) return false;
        const proto = functionProtoBrand(value);
        if (proto !== "none" && bootProtos.arrayIndexOfIntrinsic(protoBrand, proto) === -1) return false;
        return true;
    }

    // Host brand checks (V8 internal slots / QuickJS class ids) are
    // authoritative when present: they cannot be satisfied by rewiring a
    // prototype or forging `Symbol.toStringTag` (NUTIL-03). The pure-JS
    // source/prototype heuristics remain only as a no-host fallback.
    function hostBrandOrNull(op, value) {
        if (typeof op !== "function") return null;
        try {
            return !!op(value);
        } catch {
            return false;
        }
    }

    function isAsyncFunctionBrand(value) {
        const hostAsync = hostBrandOrNull(host.utilIsAsyncFunction, value);
        if (hostAsync !== null) {
            if (hostAsync) return true;
            const hostGen = hostBrandOrNull(host.utilIsGeneratorFunction, value);
            if (hostGen) return functionSourceBrand(value) === "asyncGenerator";
            return false;
        }
        return matchesFunctionBrand(value, ["async", "asyncGenerator"], ["async", "asyncGenerator"]);
    }

    function isGeneratorFunctionBrand(value) {
        const hostGen = hostBrandOrNull(host.utilIsGeneratorFunction, value);
        if (hostGen !== null) {
            if (hostGen) return true;
            const hostAsync = hostBrandOrNull(host.utilIsAsyncFunction, value);
            if (hostAsync) return functionSourceBrand(value) === "asyncGenerator";
            return false;
        }
        return matchesFunctionBrand(value, ["generator", "asyncGenerator"], ["generator", "asyncGenerator"]);
    }

    function isNativeErrorBrand(value) {
        if (typeof host.utilIsNativeError === "function") {
            try {
                return !!host.utilIsNativeError(value);
            } catch {
                return false;
            }
        }
        if (errorIsError !== null) {
            try {
                return !!errorIsError(value);
            } catch {
                return false;
            }
        }
        if (value === null || typeof value !== "object") return false;
        try {
            if (hasToStringTagInChain(value)) return false;
            if (isProxyInspectValue(value)) return false;
            return value instanceof makeError;
        } catch {
            return false;
        }
    }

    function checkTag(value, tag) {
        if (value === null || typeof value !== "object") return false;
        try {
            return taTagOf(value) === tag;
        } catch {
            return false;
        }
    }

    // Native brand checks never walk prototypes or read `.then`. A missing host
    // op fails closed so structural lookalikes cannot pass as the real brand.
    function hostTypeBrand(op, value) {
        if (typeof op !== "function") return false;
        try {
            return !!op(value);
        } catch {
            return false;
        }
    }

    const utilTypesMod = objectFreeze({
        isAnyArrayBuffer(value) {
            return isRealArrayBuffer(value);
        },
        isArgumentsObject(value) {
            if (value === null || typeof value !== "object") return false;
            if (typeof host.utilIsArgumentsObject === "function") {
                return hostTypeBrand(host.utilIsArgumentsObject, value);
            }
            try {
                if (isProxyInspectValue(value)) return false;
                if (arrayIsArray(value)) return false;
                // A genuine arguments object carries no `Symbol.toStringTag`
                // anywhere in its chain; `Object.prototype.toString` then
                // reports "[object Arguments]" from the internal class.
                // Any forged tag in the chain is therefore disqualifying,
                // and the own `length`/`callee`/iterator slots must match
                // the canonical arguments shape (NUTIL-03).
                if (hasToStringTagInChain(value)) return false;
                if (objectToString(value) !== "[object Arguments]") return false;
                const lenDesc = getOwnPropertyDescriptor(value, "length");
                if (lenDesc === undefined || !hasOwn(lenDesc, "value")) return false;
                if (typeof lenDesc.value !== "number" || !numberIsInteger(lenDesc.value) || lenDesc.value < 0) return false;
                if (getOwnPropertyDescriptor(value, "callee") === undefined) return false;
                const iterDesc = getOwnPropertyDescriptor(value, symbolIterator);
                if (iterDesc === undefined || !hasOwn(iterDesc, "value") || iterDesc.value !== inspectArrayValuesFn) return false;
                return true;
            } catch {
                return false;
            }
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
            return isAsyncFunctionBrand(value);
        },
        isBigIntObject(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                bigIntValueOf(value);
                return true;
            } catch {
                return false;
            }
        },
        isCryptoKey(value) {
            if (value === null || (typeof value !== "object" && typeof value !== "function")) return false;
            if (isProxyInspectValue(value)) return false;
            try {
                // `webCrypto` (factory scope) exposes the WebCrypto slot
                // WeakMap reader; only genuine CryptoKey instances have a slot.
                const getter = typeof webCrypto !== "undefined" && webCrypto !== null
                    ? webCrypto.getCryptoKeySlot : undefined;
                if (typeof getter !== "function") return false;
                return getter(value) !== undefined && getter(value) !== null;
            } catch {
                return false;
            }
        },
        isExternal(value) {
            // No JS-reachable external (FFI/native) objects exist in this
            // runtime; every JS value is internal. Node likewise returns
            // `false` for all ordinary JS values.
            void value;
            return false;
        },
        isFloat16Array(value) {
            return checkTag(value, "Float16Array");
        },
        isKeyObject(value) {
            if (value === null || (typeof value !== "object" && typeof value !== "function")) return false;
            if (isProxyInspectValue(value)) return false;
            try {
                // `keyObjectMaterial` (factory scope) is the node:crypto
                // KeyObject slot WeakMap; only genuine KeyObjects have a slot.
                return typeof keyObjectMaterial !== "undefined"
                    && weakMapGet(keyObjectMaterial, value) !== undefined;
            } catch {
                return false;
            }
        },
        isAsyncGeneratorFunction(value) {
            return matchesFunctionBrand(value, ["asyncGenerator"], ["asyncGenerator"]);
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
            return isGeneratorFunctionBrand(value);
        },
        isGeneratorObject(value) {
            if (value === null || typeof value !== "object") return false;
            if (typeof host.utilIsGeneratorObject === "function") {
                return hostTypeBrand(host.utilIsGeneratorObject, value);
            }
            try {
                if (isProxyInspectValue(value)) return false;
                if (getOwnPropertyDescriptor(value, utilSymbolToStringTag) !== undefined) return false;
                const proto = getPrototypeOf(value);
                if (proto === null) return false;
                const shared = getPrototypeOf(proto);
                return shared === GeneratorProto || shared === AsyncGeneratorProto;
            } catch {
                return false;
            }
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
            return hostTypeBrand(host.utilIsMapIterator, value);
        },
        isModuleNamespaceObject(value) {
            return hostTypeBrand(host.utilIsModuleNamespaceObject, value);
        },
        isNativeError(value) {
            return isNativeErrorBrand(value);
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
            return hostTypeBrand(host.utilIsPromise, value);
        },
        isProxy(value) {
            if (typeof host.utilIsProxy === "function") {
                return !!host.utilIsProxy(value);
            }
            return false;
        },
        isRegExp(value) {
            if (value === null || typeof value !== "object") return false;
            try {
                regExpSource(value);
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
            return hostTypeBrand(host.utilIsSetIterator, value);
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

    // Identity-only brands: distinct WeakMap/WeakSet/Promise instances are
    // never deeply equal, even though they expose no enumerable keys
    // (NUTIL-11). Identity (`Object.is`/`===`) is handled by callers first.
    function isIdentityOnlyPair(val1, val2) {
        return utilTypesMod.isWeakMap(val1) || utilTypesMod.isWeakMap(val2)
            || utilTypesMod.isWeakSet(val1) || utilTypesMod.isWeakSet(val2)
            || utilTypesMod.isPromise(val1) || utilTypesMod.isPromise(val2);
    }

    // Cheap structural fingerprint used only to bucket Set/Map candidates
    // in strict mode (NUTIL-06). Contract: deeply-equal values always
    // produce the same fingerprint; a `null` ("complex") fingerprint means
    // "compare against everything". Accessors, proxies, cycles, functions
    // and over-deep/over-wide values are complex, so no getter or trap is
    // ever invoked and correctness never depends on the fingerprint.
    function deepFingerprint(value, depth, path, budget) {
        budget.n += 1;
        if (budget.n > 512) return null;
        if (value === null) return "null";
        const t = typeof value;
        if (t === "undefined") return "u";
        if (t === "boolean") return value ? "b:1" : "b:0";
        if (t === "number") {
            if (bootNumberIsNaN(value)) return "n:NaN";
            return utilObjectIs(value, -0) ? "n:-0" : "n:" + stringCoerce(value);
        }
        if (t === "bigint") return "bi:" + stringCoerce(value);
        if (t === "string") return "s:" + value.length + ":" + value;
        if (t === "symbol") {
            try {
                return "sy:" + symbolToString(value);
            } catch {
                return null;
            }
        }
        if (t === "function") return null;
        if (isProxyInspectValue(value)) return null;
        if (depth > 3) return null;
        for (let i = 0; i < path.length; i++) {
            if (path[i] === value) return null;
        }
        // Plain-prototype shortcut (as in inspect): objects on
        // Object.prototype / null / Array.prototype cannot carry Date,
        // RegExp, Map, TypedArray etc. slots in the common case, so the
        // throwing brand probes are skipped. Fingerprinting contract is
        // preserved (equal values fingerprint identically); a guest who
        // rewires a branded object's prototype only loses bucket
        // selectivity, never correctness.
        let fpPlainProto;
        try { fpPlainProto = getPrototypeOf(value); } catch { fpPlainProto = undefined; }
        const fpPlain = fpPlainProto === null || fpPlainProto === utilObjectPrototype
            || (fpPlainProto === arrayPrototype && arrayIsArray(value));
        if (!fpPlain) {
        if (utilTypesMod.isWeakMap(value) || utilTypesMod.isWeakSet(value) || utilTypesMod.isPromise(value)) return null;
        if (utilTypesMod.isDate(value)) return "date:" + stringCoerce(dateGetTime(value));
        if (utilTypesMod.isRegExp(value)) {
            let last = "";
            const d = getOwnPropertyDescriptor(value, "lastIndex");
            if (d !== undefined && hasOwn(d, "value")) last = stringCoerce(d.value);
            return "re:" + regExpSource(value) + "/" + readRegExpInternalFlags(value) + "@" + last;
        }
        if (utilTypesMod.isNativeError(value)) {
            return "err:" + stringCoerce(readErrorStringField(value, "name")) + "|" + stringCoerce(readErrorStringField(value, "message"));
        }
        if (utilTypesMod.isBoxedPrimitive(value)) {
            if (utilTypesMod.isNumberObject(value)) return "boxn:" + stringCoerce(numValueOf(value));
            if (utilTypesMod.isStringObject(value)) return "boxs:" + strValueOf(value);
            if (utilTypesMod.isBooleanObject(value)) return "boxb:" + stringCoerce(boolValueOf(value));
            if (utilTypesMod.isSymbolObject(value)) return "boxsy";
            try {
                return "boxbi:" + stringCoerce(bigIntValueOf(value));
            } catch {
                return null;
            }
        }
        const sampleBytes = (bytes) => {
            const len = bytes.length;
            let sample = "";
            const takeHead = len > 32 ? 32 : len;
            for (let i = 0; i < takeHead; i++) sample += hexUpper(bytes[i], 2);
            if (len > 32) {
                const mid = mathFloor(len / 2) - 8;
                for (let i = mid; i < mid + 16 && i < len; i++) sample += hexUpper(bytes[i], 2);
                for (let i = len - 16; i < len; i++) sample += hexUpper(bytes[i], 2);
            }
            return sample;
        };
        const view = readViewSlice(value);
        if (view !== null) {
            const tag = taTagOf(value);
            return "view:" + stringCoerce(tag) + ":" + view.length + ":" + sampleBytes(view);
        }
        if (isRealArrayBuffer(value)) {
            const isSab = utilTypesMod.isSharedArrayBuffer(value);
            const len = isSab ? sabByteLengthOf(value) : abByteLengthOf(value);
            const bytes = new makeUint8Array(value);
            return "ab:" + (isSab ? "sab" : "ab") + ":" + len + ":" + sampleBytes(bytes);
        }
        }
        inspectArrayPush(path, value);
        try {
            if (utilTypesMod.isMap(value)) {
                if (mapSize(value) > 64) return null;
                const parts = [];
                const iter = bootProtos.mapEntriesIntrinsic(value);
                for (;;) {
                    const step = bootProtos.mapIterProtoNext(iter);
                    if (step.done) break;
                    const kf = deepFingerprint(step.value[0], depth + 1, path, budget);
                    const vf = deepFingerprint(step.value[1], depth + 1, path, budget);
                    if (kf === null || vf === null) return null;
                    deepArrayPush(parts, kf + "=" + vf);
                }
                bootArraySort(parts);
                return "map:" + inspectArrayJoin(parts, ",");
            }
            if (utilTypesMod.isSet(value)) {
                if (setSize(value) > 64) return null;
                const parts = [];
                const iter = bootProtos.setValuesIntrinsic(value);
                for (;;) {
                    const step = bootProtos.setIterProtoNext(iter);
                    if (step.done) break;
                    const vf = deepFingerprint(step.value, depth + 1, path, budget);
                    if (vf === null) return null;
                    deepArrayPush(parts, vf);
                }
                bootArraySort(parts);
                return "set:" + inspectArrayJoin(parts, ",");
            }
            const isArr = arrayIsArray(value);
            if (isArr && value.length > 64) return null;
            const keys = getEnumerableKeys(value, true);
            if (keys.length > 64) return null;
            const sortedKeys = [];
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                if (isArr && typeof k === "string") {
                    const idxNum = numberCoerce(k);
                    if (numberIsInteger(idxNum) && idxNum >= 0 && idxNum < value.length && stringCoerce(idxNum) === k) continue;
                }
                deepArrayPush(sortedKeys, k);
            }
            // Deterministic order without invoking user comparators on
            // attacker-controlled keys: sort string keys, symbols by text.
            const strKeys = [];
            const symKeys = [];
            for (let i = 0; i < sortedKeys.length; i++) {
                if (typeof sortedKeys[i] === "symbol") deepArrayPush(symKeys, sortedKeys[i]);
                else deepArrayPush(strKeys, sortedKeys[i]);
            }
            bootArraySort(strKeys);
            // Deterministic symbol order: deeply-equal objects whose
            // symbol keys were inserted in different orders must still
            // fingerprint identically (Audit M-5).
            try {
                bootArraySort(symKeys, (a, b) => {
                    const ta = symbolToString(a);
                    const tb = symbolToString(b);
                    return ta < tb ? -1 : (ta > tb ? 1 : 0);
                });
            } catch {
                // Keep enumeration order; equal objects may fall back
                // to the complex (compare-all) path via a null below.
            }
            let out = (isArr ? "arr:" + value.length + ":[" : "obj:{");
            let first = true;
            const appendPart = (part) => {
                if (!first) out += ",";
                first = false;
                out += part;
            };
            const fingerprintKey = (k) => (typeof k === "symbol" ? symbolToString(k) : k);
            for (let i = 0; i < strKeys.length; i++) {
                const k = strKeys[i];
                const desc = getOwnPropertyDescriptor(value, k);
                if (desc === undefined || !hasOwn(desc, "value")) return null;
                const vf = deepFingerprint(desc.value, depth + 1, path, budget);
                if (vf === null) return null;
                appendPart(fingerprintKey(k) + "=" + vf);
                if (out.length > 2048) return null;
            }
            for (let i = 0; i < symKeys.length; i++) {
                const k = symKeys[i];
                const desc = getOwnPropertyDescriptor(value, k);
                if (desc === undefined || !hasOwn(desc, "value")) return null;
                const vf = deepFingerprint(desc.value, depth + 1, path, budget);
                if (vf === null) return null;
                appendPart(fingerprintKey(k) + "=" + vf);
                if (out.length > 2048) return null;
            }
            if (isArr) {
                // Array elements participate in the fingerprint: without
                // them `[1]` and `[2]` collide into one bucket and Set
                // matching degenerates to quadratic (Audit M-5).
                for (let i = 0; i < value.length; i++) {
                    const desc = getOwnPropertyDescriptor(value, i);
                    if (desc === undefined) {
                        appendPart(i + "=hole");
                        continue;
                    }
                    if (!hasOwn(desc, "value")) return null;
                    const vf = deepFingerprint(desc.value, depth + 1, path, budget);
                    if (vf === null) return null;
                    appendPart(i + "=" + vf);
                    if (out.length > 2048) return null;
                }
            }
            return out + "]";
        } finally {
            bootProtos.arrayPop(path);
        }
    }

    function fingerprintOf(value) {
        try {
            return deepFingerprint(value, 0, [], { n: 0 });
        } catch {
            return null;
        }
    }

    // Sorted numeric own index keys of an array, via own property names
    // only: a sparse `new Array(2**32 - 1)` has O(1) own names, so
    // inspect/deep-equal over it never iterates `0..length` (Audit H-3).
    function ownArrayIndices(arr, len) {
        let names;
        try {
            names = utilObjectGetOwnPropertyNames(arr);
        } catch {
            return [];
        }
        const indices = [];
        for (let i = 0; i < names.length; i++) {
            const k = names[i];
            if (typeof k !== "string") continue;
            const idx = numberCoerce(k);
            if (numberIsInteger(idx) && idx >= 0 && idx < len && stringCoerce(idx) === k) {
                deepArrayPush(indices, idx);
            }
        }
        try {
            bootArraySort(indices, (a, b) => a - b);
        } catch {
            // Own-name order is already index-ascending for arrays.
        }
        return indices;
    }

    function getEnumerableKeys(obj, strict) {
        const keys = objectKeys(obj);
        if (!strict) return keys;
        const syms = utilObjectGetOwnPropertySymbols(obj);
        for (let i = 0; i < syms.length; i++) {
            const desc = getOwnPropertyDescriptor(obj, syms[i]);
            if (desc && desc.enumerable) deepArrayPush(keys, syms[i]);
        }
        return keys;
    }

    function boxedEqual(a, b) {
        if (utilTypesMod.isNumberObject(a)) {
            return utilTypesMod.isNumberObject(b) && utilObjectIs(numValueOf(a), numValueOf(b));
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

    function innerDeepEqualImpl(val1, val2, strict, memos, doneMemos, ctx) {
        if (strict ? utilObjectIs(val1, val2) : val1 === val2) {
            return true;
        }
        if (val1 === null || val2 === null || typeof val1 !== "object" || typeof val2 !== "object") {
            if (!strict) {
                return typeof val1 !== "object" && typeof val2 !== "object"
                    ? (val1 == val2 || (bootNumberIsNaN(val1) && bootNumberIsNaN(val2)))
                    : false;
            }
            return false;
        }
        if (isProxyInspectValue(val1) || isProxyInspectValue(val2)) return false;
        if (isIdentityOnlyPair(val1, val2)) return false;

        if (strict && !(ctx !== undefined && ctx !== null && ctx.skipPrototype)
            && getPrototypeOf(val1) !== getPrototypeOf(val2)) {
            return false;
        }

        // Date
        if (utilTypesMod.isDate(val1) || utilTypesMod.isDate(val2)) {
            if (!utilTypesMod.isDate(val1) || !utilTypesMod.isDate(val2)) return false;
            const t1 = dateGetTime(val1);
            const t2 = dateGetTime(val2);
            if (!(strict ? utilObjectIs(t1, t2) : (t1 === t2 || (bootNumberIsNaN(t1) && bootNumberIsNaN(t2))))) {
                return false;
            }
        }

        // RegExp
        if (utilTypesMod.isRegExp(val1) || utilTypesMod.isRegExp(val2)) {
            if (!utilTypesMod.isRegExp(val1) || !utilTypesMod.isRegExp(val2)) return false;
            if (regExpSource(val1) !== regExpSource(val2) || readRegExpInternalFlags(val1) !== readRegExpInternalFlags(val2)) {
                return false;
            }
            try {
                const desc1 = getOwnPropertyDescriptor(val1, "lastIndex");
                const desc2 = getOwnPropertyDescriptor(val2, "lastIndex");
                const l1 = desc1 !== undefined && hasOwn(desc1, "value") ? desc1.value : undefined;
                const l2 = desc2 !== undefined && hasOwn(desc2, "value") ? desc2.value : undefined;
                if (strict ? !utilObjectIs(l1, l2) : l1 !== l2) return false;
            } catch {
                return false;
            }
        }

        // Error
        if (utilTypesMod.isNativeError(val1) || utilTypesMod.isNativeError(val2)) {
            if (!utilTypesMod.isNativeError(val1) || !utilTypesMod.isNativeError(val2)) return false;
            const name1 = readErrorStringField(val1, "name");
            const name2 = readErrorStringField(val2, "name");
            const message1 = readErrorStringField(val1, "message");
            const message2 = readErrorStringField(val2, "message");
            if (message1 !== message2 || name1 !== name2) return false;
        }

        // Boxed primitives
        if (utilTypesMod.isBoxedPrimitive(val1) || utilTypesMod.isBoxedPrimitive(val2)) {
            if (!boxedEqual(val1, val2)) return false;
        }

        // ArrayBuffer / SharedArrayBuffer
        if (isRealArrayBuffer(val1) || isRealArrayBuffer(val2)) {
            if (!isRealArrayBuffer(val1) || !isRealArrayBuffer(val2)) return false;
            const isSAB1 = utilTypesMod.isSharedArrayBuffer(val1);
            const isSAB2 = utilTypesMod.isSharedArrayBuffer(val2);
            if (isSAB1 !== isSAB2) return false;
            const bufLen1 = isSAB1 ? sabByteLengthOf(val1) : abByteLengthOf(val1);
            const bufLen2 = isSAB2 ? sabByteLengthOf(val2) : abByteLengthOf(val2);
            if (bufLen1 !== bufLen2) return false;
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
            const tag1 = taTagOf(val1);
            if (tag1 !== taTagOf(val2)) return false;
            if (view1.length !== view2.length) return false;
            const isFloatView = tag1 === "Float16Array" || tag1 === "Float32Array" || tag1 === "Float64Array";
            if (!strict && isFloatView) {
                const elemCount = bootProtos.taLengthOf(val1);
                if (elemCount !== bootProtos.taLengthOf(val2)) return false;
                for (let i = 0; i < elemCount; i++) {
                    if (val1[i] !== val2[i]) return false;
                }
            } else {
                for (let i = 0; i < view1.length; i++) {
                    if (view1[i] !== view2[i]) return false;
                }
            }
            if (!strict) return true;
        }

        // Array check
        const arr1 = arrayIsArray(val1);
        const arr2 = arrayIsArray(val2);
        if (arr1 !== arr2) return false;
        if (arr1) {
            const len1 = val1.length;
            const len2 = val2.length;
            if (len1 !== len2) return false;
        }

        // Map check
        const map1 = utilTypesMod.isMap(val1);
        const map2 = utilTypesMod.isMap(val2);
        if (map1 !== map2) return false;
        if (map1 && mapSize(val1) !== mapSize(val2)) return false;

        // Set check
        const set1 = utilTypesMod.isSet(val1);
        const set2 = utilTypesMod.isSet(val2);
        if (set1 !== set2) return false;
        if (set1 && setSize(val1) !== setSize(val2)) return false;

        // Cyclic reference tracking
        let aMemos = weakMapGet(memos, val1);
        if (aMemos === undefined) {
            aMemos = new makeSet();
            weakMapSet(memos, val1, aMemos);
        } else if (bootProtos.setHasIntrinsic(aMemos, val2)) {
            // Tentative cycle hit: this equality depends on the active
            // ancestor assumption. Taint every open frame from that
            // ancestor upward so none of them is cached in doneMemos.
            if (ctx !== undefined && ctx !== null) {
                for (let fi = 0; fi < ctx.stack.length; fi++) {
                    ctx.stack[fi].tainted = true;
                }
            }
            return true;
        }
        bootProtos.setAddIntrinsic(aMemos, val2);

        try {
            let arrayLength = 0;
            if (arr1) {
                arrayLength = val1.length;
                // Sparse-safe: compare own-present indices only, charging
                // the step count against the shared node budget so a
                // `new Array(2**32 - 1)` pair resolves in O(present).
                const indices1 = ownArrayIndices(val1, arrayLength);
                const indices2 = ownArrayIndices(val2, val2.length);
                if (ctx !== undefined && ctx !== null) {
                    ctx.nodes = (ctx.nodes || 0) + indices1.length;
                    if (ctx.nodes > DEEP_EQUAL_MAX_NODES) throw new makeRangeError("Maximum deep equality depth exceeded");
                }
                if (indices1.length !== indices2.length) return false;
                for (let i = 0; i < indices1.length; i++) {
                    if (indices1[i] !== indices2[i]) return false;
                    const idx = indices1[i];
                    const item1 = val1[idx];
                    const item2 = val2[idx];
                    if (!innerDeepEqual(item1, item2, strict, memos, doneMemos, ctx)) return false;
                }
            }

            const keys1 = getEnumerableKeys(val1, strict);
            const keys2 = getEnumerableKeys(val2, strict);
            if (keys1.length !== keys2.length) return false;
            for (let i = 0; i < keys1.length; i++) {
                const k = keys1[i];
                if (arr1 && typeof k === "string") {
                    const idxNum = numberCoerce(k);
                    if (numberIsInteger(idxNum) && idxNum >= 0 && idxNum < arrayLength && stringCoerce(idxNum) === k) {
                        continue;
                    }
                }
                if (!hasOwn(val2, k)) return false;
                if (!innerDeepEqual(val1[k], val2[k], strict, memos, doneMemos, ctx)) return false;
            }

            if (utilTypesMod.isNativeError(val1) && utilTypesMod.isNativeError(val2)) {
                const hasCause1 = hasOwn(val1, "cause");
                const hasCause2 = hasOwn(val2, "cause");
                if (hasCause1 !== hasCause2) return false;
                if (hasCause1 && !innerDeepEqual(val1.cause, val2.cause, strict, memos, doneMemos, ctx)) return false;
                const hasErrors1 = hasOwn(val1, "errors");
                const hasErrors2 = hasOwn(val2, "errors");
                if (hasErrors1 !== hasErrors2) return false;
                if (hasErrors1 && !innerDeepEqual(val1.errors, val2.errors, strict, memos, doneMemos, ctx)) return false;
            }

            if (set1) {
                const unmatched = [];
                {
                    const iter = bootProtos.setValuesIntrinsic(val2);
                    for (;;) {
                        const step = bootProtos.setIterProtoNext(iter);
                        if (step.done) break;
                        deepArrayPush(unmatched, step.value);
                    }
                }
                const matched = new makeUint8Array(unmatched.length);
                const indexByValue = new makeMap();
                for (let j = 0; j < unmatched.length; j++) {
                    const cand = unmatched[j];
                    const existing = bootProtos.mapGetIntrinsic(indexByValue, cand);
                    if (existing === undefined) {
                        bootProtos.mapSetIntrinsic(indexByValue, cand, [j]);
                    } else {
                        deepArrayPush(existing, j);
                    }
                }
                const leftoverItems = [];
                const val1Iter = bootProtos.setValuesIntrinsic(val1);
                for (;;) {
                    const val1Step = bootProtos.setIterProtoNext(val1Iter);
                    if (val1Step.done) break;
                    const item = val1Step.value;
                    const skipFast = strict && typeof item === "number" && item === 0;
                    if (!skipFast) {
                        const bucket = bootProtos.mapGetIntrinsic(indexByValue, item);
                        if (bucket !== undefined) {
                            let foundIndex = -1;
                            for (let b = 0; b < bucket.length; b++) {
                                if (!matched[bucket[b]]) { foundIndex = bucket[b]; break; }
                            }
                            if (foundIndex !== -1) {
                                matched[foundIndex] = 1;
                                continue;
                            }
                        }
                    }
                    deepArrayPush(leftoverItems, item);
                }
                // Strict-mode fingerprint buckets (NUTIL-06): deeply-equal
                // items share a fingerprint, complex items compare against
                // every unmatched candidate, so matching stays linear for
                // the common distinct-object case without changing results.
                let setSigBuckets = null;
                let setComplexIdx = null;
                if (strict) {
                    setSigBuckets = new makeMap();
                    setComplexIdx = [];
                    for (let j = 0; j < unmatched.length; j++) {
                        if (matched[j]) continue;
                        const sig = fingerprintOf(unmatched[j]);
                        if (sig === null) {
                            deepArrayPush(setComplexIdx, j);
                        } else {
                            let bucket = bootProtos.mapGetIntrinsic(setSigBuckets, sig);
                            if (bucket === undefined) {
                                bucket = [];
                                bootProtos.mapSetIntrinsic(setSigBuckets, sig, bucket);
                            }
                            deepArrayPush(bucket, j);
                        }
                    }
                }
                for (let li = 0; li < leftoverItems.length; li++) {
                    const item = leftoverItems[li];
                    let found = false;
                    const tryCandidate = (j) => {
                        if (matched[j]) return false;
                        if (innerDeepEqual(item, unmatched[j], strict, memos, doneMemos, ctx)) {
                            matched[j] = 1;
                            return true;
                        }
                        return false;
                    };
                    let itemSig = null;
                    let hasItemSig = false;
                    if (setSigBuckets !== null) {
                        itemSig = fingerprintOf(item);
                        hasItemSig = itemSig !== null;
                        if (hasItemSig) {
                            const bucket = bootProtos.mapGetIntrinsic(setSigBuckets, itemSig);
                            if (bucket !== undefined) {
                                for (let b = 0; b < bucket.length && !found; b++) found = tryCandidate(bucket[b]);
                            }
                            for (let b = 0; b < setComplexIdx.length && !found; b++) found = tryCandidate(setComplexIdx[b]);
                        }
                    }
                    if (!found && setSigBuckets === null) {
                        for (let j = 0; j < unmatched.length && !found; j++) found = tryCandidate(j);
                    } else if (!found && setSigBuckets !== null && !hasItemSig) {
                        for (let j = 0; j < unmatched.length && !found; j++) found = tryCandidate(j);
                    }
                    if (!found) return false;
                }
            }

            if (map1) {
                const keys2 = [];
                const vals2 = [];
                {
                    const entriesIter = bootProtos.mapEntriesIntrinsic(val2);
                    for (;;) {
                        const step = bootProtos.mapIterProtoNext(entriesIter);
                        if (step.done) break;
                        deepArrayPush(keys2, step.value[0]);
                        deepArrayPush(vals2, step.value[1]);
                    }
                }
                const matched = new makeUint8Array(keys2.length);
                const indexByKey = new makeMap();
                for (let j = 0; j < keys2.length; j++) {
                    if (!bootProtos.mapHasIntrinsic(indexByKey, keys2[j])) bootProtos.mapSetIntrinsic(indexByKey, keys2[j], j);
                }
                const leftoverEntries = [];
                const val1EntriesIter = bootProtos.mapEntriesIntrinsic(val1);
                for (;;) {
                    const entryStep = bootProtos.mapIterProtoNext(val1EntriesIter);
                    if (entryStep.done) break;
                    const k1 = entryStep.value[0];
                    const v1 = entryStep.value[1];
                    const skipFast = strict && typeof k1 === "number" && k1 === 0;
                    let handled = false;
                    if (!skipFast) {
                        const idx = bootProtos.mapGetIntrinsic(indexByKey, k1);
                        if (idx !== undefined && !matched[idx] && innerDeepEqual(v1, vals2[idx], strict, memos, doneMemos, ctx)) {
                            matched[idx] = 1;
                            handled = true;
                        }
                    }
                    if (!handled) deepArrayPush(leftoverEntries, [k1, v1]);
                }
                let mapSigBuckets = null;
                let mapComplexIdx = null;
                if (strict) {
                    mapSigBuckets = new makeMap();
                    mapComplexIdx = [];
                    for (let j = 0; j < keys2.length; j++) {
                        if (matched[j]) continue;
                        const sig = fingerprintOf(keys2[j]);
                        if (sig === null) {
                            deepArrayPush(mapComplexIdx, j);
                        } else {
                            let bucket = bootProtos.mapGetIntrinsic(mapSigBuckets, sig);
                            if (bucket === undefined) {
                                bucket = [];
                                bootProtos.mapSetIntrinsic(mapSigBuckets, sig, bucket);
                            }
                            deepArrayPush(bucket, j);
                        }
                    }
                }
                for (let li = 0; li < leftoverEntries.length; li++) {
                    const k1 = leftoverEntries[li][0];
                    const v1 = leftoverEntries[li][1];
                    let found = false;
                    const tryCandidate = (j) => {
                        if (matched[j]) return false;
                        if (innerDeepEqual(k1, keys2[j], strict, memos, doneMemos, ctx) && innerDeepEqual(v1, vals2[j], strict, memos, doneMemos, ctx)) {
                            matched[j] = 1;
                            return true;
                        }
                        return false;
                    };
                    let keySig = null;
                    let hasKeySig = false;
                    if (mapSigBuckets !== null) {
                        keySig = fingerprintOf(k1);
                        hasKeySig = keySig !== null;
                        if (hasKeySig) {
                            const bucket = bootProtos.mapGetIntrinsic(mapSigBuckets, keySig);
                            if (bucket !== undefined) {
                                for (let b = 0; b < bucket.length && !found; b++) found = tryCandidate(bucket[b]);
                            }
                            for (let b = 0; b < mapComplexIdx.length && !found; b++) found = tryCandidate(mapComplexIdx[b]);
                        }
                    }
                    if (!found && (mapSigBuckets === null || !hasKeySig)) {
                        for (let j = 0; j < keys2.length && !found; j++) found = tryCandidate(j);
                    }
                    if (!found) return false;
                }
            }

            return true;
        } finally {
            bootProtos.setDeleteIntrinsic(aMemos, val2);
        }
    }

    const DEEP_EQUAL_MAX_DEPTH = 10000;
    const DEEP_EQUAL_MAX_NODES = 1000000;
    const DEEP_EQUAL_MAX_DONE = 65536;

    function innerDeepEqual(val1, val2, strict, memos, doneMemos, ctx) {
        const trackable = doneMemos !== undefined
            && val1 !== null && val2 !== null
            && typeof val1 === "object" && typeof val2 === "object";
        if (trackable) {
            const doneSet = weakMapGet(doneMemos, val1);
            if (doneSet !== undefined && bootProtos.setHasIntrinsic(doneSet, val2)) return true;
        }
        let frame = null;
        if (ctx !== undefined && ctx !== null) {
            if (ctx.depth > DEEP_EQUAL_MAX_DEPTH) throw new makeRangeError("Maximum deep equality depth exceeded");
            ctx.nodes = (ctx.nodes || 0) + 1;
            if (ctx.nodes > DEEP_EQUAL_MAX_NODES) throw new makeRangeError("Maximum deep equality depth exceeded");
            ctx.depth += 1;
            if (trackable) {
                frame = { a: val1, b: val2, tainted: false };
                deepArrayPush(ctx.stack, frame);
            }
        }
        let result;
        try {
            result = innerDeepEqualImpl(val1, val2, strict, memos, doneMemos, ctx);
        } finally {
            if (ctx !== undefined && ctx !== null) {
                ctx.depth -= 1;
                if (frame !== null) {
                    // Pop our frame (and anything unbalanced above it).
                    for (let fi = ctx.stack.length - 1; fi >= 0; fi--) {
                        if (ctx.stack[fi] === frame) {
                            ctx.stack.length = fi;
                            break;
                        }
                    }
                }
            }
        }
        // Only cache pairs whose proof never depended on a tentative
        // cycle assumption, and only up to a bounded number of entries.
        if (result && trackable && frame !== null && !frame.tainted && ctx !== undefined && ctx !== null) {
            if (ctx.doneCount < DEEP_EQUAL_MAX_DONE) {
                let doneSet = weakMapGet(doneMemos, val1);
                if (doneSet === undefined) {
                    doneSet = new makeSet();
                    weakMapSet(doneMemos, val1, doneSet);
                }
                if (!bootProtos.setHasIntrinsic(doneSet, val2)) {
                    bootProtos.setAddIntrinsic(doneSet, val2);
                    ctx.doneCount += 1;
                }
            }
        }
        return result;
    }

    function iterativeDeepEqual(root1, root2, strict, skipPrototype) {
        let nodes = 0;
        let doneCount = 0;
        let cycleHitCount = 0;
        const activePairs = new makeWeakMap();
        const donePairs = new makeWeakMap();
        const stack = [];
        const recStack = [];
        const pairSetFor = (map, a) => {
            let set = weakMapGet(map, a);
            if (set === undefined) {
                set = new makeSet();
                weakMapSet(map, a, set);
            }
            return set;
        };
        const markDonePair = (a, b) => {
            if (doneCount >= DEEP_EQUAL_MAX_DONE) return;
            const doneSet = pairSetFor(donePairs, a);
            if (!bootProtos.setHasIntrinsic(doneSet, b)) {
                bootProtos.setAddIntrinsic(doneSet, b);
                doneCount += 1;
            }
        };
        const taintActiveFrames = () => {
            cycleHitCount += 1;
            for (let i = 0; i < stack.length; i++) stack[i].tainted = true;
            for (let i = 0; i < recStack.length; i++) recStack[i].tainted = true;
        };
        const classifyPair = (val1, val2, baseDepth) => {
            if (strict ? utilObjectIs(val1, val2) : val1 === val2) return true;
            if (val1 === null || val2 === null || typeof val1 !== "object" || typeof val2 !== "object") {
                if (!strict) {
                    return typeof val1 !== "object" && typeof val2 !== "object"
                        ? (val1 == val2 || (bootNumberIsNaN(val1) && bootNumberIsNaN(val2)))
                        : false;
                }
                return false;
            }
            if (isProxyInspectValue(val1) || isProxyInspectValue(val2)) return false;
            if (isIdentityOnlyPair(val1, val2)) return false;
            if (strict && !skipPrototype && getPrototypeOf(val1) !== getPrototypeOf(val2)) return false;
            if (utilTypesMod.isDate(val1) || utilTypesMod.isDate(val2)) {
                if (!utilTypesMod.isDate(val1) || !utilTypesMod.isDate(val2)) return false;
                const t1 = dateGetTime(val1);
                const t2 = dateGetTime(val2);
                const timesEqual = strict ? utilObjectIs(t1, t2) : (t1 === t2 || (bootNumberIsNaN(t1) && bootNumberIsNaN(t2)));
                if (!timesEqual) return false;
            }
            if (utilTypesMod.isRegExp(val1) || utilTypesMod.isRegExp(val2)) {
                if (!utilTypesMod.isRegExp(val1) || !utilTypesMod.isRegExp(val2)) return false;
                if (regExpSource(val1) !== regExpSource(val2)) return false;
                if (readRegExpInternalFlags(val1) !== readRegExpInternalFlags(val2)) return false;
                const d1 = getOwnPropertyDescriptor(val1, "lastIndex");
                const d2 = getOwnPropertyDescriptor(val2, "lastIndex");
                const l1 = d1 !== undefined && hasOwn(d1, "value") ? d1.value : undefined;
                const l2 = d2 !== undefined && hasOwn(d2, "value") ? d2.value : undefined;
                if (strict ? !utilObjectIs(l1, l2) : l1 !== l2) return false;
            }
            const bothErrors = utilTypesMod.isNativeError(val1) && utilTypesMod.isNativeError(val2);
            if (utilTypesMod.isNativeError(val1) || utilTypesMod.isNativeError(val2)) {
                if (!bothErrors) return false;
                if (readErrorStringField(val1, "name") !== readErrorStringField(val2, "name")) return false;
                if (readErrorStringField(val1, "message") !== readErrorStringField(val2, "message")) return false;
            }
            if (utilTypesMod.isBoxedPrimitive(val1) || utilTypesMod.isBoxedPrimitive(val2)) {
                if (!boxedEqual(val1, val2)) return false;
            }
            if (isRealArrayBuffer(val1) || isRealArrayBuffer(val2)) {
                if (!isRealArrayBuffer(val1) || !isRealArrayBuffer(val2)) return false;
                const sab1 = utilTypesMod.isSharedArrayBuffer(val1);
                if (sab1 !== utilTypesMod.isSharedArrayBuffer(val2)) return false;
                const len1 = sab1 ? sabByteLengthOf(val1) : abByteLengthOf(val1);
                const len2 = sab1 ? sabByteLengthOf(val2) : abByteLengthOf(val2);
                if (len1 !== len2) return false;
                const b1 = new makeUint8Array(val1);
                const b2 = new makeUint8Array(val2);
                for (let i = 0; i < b1.length; i++) if (b1[i] !== b2[i]) return false;
            }
            const view1 = readViewSlice(val1);
            const view2 = readViewSlice(val2);
            if (view1 !== null || view2 !== null) {
                if (view1 === null || view2 === null) return false;
                const tag1 = taTagOf(val1);
                if (tag1 !== taTagOf(val2)) return false;
                if (view1.length !== view2.length) return false;
                const isFloatView = tag1 === "Float16Array" || tag1 === "Float32Array" || tag1 === "Float64Array";
                if (!strict && isFloatView) {
                    const elemCount = bootProtos.taLengthOf(val1);
                    if (elemCount !== bootProtos.taLengthOf(val2)) return false;
                    for (let i = 0; i < elemCount; i++) if (val1[i] !== val2[i]) return false;
                } else {
                    for (let i = 0; i < view1.length; i++) if (view1[i] !== view2[i]) return false;
                }
                if (!strict) return true;
                // strict views still compare own enumerable keys below (none typically)
                const children = [];
                const k1s = getEnumerableKeys(val1, strict);
                const k2s = getEnumerableKeys(val2, strict);
                if (k1s.length !== k2s.length) return false;
                for (let i = 0; i < k1s.length; i++) {
                    const k = k1s[i];
                    if (!hasOwn(val2, k)) return false;
                    deepArrayPush(children, [val1[k], val2[k]]);
                }
                return children;
            }
            const arr1 = arrayIsArray(val1);
            const arr2 = arrayIsArray(val2);
            if (arr1 !== arr2) return false;
            if (arr1 && val1.length !== val2.length) return false;
            const map1 = utilTypesMod.isMap(val1);
            const map2 = utilTypesMod.isMap(val2);
            if (map1 !== map2) return false;
            const set1 = utilTypesMod.isSet(val1);
            const set2 = utilTypesMod.isSet(val2);
            if (set1 !== set2) return false;
            if (map1) {
                if (mapSize(val1) !== mapSize(val2)) return false;
                const entries1 = [];
                const entries2 = [];
                {
                    const it1 = bootProtos.mapEntriesIntrinsic(val1);
                    for (;;) { const st = bootProtos.mapIterProtoNext(it1); if (st.done) break; deepArrayPush(entries1, st.value); }
                    const it2 = bootProtos.mapEntriesIntrinsic(val2);
                    for (;;) { const st = bootProtos.mapIterProtoNext(it2); if (st.done) break; deepArrayPush(entries2, st.value); }
                }
                const matched = new makeUint8Array(entries2.length);
                for (let i = 0; i < entries1.length; i++) {
                    let found = false;
                    for (let j = 0; j < entries2.length; j++) {
                        if (matched[j]) continue;
                        if (equalShared(entries1[i][0], entries2[j][0], (baseDepth || 0) + 1)
                            && equalShared(entries1[i][1], entries2[j][1], (baseDepth || 0) + 1)) {
                            matched[j] = 1;
                            found = true;
                            break;
                        }
                    }
                    if (!found) return false;
                }
            }
            if (set1) {
                if (setSize(val1) !== setSize(val2)) return false;
                const values1 = [];
                const values2 = [];
                {
                    const it1 = bootProtos.setValuesIntrinsic(val1);
                    for (;;) { const st = bootProtos.setIterProtoNext(it1); if (st.done) break; deepArrayPush(values1, st.value); }
                    const it2 = bootProtos.setValuesIntrinsic(val2);
                    for (;;) { const st = bootProtos.setIterProtoNext(it2); if (st.done) break; deepArrayPush(values2, st.value); }
                }
                const matched = new makeUint8Array(values2.length);
                for (let i = 0; i < values1.length; i++) {
                    let found = false;
                    for (let j = 0; j < values2.length; j++) {
                        if (matched[j]) continue;
                        if (equalShared(values1[i], values2[j], (baseDepth || 0) + 1)) {
                            matched[j] = 1;
                            found = true;
                            break;
                        }
                    }
                    if (!found) return false;
                }
            }
            const children = [];
            let arrayLength = 0;
            if (arr1) {
                arrayLength = val1.length;
                const indices1 = ownArrayIndices(val1, arrayLength);
                const indices2 = ownArrayIndices(val2, val2.length);
                nodes += indices1.length;
                if (nodes > DEEP_EQUAL_MAX_NODES) throw new makeRangeError("Maximum deep equality depth exceeded");
                if (indices1.length !== indices2.length) return false;
                for (let i = 0; i < indices1.length; i++) {
                    if (indices1[i] !== indices2[i]) return false;
                    const idx = indices1[i];
                    deepArrayPush(children, [val1[idx], val2[idx]]);
                }
            }
            const keys1 = getEnumerableKeys(val1, strict);
            const keys2 = getEnumerableKeys(val2, strict);
            if (keys1.length !== keys2.length) return false;
            for (let i = 0; i < keys1.length; i++) {
                const k = keys1[i];
                if (arr1 && typeof k === "string") {
                    const idxNum = numberCoerce(k);
                    if (numberIsInteger(idxNum) && idxNum >= 0 && idxNum < arrayLength && stringCoerce(idxNum) === k) continue;
                }
                if (!hasOwn(val2, k)) return false;
                deepArrayPush(children, [val1[k], val2[k]]);
            }
            if (bothErrors) {
                const hasCause1 = hasOwn(val1, "cause");
                const hasCause2 = hasOwn(val2, "cause");
                if (hasCause1 !== hasCause2) return false;
                if (hasCause1) deepArrayPush(children, [val1.cause, val2.cause]);
                const hasErrors1 = hasOwn(val1, "errors");
                const hasErrors2 = hasOwn(val2, "errors");
                if (hasErrors1 !== hasErrors2) return false;
                if (hasErrors1) deepArrayPush(children, [val1.errors, val2.errors]);
            }
            return children;
        };
        const equalShared = (a, b, depth) => {
            nodes += 1;
            if (nodes > DEEP_EQUAL_MAX_NODES) throw new makeRangeError("Maximum deep equality depth exceeded");
            if (depth > DEEP_EQUAL_MAX_DEPTH) throw new makeRangeError("Maximum deep equality depth exceeded");
            const isObjPair = a !== null && b !== null && typeof a === "object" && typeof b === "object";
            if (isObjPair) {
                const doneSet = weakMapGet(donePairs, a);
                if (doneSet !== undefined && bootProtos.setHasIntrinsic(doneSet, b)) return true;
                const activeExisting = weakMapGet(activePairs, a);
                if (activeExisting !== undefined && bootProtos.setHasIntrinsic(activeExisting, b)) {
                    taintActiveFrames();
                    return true;
                }
            }
            let activeSet = null;
            let frame = null;
            if (isObjPair) {
                activeSet = pairSetFor(activePairs, a);
                bootProtos.setAddIntrinsic(activeSet, b);
                frame = { a, b, tainted: false };
                deepArrayPush(recStack, frame);
            }
            const cleanupShared = () => {
                if (isObjPair && activeSet !== null) bootProtos.setDeleteIntrinsic(activeSet, b);
                if (frame !== null) {
                    for (let fi = recStack.length - 1; fi >= 0; fi--) {
                        if (recStack[fi] === frame) { recStack.length = fi; break; }
                    }
                }
            };
            let cls;
            try {
                cls = classifyPair(a, b, depth);
            } catch (e) {
                cleanupShared();
                throw e;
            }
            if (cls === false) { cleanupShared(); return false; }
            if (cls === true) {
                const wasTaintedLeaf = frame !== null && frame.tainted;
                cleanupShared();
                if (isObjPair && !wasTaintedLeaf) markDonePair(a, b);
                return true;
            }
            let ok = true;
            try {
                for (let ci = 0; ci < cls.length; ci++) {
                    if (!equalShared(cls[ci][0], cls[ci][1], depth + 1)) { ok = false; break; }
                }
            } catch (e) {
                cleanupShared();
                throw e;
            }
            const wasTainted = frame !== null && frame.tainted;
            cleanupShared();
            if (ok && isObjPair && !wasTainted) markDonePair(a, b);
            return ok;
        };
        const pushPair = (a, b) => {
            nodes += 1;
            if (nodes > DEEP_EQUAL_MAX_NODES) throw new makeRangeError("Maximum deep equality depth exceeded");
            if (stack.length > DEEP_EQUAL_MAX_DEPTH) throw new makeRangeError("Maximum deep equality depth exceeded");
            const isObjPair = a !== null && b !== null && typeof a === "object" && typeof b === "object";
            if (isObjPair) {
                const doneSet = weakMapGet(donePairs, a);
                if (doneSet !== undefined && bootProtos.setHasIntrinsic(doneSet, b)) return true;
                const activeExisting = weakMapGet(activePairs, a);
                if (activeExisting !== undefined && bootProtos.setHasIntrinsic(activeExisting, b)) {
                    taintActiveFrames();
                    return true;
                }
            }
            let activeSet = null;
            if (isObjPair) {
                activeSet = pairSetFor(activePairs, a);
                bootProtos.setAddIntrinsic(activeSet, b);
            }
            const taintBefore = cycleHitCount;
            let cls;
            try {
                cls = classifyPair(a, b, stack.length);
            } catch (e) {
                if (isObjPair && activeSet !== null) bootProtos.setDeleteIntrinsic(activeSet, b);
                throw e;
            }
            if (cls === false) {
                if (isObjPair && activeSet !== null) bootProtos.setDeleteIntrinsic(activeSet, b);
                return false;
            }
            if (cls === true) {
                if (isObjPair && activeSet !== null) bootProtos.setDeleteIntrinsic(activeSet, b);
                if (isObjPair) markDonePair(a, b);
                return true;
            }
            deepArrayPush(stack, { a, b, children: cls, idx: 0, tainted: cycleHitCount !== taintBefore });
            return true;
        };
        if (!pushPair(root1, root2)) return false;
        while (stack.length > 0) {
            const frame = stack[stack.length - 1];
            if (frame.idx < frame.children.length) {
                const child = frame.children[frame.idx];
                frame.idx += 1;
                if (!pushPair(child[0], child[1])) return false;
                continue;
            }
            const fa = frame.a;
            const fb = frame.b;
            if (fa !== null && fb !== null && typeof fa === "object" && typeof fb === "object") {
                const activeSet = weakMapGet(activePairs, fa);
                if (activeSet !== undefined) bootProtos.setDeleteIntrinsic(activeSet, fb);
                if (!frame.tainted) markDonePair(fa, fb);
            }
            stack.length -= 1;
        }
        return true;
    }

    function isDeepStrictEqual(val1, val2, options) {
        let skipPrototype = false;
        if (options !== undefined) {
            if (options === null || (typeof options !== "object" && typeof options !== "function")) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                    `The "options" argument must be of type object.${formatArgTypeReceived(options)}`);
            }
            const skipValue = ownOpt(options, "skipPrototype");
            if (skipValue !== undefined) {
                if (typeof skipValue !== "boolean") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                        `The "options.skipPrototype" property must be of type boolean.${formatArgTypeReceived(skipValue)}`);
                }
                skipPrototype = skipValue;
            }
        }
        try {
            return innerDeepEqual(val1, val2, true, new makeWeakMap(), new makeWeakMap(), { stack: [], depth: 0, doneCount: 0, nodes: 0, skipPrototype: skipPrototype });
        } catch (e) {
            if (e instanceof makeRangeError && typeof e.message === "string" && stringIndexOf(e.message, "call stack") !== -1) {
                return iterativeDeepEqual(val1, val2, true, skipPrototype);
            }
            throw e;
        }
    }

    function isDeepLooseEqual(val1, val2) {
        try {
            return innerDeepEqual(val1, val2, false, new makeWeakMap(), new makeWeakMap(), { stack: [], depth: 0, doneCount: 0, nodes: 0 });
        } catch (e) {
            if (e instanceof makeRangeError && typeof e.message === "string" && stringIndexOf(e.message, "call stack") !== -1) {
                return iterativeDeepEqual(val1, val2, false);
            }
            throw e;
        }
    }

    // -------------------------------------------------------------------------
    // node:util (inspect, format, promisify, callbackify, parseArgs, TextEncoder/Decoder)
    // -------------------------------------------------------------------------
    const inspectCustomSymbol = Symbol.for("nodejs.util.inspect.custom");
    const promisifyCustomSymbol = Symbol.for("nodejs.util.promisify.custom");

    // ---------------------------------------------------------------------
    // inspect / format internals.
    //
    // Safety contract (NUTIL-01/02/05/13/14/15/16, NCONS-01..04):
    // - strings, keys, symbols and error text never emit raw C0/C1/DEL,
    //   bidi controls, line/paragraph separators, or lone surrogates;
    // - property reads go through own descriptors: getters are not invoked
    //   unless `opts.getters` asks for them, proxies are never trapped
    //   (the host brand/target ops are side-effect free), and reflective
    //   reads (`constructor`, custom hooks) degrade instead of throwing;
    // - intrinsics are the boot-captured ones above, never call-time
    //   prototype or global lookups;
    // - recursion is budgeted (nodes, depth, collections, DAG cycles) so
    //   hostile or merely deep values degrade to placeholders.
    // ---------------------------------------------------------------------
    const INSPECT_MAX_NODES = 10000;
    const INSPECT_MAX_OBJECT_KEYS = 1000;
    // Lite (QuickJS) frames are far more expensive than V8's, so the
    // hard recursion budget is engine-aware: past it, inspect degrades
    // to placeholders instead of overflowing the engine stack (NUTIL-16).
    const INSPECT_MAX_DEPTH_HARD = typeof isV8 !== "undefined" && isV8 ? 1000 : 20;

    function inspectIsBidiControl(code) {
        return code === 0x061c || code === 0x200e || code === 0x200f
            || (code >= 0x202a && code <= 0x202e)
            || (code >= 0x2066 && code <= 0x2069);
    }

    function inspectNeedsUnicodeEscape(code) {
        return inspectIsBidiControl(code) || code === 0x2028 || code === 0x2029;
    }

    // Escape a string body for embedding between quotes (`quote` is `'`,
    // `"` or '`'; pass "" to escape controls without touching quotes).
    // Single chunked pass over boot-captured intrinsics only.
    function escapeInspectBody(s, quote, keepNewlineTab) {
        const parts = [];
        let segStart = 0;
        let i = 0;
        const flush = (end) => {
            if (end > segStart) inspectArrayPush(parts, inspectStringSlice(s, segStart, end));
        };
        while (i < s.length) {
            const code = inspectCharCodeAt(s, i);
            let esc = null;
            if (code === 92) esc = "\\\\";
            else if (code === 39 && quote === "'") esc = "\\'";
            else if (code === 34 && quote === '"') esc = '\\"';
            else if (code === 96 && quote === "`") esc = "\\`";
            else if (code === 8) esc = "\\b";
            else if (code === 9) { if (!keepNewlineTab) esc = "\\t"; }
            else if (code === 10) { if (!keepNewlineTab) esc = "\\n"; }
            else if (code === 11) esc = "\\v";
            else if (code === 12) esc = "\\f";
            else if (code === 13) esc = "\\r";
            else if (code < 0x20 || code === 0x7f || (code >= 0x80 && code <= 0x9f)) esc = "\\x" + hexUpper(code, 2);
            else if (inspectNeedsUnicodeEscape(code)) esc = "\\u" + hexUpper(code, 4);
            else if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < s.length ? inspectCharCodeAt(s, i + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) { i += 2; continue; }
                esc = "\\u" + hexLower(code, 4);
            } else if (code >= 0xdc00 && code <= 0xdfff) esc = "\\u" + hexLower(code, 4);
            if (esc !== null) {
                flush(i);
                inspectArrayPush(parts, esc);
                i += 1;
                segStart = i;
                continue;
            }
            i += 1;
        }
        flush(s.length);
        if (parts.length === 0) return "";
        if (parts.length === 1) return parts[0];
        return inspectArrayJoin(parts, "");
    }

    function chooseInspectQuote(s) {
        let hasSingle = false;
        let hasDouble = false;
        let hasBacktick = false;
        let hasInterp = false;
        for (let i = 0; i < s.length; i++) {
            const code = inspectCharCodeAt(s, i);
            if (code === 39) hasSingle = true;
            else if (code === 34) hasDouble = true;
            else if (code === 96) hasBacktick = true;
            else if (code === 36 && i + 1 < s.length && inspectCharCodeAt(s, i + 1) === 123) hasInterp = true;
            if (hasSingle && hasDouble && (hasBacktick || hasInterp)) break;
        }
        if (hasSingle && hasDouble && !hasBacktick && !hasInterp) return "`";
        if (hasSingle && !hasDouble) return '"';
        return "'";
    }

    function quoteInspectString(s) {
        const q = chooseInspectQuote(s);
        return q + escapeInspectBody(s, q, false) + q;
    }

    // Terminal-safe text for error headers/stacks and symbol descriptions:
    // controls are escaped, line structure (for stacks) is preserved.
    function escapeTerminalText(s, keepNewlineTab) {
        return escapeInspectBody(s, "", keepNewlineTab);
    }

    function isInspectIdentifier(key) {
        if (key.length === 0) return false;
        for (let i = 0; i < key.length; i++) {
            const code = inspectCharCodeAt(key, i);
            const isAlpha = (code >= 65 && code <= 90) || (code >= 97 && code <= 122) || code === 95 || code === 36;
            const isDigit = code >= 48 && code <= 57;
            if (i === 0) { if (!isAlpha) return false; }
            else if (!isAlpha && !isDigit) return false;
        }
        return true;
    }

    const INSPECT_COLOR_PAIRS = {
        __proto__: null,
        bold: [1, 22], dim: [2, 22], italic: [3, 23], underline: [4, 24],
        yellow: [33, 39], green: [32, 39], red: [31, 39], cyan: [36, 39],
        magenta: [35, 39], blue: [34, 39], grey: [90, 39], gray: [90, 39],
    };
    const INSPECT_STYLE_FOR = {
        __proto__: null,
        number: "yellow", bigint: "yellow", boolean: "yellow",
        string: "green", symbol: "green", undefined: "grey", null: "bold",
        date: "magenta", special: "cyan", module: "underline",
    };

    function applyInspectColor(rendered, styleName, opts) {
        if (!opts || !opts.colors) return rendered;
        const colorName = INSPECT_STYLE_FOR[styleName];
        if (colorName === undefined) return rendered;
        const pair = INSPECT_COLOR_PAIRS[colorName];
        if (pair === undefined) return rendered;
        return "\x1b[" + pair[0] + "m" + rendered + "\x1b[" + pair[1] + "m";
    }

    function specialInspectColor(rendered, opts) {
        return applyInspectColor(rendered, "special", opts);
    }

    function insertNumericSeparators(s) {
        let expAt = -1;
        for (let i = 0; i < s.length; i++) {
            const c = inspectCharCodeAt(s, i);
            if (c === 101 || c === 69) { expAt = i; break; }
        }
        const mantissa = expAt === -1 ? s : inspectStringSlice(s, 0, expAt);
        const exponent = expAt === -1 ? "" : inspectStringSlice(s, expAt);
        let sign = "";
        let body = mantissa;
        if (inspectStringSlice(body, 0, 1) === "-" || inspectStringSlice(body, 0, 1) === "+") {
            sign = inspectStringSlice(body, 0, 1);
            body = inspectStringSlice(body, 1);
        }
        let intPart = body;
        let fracPart = null;
        for (let i = 0; i < body.length; i++) {
            if (inspectCharCodeAt(body, i) === 46) {
                intPart = inspectStringSlice(body, 0, i);
                fracPart = inspectStringSlice(body, i + 1);
                break;
            }
        }
        const allDigits = (text) => {
            if (text.length === 0) return false;
            for (let i = 0; i < text.length; i++) {
                const c = inspectCharCodeAt(text, i);
                if (c < 48 || c > 57) return false;
            }
            return true;
        };
        if (!allDigits(intPart)) return s;
        let groupedInt = "";
        for (let i = 0; i < intPart.length; i++) {
            if (i > 0 && (intPart.length - i) % 3 === 0) groupedInt += "_";
            groupedInt += inspectStringSlice(intPart, i, i + 1);
        }
        let groupedFrac = "";
        if (fracPart !== null && allDigits(fracPart)) {
            for (let i = 0; i < fracPart.length; i++) {
                if (i > 0 && i % 3 === 0) groupedFrac += "_";
                groupedFrac += inspectStringSlice(fracPart, i, i + 1);
            }
        } else if (fracPart !== null) {
            groupedFrac = fracPart;
        }
        return sign + groupedInt + (fracPart !== null ? "." + groupedFrac : "") + exponent;
    }

    function formatInspectNumberValue(v, opts) {
        const s = utilObjectIs(v, -0) ? "-0" : stringCoerce(v);
        if (!opts || !opts.numericSeparator) return s;
        return insertNumericSeparators(s);
    }

    function formatInspectBigIntValue(v, opts) {
        const s = stringCoerce(v);
        if (!opts || !opts.numericSeparator) return s + "n";
        return insertNumericSeparators(s) + "n";
    }

    function effectiveMaxDepth(opts) {
        const d = opts ? opts.depth : undefined;
        if (d === null) return Infinity;
        if (typeof d === "number") return d;
        return 2;
    }

    function resolveInspectMaxArrayLength(opts, fallback) {
        const v = opts ? opts.maxArrayLength : undefined;
        if (v === null || v === Infinity) return Infinity;
        if (typeof v === "number" && v >= 0 && !bootNumberIsNaN(v)) return mathTrunc(v);
        return fallback;
    }

    function resolveInspectMaxStringLength(opts) {
        const v = opts ? opts.maxStringLength : undefined;
        if (v === null || v === Infinity) return Infinity;
        if (typeof v === "number" && v >= 0 && !bootNumberIsNaN(v)) return mathTrunc(v);
        return 10000;
    }

    const HARD_INSPECT_DEFAULTS = objectFreeze({
        __proto__: null,
        showHidden: false, depth: 2, colors: false, customInspect: true,
        showProxy: false, maxArrayLength: 100, maxStringLength: 10000,
        breakLength: 80, compact: 3, sorted: false, getters: false,
        numericSeparator: false,
    });
    const INSPECT_OPTION_KEYS = [
        "showHidden", "depth", "colors", "customInspect", "showProxy",
        "maxArrayLength", "maxStringLength", "breakLength", "compact",
        "sorted", "getters", "numericSeparator",
    ];
    // Mutable `util.inspect.defaultOptions` (Node parity): snapshots read
    // current data values and fall back per-key to the hard defaults.
    const inspectDefaultOptions = {
        showHidden: false, depth: 2, colors: false, customInspect: true,
        showProxy: false, maxArrayLength: 100, maxStringLength: 10000,
        breakLength: 80, compact: 3, sorted: false, getters: false,
        numericSeparator: false,
    };

    function snapshotInspectOpts(raw) {
        // Plain object in Node's key order: custom hooks receive this.
        const out = {
            showHidden: false, depth: 2, colors: false, customInspect: true,
            showProxy: false, maxArrayLength: 100, maxStringLength: 10000,
            breakLength: 80, compact: 3, sorted: false, getters: false,
            numericSeparator: false,
        };
        for (let i = 0; i < INSPECT_OPTION_KEYS.length; i++) {
            const key = INSPECT_OPTION_KEYS[i];
            const desc = findDataDescriptor(inspectDefaultOptions, key);
            if (desc !== undefined && hasOwn(desc, "value")) out[key] = desc.value;
            else out[key] = HARD_INSPECT_DEFAULTS[key];
        }
        if (raw !== null && (typeof raw === "object" || typeof raw === "function")) {
            for (let i = 0; i < INSPECT_OPTION_KEYS.length; i++) {
                const key = INSPECT_OPTION_KEYS[i];
                const desc = findDataDescriptor(raw, key);
                if (desc !== undefined && hasOwn(desc, "value")) out[key] = desc.value;
            }
        }
        return out;
    }

    function cloneInspectOptsWith(base, overrides) {
        const out = snapshotInspectOpts(base);
        const keys = objectKeys(overrides);
        for (let i = 0; i < keys.length; i++) out[keys[i]] = overrides[keys[i]];
        return out;
    }

    function isProxyInspectValue(value) {
        try {
            return typeof host.utilIsProxy === "function" && !!host.utilIsProxy(value);
        } catch {
            return false;
        }
    }

    function findDataDescriptor(obj, key) {
        let cur = obj;
        let guard = 0;
        while (cur !== null && guard++ < 64) {
            if (isProxyInspectValue(cur)) return undefined;
            let desc;
            try {
                desc = getOwnPropertyDescriptor(cur, key);
            } catch {
                return undefined;
            }
            if (desc !== undefined) return desc;
            try {
                cur = getPrototypeOf(cur);
            } catch {
                return undefined;
            }
        }
        return undefined;
    }

    function safeOwnDescriptor(obj, key) {
        try {
            return getOwnPropertyDescriptor(obj, key);
        } catch {
            return undefined;
        }
    }

    function safeCtorName(value) {
        let cur = value;
        let guard = 0;
        while (cur !== null && guard++ < 64) {
            if (isProxyInspectValue(cur)) return "";
            let desc;
            try {
                desc = getOwnPropertyDescriptor(cur, "constructor");
            } catch {
                return "";
            }
            if (desc !== undefined) {
                if (!hasOwn(desc, "value")) return "";
                const ctor = desc.value;
                if (typeof ctor === "function" || (ctor && typeof ctor === "object")) {
                    const nameDesc = findDataDescriptor(ctor, "name");
                    if (
                        nameDesc !== undefined &&
                        hasOwn(nameDesc, "value") &&
                        typeof nameDesc.value === "string"
                    ) {
                        return nameDesc.value;
                    }
                }
                return "";
            }
            try {
                cur = getPrototypeOf(cur);
            } catch {
                return "";
            }
        }
        return "";
    }

    function readErrorStringField(value, key) {
        const desc = findDataDescriptor(value, key);
        if (desc === undefined || !hasOwn(desc, "value")) return undefined;
        return typeof desc.value === "string" ? desc.value : undefined;
    }

    // Error `name`/`message`/`stack` are read descriptor-only: user
    // getters installed on an error are never invoked by inspect (the
    // wave1c security contract). The single exception is the engine's
    // own native `stack` accessor on genuine errors, invoked only when
    // `name`/`message` are plain data (so engine stack formatting cannot
    // be tricked into running a user message getter either).
    // Boot-captured identity of the engine's own `Error` stack getter
    // (V8: shared native own accessor discovered from a probe error;
    // Lite: the prototype shim getter captured at boot). Guest getters
    // are NEVER executed for stack formatting: identity is exact, so a
    // source-spoofed "[native code]" lookalike or a subclass-prototype
    // accessor can never run when `getters` is false (Audit M-1).
    const bootErrorStackGetter = (() => {
        try {
            const info = typeof bootErrorStackInfo !== "undefined" ? bootErrorStackInfo : null;
            if (info !== null && info !== undefined && typeof info.stackGetter === "function") {
                return info.stackGetter;
            }
        } catch {
            // Fall through to the probe below.
        }
        try {
            const probe = new makeError();
            const ownDesc = getOwnPropertyDescriptor(probe, "stack");
            if (ownDesc !== undefined && typeof ownDesc.get === "function") return ownDesc.get;
            const protoDesc = getOwnPropertyDescriptor(makeError.prototype, "stack");
            if (protoDesc !== undefined && typeof protoDesc.get === "function") return protoDesc.get;
        } catch {
            // No discoverable native stack getter at boot.
        }
        return null;
    })();

    function isNativeAccessorGetter(getter) {
        return bootErrorStackGetter !== null && getter === bootErrorStackGetter;
    }

    // The native stack getter formats `name`/`message` internally and
    // would invoke a user `toString()` on object-valued fields. Only run
    // it when both fields, walking descriptors all the way up to `null`
    // (R4 Security L4: never stopping at `Error.prototype`, where a
    // planted accessor/object on `Object.prototype` would otherwise be
    // missed), are absent or data descriptors holding `undefined`/a
    // string.
    function errorFieldSafeForNativeStack(value, key) {
        let cur = value;
        let guard = 0;
        while (cur !== null && guard++ < 64) {
            if (isProxyInspectValue(cur)) return false;
            let desc;
            try {
                desc = getOwnPropertyDescriptor(cur, key);
            } catch {
                return false;
            }
            if (desc !== undefined) {
                if (!hasOwn(desc, "value")) return false;
                return desc.value === undefined || typeof desc.value === "string";
            }
            try {
                cur = getPrototypeOf(cur);
            } catch {
                return false;
            }
        }
        return cur === null;
    }

    function readErrorFieldForInspect(value, key) {
        const desc = findDataDescriptor(value, key);
        if (desc === undefined) return undefined;
        if (hasOwn(desc, "value")) return desc.value;
        if (key === "stack" && typeof desc.get === "function"
            && errorFieldSafeForNativeStack(value, "name")
            && errorFieldSafeForNativeStack(value, "message")) {
            // Only the exact boot-captured engine stack getter runs:
            // own or inherited user accessors (including subclass
            // prototype getters) are never invoked.
            if (desc.get === bootErrorStackGetter) {
                return reflectApplyIntrinsic(desc.get, value, []);
            }
            // Lite installs its `prepareStackTrace` shim getter on
            // `Error.prototype` after this factory captured the
            // original native getter. When the descriptor owner is
            // exactly `Error.prototype` (never a subclass or the error
            // itself), invoke the boot-captured native getter directly
            // - a guest-replaced prototype accessor is bypassed, not run.
            if (bootErrorStackGetter !== null) {
                let owner = value;
                let foundOwner = null;
                let guard = 0;
                while (owner !== null && guard < 64) {
                    guard += 1;
                    let ownDesc;
                    try { ownDesc = getOwnPropertyDescriptor(owner, "stack"); } catch { ownDesc = undefined; }
                    if (ownDesc !== undefined) { foundOwner = owner; break; }
                    try { owner = getPrototypeOf(owner); } catch { owner = null; }
                }
                if (foundOwner !== null && foundOwner === makeError.prototype) {
                    try {
                        return reflectApplyIntrinsic(bootErrorStackGetter, value, []);
                    } catch {
                        return undefined;
                    }
                }
            }
        }
        return undefined;
    }

    function escapedSymbolText(sym) {
        try {
            return escapeTerminalText(symbolToString(sym), false);
        } catch {
            return "Symbol()";
        }
    }

    function formatInspectKeyText(key, hidden, opts) {
        let text;
        if (typeof key === "symbol") {
            text = applyInspectColor(escapedSymbolText(key), "symbol", opts);
        } else if (isInspectIdentifier(key)) {
            text = key;
        } else {
            text = quoteInspectString(key);
        }
        return hidden ? "[" + text + "]" : text;
    }

    function isCanonicalIndexKey(key, length) {
        if (typeof key !== "string") return false;
        const idx = numberCoerce(key);
        return numberIsInteger(idx) && idx >= 0 && idx < length && stringCoerce(idx) === key;
    }

    function hasCustomInspectHook(value, opts) {
        if (!opts || opts.customInspect === false) return false;
        if (value === null || (typeof value !== "object" && typeof value !== "function")) return false;
        const desc = findDataDescriptor(value, inspectCustomSymbol);
        return desc !== undefined && hasOwn(desc, "value") && typeof desc.value === "function";
    }

    function gettersWouldInvoke(desc, opts) {
        const hasGet = typeof desc.get === "function";
        const hasSet = typeof desc.set === "function";
        if (!hasGet) return false;
        const mode = opts ? opts.getters : false;
        if (mode === true) return true;
        if (mode === "get") return !hasSet;
        if (mode === "set") return hasSet;
        return false;
    }

    function formatPropertyFromDescriptor(desc, target, opts, seen, depth, budget) {
        const hasGet = typeof desc.get === "function";
        const hasSet = typeof desc.set === "function";
        if (hasGet || hasSet) {
            if (gettersWouldInvoke(desc, opts)) {
                try {
                    const value = reflectApplyIntrinsic(desc.get, target, []);
                    const inner = formatValue(value, opts, seen, depth, budget);
                    const label = hasSet ? `[Getter/Setter: ${inner}]` : `[Getter: ${inner}]`;
                    return specialInspectColor(label, opts);
                } catch (err) {
                    let message;
                    try {
                        message = escapeTerminalText(formatValue(err, opts, seen, depth, budget), false);
                    } catch {
                        try {
                            message = escapeTerminalText(stringCoerce(err && err.message ? err.message : err), false);
                        } catch {
                            message = "Error";
                        }
                    }
                    return specialInspectColor(`[Getter: <Inspection threw (${message})>]`, opts);
                }
            }
            if (hasGet && hasSet) return specialInspectColor("[Getter/Setter]", opts);
            return specialInspectColor(hasGet ? "[Getter]" : "[Setter]", opts);
        }
        return formatValue(desc.value, opts, seen, depth, budget);
    }

    function inspectIndentString(depth) {
        let out = "";
        const count = depth * 2;
        for (let i = 0; i < count; i++) out += " ";
        return out;
    }

    function renderInspectPartsBlock(parts, open, close, depth, opts, height) {
        if (parts.length === 0) return open + close;
        const single = open + " " + inspectArrayJoin(parts, ", ") + " " + close;
        let breakLines = false;
        for (let i = 0; i < parts.length; i++) {
            if (stringIndexOf(parts[i], "\n") !== -1) { breakLines = true; break; }
        }
        if (!breakLines) {
            const compact = opts ? opts.compact : undefined;
            if (compact === false) breakLines = true;
            else if (typeof compact === "number" && height > compact) breakLines = true;
        }
        if (!breakLines) {
            const bl = opts && typeof opts.breakLength === "number" ? opts.breakLength : 80;
            if (bl !== Infinity && single.length + depth * 2 > bl) breakLines = true;
        }
        if (!breakLines) return single;
        const innerIndent = inspectIndentString(depth + 1);
        let out = open + "\n";
        for (let i = 0; i < parts.length; i++) {
            out += innerIndent + parts[i] + (i < parts.length - 1 ? "," : "") + "\n";
        }
        out += inspectIndentString(depth) + close;
        return out;
    }

    function collectOwnParts(val, opts, seen, depth, budget, excludeKeys, skipIndexLength) {
        const parts = [];
        let names;
        try {
            names = opts.showHidden ? utilObjectGetOwnPropertyNames(val) : objectKeys(val);
        } catch {
            return parts;
        }
        if (opts.sorted) {
            const comparator = typeof opts.sorted === "function" ? opts.sorted : undefined;
            try {
                bootArraySort(names, comparator);
            } catch {
                // A throwing user comparator degrades to insertion order.
            }
        }
        let count = 0;
        for (let i = 0; i < names.length && count < INSPECT_MAX_OBJECT_KEYS; i++) {
            const k = names[i];
            if (excludeKeys !== null && hasOwn(excludeKeys, k)) continue;
            if (skipIndexLength !== null && isCanonicalIndexKey(k, skipIndexLength)) continue;
            const desc = safeOwnDescriptor(val, k);
            if (desc === undefined) continue;
            const hidden = !!opts.showHidden && !desc.enumerable;
            const part = formatInspectKeyText(k, hidden, opts) + ": "
                + formatPropertyFromDescriptor(desc, val, opts, seen, depth + 1, budget);
            inspectArrayPush(parts, part);
            count += 1;
        }
        let syms;
        try {
            syms = utilObjectGetOwnPropertySymbols(val);
        } catch {
            syms = [];
        }
        if (opts.sorted === true) {
            try {
                bootArraySort(syms, (a, b) => {
                    const ta = escapedSymbolText(a);
                    const tb = escapedSymbolText(b);
                    return ta < tb ? -1 : (ta > tb ? 1 : 0);
                });
            } catch {
                // Keep enumeration order.
            }
        }
        for (let i = 0; i < syms.length && count < INSPECT_MAX_OBJECT_KEYS; i++) {
            const s = syms[i];
            const desc = safeOwnDescriptor(val, s);
            if (desc === undefined) continue;
            if (!opts.showHidden && !desc.enumerable) continue;
            const hidden = !!opts.showHidden && !desc.enumerable;
            const part = formatInspectKeyText(s, hidden, opts) + ": "
                + formatPropertyFromDescriptor(desc, val, opts, seen, depth + 1, budget);
            inspectArrayPush(parts, part);
            count += 1;
        }
        return parts;
    }

    // Child values that formatting (or a height/cycle walk) will visit.
    // Descriptor data values only: no getter is ever invoked here.
    function inspectChildValues(val, opts, depth) {
        const out = [];
        const pushValue = (v) => inspectArrayPush(out, v);
        const addOwnDataValues = (target, excludeKeys, skipIndexLength) => {
            let names;
            try {
                names = opts.showHidden ? utilObjectGetOwnPropertyNames(target) : objectKeys(target);
            } catch {
                return;
            }
            let count = 0;
            for (let i = 0; i < names.length && count < INSPECT_MAX_OBJECT_KEYS; i++) {
                const k = names[i];
                if (excludeKeys !== null && hasOwn(excludeKeys, k)) continue;
                if (skipIndexLength !== null && isCanonicalIndexKey(k, skipIndexLength)) continue;
                const desc = safeOwnDescriptor(target, k);
                if (desc === undefined || !hasOwn(desc, "value")) continue;
                pushValue(desc.value);
                count += 1;
            }
            let syms;
            try {
                syms = utilObjectGetOwnPropertySymbols(target);
            } catch {
                return;
            }
            for (let i = 0; i < syms.length && count < INSPECT_MAX_OBJECT_KEYS; i++) {
                const desc = safeOwnDescriptor(target, syms[i]);
                if (desc === undefined || !hasOwn(desc, "value")) continue;
                if (!opts.showHidden && !desc.enumerable) continue;
                pushValue(desc.value);
                count += 1;
            }
        };
        try {
            // Plain-prototype shortcut: objects on Object.prototype (or a
            // null prototype) cannot carry internal slots for any branded
            // type below, so the throwing brand probes are skipped. This
            // is the hot path for ordinary data in height/cycle walks.
            let plainProtoCheck;
            try { plainProtoCheck = getPrototypeOf(val); } catch { plainProtoCheck = undefined; }
            if (plainProtoCheck === null || plainProtoCheck === utilObjectPrototype) {
                addOwnDataValues(val, null, null);
                return out;
            }
            if (utilTypesMod.isDate(val) || utilTypesMod.isRegExp(val)) return out;
            if (utilTypesMod.isNativeError(val)) {
                const exclude = objectCreate(null);
                exclude.name = true; exclude.message = true; exclude.stack = true; exclude.cause = true;
                const causeDesc = safeOwnDescriptor(val, "cause");
                if (causeDesc !== undefined && hasOwn(causeDesc, "value")) pushValue(causeDesc.value);
                const stackDesc = findDataDescriptor(val, "stack");
                if (stackDesc !== undefined && hasOwn(stackDesc, "value")) {
                    const sv = stackDesc.value;
                    if (sv !== null && (typeof sv === "object" || typeof sv === "function")) pushValue(sv);
                }
                addOwnDataValues(val, exclude, null);
                return out;
            }
            if (utilTypesMod.isBoxedPrimitive(val)) {
                let skipLen = null;
                if (utilTypesMod.isStringObject(val)) {
                    try { skipLen = strValueOf(val).length; } catch { skipLen = null; }
                }
                addOwnDataValues(val, null, skipLen);
                return out;
            }
            if (utilTypesMod.isPromise(val)) {
                if (typeof host.utilPromiseState === "function" && typeof host.utilPromiseResult === "function") {
                    try {
                        const state = host.utilPromiseState(val);
                        if (state === "fulfilled" || state === "rejected") {
                            const result = host.utilPromiseResult(val);
                            if (result !== null && (typeof result === "object" || typeof result === "function")) pushValue(result);
                        }
                    } catch {
                        // State unavailable: treat as a leaf.
                    }
                }
                addOwnDataValues(val, null, null);
                return out;
            }
            const tag = (() => { try { return taTagOf(val); } catch { return undefined; } })();
            if (tag !== undefined) {
                let elemLen = 0;
                try { elemLen = bootProtos.taLengthOf(val); } catch { elemLen = 0; }
                addOwnDataValues(val, null, elemLen);
                if (opts.showHidden) {
                    try { pushValue(taBufferOf(val)); } catch { /* ignore */ }
                }
                return out;
            }
            try {
                dvBufferOf(val);
                pushValue(dvBufferOf(val));
                addOwnDataValues(val, null, null);
                return out;
            } catch {
                // Not a DataView.
            }
            if (isRealArrayBuffer(val)) return out;
            if (utilTypesMod.isMap(val)) {
                const limit = resolveInspectMaxArrayLength(opts, 100);
                const iter = bootProtos.mapEntriesIntrinsic(val);
                let taken = 0;
                for (;;) {
                    if (taken >= limit) break;
                    const step = bootProtos.mapIterProtoNext(iter);
                    if (step.done) break;
                    pushValue(step.value[0]);
                    pushValue(step.value[1]);
                    taken += 1;
                }
                addOwnDataValues(val, null, null);
                return out;
            }
            if (utilTypesMod.isSet(val)) {
                const limit = resolveInspectMaxArrayLength(opts, 100);
                const iter = bootProtos.setValuesIntrinsic(val);
                let taken = 0;
                for (;;) {
                    if (taken >= limit) break;
                    const step = bootProtos.setIterProtoNext(iter);
                    if (step.done) break;
                    pushValue(step.value);
                    taken += 1;
                }
                addOwnDataValues(val, null, null);
                return out;
            }
            if (utilTypesMod.isWeakMap(val) || utilTypesMod.isWeakSet(val)) {
                addOwnDataValues(val, null, null);
                return out;
            }
            if (arrayIsArray(val)) {
                let len = 0;
                const lenDesc = safeOwnDescriptor(val, "length");
                if (lenDesc !== undefined && hasOwn(lenDesc, "value") && typeof lenDesc.value === "number") len = lenDesc.value;
                const limit = resolveInspectMaxArrayLength(opts, 100);
                const take = len < limit ? len : limit;
                // Own-present indices only: `new Array(2**32 - 1)` has a
                // handful of own names regardless of its length.
                const present = ownArrayIndices(val, len);
                for (let i = 0; i < present.length; i++) {
                    const idx = present[i];
                    if (idx >= take) break;
                    const desc = safeOwnDescriptor(val, idx);
                    if (desc !== undefined && hasOwn(desc, "value")) pushValue(desc.value);
                }
                addOwnDataValues(val, null, len);
                return out;
            }
            if (typeof val === "function") {
                const exclude = objectCreate(null);
                exclude.arguments = true;
                exclude.caller = true;
                addOwnDataValues(val, exclude, null);
                return out;
            }
            addOwnDataValues(val, null, null);
            return out;
        } catch {
            return out;
        }
    }

    function markInspectCycles(root, opts) {
        const circular = new makeSet();
        const budget = { n: 0 };
        const visit = (val, depth, path) => {
            if (val === null || (typeof val !== "object" && typeof val !== "function")) return;
            budget.n += 1;
            if (budget.n > INSPECT_MAX_NODES) return;
            if (isProxyInspectValue(val)) return;
            for (let i = 0; i < path.length; i++) {
                if (path[i] === val) {
                    bootProtos.setAddIntrinsic(circular, val);
                    return;
                }
            }
            if (hasCustomInspectHook(val, opts)) return;
            const isErr = utilTypesMod.isNativeError(val);
            if (depth > effectiveMaxDepth(opts) && !isErr) return;
            if (depth > INSPECT_MAX_DEPTH_HARD) return;
            inspectArrayPush(path, val);
            try {
                const children = inspectChildValues(val, opts, depth);
                for (let i = 0; i < children.length; i++) {
                    if (budget.n > INSPECT_MAX_NODES) break;
                    visit(children[i], depth + 1, path);
                }
            } finally {
                bootProtos.arrayPop(path);
            }
        };
        try {
            visit(root, 0, []);
        } catch {
            // Cycle marking is best-effort; formatting stays budgeted.
        }
        return circular;
    }

    function effectiveInspectHeight(raw, depth, maxDepth) {
        if (raw === 0) return 0;
        if (depth > maxDepth) return 0;
        if (maxDepth === Infinity) return raw;
        const remaining = mathFloor(maxDepth - depth) + 1;
        if (remaining <= 0) return 0;
        return raw < remaining ? raw : remaining;
    }

    function inspectHeightOf(value, opts, depth, budget) {
        const maxDepth = effectiveMaxDepth(opts);
        const cache = budget !== undefined && budget !== null && budget.heightCache ? budget.heightCache : null;
        if (cache !== null && bootProtos.mapHasIntrinsic(cache, value)) {
            return effectiveInspectHeight(bootProtos.mapGetIntrinsic(cache, value), depth, maxDepth);
        }
        // Height steps are charged against ONE budget shared by the
        // whole `inspect()` call (not per node), so a DAG above a cycle
        // (where the height cache must stay cold) cannot trigger
        // exponential re-walks (Audit H-3).
        const shared = budget !== undefined && budget !== null ? budget : null;
        const counter = { n: 0 };
        let cycleHits = 0;
        const heightOf = (val, d, path) => {
            if (shared !== null) {
                shared.heightOps = (shared.heightOps || 0) + 1;
                counter.n = shared.heightOps;
                if (shared.heightOps > 4096) return 0;
            } else {
                counter.n += 1;
                if (counter.n > 4096) return 0;
            }
            if (val === null || (typeof val !== "object" && typeof val !== "function")) return 0;
            if (isProxyInspectValue(val)) return 0;
            if (hasCustomInspectHook(val, opts)) return 0;
            if (utilTypesMod.isDate(val) || utilTypesMod.isRegExp(val)) return 0;
            for (let i = 0; i < path.length; i++) {
                if (path[i] === val) { cycleHits += 1; return 0; }
            }
            if (d > INSPECT_MAX_DEPTH_HARD) return 0;
            if (cache !== null && bootProtos.mapHasIntrinsic(cache, val)) {
                return bootProtos.mapGetIntrinsic(cache, val);
            }
            const hitsBefore = cycleHits;
            let children;
            inspectArrayPush(path, val);
            try {
                children = inspectChildValues(val, opts, d);
            } catch {
                children = [];
            }
            let max = 0;
            for (let i = 0; i < children.length; i++) {
                if (shared !== null && shared.heightOps > 4096) break;
                const h = heightOf(children[i], d + 1, path);
                if (h > max) max = h;
            }
            bootProtos.arrayPop(path);
            // Leaf-like wrappers (boxed primitives without extra props,
            // promises without object results) still occupy one level when
            // they carry parts; empty collections are height 1.
            const raw = children.length === 0 ? 1 : max + 1;
            if (cache !== null && cycleHits === hitsBefore && counter.n <= 4096) {
                bootProtos.mapSetIntrinsic(cache, val, raw);
            }
            return raw;
        };
        let raw;
        try {
            raw = heightOf(value, depth, []);
        } catch {
            return 0;
        }
        return effectiveInspectHeight(raw, depth, maxDepth);
    }

    function formatRegExpForInspect(val, opts) {
        const source = escapeTerminalText(regExpSource(val), false);
        const flags = readRegExpInternalFlags(val);
        if (!opts || !opts.colors) return "/" + source + "/" + flags;
        let out = "\x1b[32m/\x1b[39m";
        if (source.length > 0) out += "\x1b[33m" + source + "\x1b[39m";
        out += "\x1b[32m/\x1b[39m";
        if (flags.length > 0) out += "\x1b[31m" + flags + "\x1b[39m";
        return out;
    }

    function isHeaderlessStackText(rawStack) {
        let i = 0;
        while (i < rawStack.length && (inspectCharCodeAt(rawStack, i) === 32 || inspectCharCodeAt(rawStack, i) === 9)) i += 1;
        return inspectStringSlice(rawStack, i, i + 3) === "at ";
    }

    function formatErrorForInspect(val, opts, seen, depth, budget) {
        let rawName;
        let rawMessage;
        let rawStack;
        try {
            rawName = readErrorFieldForInspect(val, "name");
            rawMessage = readErrorFieldForInspect(val, "message");
            rawStack = readErrorFieldForInspect(val, "stack");
        } catch {
            return "[object Error]";
        }
        const name = typeof rawName === "string" && rawName.length > 0 ? rawName : "Error";
        const message = typeof rawMessage === "string" ? rawMessage : "";
        const headerRaw = message.length > 0 ? name + ": " + message : name;
        const header = escapeTerminalText(headerRaw, false);
        let base;
        if (typeof rawStack === "string") {
            const stack = escapeTerminalText(rawStack, true);
            if (rawStack.length === 0 || rawStack === headerRaw) {
                base = "[" + header + "]";
            } else if (stringIndexOf(rawStack, headerRaw) === 0) {
                base = stack;
            } else if (isHeaderlessStackText(rawStack)) {
                // Lite stacks omit the `Name: message` header (NUTIL-25):
                // synthesise it so the message is never lost.
                base = header + "\n" + stack;
            } else {
                base = "[" + stack + "]";
            }
        } else if (rawStack === null || rawStack === undefined) {
            base = "[" + header + "]";
        } else {
            const formatted = formatValue(rawStack, opts, seen, depth + 1, budget);
            const lines = stringSplitIntrinsicForError(formatted);
            let indented = "";
            for (let i = 0; i < lines.length; i++) {
                if (i > 0) indented += "\n";
                indented += "    " + lines[i];
            }
            base = "[" + header + "\n" + indented + "]";
        }
        const exclude = objectCreate(null);
        exclude.name = true; exclude.message = true; exclude.stack = true; exclude.cause = true;
        const extraParts = [];
        const causeDesc = safeOwnDescriptor(val, "cause");
        if (causeDesc !== undefined) {
            const causeText = formatPropertyFromDescriptor(causeDesc, val, opts, seen, depth + 1, budget);
            inspectArrayPush(extraParts, "[cause]: " + causeText);
        }
        const ownParts = collectOwnParts(val, opts, seen, depth, budget, exclude, null);
        for (let i = 0; i < ownParts.length; i++) inspectArrayPush(extraParts, ownParts[i]);
        if (extraParts.length === 0) return base;
        const height = 1;
        const singleExtra = "{ " + inspectArrayJoin(extraParts, ", ") + " }";
        if (stringIndexOf(base, "\n") !== -1 || stringIndexOf(singleExtra, "\n") !== -1) {
            const inner = inspectIndentString(depth + 1);
            let out = base + " {\n";
            for (let i = 0; i < extraParts.length; i++) {
                out += inner + extraParts[i] + (i < extraParts.length - 1 ? "," : "") + "\n";
            }
            out += inspectIndentString(depth) + "}";
            return out;
        }
        void height;
        return base + " " + singleExtra;
    }

    function stringSplitIntrinsicForError(text) {
        // Boot-captured split (bootProtos) keeps this off the tamperable
        // `String.prototype.split` of the formatted value's realm lookup.
        return bootProtos.stringSplitIntrinsic(text, "\n");
    }

    const INSPECT_TYPED_BYTES = {
        __proto__: null,
        Int8Array: 1, Uint8Array: 1, Uint8ClampedArray: 1,
        Int16Array: 2, Uint16Array: 2, Float16Array: 2,
        Int32Array: 4, Uint32Array: 4, Float32Array: 4,
        Float64Array: 8, BigInt64Array: 8, BigUint64Array: 8,
    };

    // Boot-time captures for URL / URLSearchParams trusted accessors.
    // Captured NOW (factory construction, before any guest code runs)
    // from the trusted `web` installer result - never lazily on first
    // `inspect()`, when a tampered global `URL` could be substituted.
    const bootSearchParamsEntriesFn = typeof getSearchParamsEntries === "function" ? getSearchParamsEntries : null;
    const inspectUrlFieldGetters = (() => {
        const fields = objectCreate(null);
        try {
            const urlCtor = web !== null && web !== undefined && web.url !== null && web.url !== undefined
                ? web.url.URL
                : (typeof URL === "function" ? URL : null);
            const proto = urlCtor !== null && urlCtor !== undefined ? urlCtor.prototype : null;
            if (proto !== null && proto !== undefined) {
                const names = ["href", "origin", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "searchParams", "hash"];
                for (let i = 0; i < names.length; i++) {
                    const desc = getOwnPropertyDescriptor(proto, names[i]);
                    fields[names[i]] = desc !== undefined && typeof desc.get === "function" ? fnCallBind(desc.get) : null;
                }
            }
        } catch {
            // Leave nulls; URL detection then fails closed to generic.
        }
        return fields;
    })();
    const inspectUrlSearchParamsCtor = (() => {
        try {
            if (web !== null && web !== undefined && web.url !== null && web.url !== undefined
                && typeof web.url.URLSearchParams === "function") {
                return web.url.URLSearchParams;
            }
            return typeof URLSearchParams === "function" ? URLSearchParams : null;
        } catch {
            return null;
        }
    })();
    let inspectUrlSearchParamsEntriesFn = null;

    function loadInspectUrlCaptures() {
        return inspectUrlFieldGetters;
    }

    function readInspectUrlStringField(val, key, getters) {
        const getter = getters ? getters[key] : null;
        if (getter === null || getter === undefined) return undefined;
        // The boot-captured getter IS the brand check: invoking it on a
        // non-URL receiver throws in both engines. A plain data property
        // (`href` on a Map/Array/plain object) is never accepted.
        try {
            const v = getter(val);
            return typeof v === "string" ? v : undefined;
        } catch {
            return undefined;
        }
    }

    function formatValueInner(val, opts, seen, depth, budget) {
        const maxDepth = effectiveMaxDepth(opts);
        if (val === null) return applyInspectColor("null", "null", opts);
        if (val === undefined) return applyInspectColor("undefined", "undefined", opts);
        const t = typeof val;
        if (t === "string") {
            const maxStringLength = resolveInspectMaxStringLength(opts);
            let body = val;
            let suffix = "";
            if (val.length > maxStringLength) {
                body = inspectStringSlice(val, 0, maxStringLength);
                suffix = "... " + (val.length - maxStringLength) + " more characters";
            }
            const quoted = quoteInspectString(body);
            return applyInspectColor(quoted, "string", opts) + suffix;
        }
        if (t === "number") {
            return applyInspectColor(formatInspectNumberValue(val, opts), "number", opts);
        }
        if (t === "boolean") return applyInspectColor(val ? "true" : "false", "boolean", opts);
        if (t === "bigint") return applyInspectColor(formatInspectBigIntValue(val, opts), "bigint", opts);
        if (t === "symbol") return applyInspectColor(escapedSymbolText(val), "symbol", opts);

        if (isProxyInspectValue(val)) {
            let target;
            try {
                target = typeof host.utilProxyTarget === "function" ? host.utilProxyTarget(val) : undefined;
            } catch {
                target = undefined;
            }
            if (target === undefined || target === null) {
                return typeof host.utilProxyTarget === "function" ? "<Revoked Proxy>" : (opts.showProxy ? "Proxy [Object]" : "Proxy(Object)");
            }
            if (opts.showProxy) {
                let handler;
                try {
                    handler = typeof host.utilProxyHandler === "function" ? host.utilProxyHandler(val) : undefined;
                } catch {
                    handler = undefined;
                }
                const parts = [
                    formatValue(target, opts, seen, depth + 1, budget),
                    formatValue(handler, opts, seen, depth + 1, budget),
                ];
                return renderInspectPartsBlock(parts, "Proxy [", "]", depth, opts, 2);
            }
            return "Proxy(" + formatValue(target, opts, seen, depth + 1, budget) + ")";
        }

        if (opts.customInspect !== false) {
            const customDesc = findDataDescriptor(val, inspectCustomSymbol);
            if (customDesc !== undefined && hasOwn(customDesc, "value") && typeof customDesc.value === "function") {
                let customResult;
                let customThrew = false;
                let thrownMessage = "";
                try {
                    const rawDepth = opts.depth;
                    const remaining = rawDepth === null || rawDepth === Infinity ? null : rawDepth - depth;
                    customResult = reflectApplyIntrinsic(customDesc.value, val, [remaining, snapshotInspectOpts(opts), inspectFn]);
                } catch (err) {
                    customThrew = true;
                    try {
                        thrownMessage = escapeTerminalText(formatValue(err, opts, seen, depth + 1, budget), false);
                    } catch {
                        try {
                            thrownMessage = escapeTerminalText(stringCoerce(err && err.message ? err.message : err), false);
                        } catch {
                            thrownMessage = "Error";
                        }
                    }
                }
                if (customThrew) {
                    return specialInspectColor("<Inspection threw (" + thrownMessage + ")>", opts);
                }
                if (customResult === val) {
                    // Returning `val` itself opts out of the custom
                    // renderer; fall through to normal inspection.
                } else if (typeof customResult === "string") {
                    return customResult;
                } else {
                    return formatValue(customResult, opts, seen, depth + 1, budget);
                }
            }
        }

        {
            // Plain-prototype shortcut (see inspectChildValues): renders
            // ordinary objects without paying for throwing brand probes.
            let plainProto;
            try { plainProto = getPrototypeOf(val); } catch { plainProto = undefined; }
            if (plainProto === null || plainProto === utilObjectPrototype) {
                if (depth > maxDepth) {
                    return specialInspectColor(plainProto === null ? "[Object: null prototype]" : "[Object]", opts);
                }
                if (depth > INSPECT_MAX_DEPTH_HARD) return specialInspectColor("[Object]", opts);
                let prefix = "";
                const isModuleNamespacePlain = typeof host.utilIsModuleNamespaceObject === "function"
                    && hostTypeBrand(host.utilIsModuleNamespaceObject, val);
                if (isModuleNamespacePlain) {
                    prefix = "[Module: null prototype] ";
                } else if (utilTypesMod.isArgumentsObject(val)) {
                    prefix = "[Arguments] ";
                } else if (plainProto === null) {
                    prefix = "[Object: null prototype] ";
                } else {
                    const tagDescPlain = safeOwnDescriptor(val, utilSymbolToStringTag);
                    const tagValuePlain = tagDescPlain !== undefined && hasOwn(tagDescPlain, "value") && typeof tagDescPlain.value === "string"
                        ? tagDescPlain.value : null;
                    if (tagValuePlain === "Math" || tagValuePlain === "JSON" || tagValuePlain === "global") {
                        prefix = "Object [" + tagValuePlain + "] ";
                    } else {
                        const ctorNamePlain = safeCtorName(val);
                        if (ctorNamePlain && ctorNamePlain !== "Object") prefix = escapeTerminalText(ctorNamePlain, false) + " ";
                    }
                }
                const plainParts = collectOwnParts(val, opts, seen, depth, budget, null, null);
                const plainHeight = inspectHeightOf(val, opts, depth, budget);
                return renderInspectPartsBlock(plainParts, prefix + "{", "}", depth, opts, plainHeight);
            }
        }

        if (utilTypesMod.isDate(val)) {
            const ms = dateGetTime(val);
            if (bootNumberIsNaN(ms)) return "Invalid Date";
            let iso;
            try {
                iso = dateToISOString(val);
            } catch {
                return "Invalid Date";
            }
            return applyInspectColor(escapeTerminalText(iso, false), "date", opts);
        }
        if (utilTypesMod.isRegExp(val)) {
            return formatRegExpForInspect(val, opts);
        }
        if (utilTypesMod.isNativeError(val)) {
            return formatErrorForInspect(val, opts, seen, depth, budget);
        }

        // Boxed primitives: `[Number: 3]`, `[String: 'ab']`, plus any extra
        // own properties in braces. Depth-excess still shows the wrapper.
        {
            let boxedPrefix = null;
            let boxedStyle = "number";
            let stringBoxLength = null;
            if (utilTypesMod.isNumberObject(val)) {
                boxedPrefix = "[Number: " + formatInspectNumberValue(numValueOf(val), opts) + "]";
            } else if (utilTypesMod.isStringObject(val)) {
                const primitiveStr = strValueOf(val);
                stringBoxLength = primitiveStr.length;
                boxedPrefix = "[String: " + quoteInspectString(primitiveStr) + "]";
                boxedStyle = "string";
            } else if (utilTypesMod.isBooleanObject(val)) {
                boxedPrefix = "[Boolean: " + (boolValueOf(val) ? "true" : "false") + "]";
            } else if (utilTypesMod.isSymbolObject(val)) {
                boxedPrefix = "[Symbol: " + escapedSymbolText(symValueOf(val)) + "]";
                boxedStyle = "symbol";
            } else if (utilTypesMod.isBigIntObject(val)) {
                boxedPrefix = "[BigInt: " + formatInspectBigIntValue(bigIntValueOf(val), opts) + "]";
            }
            if (boxedPrefix !== null) {
                const coloredPrefix = applyInspectColor(boxedPrefix, boxedStyle, opts);
                if (depth > maxDepth) return coloredPrefix;
                const parts = collectOwnParts(val, opts, seen, depth, budget, null, stringBoxLength);
                if (parts.length === 0) return coloredPrefix;
                const height = inspectHeightOf(val, opts, depth, budget);
                return renderInspectPartsBlock(parts, coloredPrefix + " {", "}", depth, opts, height);
            }
        }

        if (t === "function") {
            const nameDesc = findDataDescriptor(val, "name");
            const name = nameDesc !== undefined && hasOwn(nameDesc, "value") && typeof nameDesc.value === "string"
                ? nameDesc.value : "";
            let isClass = false;
            try {
                const src = stringTrim(functionToString(val));
                if (inspectStringSlice(src, 0, 5) === "class") {
                    const after = src.length > 5 ? inspectCharCodeAt(src, 5) : 32;
                    isClass = after === 32 || after === 9 || after === 10 || after === 13 || after === 123;
                }
            } catch {
                isClass = false;
            }
            let label;
            if (isClass) label = name.length > 0 ? "[class " + escapeTerminalText(name, false) + "]" : "[class (anonymous)]";
            else label = name.length > 0 ? "[Function: " + escapeTerminalText(name, false) + "]" : "[Function (anonymous)]";
            const coloredLabel = applyInspectColor(label, "special", opts);
            if (depth > maxDepth) return coloredLabel;
            const exclude = objectCreate(null);
            exclude.arguments = true;
            exclude.caller = true;
            const parts = collectOwnParts(val, opts, seen, depth, budget, exclude, null);
            if (parts.length === 0) return coloredLabel;
            const height = inspectHeightOf(val, opts, depth, budget);
            return renderInspectPartsBlock(parts, coloredLabel + " {", "}", depth, opts, height);
        }

        // Promises are leaf-like at excess depth, like Node's `[Promise]`.
        if (utilTypesMod.isPromise(val)) {
            if (depth > maxDepth) return specialInspectColor("[Promise]", opts);
            const parts = [];
            let state = null;
            let result;
            try {
                if (typeof host.utilPromiseState === "function") state = host.utilPromiseState(val);
                if (state === "fulfilled" || state === "rejected") result = host.utilPromiseResult(val);
            } catch {
                state = null;
            }
            if (state === "fulfilled") {
                inspectArrayPush(parts, formatValue(result, opts, seen, depth + 1, budget));
            } else if (state === "rejected") {
                inspectArrayPush(parts, "<rejected> " + formatValue(result, opts, seen, depth + 1, budget));
            } else {
                inspectArrayPush(parts, specialInspectColor("<pending>", opts));
            }
            const extraParts = collectOwnParts(val, opts, seen, depth, budget, null, null);
            for (let i = 0; i < extraParts.length; i++) inspectArrayPush(parts, extraParts[i]);
            const height = inspectHeightOf(val, opts, depth, budget);
            return renderInspectPartsBlock(parts, "Promise {", "}", depth, opts, height);
        }

        // URL instances (trusted accessors only; depth-excess is `URL {}`).
        {
            const getters = loadInspectUrlCaptures();
            const href = readInspectUrlStringField(val, "href", getters);
            if (href !== undefined) {
                if (depth > maxDepth) return "URL {}";
                const fieldNames = ["href", "origin", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search"];
                const parts = [];
                for (let i = 0; i < fieldNames.length; i++) {
                    const fieldName = fieldNames[i];
                    const fieldValue = fieldName === "href" ? href : readInspectUrlStringField(val, fieldName, getters);
                    if (fieldValue === undefined) continue;
                    inspectArrayPush(parts, fieldName + ": " + formatValue(fieldValue, opts, seen, depth + 1, budget));
                }
                let searchParamsValue;
                try {
                    searchParamsValue = getters && getters.searchParams ? getters.searchParams(val) : undefined;
                } catch {
                    searchParamsValue = undefined;
                }
                if (searchParamsValue !== undefined) {
                    inspectArrayPush(parts, "searchParams: " + formatValue(searchParamsValue, opts, seen, depth + 1, budget));
                }
                const hashValue = readInspectUrlStringField(val, "hash", getters);
                if (hashValue !== undefined) {
                    inspectArrayPush(parts, "hash: " + formatValue(hashValue, opts, seen, depth + 1, budget));
                }
                return renderInspectPartsBlock(parts, "URL {", "}", depth, opts, 2);
            }
        }

        // Depth guard for the remaining collection types (NUTIL-13): the
        // root (depth 0) is always shown for depth >= 0; children enter at
        // depth+1, so placeholders appear only past the limit.
        const ctorNameForPlaceholder = safeCtorName(val);
        if (depth > maxDepth) {
            if (arrayIsArray(val)) return specialInspectColor("[Array]", opts);
            if (utilTypesMod.isWeakMap(val)) return specialInspectColor("[WeakMap]", opts);
            if (utilTypesMod.isWeakSet(val)) return specialInspectColor("[WeakSet]", opts);
            if (utilTypesMod.isMap(val)) return specialInspectColor("[Map]", opts);
            if (utilTypesMod.isSet(val)) return specialInspectColor("[Set]", opts);
            {
                let tag;
                try { tag = taTagOf(val); } catch { tag = undefined; }
                if (tag !== undefined) return specialInspectColor("[" + tag + "]", opts);
            }
            try {
                dvBufferOf(val);
                return specialInspectColor("[DataView]", opts);
            } catch {
                // Not a DataView.
            }
            if (utilTypesMod.isSharedArrayBuffer(val)) return specialInspectColor("[SharedArrayBuffer]", opts);
            if (isRealArrayBuffer(val)) return specialInspectColor("[ArrayBuffer]", opts);
            let protoForPlaceholder = null;
            try { protoForPlaceholder = getPrototypeOf(val); } catch { protoForPlaceholder = null; }
            if (protoForPlaceholder === null) return specialInspectColor("[Object: null prototype]", opts);
            if (ctorNameForPlaceholder && ctorNameForPlaceholder !== "Object") {
                return specialInspectColor("[" + escapeTerminalText(ctorNameForPlaceholder, false) + "]", opts);
            }
            return specialInspectColor("[Object]", opts);
        }
        if (depth > INSPECT_MAX_DEPTH_HARD) return specialInspectColor("[Object]", opts);

        // Buffer (before generic typed arrays): `<Buffer 01 02>`.
        {
            let isBufferValue = false;
            try {
                isBufferValue = typeof nativeIsBuffer === "function" ? !!nativeIsBuffer(val) : false;
            } catch {
                isBufferValue = false;
            }
            if (isBufferValue) {
                const view = readViewSlice(val);
                if (view !== null) {
                    const limit = resolveInspectMaxArrayLength(opts, 50);
                    const take = view.length < limit ? view.length : limit;
                    const hexBytes = [];
                    for (let i = 0; i < take; i++) inspectArrayPush(hexBytes, hexLower(view[i], 2));
                    const more = view.length > take ? " ... " + (view.length - take) + " more bytes" : "";
                    const hexText = inspectArrayJoin(hexBytes, " ");
                    return "<Buffer" + (hexText.length > 0 || more.length > 0 ? " " : "") + hexText + more + ">";
                }
            }
        }

        // Typed arrays: `Ctor(len) [ ... ]` plus extra own properties.
        {
            let tag;
            try { tag = taTagOf(val); } catch { tag = undefined; }
            if (tag !== undefined) {
                const elemLen = bootProtos.taLengthOf(val);
                const limit = resolveInspectMaxArrayLength(opts, 100);
                const take = elemLen < limit ? elemLen : limit;
                const parts = [];
                const isBig = tag === "BigInt64Array" || tag === "BigUint64Array";
                const isFloat = tag === "Float16Array" || tag === "Float32Array" || tag === "Float64Array";
                void isFloat;
                for (let i = 0; i < take; i++) {
                    const desc = safeOwnDescriptor(val, i);
                    let element;
                    if (desc !== undefined && hasOwn(desc, "value")) element = desc.value;
                    else {
                        try { element = val[i]; } catch { element = undefined; }
                    }
                    let rendered;
                    if (isBig) rendered = applyInspectColor(formatInspectBigIntValue(element, opts), "bigint", opts);
                    else if (typeof element === "number") rendered = applyInspectColor(formatInspectNumberValue(element, opts), "number", opts);
                    else rendered = formatValue(element, opts, seen, depth + 1, budget);
                    inspectArrayPush(parts, rendered);
                }
                if (elemLen > take) {
                    const remaining = elemLen - take;
                    inspectArrayPush(parts, "... " + remaining + " more item" + (remaining === 1 ? "" : "s"));
                }
                if (opts.showHidden) {
                    const bytesPerElement = INSPECT_TYPED_BYTES[tag];
                    if (bytesPerElement !== undefined) {
                        inspectArrayPush(parts, "[BYTES_PER_ELEMENT]: " + applyInspectColor(stringCoerce(bytesPerElement), "number", opts));
                    }
                    inspectArrayPush(parts, "[length]: " + applyInspectColor(stringCoerce(elemLen), "number", opts));
                    let byteLength = 0;
                    let byteOffset = 0;
                    try { byteLength = taByteLengthOf(val); } catch { byteLength = 0; }
                    try { byteOffset = taByteOffsetOf(val); } catch { byteOffset = 0; }
                    inspectArrayPush(parts, "[byteLength]: " + applyInspectColor(stringCoerce(byteLength), "number", opts));
                    inspectArrayPush(parts, "[byteOffset]: " + applyInspectColor(stringCoerce(byteOffset), "number", opts));
                    try {
                        inspectArrayPush(parts, "[buffer]: " + formatValue(taBufferOf(val), opts, seen, depth + 1, budget));
                    } catch {
                        // Detached views degrade without the buffer part.
                    }
                }
                const extraParts = collectOwnParts(val, opts, seen, depth, budget, null, elemLen);
                for (let i = 0; i < extraParts.length; i++) inspectArrayPush(parts, extraParts[i]);
                const height = inspectHeightOf(val, opts, depth, budget);
                return renderInspectPartsBlock(parts, tag + "(" + elemLen + ") [", "]", depth, opts, height);
            }
        }

        // DataView.
        {
            let isDataViewValue = false;
            try {
                dvBufferOf(val);
                isDataViewValue = true;
            } catch {
                isDataViewValue = false;
            }
            if (isDataViewValue) {
                const parts = [];
                let byteLength = 0;
                let byteOffset = 0;
                try { byteLength = dvByteLengthOf(val); } catch { byteLength = 0; }
                try { byteOffset = dvByteOffsetOf(val); } catch { byteOffset = 0; }
                const keyColor = (keyName) => applyInspectColor(keyName, "string", opts);
                inspectArrayPush(parts, keyColor("[byteLength]") + ": " + applyInspectColor(stringCoerce(byteLength), "number", opts));
                inspectArrayPush(parts, keyColor("[byteOffset]") + ": " + applyInspectColor(stringCoerce(byteOffset), "number", opts));
                try {
                    inspectArrayPush(parts, keyColor("[buffer]") + ": " + formatValue(dvBufferOf(val), opts, seen, depth + 1, budget));
                } catch {
                    // Detached DataViews keep the scalar parts only.
                }
                const extraParts = collectOwnParts(val, opts, seen, depth, budget, null, null);
                for (let i = 0; i < extraParts.length; i++) inspectArrayPush(parts, extraParts[i]);
                const height = inspectHeightOf(val, opts, depth, budget);
                return renderInspectPartsBlock(parts, "DataView {", "}", depth, opts, height);
            }
        }

        // ArrayBuffer / SharedArrayBuffer.
        if (isRealArrayBuffer(val)) {
            const isSab = utilTypesMod.isSharedArrayBuffer(val);
            const byteLen = isSab ? sabByteLengthOf(val) : abByteLengthOf(val);
            const limit = resolveInspectMaxArrayLength(opts, 100);
            const take = byteLen < limit ? byteLen : limit;
            const bytes = new makeUint8Array(val);
            const hexBytes = [];
            for (let i = 0; i < take; i++) inspectArrayPush(hexBytes, hexLower(bytes[i], 2));
            let contents = inspectArrayJoin(hexBytes, " ");
            if (byteLen > take) contents += (contents.length > 0 ? " " : "") + "... " + (byteLen - take) + " more bytes";
            const contentsKey = specialInspectColor("[Uint8Contents]", opts);
            const lengthKey = applyInspectColor("[byteLength]", "string", opts);
            const parts = [
                contentsKey + ": <" + contents + ">",
                lengthKey + ": " + applyInspectColor(stringCoerce(byteLen), "number", opts),
            ];
            return renderInspectPartsBlock(parts, (isSab ? "SharedArrayBuffer" : "ArrayBuffer") + " {", "}", depth, opts, 1);
        }

        if (utilTypesMod.isWeakMap(val) || utilTypesMod.isWeakSet(val)) {
            const label = utilTypesMod.isWeakMap(val) ? "WeakMap" : "WeakSet";
            const parts = [specialInspectColor("<items unknown>", opts)];
            const extraParts = collectOwnParts(val, opts, seen, depth, budget, null, null);
            for (let i = 0; i < extraParts.length; i++) inspectArrayPush(parts, extraParts[i]);
            return renderInspectPartsBlock(parts, label + " {", "}", depth, opts, 1 + extraParts.length);
        }

        // URLSearchParams: genuine instances only, identified by the
        // boot-captured `web.getSearchParamsEntries` brand (internal
        // WeakMap state), never by a forgeable constructor name. The
        // internal entries array is iterated directly - no live
        // `getPrototypeOf(iterator).next` lookup.
        if (bootSearchParamsEntriesFn !== null) {
            let uspEntries = null;
            try {
                uspEntries = bootSearchParamsEntriesFn(val);
            } catch {
                uspEntries = null;
            }
            if (uspEntries !== null && uspEntries !== undefined) {
                const limit = resolveInspectMaxArrayLength(opts, 100);
                const total = uspEntries.length;
                const take = total < limit ? total : limit;
                const parts = [];
                for (let i = 0; i < take; i++) {
                    const entry = uspEntries[i];
                    const k = entry !== null && (typeof entry === "object" || typeof entry === "function") ? entry[0] : undefined;
                    const v = entry !== null && (typeof entry === "object" || typeof entry === "function") ? entry[1] : undefined;
                    inspectArrayPush(parts, formatValue(k, opts, seen, depth + 1, budget) + " => " + formatValue(v, opts, seen, depth + 1, budget));
                }
                if (total > take) {
                    inspectArrayPush(parts, "... " + (total - take) + " more item" + (total - take === 1 ? "" : "s"));
                }
                return renderInspectPartsBlock(parts, "URLSearchParams {", "}", depth, opts, 1);
            }
        }

        if (utilTypesMod.isMap(val)) {
            const size = mapSize(val);
            if (size === 0) {
                const parts = collectOwnParts(val, opts, seen, depth, budget, null, null);
                if (parts.length === 0) return "Map(0) {}";
                return renderInspectPartsBlock(parts, "Map(0) {", "}", depth, opts, 2);
            }
            const limit = resolveInspectMaxArrayLength(opts, 100);
            const parts = [];
            const iter = bootProtos.mapEntriesIntrinsic(val);
            let taken = 0;
            for (;;) {
                if (taken >= limit) break;
                const step = bootProtos.mapIterProtoNext(iter);
                if (step.done) break;
                inspectArrayPush(parts, formatValue(step.value[0], opts, seen, depth + 1, budget) + " => " + formatValue(step.value[1], opts, seen, depth + 1, budget));
                taken += 1;
                if (budget.nodes > INSPECT_MAX_NODES) break;
            }
            if (size > taken) {
                inspectArrayPush(parts, "... " + (size - taken) + " more item" + (size - taken === 1 ? "" : "s"));
            }
            const extraParts = collectOwnParts(val, opts, seen, depth, budget, null, null);
            for (let i = 0; i < extraParts.length; i++) inspectArrayPush(parts, extraParts[i]);
            const height = inspectHeightOf(val, opts, depth, budget);
            return renderInspectPartsBlock(parts, "Map(" + size + ") {", "}", depth, opts, height);
        }

        if (utilTypesMod.isSet(val)) {
            const size = setSize(val);
            if (size === 0) {
                const parts = collectOwnParts(val, opts, seen, depth, budget, null, null);
                if (parts.length === 0) return "Set(0) {}";
                return renderInspectPartsBlock(parts, "Set(0) {", "}", depth, opts, 2);
            }
            const limit = resolveInspectMaxArrayLength(opts, 100);
            const parts = [];
            const iter = bootProtos.setValuesIntrinsic(val);
            let taken = 0;
            for (;;) {
                if (taken >= limit) break;
                const step = bootProtos.setIterProtoNext(iter);
                if (step.done) break;
                inspectArrayPush(parts, formatValue(step.value, opts, seen, depth + 1, budget));
                taken += 1;
                if (budget.nodes > INSPECT_MAX_NODES) break;
            }
            if (size > taken) {
                inspectArrayPush(parts, "... " + (size - taken) + " more item" + (size - taken === 1 ? "" : "s"));
            }
            const extraParts = collectOwnParts(val, opts, seen, depth, budget, null, null);
            for (let i = 0; i < extraParts.length; i++) inspectArrayPush(parts, extraParts[i]);
            const height = inspectHeightOf(val, opts, depth, budget);
            return renderInspectPartsBlock(parts, "Set(" + size + ") {", "}", depth, opts, height);
        }

        if (arrayIsArray(val)) {
            let length = 0;
            const lenDesc = safeOwnDescriptor(val, "length");
            if (lenDesc !== undefined && hasOwn(lenDesc, "value") && typeof lenDesc.value === "number") length = lenDesc.value;
            const limit = resolveInspectMaxArrayLength(opts, 100);
            const take = length < limit ? length : limit;
            const parts = [];
            // Sparse-safe rendering: walk own-present indices only and
            // collapse each hole span arithmetically into one
            // `<N empty items>` entry, so `new Array(2**32 - 1)` with an
            // unlimited `maxArrayLength` renders in O(present) time.
            const present = ownArrayIndices(val, length);
            budget.nodes += present.length;
            let cursor = 0;
            for (let i = 0; i < present.length; i++) {
                const idx = present[i];
                if (idx >= take) break;
                const desc = safeOwnDescriptor(val, idx);
                if (desc === undefined) continue;
                const holes = idx - cursor;
                if (holes === 1) {
                    inspectArrayPush(parts, applyInspectColor("<1 empty item>", "undefined", opts));
                } else if (holes > 1) {
                    inspectArrayPush(parts, applyInspectColor("<" + holes + " empty items>", "undefined", opts));
                }
                inspectArrayPush(parts, formatPropertyFromDescriptor(desc, val, opts, seen, depth + 1, budget));
                cursor = idx + 1;
                if (budget.nodes > INSPECT_MAX_NODES) break;
            }
            const tailHoles = take - cursor;
            if (tailHoles === 1) {
                inspectArrayPush(parts, applyInspectColor("<1 empty item>", "undefined", opts));
            } else if (tailHoles > 1) {
                inspectArrayPush(parts, applyInspectColor("<" + tailHoles + " empty items>", "undefined", opts));
            }
            if (length > take) {
                inspectArrayPush(parts, "... " + (length - take) + " more item" + (length - take === 1 ? "" : "s"));
            }
            const extraParts = collectOwnParts(val, opts, seen, depth, budget, null, length);
            for (let i = 0; i < extraParts.length; i++) inspectArrayPush(parts, extraParts[i]);
            const height = inspectHeightOf(val, opts, depth, budget);
            return renderInspectPartsBlock(parts, "[", "]", depth, opts, height);
        }

        // Generic objects (including arguments objects and namespaces).
        {
            const isArguments = utilTypesMod.isArgumentsObject(val);
            let prefix = "";
            let proto = null;
            try { proto = getPrototypeOf(val); } catch { proto = null; }
            const isModuleNamespace = typeof host.utilIsModuleNamespaceObject === "function"
                && hostTypeBrand(host.utilIsModuleNamespaceObject, val);
            if (isModuleNamespace) {
                prefix = "[Module: null prototype] ";
            } else if (isArguments) {
                prefix = "[Arguments] ";
            } else if (proto === null) {
                prefix = "[Object: null prototype] ";
            } else {
                const tagDesc = safeOwnDescriptor(val, utilSymbolToStringTag);
                const tagValue = tagDesc !== undefined && hasOwn(tagDesc, "value") && typeof tagDesc.value === "string"
                    ? tagDesc.value : null;
                if (tagValue === "Math" || tagValue === "JSON" || tagValue === "global") {
                    prefix = "Object [" + tagValue + "] ";
                } else if (ctorNameForPlaceholder && ctorNameForPlaceholder !== "Object") {
                    prefix = escapeTerminalText(ctorNameForPlaceholder, false) + " ";
                }
            }
            const parts = collectOwnParts(val, opts, seen, depth, budget, null, null);
            const height = inspectHeightOf(val, opts, depth, budget);
            return renderInspectPartsBlock(parts, prefix + "{", "}", depth, opts, height);
        }
    }

    function formatValue(val, opts, seen, depth, budget) {
        if (budget === undefined || budget === null) budget = { nodes: 0 };
        budget.nodes += 1;
        if (budget.nodes > INSPECT_MAX_NODES) return "[Object]";
        if (depth > INSPECT_MAX_DEPTH_HARD) return "[Object]";
        const isObjectLike = val !== null && (typeof val === "object" || typeof val === "function");
        if (!isObjectLike) {
            return formatValueInner(val, opts, seen, depth, budget);
        }
        // Proxies take the same ancestor `seen` tracking as plain
        // objects: a proxy cycle (target/handler chains looping back)
        // terminates as `[Circular *N]` instead of recursing until the
        // depth cap, and sibling repeats still re-render after exit.
        if (bootProtos.mapHasIntrinsic(seen, val)) {
            const existingId = bootProtos.mapGetIntrinsic(seen, val);
            return specialInspectColor("[Circular *" + existingId + "]", opts);
        }
        let refId = 0;
        let refPrefix = "";
        if (budget.circularSet && bootProtos.setHasIntrinsic(budget.circularSet, val)) {
            refId = budget.refNext;
            budget.refNext += 1;
            bootProtos.mapSetIntrinsic(budget.refIds, val, refId);
            refPrefix = specialInspectColor("<ref *" + refId + ">", opts) + " ";
        }
        // Enter the seen set before any nested formatting (including custom
        // hooks): a hook returning its own receiver or a self-referencing
        // child then terminates as `[Circular *N]` instead of recursing
        // until the engine stack overflows (NUTIL-16).
        bootProtos.mapSetIntrinsic(seen, val, refId === 0 ? 1 : refId);
        try {
            const rendered = formatValueInner(val, opts, seen, depth, budget);
            return refPrefix + rendered;
        } finally {
            bootProtos.mapDeleteIntrinsic(seen, val);
        }
    }

    function inspectFn(object, showHiddenOrOpts, depth, color) {
        let opts;
        if (showHiddenOrOpts && typeof showHiddenOrOpts === "object") {
            opts = snapshotInspectOpts(showHiddenOrOpts);
        } else {
            opts = snapshotInspectOpts({
                showHidden: !!showHiddenOrOpts,
                depth: depth === undefined ? 2 : depth,
                colors: !!color,
            });
        }
        try {
            const budget = {
                nodes: 0,
                heightOps: 0,
                circularSet: markInspectCycles(object, opts),
                refIds: new makeMap(),
                refNext: 1,
                heightCache: new makeMap(),
            };
            return formatValue(object, opts, new makeMap(), 0, budget);
        } catch (err) {
            let message;
            try {
                message = escapeTerminalText(stringCoerce(err && err.message ? err.message : err), false);
            } catch {
                message = "Error";
            }
            return "<Inspection threw (" + message + ")>";
        }
    }
    inspectFn.custom = inspectCustomSymbol;
    inspectFn.colors = objectFreeze({
        __proto__: null,
        reset: [0, 0], bold: [1, 22], dim: [2, 22], italic: [3, 23], underline: [4, 24],
        blink: [5, 25], inverse: [7, 27], hidden: [8, 28], strikethrough: [9, 29],
        doubleunderline: [21, 24], black: [30, 39], red: [31, 39], green: [32, 39],
        yellow: [33, 39], blue: [34, 39], magenta: [35, 39], cyan: [36, 39], white: [37, 39],
        bgBlack: [40, 49], bgRed: [41, 49], bgGreen: [42, 49], bgYellow: [43, 49],
        bgBlue: [44, 49], bgMagenta: [45, 49], bgCyan: [46, 49], bgWhite: [47, 49],
        framed: [51, 54], overlined: [53, 55],
        gray: [90, 39], redBright: [91, 39], greenBright: [92, 39], yellowBright: [93, 39],
        blueBright: [94, 39], magentaBright: [95, 39], cyanBright: [96, 39], whiteBright: [97, 39],
        bgGray: [100, 49], bgRedBright: [101, 49], bgGreenBright: [102, 49], bgYellowBright: [103, 49],
        bgBlueBright: [104, 49], bgMagentaBright: [105, 49], bgCyanBright: [106, 49], bgWhiteBright: [107, 49],
    });
    inspectFn.styles = objectFreeze({
        __proto__: null,
        special: "cyan", number: "yellow", bigint: "yellow", boolean: "yellow",
        undefined: "grey", null: "bold", string: "green", symbol: "green",
        date: "magenta", module: "underline",
    });
    inspectFn.defaultOptions = inspectDefaultOptions;

    function jsonHasCycle(value) {
        const path = [];
        const budget = { n: 0 };
        const visit = (val) => {
            if (val === null || typeof val !== "object") return false;
            budget.n += 1;
            if (budget.n > 10000) return false;
            for (let i = 0; i < path.length; i++) {
                if (path[i] === val) return true;
            }
            inspectArrayPush(path, val);
            try {
                let keys;
                try {
                    keys = arrayIsArray(val) ? null : objectKeys(val);
                } catch {
                    return false;
                }
                if (arrayIsArray(val)) {
                    const lenDesc = safeOwnDescriptor(val, "length");
                    const len = lenDesc !== undefined && hasOwn(lenDesc, "value") && typeof lenDesc.value === "number" ? lenDesc.value : 0;
                    if (len > 10000) return false;
                    for (let i = 0; i < len; i++) {
                        const desc = safeOwnDescriptor(val, i);
                        if (desc !== undefined && hasOwn(desc, "value") && visit(desc.value)) return true;
                    }
                } else {
                    for (let i = 0; i < keys.length; i++) {
                        const desc = safeOwnDescriptor(val, keys[i]);
                        if (desc !== undefined && hasOwn(desc, "value") && visit(desc.value)) return true;
                    }
                }
                return false;
            } finally {
                bootProtos.arrayPop(path);
            }
        };
        try {
            return visit(value);
        } catch {
            return false;
        }
    }

    function formatWithOptions(inspectOptions, f, ...args) {
        const opts = snapshotInspectOpts(
            inspectOptions && typeof inspectOptions === "object" ? inspectOptions : {},
        );
        if (typeof f !== "string") {
            const parts = [];
            if (arguments.length > 1) {
                inspectArrayPush(parts, typeof f === "string" ? f : inspectFn(f, opts));
                for (let i = 0; i < args.length; i++) {
                    inspectArrayPush(parts, typeof args[i] === "string" ? args[i] : inspectFn(args[i], opts));
                }
            }
            return inspectArrayJoin(parts, " ");
        }
        // Node fast path: a lone format string is returned verbatim, so
        // `%%` and stray `%` survive untouched when there are no args.
        if (args.length === 0) return f;
        let i = 0;
        let out = "";
        let lastPos = 0;
        for (let pos = 0; pos < f.length; pos++) {
            if (inspectCharCodeAt(f, pos) === 37 && pos + 1 < f.length) {
                const spec = inspectCharCodeAt(f, pos + 1);
                if (spec === 37) {
                    out += inspectStringSlice(f, lastPos, pos) + "%";
                    pos += 1;
                    lastPos = pos + 1;
                    continue;
                }
                if (i >= args.length) continue;
                let replacement = null;
                switch (spec) {
                    case 115: { // %s
                        const v = args[i]; i += 1;
                        if (typeof v === "string") {
                            replacement = v;
                        } else if (v !== null && (typeof v === "object" || typeof v === "function")) {
                            replacement = inspectFn(v, cloneInspectOptsWith(opts, { depth: 0, colors: false, compact: 3 }));
                        } else {
                            replacement = stringCoerce(v);
                        }
                        break;
                    }
                    case 100: { // %d
                        const v = args[i]; i += 1;
                        if (typeof v === "bigint") {
                            replacement = `${v}n`;
                        } else if (typeof v === "symbol") {
                            replacement = "NaN";
                        } else {
                            const n = numberCoerce(v);
                            replacement = utilObjectIs(n, -0) ? "-0" : stringCoerce(n);
                        }
                        break;
                    }
                    case 105: { // %i
                        const v = args[i]; i += 1;
                        if (typeof v === "bigint") {
                            replacement = `${v}n`;
                        } else if (typeof v === "symbol") {
                            replacement = "NaN";
                        } else {
                            replacement = stringCoerce(bootNumberParseInt(v, 10));
                        }
                        break;
                    }
                    case 102: { // %f
                        const v = args[i]; i += 1;
                        if (typeof v === "bigint") {
                            replacement = stringCoerce(v) + ".0";
                            // Node formats BigInt %f via Number conversion;
                            // fall through to the numeric path below by
                            // recomputing from the bigint's string form.
                            replacement = inspectParseFloat !== null && inspectParseFloat !== undefined
                                ? stringCoerce(inspectParseFloat(stringCoerce(v)))
                                : replacement;
                        } else if (typeof v === "symbol") {
                            replacement = "NaN";
                        } else {
                            const n = inspectParseFloat !== null && inspectParseFloat !== undefined
                                ? inspectParseFloat(v) : parseFloat(v);
                            replacement = utilObjectIs(n, -0) ? "-0" : stringCoerce(n);
                        }
                        break;
                    }
                    case 106: { // %j
                        const v = args[i]; i += 1;
                        try {
                            const json = jsonStringify(v);
                            replacement = json === undefined ? "undefined" : json;
                        } catch (err) {
                            let isCircular = false;
                            try {
                                isCircular = jsonHasCycle(v);
                            } catch {
                                isCircular = false;
                            }
                            if (!isCircular) {
                                const msg = err && typeof err.message === "string" ? stringToLowerCase(err.message) : "";
                                if (stringIndexOf(msg, "circular") !== -1) isCircular = true;
                            }
                            if (!isCircular) throw err;
                            replacement = "[Circular]";
                        }
                        break;
                    }
                    case 111: // %o
                        replacement = inspectFn(args[i], cloneInspectOptsWith(opts, { showHidden: true, showProxy: true, depth: 4 }));
                        i += 1;
                        break;
                    case 79: // %O
                        replacement = inspectFn(args[i], opts);
                        i += 1;
                        break;
                    case 99: // %c
                        i += 1;
                        replacement = "";
                        break;
                }
                if (replacement !== null) {
                    out += inspectStringSlice(f, lastPos, pos) + replacement;
                    pos += 1;
                    lastPos = pos + 1;
                }
            }
        }
        out += inspectStringSlice(f, lastPos);
        for (; i < args.length; i++) {
            const v = args[i];
            out += " " + (typeof v === "string" ? v : inspectFn(v, opts));
        }
        return out;
    }

    function formatFn(...args) {
        if (args.length === 1 && typeof args[0] === "string") return args[0];
        return formatWithOptions({}, ...args);
    }

    // Copy own descriptors from `source` onto `wrapper` (statics, `name`,
    // `length`, `prototype`), skipping individual failures (poison-pill
    // `arguments`/`caller` accessors on strict functions) and the named
    // exclusions. Descriptor-based: source getters are never invoked.
    function copyFunctionOwnDescriptors(wrapper, source, excludeNames, excludeSymbols) {
        if (source === null || (typeof source !== "object" && typeof source !== "function")) return;
        const names = utilObjectGetOwnPropertyNames(source);
        for (let i = 0; i < names.length; i++) {
            const key = names[i];
            if (excludeNames !== null && hasOwn(excludeNames, key)) continue;
            const desc = safeOwnDescriptor(source, key);
            if (desc === undefined) continue;
            try {
                objectDefineProperty(wrapper, key, nullProtoDescriptorCopy(desc));
            } catch {
                // Non-configurable targets (e.g. `prototype` on some
                // wrappers) keep their own values.
            }
        }
        const syms = utilObjectGetOwnPropertySymbols(source);
        for (let i = 0; i < syms.length; i++) {
            const key = syms[i];
            if (excludeSymbols !== null) {
                let skip = false;
                for (let j = 0; j < excludeSymbols.length; j++) {
                    if (excludeSymbols[j] === key) { skip = true; break; }
                }
                if (skip) continue;
            }
            const desc = safeOwnDescriptor(source, key);
            if (desc === undefined) continue;
            try {
                objectDefineProperty(wrapper, key, nullProtoDescriptorCopy(desc));
            } catch {
                // As above.
            }
        }
    }

    function readFunctionNameData(fn) {
        const desc = findDataDescriptor(fn, "name");
        return desc !== undefined && hasOwn(desc, "value") && typeof desc.value === "string" ? desc.value : "";
    }

    function promisifyFn(original) {
        if (typeof original !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "original" argument must be of type function.${formatArgTypeReceived(original)}`);
        }
        const customDesc = findDataDescriptor(original, promisifyCustomSymbol);
        if (customDesc !== undefined) {
            let customFn;
            if (hasOwn(customDesc, "value")) {
                customFn = customDesc.value;
            } else if (typeof customDesc.get === "function") {
                customFn = reflectApplyIntrinsic(customDesc.get, original, []);
            } else {
                customFn = undefined;
            }
            if (typeof customFn !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                    `The "util.promisify.custom" property must be of type function.${formatArgTypeReceived(customFn)}`);
            }
            return customFn;
        }
        function fn(...args) {
            return new utilPromiseCtor((resolve, reject) => {
                inspectArrayPush(args, (err, ...values) => {
                    if (err) {
                        reject(err);
                    } else {
                        resolve(values[0]);
                    }
                });
                reflectApplyIntrinsic(original, this, args);
            });
        }
        utilObjectSetPrototypeOf(fn, getPrototypeOf(original));
        copyFunctionOwnDescriptors(fn, original, null, [promisifyCustomSymbol]);
        try {
            objectDefineProperty(fn, promisifyCustomSymbol, nullProtoDescriptor({
                value: fn,
                enumerable: false,
                writable: false,
                configurable: true,
            }));
        } catch {
            // A copied non-configurable custom slot (unreachable after the
            // exclusion above) must not break promisification.
        }
        return fn;
    }
    promisifyFn.custom = promisifyCustomSymbol;

    function callbackifyFn(original) {
        if (typeof original !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "original" argument must be of type function.${formatArgTypeReceived(original)}`);
        }
        function callbackified(...args) {
            const cb = bootProtos.arrayPop(args);
            if (typeof cb !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The last argument must be of type function");
            }
            const self = this;
            // Species-free adoption (R4): a genuine result promise is
            // adopted via `adoptPromiseResult` (native reaction attach),
            // so a frozen Promise-subclass result under a throwing
            // `Promise[Symbol.species]` getter still delivers to `cb`
            // without mutating the caller's promise.
            let result;
            try {
                result = reflectApplyIntrinsic(original, self, args);
            } catch (reason) {
                let err = reason;
                if (!err) {
                    err = new makeError("Promise was rejected with falsy value");
                    defineDataProp(err, "code", "ERR_FALSY_VALUE_REJECTION");
                    defineDataProp(err, "reason", reason);
                }
                cb(err);
                return;
            }
            // Deliver `cb` via the captured next-tick path so these
            // reaction handlers never throw (R5): a throwing `cb`
            // surfaces as an uncaught exception, exactly as in Node,
            // instead of being swallowed by the marked-handled derived
            // promise of the native reaction attach.
            adoptPromiseResult(result,
                (value) => {
                    scheduleCallbackifyCallback(() => cb(null, value));
                },
                (reason) => {
                    let err = reason;
                    if (!err) {
                        err = new makeError("Promise was rejected with falsy value");
                        defineDataProp(err, "code", "ERR_FALSY_VALUE_REJECTION");
                        defineDataProp(err, "reason", reason);
                    }
                    scheduleCallbackifyCallback(() => cb(err));
                });
        }
        utilObjectSetPrototypeOf(callbackified, getPrototypeOf(original));
        copyFunctionOwnDescriptors(callbackified, original, null, null);
        const originalName = readFunctionNameData(original);
        const callbackifiedName = originalName.length > 0 ? originalName + "Callbackified" : "Callbackified";
        try {
            objectDefineProperty(callbackified, "name", nullProtoDescriptor({
                value: callbackifiedName,
                writable: false,
                enumerable: false,
                configurable: true,
            }));
        } catch {
            // The copied name descriptor may be non-configurable on some
            // function kinds; the wrapper keeps the copied name then.
        }
        return callbackified;
    }

    // Node deduplicates `util.deprecate` warnings per `code` across every
    // wrapper sharing that code (not just per wrapper). This null-prototype
    // table is bounded so unbounded distinct codes cannot OOM the process;
    // past the cap a new code is not recorded, so it still warns once per
    // wrapper (the `warned` flag below) instead of suppressing forever.
    const codesWarned = objectCreate(null);
    let codesWarnedCount = 0;
    const MAX_CODES_WARNED = 4096;

    function deprecateFn(fn, msg, code) {
        if (code !== undefined && typeof code !== "string") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                'The "code" argument must be of type string.' + formatArgTypeReceived(code));
        }
        let warned = false;
        function deprecated(...args) {
            if (!warned) {
                warned = true;
                let alreadyWarnedForCode = false;
                if (code !== undefined) {
                    if (hasOwn(codesWarned, code)) {
                        alreadyWarnedForCode = true;
                    } else if (codesWarnedCount < MAX_CODES_WARNED) {
                        codesWarned[code] = true;
                        codesWarnedCount++;
                    }
                }
                if (!alreadyWarnedForCode) {
                    const proc = typeof processMod !== "undefined" ? processMod : null;
                    if (proc !== null && typeof proc.emitWarning === "function") {
                        if (code !== undefined) {
                            proc.emitWarning(msg, { type: "DeprecationWarning", code: code });
                        } else {
                            proc.emitWarning(msg, "DeprecationWarning");
                        }
                    } else if (proc !== null && proc.stderr) {
                        const prefix = code ? `[${code}] ` : "";
                        proc.stderr.write(`DeprecationWarning: ${prefix}${msg}\n`);
                    }
                }
            }
            return reflectApplyIntrinsic(fn, this, args);
        }
        // Node sets the wrapper's prototype to `fn` itself (so `instanceof`
        // and inherited statics keep working) and copies fn's own
        // descriptors except the identity slots (`name` stays
        // "deprecated", matching Node). Non-function `fn` values throw
        // from `setPrototypeOf`, exactly as in Node.
        utilObjectSetPrototypeOf(deprecated, fn);
        const exclude = objectCreate(null);
        exclude.name = true;
        exclude.length = true;
        exclude.prototype = true;
        copyFunctionOwnDescriptors(deprecated, fn, exclude, null);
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
        objectDefineProperty(ctor, "super_", nullProtoDescriptor({
            value: superCtor,
            writable: true,
            configurable: true,
        }));
        utilObjectSetPrototypeOf(ctor.prototype, superCtor.prototype);
    }

    function parseArgsFn(config = {}) {
        if (config === null || typeof config !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "config must be an object");
        }
        const readConfigField = (key) => ownOpt(config, key);
        // `args` must be a real array when present (NUTIL-21): strings and
        // other iterables are rejected instead of being iterated.
        let args;
        const argsField = readConfigField("args");
        if (argsField !== undefined) {
            if (!arrayIsArray(argsField)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                    `The "args" argument must be an instance of Array.${formatArgTypeReceived(argsField)}`);
            }
            args = [];
            for (let i = 0; i < argsField.length; i++) inspectArrayPush(args, argsField[i]);
        } else {
            const argv = processMod.argv;
            args = [];
            const start = argv !== null && argv !== undefined && typeof argv.length === "number" && argv.length > 2 ? 2 : 0;
            for (let i = start; argv !== null && argv !== undefined && i < argv.length; i++) inspectArrayPush(args, argv[i]);
        }
        const readBooleanConfig = (key, fallback) => {
            const value = readConfigField(key);
            if (value === undefined) return fallback;
            if (typeof value !== "boolean") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                    `The "${key}" argument must be of type boolean.${formatArgTypeReceived(value)}`);
            }
            return value;
        };
        const strict = readBooleanConfig("strict", true);
        const allowPositionals = readBooleanConfig("allowPositionals", !strict);
        const allowNegative = readBooleanConfig("allowNegative", false);
        const returnTokens = readBooleanConfig("tokens", false);

        let options = {};
        const optionsField = readConfigField("options");
        if (optionsField !== undefined && optionsField !== null) {
            if (typeof optionsField !== "object" || arrayIsArray(optionsField)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                    `The "options" argument must be of type object.${formatArgTypeReceived(optionsField)}`);
            }
            options = optionsField;
        }
        const optionNames = objectKeys(options);

        // Validate every option spec up front with Node's error codes
        // (NUTIL-21), then build the short-flag map: explicit `short`
        // aliases win over single-character long names, and the first
        // explicit alias wins among duplicates (Node behaviour).
        const shortMap = new makeMap();
        const specTypeIs = (spec, typeName) => {
            const t = spec !== null && typeof spec === "object" ? ownOpt(spec, "type") : undefined;
            return t === typeName;
        };
        for (let oi = 0; oi < optionNames.length; oi++) {
            const longName = optionNames[oi];
            const spec = ownOpt(options, longName);
            if (spec === null || typeof spec !== "object" || arrayIsArray(spec)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                    `The "options.${longName}" property must be of type object.${formatArgTypeReceived(spec)}`);
            }
            const specType = ownOpt(spec, "type");
            if (specType !== "string" && specType !== "boolean") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                    `The "options.${longName}.type" property must be ('string|boolean').${formatArgTypeReceived(specType)}`);
            }
            const shortValue = ownOpt(spec, "short");
            if (shortValue !== undefined) {
                if (typeof shortValue !== "string") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                        `The "options.${longName}.short" property must be of type string.${formatArgTypeReceived(shortValue)}`);
                }
                if (shortValue.length !== 1) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE",
                        `The property 'options.${longName}.short' must be a single character. Received '${shortValue}'`);
                }
            }
            const multipleValue = ownOpt(spec, "multiple");
            if (multipleValue !== undefined && typeof multipleValue !== "boolean") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                    `The "options.${longName}.multiple" property must be of type boolean.${formatArgTypeReceived(multipleValue)}`);
            }
            const defaultValue = ownOpt(spec, "default");
            if (defaultValue !== undefined) {
                const validateDefaultValue = (value, label) => {
                    if (specType === "string" && typeof value !== "string") {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                            `The "options.${longName}.default${label}" property must be of type string.${formatArgTypeReceived(value)}`);
                    }
                    if (specType === "boolean" && typeof value !== "boolean") {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                            `The "options.${longName}.default${label}" property must be of type boolean.${formatArgTypeReceived(value)}`);
                    }
                };
                if (multipleValue === true) {
                    if (!arrayIsArray(defaultValue)) {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                            `The "options.${longName}.default" property must be an instance of Array.${formatArgTypeReceived(defaultValue)}`);
                    }
                    for (let di = 0; di < defaultValue.length; di++) {
                        validateDefaultValue(defaultValue[di], "[" + di + "]");
                    }
                } else {
                    validateDefaultValue(defaultValue, "");
                }
            }
        }
        for (let oi = 0; oi < optionNames.length; oi++) {
            const longName = optionNames[oi];
            const spec = ownOpt(options, longName);
            const shortValue = ownOpt(spec, "short");
            if (shortValue !== undefined && !bootProtos.mapHasIntrinsic(shortMap, shortValue)) {
                bootProtos.mapSetIntrinsic(shortMap, shortValue, longName);
            }
        }
        for (let oi = 0; oi < optionNames.length; oi++) {
            const longName = optionNames[oi];
            // Single-character long names are usable as short flags without
            // an explicit `short` declaration (NUTIL-12).
            if (longName.length === 1 && !bootProtos.mapHasIntrinsic(shortMap, longName)) {
                bootProtos.mapSetIntrinsic(shortMap, longName, longName);
            }
        }

        const values = objectCreate(null);
        const positionals = [];
        const tokens = [];

        function recordOption(name, rawName, index, value, inlineValue) {
            const spec = hasOwn(options, name) ? ownOpt(options, name) : undefined;
            const multiple = spec !== undefined && ownOpt(spec, "multiple") === true;
            if (multiple) {
                const existing = hasOwn(values, name) ? values[name] : undefined;
                if (!arrayIsArray(existing)) {
                    values[name] = [];
                }
                inspectArrayPush(values[name], value);
            } else {
                values[name] = value;
            }
            if (returnTokens) {
                // Built in one literal expression so a planted
                // `Object.prototype.value`/`inlineValue` setter can never
                // intercept an assignment (R3 Security L4).
                const token = inlineValue !== undefined
                    ? { kind: "option", name, rawName, index, value, inlineValue }
                    : { kind: "option", name, rawName, index };
                inspectArrayPush(tokens, token);
            }
        }

        let afterTerminator = false;
        for (let i = 0; i < args.length; i++) {
            const rawArg = args[i];
            const arg = typeof rawArg === "string" ? rawArg : stringCoerce(rawArg);
            if (afterTerminator) {
                if (!allowPositionals) {
                    throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_UNEXPECTED_POSITIONAL", `Unexpected argument '${arg}'`);
                }
                inspectArrayPush(positionals, rawArg);
                if (returnTokens) inspectArrayPush(tokens, { kind: "positional", value: rawArg, index: i });
                continue;
            }
            if (arg === "--") {
                afterTerminator = true;
                if (returnTokens) inspectArrayPush(tokens, { kind: "option-terminator", index: i });
                continue;
            }
            if (stringStartsWith(arg, "--")) {
                const eqIdx = stringIndexOf(arg, "=");
                const hasEq = eqIdx > 2;
                const rawName = hasEq ? inspectStringSlice(arg, 0, eqIdx) : arg;
                let longName = inspectStringSlice(rawName, 2);
                let negated = false;
                let negatedUnknown = false;
                if (allowNegative && stringStartsWith(longName, "no-") && !hasOwn(options, longName)) {
                    const candidate = inspectStringSlice(longName, 3);
                    const candidateSpec = hasOwn(options, candidate) ? ownOpt(options, candidate) : undefined;
                    if (candidateSpec !== undefined && specTypeIs(candidateSpec, "boolean")) {
                        longName = candidate;
                        negated = true;
                    } else if (!strict) {
                        longName = candidate;
                        negated = true;
                        negatedUnknown = true;
                    }
                }
                const spec = hasOwn(options, longName) ? ownOpt(options, longName) : undefined;
                if (spec === undefined && strict) {
                    throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_UNKNOWN_OPTION", `Unknown option '${rawName}'`);
                }
                if (spec !== undefined && specTypeIs(spec, "string")) {
                    if (hasEq) {
                        recordOption(longName, rawName, i, inspectStringSlice(arg, eqIdx + 1), true);
                    } else {
                        if (i + 1 >= args.length) {
                            throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_INVALID_OPTION_VALUE", `Option '${rawName}' argument missing`);
                        }
                        i += 1;
                        recordOption(longName, rawName, i - 1, typeof args[i] === "string" ? args[i] : stringCoerce(args[i]), false);
                    }
                } else if (spec !== undefined && specTypeIs(spec, "boolean")) {
                    if (hasEq && strict) {
                        throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_INVALID_OPTION_VALUE", `Option '${rawName}' does not take an argument`);
                    }
                    if (hasEq) {
                        recordOption(longName, rawName, i, inspectStringSlice(arg, eqIdx + 1), true);
                    } else if (negated) {
                        recordOption(longName, rawName, i, false, undefined);
                    } else {
                        recordOption(longName, rawName, i, true, undefined);
                    }
                } else {
                    // Unknown option in non-strict mode: keep the inline
                    // value when present, `false` for `--no-*` negations.
                    if (hasEq) {
                        recordOption(longName, rawName, i, inspectStringSlice(arg, eqIdx + 1), true);
                    } else if (negated) {
                        recordOption(longName, rawName, i, false, undefined);
                    } else {
                        recordOption(longName, rawName, i, true, undefined);
                    }
                    void negatedUnknown;
                }
                continue;
            }
            if (inspectStringSlice(arg, 0, 1) === "-" && arg.length > 1) {
                const shorts = inspectStringSlice(arg, 1);
                for (let j = 0; j < shorts.length; j++) {
                    const ch = inspectStringSlice(shorts, j, j + 1);
                    const longName = bootProtos.mapGetIntrinsic(shortMap, ch);
                    const spec = longName !== undefined ? ownOpt(options, longName) : undefined;
                    if (spec === undefined && strict) {
                        throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_UNKNOWN_OPTION", `Unknown option '-${ch}'`);
                    }
                    const name = longName !== undefined ? longName : ch;
                    if (spec !== undefined && specTypeIs(spec, "string")) {
                        if (j + 1 < shorts.length) {
                            recordOption(name, `-${ch}`, i, inspectStringSlice(shorts, j + 1), true);
                            break;
                        }
                        if (i + 1 >= args.length) {
                            throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_INVALID_OPTION_VALUE", `Option '-${ch}' argument missing`);
                        }
                        i += 1;
                        recordOption(name, `-${ch}`, i - 1, typeof args[i] === "string" ? args[i] : stringCoerce(args[i]), false);
                        break;
                    }
                    recordOption(name, `-${ch}`, i, true, undefined);
                }
                continue;
            }
            if (!allowPositionals) {
                throw makeNodeError(makeTypeError, "ERR_PARSE_ARGS_UNEXPECTED_POSITIONAL", `Unexpected argument '${arg}'`);
            }
            inspectArrayPush(positionals, rawArg);
            if (returnTokens) inspectArrayPush(tokens, { kind: "positional", value: rawArg, index: i });
        }

        for (let oi = 0; oi < optionNames.length; oi++) {
            const longName = optionNames[oi];
            const spec = ownOpt(options, longName);
            const defaultValue = ownOpt(spec, "default");
            if (defaultValue !== undefined && !hasOwn(values, longName)) {
                if (arrayIsArray(defaultValue)) {
                    const copy = [];
                    for (let di = 0; di < defaultValue.length; di++) inspectArrayPush(copy, defaultValue[di]);
                    values[longName] = copy;
                } else {
                    values[longName] = defaultValue;
                }
            }
        }

        // One-expression construction: a planted
        // `Object.prototype.tokens` setter is never invoked (R3 L4).
        const out = returnTokens ? { values, positionals, tokens } : { values, positionals };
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
        framed: [51, 54],
        overlined: [53, 55],
        faint: [2, 22],
        crossedout: [9, 29],
        strikeThrough: [9, 29],
        crossedOut: [9, 29],
        conceal: [8, 28],
        swapColors: [7, 27],
        swapcolors: [7, 27],
        doubleUnderline: [21, 24],
    };

    const STYLE_FORMAT_NAMES = [
        "reset", "bold", "dim", "italic", "underline", "blink", "inverse", "hidden",
        "strikethrough", "doubleunderline", "black", "red", "green", "yellow", "blue",
        "magenta", "cyan", "white", "bgBlack", "bgRed", "bgGreen", "bgYellow", "bgBlue",
        "bgMagenta", "bgCyan", "bgWhite", "framed", "overlined", "gray", "redBright",
        "greenBright", "yellowBright", "blueBright", "magentaBright", "cyanBright",
        "whiteBright", "bgGray", "bgRedBright", "bgGreenBright", "bgYellowBright",
        "bgBlueBright", "bgMagentaBright", "bgCyanBright", "bgWhiteBright", "grey",
        "blackBright", "bgGrey", "bgBlackBright", "faint", "crossedout", "strikeThrough",
        "crossedOut", "conceal", "swapColors", "swapcolors", "doubleUnderline", "none",
    ];

    function styleTextReceivedText(value) {
        if (typeof value === "string") return "'" + value + "'";
        if (value === null || value === undefined || typeof value === "number" || typeof value === "boolean" || typeof value === "bigint") {
            return stringCoerce(value);
        }
        return typeof value;
    }

    const STYLE_FORMAT_ERROR_LIST = "'reset', 'bold', 'dim', 'italic', 'underline', 'blink', 'inverse', 'hidden', 'strikethrough', 'doubleunderline', 'black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white', 'bgBlack', 'bgRed', 'bgGreen', 'bgYellow', 'bgBlue', 'bgMagenta', 'bgCyan', 'bgWhite', 'framed', 'overlined', 'gray', 'redBright', 'greenBright', 'yellowBright', 'blueBright', 'magentaBright', 'cyanBright', 'whiteBright', 'bgGray', 'bgRedBright', 'bgGreenBright', 'bgYellowBright', 'bgBlueBright', 'bgMagentaBright', 'bgCyanBright', 'bgWhiteBright', 'grey', 'blackBright', 'bgGrey', 'bgBlackBright', 'faint', 'crossedout', 'strikeThrough', 'crossedOut', 'conceal', 'swapColors', 'swapcolors', 'doubleUnderline'";

    function styleTextFormatError(value) {
        return makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE",
            "The argument 'format' must be one of: " + STYLE_FORMAT_ERROR_LIST
            + ". Received " + styleTextReceivedText(value));
    }

    function streamHasDataMethod(stream, name) {
        const desc = findDataDescriptor(stream, name);
        return desc !== undefined && hasOwn(desc, "value") && typeof desc.value === "function";
    }

    function validateStyleTextStream(stream) {
        let valid = false;
        if (stream !== null && (typeof stream === "object" || typeof stream === "function")
            && !isProxyInspectValue(stream)) {
            // Web streams carry `getWriter` on their prototype.
            valid = streamHasDataMethod(stream, "getWriter");
            if (!valid) {
                valid = streamHasDataMethod(stream, "write")
                    && (streamHasDataMethod(stream, "on") || streamHasDataMethod(stream, "once")
                        || streamHasDataMethod(stream, "pipe") || streamHasDataMethod(stream, "addListener"));
            }
        }
        if (!valid) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "stream" argument must be an instance of ReadableStream, WritableStream, or Stream.${formatArgTypeReceived(stream)}`);
        }
    }

    function readStreamIsTTY(stream) {
        if (stream === null || (typeof stream !== "object" && typeof stream !== "function")) return false;
        if (isProxyInspectValue(stream)) return false;
        const desc = findDataDescriptor(stream, "isTTY");
        if (desc === undefined) return false;
        if (hasOwn(desc, "value")) return desc.value === true;
        if (typeof desc.get === "function") {
            try {
                return reflectApplyIntrinsic(desc.get, stream, []) === true;
            } catch {
                return false;
            }
        }
        return false;
    }

    function styleTextFn(format, text, options) {
        if (typeof text !== "string") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "text" argument must be of type string.${formatArgTypeReceived(text)}`);
        }
        let validateStream = true;
        let stream;
        if (options !== undefined) {
            if (options === null || typeof options !== "object" || arrayIsArray(options)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                    `The "options" argument must be of type object.${formatArgTypeReceived(options)}`);
            }
            const validateValue = ownOpt(options, "validateStream");
            if (validateValue !== undefined) {
                if (typeof validateValue !== "boolean") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                        `The "options.validateStream" property must be of type boolean.${formatArgTypeReceived(validateValue)}`);
                }
                validateStream = validateValue;
            }
            stream = ownOpt(options, "stream");
        }
        const formats = [];
        if (typeof format === "string") {
            inspectArrayPush(formats, format);
        } else if (arrayIsArray(format)) {
            if (format.length > 64) throw styleTextFormatError(format);
            for (let i = 0; i < format.length; i++) inspectArrayPush(formats, format[i]);
        } else {
            throw styleTextFormatError(format);
        }
        let sawNone = false;
        for (let i = 0; i < formats.length; i++) {
            const name = formats[i];
            if (name === "none") {
                sawNone = true;
                continue;
            }
            if (typeof name !== "string" || !hasOwn(STYLE_CODES, name)) {
                throw styleTextFormatError(name);
            }
        }
        if (sawNone || formats.length === 0) return text;
        const effectiveStream = stream !== undefined ? stream
            : (typeof processMod !== "undefined" && processMod !== null ? processMod.stdout : undefined);
        if (validateStream) {
            if (stream !== undefined) validateStyleTextStream(stream);
            if (!readStreamIsTTY(effectiveStream)) return text;
        }
        // Prefix/suffix built once and joined once: O(K) instead of
        // re-wrapping (and re-copying) the growing string per format.
        const prefixParts = [];
        const suffixParts = [];
        for (let i = 0; i < formats.length; i++) {
            const name = formats[i];
            if (name === "none") continue;
            const pair = STYLE_CODES[name];
            inspectArrayPush(prefixParts, "\x1b[" + pair[0] + "m");
        }
        for (let i = formats.length - 1; i >= 0; i--) {
            const name = formats[i];
            if (name === "none") continue;
            const pair = STYLE_CODES[name];
            inspectArrayPush(suffixParts, "\x1b[" + pair[1] + "m");
        }
        return inspectArrayJoin(prefixParts, "") + text + inspectArrayJoin(suffixParts, "");
    }

    function stripVTControlCharactersFn(str) {
        assertString(str, "str");
        // Single-pass linear scanner for 7-bit ESC and 8-bit C1 controls:
        // CSI, OSC/DCS/SOS/PM/APC strings, 2-byte ESC sequences, and lone C1.
        // Kept slices are joined once so an unterminated control suffix is O(N).
        const len = str.length;
        const parts = [];
        let i = 0;
        let start = 0;
        const flush = (end) => {
            if (end > start) inspectArrayPush(parts, stringSlice(str, start, end));
        };
        const consumeString = (from) => {
            let j = from;
            while (j < len) {
                const c = bootStringCharCodeAt(str, j);
                if (c === 0x07 || c === 0x9c) return j + 1;
                if (
                    c === 0x1b &&
                    j + 1 < len &&
                    bootStringCharCodeAt(str, j + 1) === 0x5c
                ) {
                    return j + 2;
                }
                j++;
            }
            return len;
        };
        const consumeCsi = (from) => {
            let j = from;
            while (j < len) {
                const c = bootStringCharCodeAt(str, j);
                if (c >= 0x30 && c <= 0x3f) {
                    j++;
                    continue;
                }
                break;
            }
            while (j < len) {
                const c = bootStringCharCodeAt(str, j);
                if (c >= 0x20 && c <= 0x2f) {
                    j++;
                    continue;
                }
                break;
            }
            if (j < len) {
                const c = bootStringCharCodeAt(str, j);
                if (c >= 0x40 && c <= 0x7e) return j + 1;
            }
            return j;
        };
        while (i < len) {
            const ch = bootStringCharCodeAt(str, i);
            if (ch === 0x1b) {
                flush(i);
                if (i + 1 < len) {
                    const next = bootStringCharCodeAt(str, i + 1);
                    if (next === 0x5b) {
                        i = consumeCsi(i + 2);
                        start = i;
                        continue;
                    }
                    if (
                        next === 0x5d ||
                        next === 0x50 ||
                        next === 0x58 ||
                        next === 0x5e ||
                        next === 0x5f
                    ) {
                        i = consumeString(i + 2);
                        start = i;
                        continue;
                    }
                    if (next >= 0x20 && next <= 0x2f) {
                        // nF escape sequence: ESC + intermediate bytes
                        // (0x20..0x2f)+ + one final byte (0x30..0x7e),
                        // e.g. `\x1b(B` (designate charset).
                        let j = i + 1;
                        while (j < len) {
                            const c = bootStringCharCodeAt(str, j);
                            if (c >= 0x20 && c <= 0x2f) {
                                j += 1;
                                continue;
                            }
                            break;
                        }
                        if (j < len) {
                            const c = bootStringCharCodeAt(str, j);
                            if (c >= 0x30 && c <= 0x7e) j += 1;
                        }
                        i = j;
                        start = i;
                        continue;
                    }
                    if (next >= 0x30 && next <= 0x7e) {
                        i += 2;
                        start = i;
                        continue;
                    }
                }
                i += 1;
                start = i;
                continue;
            }
            if (ch >= 0x80 && ch <= 0x9f) {
                flush(i);
                if (ch === 0x9b) {
                    i = consumeCsi(i + 1);
                } else if (
                    ch === 0x90 ||
                    ch === 0x98 ||
                    ch === 0x9d ||
                    ch === 0x9e ||
                    ch === 0x9f
                ) {
                    i = consumeString(i + 1);
                } else {
                    i += 1;
                }
                start = i;
                continue;
            }
            i += 1;
        }
        flush(len);
        if (parts.length === 0) return "";
        if (parts.length === 1) return parts[0];
        return inspectArrayJoin(parts, "");
    }

    const { TextEncoder, TextDecoder } = web.encoding;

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
        const segments = bootProtos.stringSplitIntrinsic(pattern, "*");
        if (segments.length === 1) return pattern === text;
        const prefix = segments[0];
        const suffix = segments[segments.length - 1];
        if (text.length < prefix.length + suffix.length) return false;
        if (prefix.length > 0 && !stringStartsWith(text, prefix)) return false;
        if (suffix.length > 0 && !stringEndsWith(text, suffix)) return false;
        let pos = prefix.length;
        const endLimit = text.length - suffix.length;
        for (let i = 1; i < segments.length - 1; i++) {
            const seg = segments[i];
            if (seg.length === 0) continue;
            const idx = stringIndexOf(text, seg, pos);
            if (idx < 0 || idx + seg.length > endLimit) return false;
            pos = idx + seg.length;
        }
        return pos <= endLimit;
    }

    function debugSectionEnabled(section) {
        const raw = processMod.env && processMod.env.NODE_DEBUG;
        if (typeof raw !== "string" || raw.length === 0) return false;
        const source = raw.length > MAX_NODE_DEBUG_CHARS ? stringSlice(raw, 0, MAX_NODE_DEBUG_CHARS) : raw;
        const parts = [];
        let start = 0;
        for (let i = 0; i <= source.length && parts.length < MAX_NODE_DEBUG_PARTS; i++) {
            const atEnd = i === source.length;
            if (atEnd || isDebugSeparator(bootStringCharCodeAt(source, i))) {
                const partLen = i - start;
                if (partLen > 0 && partLen <= MAX_NODE_DEBUG_PART_CHARS) {
                    inspectArrayPush(parts, stringToUpperCase(stringSlice(source, start, i)));
                }
                start = i + 1;
            }
        }
        if (parts.length === 0) return false;
        const target = stringToUpperCase(stringCoerce(section));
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
            const line = `${stringToUpperCase(section)} ${processMod.pid}: ${msg}\n`;
            processMod.stderr.write(line);
        }
        objectDefineProperty(debug, "enabled", nullProtoDescriptor({
            enumerable: true,
            configurable: true,
            get() {
                init();
                return enabled;
            },
        }));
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
                // Close the check-then-listen race (NUTIL-23): the signal
                // may have aborted between the caller's check and listener
                // registration, in which case the event will never fire.
                let nowAborted = false;
                try {
                    nowAborted = signal.aborted === true;
                } catch {
                    nowAborted = false;
                }
                if (nowAborted) onAbort();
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

    // Genuine AbortSignal brand check (NUTIL-23). The runtime's abort
    // registry is a private WeakMap keyed by real signal instances:
    // subscribing to it succeeds only for branded signals, which rejects
    // duck-typed lookalikes (and proxies) without reading their
    // properties or invoking their methods. Falls back to the
    // boot-captured constructor only when the registry is unavailable.
    function isRealAbortSignal(signal) {
        if (signal === null || typeof signal !== "object") return false;
        if (isProxyInspectValue(signal)) return false;
        try {
            const wf = typeof webFetchExports !== "undefined" ? webFetchExports : null;
            if (wf !== null && wf !== undefined && typeof wf.subscribeAbortAlgorithm === "function") {
                const unsubscribe = wf.subscribeAbortAlgorithm(signal, () => {});
                if (unsubscribe === null || unsubscribe === undefined) return false;
                try {
                    unsubscribe();
                } catch {
                    // Detach failure must not flip the brand verdict.
                }
                return true;
            }
        } catch {
            return false;
        }
        try {
            return bootAbortSignalCtor !== null && signal instanceof bootAbortSignalCtor;
        } catch {
            return false;
        }
    }

    function readSignalAbortedState(signal) {
        try {
            return signal.aborted === true;
        } catch {
            return false;
        }
    }

    function readSignalReason(signal) {
        try {
            const reason = signal.reason;
            return reason === undefined ? undefined : reason;
        } catch {
            return undefined;
        }
    }

    function makeUtilAbortError(signal) {
        // Node v26 `debounce`/`throttle` always reject with a fresh
        // ABORT_ERR AbortError, ignoring `signal.reason` (verified
        // locally, including custom abort reasons).
        void signal;
        const err = new makeError("The operation was aborted");
        defineDataProp(err, "name", "AbortError");
        defineDataProp(err, "code", "ABORT_ERR");
        return err;
    }

    function abortedFn(signal, resource) {
        if (!isRealAbortSignal(signal)) {
            return bootPromiseReject(
                makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "signal is not of type AbortSignal.",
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
        if (readSignalAbortedState(signal)) {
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
        // Remove CRs in one joined pass (NUTIL-07): repeated `+=` on a
        // growing string is quadratic on CRLF-heavy input in Lite.
        let text;
        if (stringIndexOf(content, "\r") === -1) {
            text = content;
        } else {
            const parts = [];
            let segment = 0;
            for (let k = 0; k < content.length; k += 1) {
                if (bootStringCharCodeAt(content, k) === 13) {
                    if (k > segment) inspectArrayPush(parts, stringSlice(content, segment, k));
                    segment = k + 1;
                }
            }
            if (segment < content.length) inspectArrayPush(parts, stringSlice(content, segment));
            text = parts.length === 0 ? "" : (parts.length === 1 ? parts[0] : inspectArrayJoin(parts, ""));
        }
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
                        const convParts = [];
                        let from = 0;
                        let at = stringIndexOf(raw, "\\n", from);
                        while (at !== -1) {
                            inspectArrayPush(convParts, stringSlice(raw, from, at));
                            inspectArrayPush(convParts, "\n");
                            from = at + 2;
                            at = stringIndexOf(raw, "\\n", from);
                        }
                        inspectArrayPush(convParts, stringSlice(raw, from));
                        raw = convParts.length === 1 ? convParts[0] : inspectArrayJoin(convParts, "");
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

    // ---------------------------------------------------------------------
    // Remaining `node:util` surface (NUTIL-10): system-error helpers,
    // MIME types, scheduling helpers (`debounce`/`throttle`/`diff`),
    // call-site capture, transferable abort helpers, and miscellany.
    // Every helper is descriptor/coercion-guarded and bounded.
    // ---------------------------------------------------------------------
    const inspectCodePointAt = fnCallBind(String.prototype.codePointAt);
    const diffDataViewSetUint32 = fnCallBind(DataView.prototype.setUint32);
    const diffDataViewGetUint32 = fnCallBind(DataView.prototype.getUint32);

    function utilSetTimeout(callback, delay) {
        const mod = typeof timersMod !== "undefined" ? timersMod : null;
        if (mod !== null && mod !== undefined && typeof mod.setTimeout === "function") {
            return mod.setTimeout(callback, delay);
        }
        if (typeof setTimeout === "function") return setTimeout(callback, delay);
        throw makeNodeError(makeError, "ERR_UNSUPPORTED", "timers are not available");
    }

    function utilClearTimeout(handle) {
        const mod = typeof timersMod !== "undefined" ? timersMod : null;
        if (mod !== null && mod !== undefined && typeof mod.clearTimeout === "function") {
            mod.clearTimeout(handle);
            return;
        }
        if (typeof clearTimeout === "function") clearTimeout(handle);
    }

    // [errno, name, message] rows (Linux/libuv numbering, as in Node).
    const SYSTEM_ERROR_ROWS = [[-4095,"EOF","end of file"],[-4094,"UNKNOWN","unknown error"],[-4080,"ECHARSET","invalid Unicode character"],[-4028,"EFTYPE","inappropriate file type or format"],[-3014,"EAI_PROTOCOL","resolved protocol is unknown"],[-3013,"EAI_BADHINTS","invalid value for hints"],[-3011,"EAI_SOCKTYPE","socket type not supported"],[-3010,"EAI_SERVICE","service not available for socket type"],[-3009,"EAI_OVERFLOW","argument buffer overflow"],[-3008,"EAI_NONAME","unknown node or service"],[-3007,"EAI_NODATA","no address"],[-3006,"EAI_MEMORY","out of memory"],[-3005,"EAI_FAMILY","ai_family not supported"],[-3004,"EAI_FAIL","permanent failure"],[-3003,"EAI_CANCELED","request canceled"],[-3002,"EAI_BADFLAGS","bad ai_flags value"],[-3001,"EAI_AGAIN","temporary failure"],[-3000,"EAI_ADDRFAMILY","address family not supported"],[-125,"ECANCELED","operation canceled"],[-121,"EREMOTEIO","remote I/O error"],[-114,"EALREADY","connection already in progress"],[-113,"EHOSTUNREACH","host is unreachable"],[-112,"EHOSTDOWN","host is down"],[-111,"ECONNREFUSED","connection refused"],[-110,"ETIMEDOUT","connection timed out"],[-108,"ESHUTDOWN","cannot send after transport endpoint shutdown"],[-107,"ENOTCONN","socket is not connected"],[-106,"EISCONN","socket is already connected"],[-105,"ENOBUFS","no buffer space available"],[-104,"ECONNRESET","connection reset by peer"],[-103,"ECONNABORTED","software caused connection abort"],[-101,"ENETUNREACH","network is unreachable"],[-100,"ENETDOWN","network is down"],[-99,"EADDRNOTAVAIL","address not available"],[-98,"EADDRINUSE","address already in use"],[-97,"EAFNOSUPPORT","address family not supported"],[-95,"ENOTSUP","operation not supported on socket"],[-94,"ESOCKTNOSUPPORT","socket type not supported"],[-93,"EPROTONOSUPPORT","protocol not supported"],[-92,"ENOPROTOOPT","protocol not available"],[-91,"EPROTOTYPE","protocol wrong type for socket"],[-90,"EMSGSIZE","message too long"],[-89,"EDESTADDRREQ","destination address required"],[-88,"ENOTSOCK","socket operation on non-socket"],[-84,"EILSEQ","illegal byte sequence"],[-75,"EOVERFLOW","value too large for defined data type"],[-71,"EPROTO","protocol error"],[-64,"ENONET","machine is not on the network"],[-61,"ENODATA","no data available"],[-49,"EUNATCH","protocol driver not attached"],[-40,"ELOOP","too many symbolic links encountered"],[-39,"ENOTEMPTY","directory not empty"],[-38,"ENOSYS","function not implemented"],[-36,"ENAMETOOLONG","name too long"],[-34,"ERANGE","result too large"],[-32,"EPIPE","broken pipe"],[-31,"EMLINK","too many links"],[-30,"EROFS","read-only file system"],[-29,"ESPIPE","invalid seek"],[-28,"ENOSPC","no space left on device"],[-27,"EFBIG","file too large"],[-26,"ETXTBSY","text file is busy"],[-25,"ENOTTY","inappropriate ioctl for device"],[-24,"EMFILE","too many open files"],[-23,"ENFILE","file table overflow"],[-22,"EINVAL","invalid argument"],[-21,"EISDIR","illegal operation on a directory"],[-20,"ENOTDIR","not a directory"],[-19,"ENODEV","no such device"],[-18,"EXDEV","cross-device link not permitted"],[-17,"EEXIST","file already exists"],[-16,"EBUSY","resource busy or locked"],[-14,"EFAULT","bad address in system call argument"],[-13,"EACCES","permission denied"],[-12,"ENOMEM","not enough memory"],[-11,"EAGAIN","resource temporarily unavailable"],[-9,"EBADF","bad file descriptor"],[-8,"ENOEXEC","exec format error"],[-7,"E2BIG","argument list too long"],[-6,"ENXIO","no such device or address"],[-5,"EIO","i/o error"],[-4,"EINTR","interrupted system call"],[-3,"ESRCH","no such process"],[-2,"ENOENT","no such file or directory"],[-1,"EPERM","operation not permitted"]];
    let systemErrorByErrno = null;

    function loadSystemErrorMap() {
        if (systemErrorByErrno !== null) return systemErrorByErrno;
        const map = new makeMap();
        for (let i = 0; i < SYSTEM_ERROR_ROWS.length; i++) {
            const row = SYSTEM_ERROR_ROWS[i];
            bootProtos.mapSetIntrinsic(map, row[0], [row[1], row[2]]);
        }
        systemErrorByErrno = map;
        return map;
    }

    function validateSystemErrno(err) {
        if (typeof err !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "err" argument must be of type number.${formatArgTypeReceived(err)}`);
        }
        if (!numberIsInteger(err) || err >= 0) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE",
                `The value of "err" is out of range. It must be a negative integer. Received ${stringCoerce(err)}`);
        }
    }

    function systemErrorNameFor(err) {
        const entry = bootProtos.mapGetIntrinsic(loadSystemErrorMap(), err);
        return entry !== undefined ? entry[0] : "Unknown system error " + err;
    }

    function getSystemErrorMap() {
        const out = new makeMap();
        for (let i = 0; i < SYSTEM_ERROR_ROWS.length; i++) {
            const row = SYSTEM_ERROR_ROWS[i];
            bootProtos.mapSetIntrinsic(out, row[0], [row[1], row[2]]);
        }
        return out;
    }

    function getSystemErrorName(err) {
        validateSystemErrno(err);
        return systemErrorNameFor(err);
    }

    function getSystemErrorMessage(err) {
        validateSystemErrno(err);
        const entry = bootProtos.mapGetIntrinsic(loadSystemErrorMap(), err);
        return entry !== undefined ? entry[1] : "Unknown system error " + err;
    }

    function errnoExceptionFn(err, syscall, path, dest) {
        validateSystemErrno(err);
        const name = systemErrorNameFor(err);
        let message = stringCoerce(syscall) + " " + name;
        if (path !== undefined) message += " " + stringCoerce(path);
        const error = dest !== null && dest !== undefined && typeof dest === "object" ? dest : new makeError(message);
        try {
            defineDataProp(error, "message", message);
        } catch {
            // A frozen dest keeps its own message.
        }
        defineDataProp(error, "code", name);
        defineDataProp(error, "errno", err);
        defineDataProp(error, "syscall", syscall);
        return error;
    }

    function exceptionWithHostPortFn(err, syscall, address, port) {
        validateSystemErrno(err);
        const name = systemErrorNameFor(err);
        let message = "";
        if (syscall !== undefined && syscall !== null) message += stringCoerce(syscall) + " ";
        message += name;
        if (address !== undefined && address !== null) {
            message += " " + stringCoerce(address);
            if (port !== undefined && port !== null) message += ":" + stringCoerce(port);
        }
        const error = new makeError(message);
        defineDataProp(error, "code", name);
        defineDataProp(error, "errno", err);
        defineDataProp(error, "syscall", syscall);
        defineDataProp(error, "address", address);
        defineDataProp(error, "port", port);
        return error;
    }

    const SIGNAL_EXIT_CODES = objectCreate(null);
    {
        const signalNumbers = {
            __proto__: null,
            SIGHUP: 1, SIGINT: 2, SIGQUIT: 3, SIGILL: 4, SIGTRAP: 5, SIGABRT: 6, SIGIOT: 6,
            SIGBUS: 7, SIGFPE: 8, SIGKILL: 9, SIGUSR1: 10, SIGSEGV: 11, SIGUSR2: 12,
            SIGPIPE: 13, SIGALRM: 14, SIGTERM: 15, SIGSTKFLT: 16, SIGCHLD: 17, SIGCONT: 18,
            SIGSTOP: 19, SIGTSTP: 20, SIGTTIN: 21, SIGTTOU: 22, SIGURG: 23, SIGXCPU: 24,
            SIGXFSZ: 25, SIGVTALRM: 26, SIGPROF: 27, SIGWINCH: 28, SIGIO: 29, SIGPOLL: 29,
            SIGPWR: 30, SIGSYS: 31,
        };
        const names = objectKeys(signalNumbers);
        for (let i = 0; i < names.length; i++) SIGNAL_EXIT_CODES[names[i]] = 128 + signalNumbers[names[i]];
    }
    const SIGNAL_EXIT_NAMES = "'SIGHUP', 'SIGINT', 'SIGQUIT', 'SIGILL', 'SIGTRAP', 'SIGABRT', 'SIGIOT', 'SIGBUS', 'SIGFPE', 'SIGKILL', 'SIGUSR1', 'SIGSEGV', 'SIGUSR2', 'SIGPIPE', 'SIGALRM', 'SIGTERM', 'SIGCHLD', 'SIGSTKFLT', 'SIGCONT', 'SIGSTOP', 'SIGTSTP', 'SIGTTIN', 'SIGTTOU', 'SIGURG', 'SIGXCPU', 'SIGXFSZ', 'SIGVTALRM', 'SIGPROF', 'SIGWINCH', 'SIGIO', 'SIGPOLL', 'SIGPWR', 'SIGSYS'";

    function convertProcessSignalToExitCodeFn(signalCode) {
        if (typeof signalCode === "string" && hasOwn(SIGNAL_EXIT_CODES, signalCode)) {
            return SIGNAL_EXIT_CODES[signalCode];
        }
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE",
            `The argument 'signalCode' must be one of: ${SIGNAL_EXIT_NAMES}. Received ${styleTextReceivedText(signalCode)}`);
    }

    function toUSVStringFn(input) {
        const str = stringCoerce(input);
        let out = "";
        for (let i = 0; i < str.length; i++) {
            const code = inspectCharCodeAt(str, i);
            if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < str.length ? inspectCharCodeAt(str, i + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    out += inspectStringSlice(str, i, i + 2);
                    i += 1;
                } else {
                    out += "\ufffd";
                }
            } else if (code >= 0xdc00 && code <= 0xdfff) {
                out += "\ufffd";
            } else {
                out += inspectStringSlice(str, i, i + 1);
            }
        }
        return out;
    }

    let isArrayDeprecationWarned = false;
    function isArrayFn(value) {
        if (!isArrayDeprecationWarned) {
            isArrayDeprecationWarned = true;
            try {
                if (typeof processMod !== "undefined" && processMod !== null && typeof processMod.emitWarning === "function") {
                    processMod.emitWarning("The `util.isArray` API is deprecated. Please use `Array.isArray()` instead.", {
                        type: "DeprecationWarning",
                        code: "DEP0044",
                    });
                }
            } catch {
                // Deprecation delivery must not break the predicate.
            }
        }
        return arrayIsArray(value);
    }

    let extendDeprecationWarned = false;
    function extendFn(target, source) {
        if (!extendDeprecationWarned) {
            extendDeprecationWarned = true;
            try {
                if (typeof processMod !== "undefined" && processMod !== null && typeof processMod.emitWarning === "function") {
                    processMod.emitWarning("The `util._extend` API is deprecated. Please use Object.assign() instead.", {
                        type: "DeprecationWarning",
                        code: "DEP0060",
                    });
                }
            } catch {
                // Deprecation delivery must not break the copy.
            }
        }
        if (source === null || source === undefined) return target;
        const keys = objectKeys(source);
        for (let i = 0; i < keys.length; i++) {
            target[keys[i]] = source[keys[i]];
        }
        const syms = utilObjectGetOwnPropertySymbols(source);
        for (let i = 0; i < syms.length; i++) {
            const desc = getOwnPropertyDescriptor(source, syms[i]);
            if (desc !== undefined && desc.enumerable) target[syms[i]] = source[syms[i]];
        }
        return target;
    }

    function isPartialDeepStrictEqualFn(val1, val2) {
        const budget = { n: 0 };
        const eq = (a, b, path) => {
            budget.n += 1;
            if (budget.n > 1000000) throw new makeRangeError("Maximum deep equality depth exceeded");
            if (utilObjectIs(a, b)) return true;
            if (a === null || b === null || typeof a !== "object" || typeof b !== "object") return false;
            if (isProxyInspectValue(a) || isProxyInspectValue(b)) return false;
            if (isIdentityOnlyPair(a, b)) return false;
            if (getPrototypeOf(a) !== getPrototypeOf(b)) return false;
            if (utilTypesMod.isDate(a) || utilTypesMod.isDate(b)) {
                return utilTypesMod.isDate(a) && utilTypesMod.isDate(b)
                    && utilObjectIs(dateGetTime(a), dateGetTime(b));
            }
            if (utilTypesMod.isRegExp(a) || utilTypesMod.isRegExp(b)) {
                if (!utilTypesMod.isRegExp(a) || !utilTypesMod.isRegExp(b)) return false;
                if (regExpSource(a) !== regExpSource(b) || readRegExpInternalFlags(a) !== readRegExpInternalFlags(b)) return false;
                const d1 = safeOwnDescriptor(a, "lastIndex");
                const d2 = safeOwnDescriptor(b, "lastIndex");
                const l1 = d1 !== undefined && hasOwn(d1, "value") ? d1.value : undefined;
                const l2 = d2 !== undefined && hasOwn(d2, "value") ? d2.value : undefined;
                return utilObjectIs(l1, l2);
            }
            const bothErrors = utilTypesMod.isNativeError(a) && utilTypesMod.isNativeError(b);
            if (utilTypesMod.isNativeError(a) || utilTypesMod.isNativeError(b)) {
                if (!bothErrors) return false;
                if (readErrorStringField(a, "name") !== readErrorStringField(b, "name")) return false;
                if (readErrorStringField(a, "message") !== readErrorStringField(b, "message")) return false;
            }
            if (utilTypesMod.isBoxedPrimitive(a) || utilTypesMod.isBoxedPrimitive(b)) {
                if (!boxedEqual(a, b)) return false;
            }
            if (isRealArrayBuffer(a) || isRealArrayBuffer(b)) {
                if (!isRealArrayBuffer(a) || !isRealArrayBuffer(b)) return false;
                if (utilTypesMod.isSharedArrayBuffer(a) !== utilTypesMod.isSharedArrayBuffer(b)) return false;
                const lenA = utilTypesMod.isSharedArrayBuffer(a) ? sabByteLengthOf(a) : abByteLengthOf(a);
                const lenB = utilTypesMod.isSharedArrayBuffer(b) ? sabByteLengthOf(b) : abByteLengthOf(b);
                if (lenA !== lenB) return false;
                const bytesA = new makeUint8Array(a);
                const bytesB = new makeUint8Array(b);
                for (let i = 0; i < bytesA.length; i++) {
                    if (bytesA[i] !== bytesB[i]) return false;
                }
            }
            const viewA = readViewSlice(a);
            const viewB = readViewSlice(b);
            if (viewA !== null || viewB !== null) {
                if (viewA === null || viewB === null) return false;
                if (taTagOf(a) !== taTagOf(b)) return false;
                if (viewA.length !== viewB.length) return false;
                for (let i = 0; i < viewA.length; i++) {
                    if (viewA[i] !== viewB[i]) return false;
                }
            }
            const aIsArray = arrayIsArray(a);
            const bIsArray = arrayIsArray(b);
            if (aIsArray !== bIsArray) return false;
            const aIsMap = utilTypesMod.isMap(a);
            const bIsMap = utilTypesMod.isMap(b);
            if (aIsMap !== bIsMap) return false;
            const aIsSet = utilTypesMod.isSet(a);
            const bIsSet = utilTypesMod.isSet(b);
            if (aIsSet !== bIsSet) return false;
            for (let i = 0; i < path.length; i++) {
                if (path[i][0] === a && path[i][1] === b) return true;
            }
            inspectArrayPush(path, [a, b]);
            try {
                if (aIsArray) {
                    if (b.length > a.length) return false;
                    const bIndices = ownArrayIndices(b, b.length);
                    budget.n += bIndices.length;
                    if (budget.n > 1000000) throw new makeRangeError("Maximum deep equality depth exceeded");
                    for (let i = 0; i < bIndices.length; i++) {
                        const idx = bIndices[i];
                        if (!hasOwn(a, idx)) return false;
                        if (!eq(a[idx], b[idx], path)) return false;
                    }
                }
                if (aIsMap) {
                    if (mapSize(b) > mapSize(a)) return false;
                    const entriesA = [];
                    const iterA = bootProtos.mapEntriesIntrinsic(a);
                    for (;;) {
                        const step = bootProtos.mapIterProtoNext(iterA);
                        if (step.done) break;
                        inspectArrayPush(entriesA, step.value);
                    }
                    const matchedA = new makeUint8Array(entriesA.length);
                    // O(1) direct-key index (R3 Security L3), mirroring
                    // `innerDeepEqualImpl`: primitive/reference keys resolve
                    // through the Map instead of an unbudgeted O(N^2) scan.
                    const indexByKey = new makeMap();
                    for (let j = 0; j < entriesA.length; j++) {
                        if (!bootProtos.mapHasIntrinsic(indexByKey, entriesA[j][0])) {
                            bootProtos.mapSetIntrinsic(indexByKey, entriesA[j][0], j);
                        }
                    }
                    const iterB = bootProtos.mapEntriesIntrinsic(b);
                    for (;;) {
                        const stepB = bootProtos.mapIterProtoNext(iterB);
                        if (stepB.done) break;
                        let found = false;
                        let directIdx = -1;
                        const keyB = stepB.value[0];
                        // Skip `0`/`-0` on the SameValueZero Map fast path
                        // (R4, matching `innerDeepEqualImpl`): the scan below
                        // compares keys with `Object.is`, so `0` and `-0`
                        // stay distinct under partial deep strict equality.
                        if (keyB !== 0 && bootProtos.mapHasIntrinsic(indexByKey, keyB)) {
                            directIdx = bootProtos.mapGetIntrinsic(indexByKey, keyB);
                        }
                        if (directIdx !== -1 && !matchedA[directIdx] && eq(entriesA[directIdx][1], stepB.value[1], path)) {
                            matchedA[directIdx] = 1;
                            found = true;
                        }
                        if (!found) {
                            for (let j = 0; j < entriesA.length && !found; j++) {
                                if (matchedA[j]) continue;
                                budget.n += 1;
                                if (budget.n > 1000000) throw new makeRangeError("Maximum deep equality depth exceeded");
                                if (eq(entriesA[j][0], stepB.value[0], path) && eq(entriesA[j][1], stepB.value[1], path)) {
                                    matchedA[j] = 1;
                                    found = true;
                                }
                            }
                        }
                        if (!found) return false;
                    }
                }
                if (aIsSet) {
                    if (setSize(b) > setSize(a)) return false;
                    const valuesA = [];
                    const iterA = bootProtos.setValuesIntrinsic(a);
                    for (;;) {
                        const step = bootProtos.setIterProtoNext(iterA);
                        if (step.done) break;
                        inspectArrayPush(valuesA, step.value);
                    }
                    const matchedA = new makeUint8Array(valuesA.length);
                    const iterB = bootProtos.setValuesIntrinsic(b);
                    for (;;) {
                        const stepB = bootProtos.setIterProtoNext(iterB);
                        if (stepB.done) break;
                        let found = false;
                        for (let j = 0; j < valuesA.length && !found; j++) {
                            if (matchedA[j]) continue;
                            if (eq(valuesA[j], stepB.value, path)) {
                                matchedA[j] = 1;
                                found = true;
                            }
                        }
                        if (!found) return false;
                    }
                }
                const keysB = getEnumerableKeys(b, true);
                for (let i = 0; i < keysB.length; i++) {
                    const k = keysB[i];
                    if (aIsArray && typeof k === "string") {
                        const idxNum = numberCoerce(k);
                        if (numberIsInteger(idxNum) && idxNum >= 0 && idxNum < b.length && stringCoerce(idxNum) === k) continue;
                    }
                    if (!hasOwn(a, k)) return false;
                    const descA = findDataDescriptor(a, k);
                    let valueA;
                    if (descA !== undefined && hasOwn(descA, "value")) valueA = descA.value;
                    else if (descA !== undefined && typeof descA.get === "function") {
                        try {
                            valueA = reflectApplyIntrinsic(descA.get, a, []);
                        } catch {
                            return false;
                        }
                    } else {
                        return false;
                    }
                    const descB = findDataDescriptor(b, k);
                    let valueB;
                    if (descB !== undefined && hasOwn(descB, "value")) valueB = descB.value;
                    else if (descB !== undefined && typeof descB.get === "function") {
                        try {
                            valueB = reflectApplyIntrinsic(descB.get, b, []);
                        } catch {
                            return false;
                        }
                    } else {
                        return false;
                    }
                    if (!eq(valueA, valueB, path)) return false;
                }
                if (bothErrors) {
                    const hasCauseB = hasOwn(b, "cause");
                    if (hasCauseB) {
                        if (!hasOwn(a, "cause")) return false;
                        if (!eq(a.cause, b.cause, path)) return false;
                    }
                }
                return true;
            } finally {
                bootProtos.arrayPop(path);
            }
        };
        return eq(val1, val2, []);
    }

    function markPromiseAsHandledFn(promise) {
        if (!utilTypesMod.isPromise(promise)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "promise" argument must be an instance of Promise.${formatArgTypeReceived(promise)}`);
        }
        // Native host mark (R3): reads no `constructor`/`then`/
        // `Symbol.species`, works on frozen promises, and never mutates
        // the caller's promise object.
        if (typeof host.utilMarkPromiseAsHandled === "function") {
            try {
                if (host.utilMarkPromiseAsHandled(promise)) return;
            } catch {
                // Fall through to the species-free async adoption below.
            }
        }
        // Species-free fallback (R4): native reaction attach (or the
        // settled-state read) inside `adoptPromiseResult`; a plain
        // `await` here would consult `Promise[Symbol.species]` for a
        // frozen Promise-subclass instance.
        adoptPromiseResult(promise,
            () => { /* Handled by this adoption reaction. */ },
            () => { /* Handled by this adoption reaction. */ });
    }

    let traceSigIntEnabled = false;
    let traceSigIntHandler = null;
    let traceSigIntPollTimer = null;
    function traceSigIntTrace() {
        try {
            const proc = typeof processMod !== "undefined" ? processMod : null;
            const err = new makeError();
            const stack = typeof err.stack === "string" ? err.stack : stringCoerce(err);
            if (proc !== null && proc !== undefined && proc.stderr !== null && proc.stderr !== undefined
                && typeof proc.stderr.write === "function") {
                proc.stderr.write(stack + "\n");
            }
        } catch {
            // Tracing must never break the signal path.
        }
    }
    // Real OS SIGINT delivery (R3): the host subscription counts genuine
    // OS `SIGINT` arrivals; this poller (an unref'd timer chain, so it
    // never keeps the process alive on its own) drains that count into
    // the trace handler while other work keeps the loop running.
    function scheduleTraceSigIntPoll() {
        if (traceSigIntPollTimer !== null) return;
        if (typeof host.utilTraceSigIntPending !== "function") return;
        try {
            traceSigIntPollTimer = utilSetTimeout(() => {
                traceSigIntPollTimer = null;
                if (!traceSigIntEnabled) return;
                try {
                    const pending = host.utilTraceSigIntPending();
                    if (typeof pending === "number" && pending > 0) {
                        for (let i = 0; i < pending; i += 1) traceSigIntTrace();
                    }
                } catch {
                    // Polling failures must not break the signal path.
                }
                if (traceSigIntEnabled) scheduleTraceSigIntPoll();
            }, 25);
            if (traceSigIntPollTimer !== null && traceSigIntPollTimer !== undefined
                && typeof traceSigIntPollTimer.unref === "function") {
                traceSigIntPollTimer.unref();
            }
        } catch {
            traceSigIntPollTimer = null;
        }
    }
    function setTraceSigIntFn(enabled) {
        if (typeof enabled !== "boolean") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "enabled" argument must be of type boolean.${formatArgTypeReceived(enabled)}`);
        }
        if (enabled) {
            // Check the host result FIRST (R4): when OS signal tracing is
            // unavailable (worker thread, virtual-fs confinement, wasm, or
            // a build without `vael-os`) `host.utilSetTraceSigInt(true)`
            // returns `false` (matching Node v26.14.0, which throws
            // `ERR_WORKER_UNSUPPORTED_OPERATION` from
            // `util.setTraceSigInt(true)` inside a Worker). Revert every
            // piece of JS state - no enabled flag, no `process` listener,
            // no poll timer - and throw cleanly instead of half-enabling.
            let hostEnabled = false;
            try {
                hostEnabled = typeof host.utilSetTraceSigInt === "function"
                    && host.utilSetTraceSigInt(true) === true;
            } catch {
                hostEnabled = false;
            }
            if (!hostEnabled) {
                traceSigIntEnabled = false;
                if (traceSigIntPollTimer !== null) {
                    try {
                        utilClearTimeout(traceSigIntPollTimer);
                    } catch {
                        // Best-effort poll teardown.
                    }
                    traceSigIntPollTimer = null;
                }
                if (traceSigIntHandler !== null) {
                    try {
                        const proc = typeof processMod !== "undefined" ? processMod : null;
                        if (proc !== null && proc !== undefined && typeof proc.removeListener === "function") {
                            proc.removeListener("SIGINT", traceSigIntHandler);
                        } else if (proc !== null && proc !== undefined && typeof proc.off === "function") {
                            proc.off("SIGINT", traceSigIntHandler);
                        }
                    } catch {
                        // Removal is best-effort; state still records intent.
                    }
                    traceSigIntHandler = null;
                }
                throw makeNodeError(makeError, "ERR_WORKER_UNSUPPORTED_OPERATION",
                    "Calling util.setTraceSigInt is not supported in this environment");
            }
            traceSigIntEnabled = true;
            if (traceSigIntHandler === null) {
                const handler = traceSigIntTrace;
                try {
                    const proc = typeof processMod !== "undefined" ? processMod : null;
                    if (proc !== null && proc !== undefined && typeof proc.on === "function") {
                        proc.on("SIGINT", handler);
                        traceSigIntHandler = handler;
                    } else if (proc !== null && proc !== undefined && typeof proc.addListener === "function") {
                        proc.addListener("SIGINT", handler);
                        traceSigIntHandler = handler;
                    }
                } catch {
                    traceSigIntHandler = null;
                }
            }
            scheduleTraceSigIntPoll();
            return;
        }
        traceSigIntEnabled = false;
        if (traceSigIntPollTimer !== null) {
            try {
                utilClearTimeout(traceSigIntPollTimer);
            } catch {
                // Best-effort poll teardown.
            }
            traceSigIntPollTimer = null;
        }
        try {
            if (typeof host.utilSetTraceSigInt === "function") host.utilSetTraceSigInt(false);
        } catch {
            // Best-effort host teardown.
        }
        if (traceSigIntHandler !== null) {
            try {
                const proc = typeof processMod !== "undefined" ? processMod : null;
                if (proc !== null && proc !== undefined && typeof proc.removeListener === "function") {
                    proc.removeListener("SIGINT", traceSigIntHandler);
                } else if (proc !== null && proc !== undefined && typeof proc.off === "function") {
                    proc.off("SIGINT", traceSigIntHandler);
                }
            } catch {
                // Removal is best-effort; state above still records intent.
            }
            traceSigIntHandler = null;
        }
    }

    function transferableAbortSignalFn(signal) {
        if (!isRealAbortSignal(signal)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "signal" argument must be an instance of AbortSignal.${formatArgTypeReceived(signal)}`);
        }
        return signal;
    }

    function makeFreshAbortController() {
        if (bootAbortControllerCtor !== null) return new bootAbortControllerCtor();
        const wf = typeof webFetchExports !== "undefined" ? webFetchExports : null;
        if (wf !== null && wf !== undefined && typeof wf.newAbortController === "function") {
            return wf.newAbortController();
        }
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
            `The "abortController" argument must be an instance of AbortController. Received undefined`);
    }

    // Node v26 zero-argument factory: `transferableAbortController()`
    // returns a fresh controller. An explicit controller argument is
    // still validated (legacy call shape) and also yields a fresh one.
    function transferableAbortControllerFn() {
        if (arguments.length === 0) {
            return makeFreshAbortController();
        }
        const abortController = arguments[0];
        if (abortController === null || abortController === undefined
            || (typeof abortController !== "object" && typeof abortController !== "function")) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "abortController" argument must be an instance of AbortController.${formatArgTypeReceived(abortController)}`);
        }
        let signal;
        try {
            signal = abortController.signal;
        } catch {
            signal = undefined;
        }
        if (!isRealAbortSignal(signal)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "abortController" argument must be an instance of AbortController.${formatArgTypeReceived(abortController)}`);
        }
        return makeFreshAbortController();
    }

    const MAX_DIFF_LEN = 65536;

    function diffInputValues(value, label) {
        if (typeof value === "string") {
            // Bound BEFORE expanding: a 50M-char string must reject in
            // O(1), never materialize a 50M-entry array first.
            if (value.length > MAX_DIFF_LEN) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "diff input is too large");
            }
            const out = [];
            for (let i = 0; i < value.length;) {
                const cp = inspectCodePointAt(value, i);
                const width = cp > 0xffff ? 2 : 1;
                inspectArrayPush(out, inspectStringSlice(value, i, i + width));
                i += width;
            }
            return out;
        }
        if (arrayIsArray(value)) {
            if (value.length > MAX_DIFF_LEN) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "diff input is too large");
            }
            const out = [];
            for (let i = 0; i < value.length; i++) {
                const item = value[i];
                if (typeof item !== "string") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                        `The "${label}[${i}]" argument must be of type string.${formatArgTypeReceived(item)}`);
                }
                inspectArrayPush(out, item);
            }
            return out;
        }
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
            `The "${label}" argument must be of type string.${formatArgTypeReceived(value)}`);
    }

    function diffFn(actual, expected) {
        // Validate BOTH inputs first (identity shortcut only AFTER
        // validation, so `diff(obj, obj)` throws like Node).
        const a = diffInputValues(actual, "actual");
        const b = diffInputValues(expected, "expected");
        const n = a.length;
        const m = b.length;
        // Identical element sequences (equal strings or equal arrays,
        // including cross-form) diff to nothing - no DP allocation.
        let identical = n === m;
        if (identical) {
            for (let i = 0; i < n; i++) {
                if (a[i] !== b[i]) { identical = false; break; }
            }
        }
        if (identical) return [];
        if (n === 0 || m === 0) {
            const out = [];
            for (let i = 0; i < n; i++) inspectArrayPush(out, [1, a[i]]);
            for (let j = 0; j < m; j++) inspectArrayPush(out, [-1, b[j]]);
            return out;
        }
        if (n * m > 4000000) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", "diff input is too large");
        }
        const width = m + 1;
        const dp = new makeUint8Array((n + 1) * width * 4);
        const dpView = new bootProtos.NativeDataView(taBufferOf(dp));
        const setDp = (i, j, v) => { diffDataViewSetUint32(dpView, (i * width + j) * 4, v); };
        const getDp = (i, j) => diffDataViewGetUint32(dpView, (i * width + j) * 4);
        for (let i = n - 1; i >= 0; i--) {
            for (let j = m - 1; j >= 0; j--) {
                if (a[i] === b[j]) setDp(i, j, getDp(i + 1, j + 1) + 1);
                else setDp(i, j, getDp(i + 1, j) >= getDp(i, j + 1) ? getDp(i + 1, j) : getDp(i, j + 1));
            }
        }
        const out = [];
        let i = 0;
        let j = 0;
        while (i < n && j < m) {
            if (a[i] === b[j]) {
                inspectArrayPush(out, [0, a[i]]);
                i += 1; j += 1;
            } else if (getDp(i + 1, j) >= getDp(i, j + 1)) {
                inspectArrayPush(out, [1, a[i]]);
                i += 1;
            } else {
                inspectArrayPush(out, [-1, b[j]]);
                j += 1;
            }
        }
        while (i < n) { inspectArrayPush(out, [1, a[i]]); i += 1; }
        while (j < m) { inspectArrayPush(out, [-1, b[j]]); j += 1; }
        return out;
    }

    function getCallSitesFn(frameCountOrOptions, optionsArg) {
        void optionsArg;
        let frameCount = 10;
        if (frameCountOrOptions !== undefined) {
            if (frameCountOrOptions !== null && typeof frameCountOrOptions === "object") {
                const fc = ownOpt(frameCountOrOptions, "frameCount");
                if (fc !== undefined) frameCount = fc;
            } else {
                frameCount = frameCountOrOptions;
            }
        }
        if (typeof frameCount !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "frameCount" argument must be of type number.${formatArgTypeReceived(frameCount)}`);
        }
        if (!numberIsInteger(frameCount) || frameCount < 1 || frameCount > 200) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE",
                `The value of "frameCount" is out of range. It must be >= 1 && <= 200. Received ${stringCoerce(frameCount)}`);
        }
        let stackText;
        const holder = objectCreate(null);
        if (bootErrorCaptureStackTrace !== null && bootErrorCaptureStackTrace !== undefined) {
            try {
                bootErrorCaptureStackTrace(holder, getCallSitesFn);
                stackText = hasOwn(holder, "stack") ? holder.stack : undefined;
            } catch {
                stackText = undefined;
            }
        }
        let dropFirstSelfFrame = false;
        if (typeof stackText !== "string") {
            const err = new makeError();
            stackText = typeof err.stack === "string" ? err.stack : "";
            dropFirstSelfFrame = true;
        }
        const frames = [];
        const lines = bootProtos.stringSplitIntrinsic(stackText, "\n");
        for (let li = 0; li < lines.length; li++) {
            let line = stringTrim(lines[li]);
            if (stringStartsWith(line, "at ")) line = inspectStringSlice(line, 3);
            if (line.length === 0) continue;
            let functionName = "";
            let location = line;
            const openParen = stringIndexOf(line, " (");
            if (openParen !== -1 && stringEndsWith(line, ")")) {
                functionName = inspectStringSlice(line, 0, openParen);
                location = inspectStringSlice(line, openParen + 2, line.length - 1);
            }
            if (stringStartsWith(functionName, "async ")) functionName = inspectStringSlice(functionName, 6);
            let lineNumber = 0;
            let column = 0;
            let scriptName = location;
            const lastColon = stringLastIndexOf(location, ":");
            if (lastColon !== -1) {
                const colText = inspectStringSlice(location, lastColon + 1);
                const prevColon = stringLastIndexOf(inspectStringSlice(location, 0, lastColon), ":");
                if (prevColon !== -1) {
                    const lineText = inspectStringSlice(location, prevColon + 1, lastColon);
                    const parsedLine = bootNumberParseInt(lineText, 10);
                    const parsedCol = bootNumberParseInt(colText, 10);
                    if (!bootNumberIsNaN(parsedLine)) lineNumber = parsedLine;
                    if (!bootNumberIsNaN(parsedCol)) column = parsedCol;
                    scriptName = inspectStringSlice(location, 0, prevColon);
                }
            }
            const frame = objectCreate(null);
            frame.functionName = functionName;
            frame.scriptId = "";
            frame.scriptName = scriptName;
            frame.lineNumber = lineNumber;
            frame.columnNumber = column;
            frame.column = column;
            inspectArrayPush(frames, frame);
        }
        let startIndex = 0;
        if (dropFirstSelfFrame && frames.length > 0) {
            const firstName = frames[0].functionName;
            if (stringIndexOf(firstName, "getCallSites") !== -1) startIndex = 1;
        }
        const out = [];
        for (let i = startIndex; i < frames.length && out.length < frameCount; i++) {
            inspectArrayPush(out, frames[i]);
        }
        return out;
    }

    function validateUtilSchedulingInteger(value, label, min, max, typeLabel) {
        if (typeof value !== "number") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "${label}" argument must be of type number.${formatArgTypeReceived(value)}`);
        }
        if (!numberIsInteger(value) || value < min || value > max) {
            throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE",
                `The value of "${label}" is out of range. It must be >= ${min} && <= ${max}. Received ${stringCoerce(value)}`);
        }
        void typeLabel;
    }

    function readSchedulingOptions(options, label) {
        if (options === undefined) return objectCreate(null);
        if (options === null || typeof options !== "object" || arrayIsArray(options)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "options" argument must be of type object.${formatArgTypeReceived(options)}`);
        }
        void label;
        return options;
    }

    function debounceFn(fn, wait, options) {
        if (typeof fn !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "fn" argument must be of type function.${formatArgTypeReceived(fn)}`);
        }
        validateUtilSchedulingInteger(wait, "wait", 0, 2147483647);
        const opts = readSchedulingOptions(options);
        const leadingOpt = ownOpt(opts, "leading");
        if (leadingOpt !== undefined && typeof leadingOpt !== "boolean") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "options.leading" property must be of type boolean.${formatArgTypeReceived(leadingOpt)}`);
        }
        const rejectOnCancelOpt = ownOpt(opts, "rejectOnCancel");
        if (rejectOnCancelOpt !== undefined && typeof rejectOnCancelOpt !== "boolean") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "options.rejectOnCancel" property must be of type boolean.${formatArgTypeReceived(rejectOnCancelOpt)}`);
        }
        // Node v26.14.0 validates `rejectOnCancel`'s type but `cancel()`
        // always rejects pending promises with ABORT_ERR.
        void rejectOnCancelOpt;
        const leading = leadingOpt === true;
        const signal = ownOpt(opts, "signal");
        let signalAborted = false;
        if (signal !== undefined) {
            if (!isRealAbortSignal(signal)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "signal is not of type AbortSignal.");
            }
            if (readSignalAbortedState(signal)) throw makeUtilAbortError(signal);
        }
        let timer = null;
        let pendingArgs = null;
        let pendingThis;
        let pendingResolvers = [];

        function settleResolvers(resolvers, error, isError, value) {
            for (let i = 0; i < resolvers.length; i++) {
                if (isError) resolvers[i].reject(error);
                else resolvers[i].resolve(value);
            }
        }

        function settlePendingWith(error, isError, value) {
            const resolvers = pendingResolvers;
            pendingResolvers = [];
            pendingArgs = null;
            pendingThis = undefined;
            settleResolvers(resolvers, error, isError, value);
        }

        function executePending() {
            const args = pendingArgs;
            const self = pendingThis;
            const resolvers = pendingResolvers;
            pendingResolvers = [];
            pendingArgs = null;
            pendingThis = undefined;
            if (signal !== undefined && (signalAborted || readSignalAbortedState(signal))) {
                settleResolvers(resolvers, makeUtilAbortError(signal), true, undefined);
                return;
            }
            let result;
            try {
                result = reflectApplyIntrinsic(fn, self, args);
            } catch (err) {
                settleResolvers(resolvers, err, true, undefined);
                return;
            }
            adoptPromiseResult(result,
                (value) => settleResolvers(resolvers, null, false, value),
                (err) => settleResolvers(resolvers, err, true, undefined));
        }

        function onDebounceTimer() {
            timer = null;
            if (pendingResolvers.length > 0) executePending();
            // Otherwise the leading window simply expired.
        }

        function debounced(...args) {
            const self = this;
            if (signal !== undefined && (signalAborted || readSignalAbortedState(signal))) {
                return bootPromiseReject(makeUtilAbortError(signal));
            }
            if (leading && timer === null && pendingResolvers.length === 0) {
                let result;
                try {
                    result = reflectApplyIntrinsic(fn, self, args);
                } catch (err) {
                    timer = utilSetTimeout(onDebounceTimer, wait);
                    return bootPromiseReject(err);
                }
                timer = utilSetTimeout(onDebounceTimer, wait);
                // Species-free leading adoption (R4): wrap in a fresh base
                // promise wired through `adoptPromiseResult` instead of
                // `await result`, which would consult `Symbol.species` for
                // a frozen Promise-subclass result.
                return new utilPromiseCtor((resolve, reject) => {
                    adoptPromiseResult(result, resolve, reject);
                });
            }
            // Trailing path: also taken by calls arriving during a leading
            // window, which schedule (not reuse) a trailing invocation.
            let entry = null;
            const promise = new utilPromiseCtor((resolve, reject) => {
                entry = { resolve, reject, promise: null };
                inspectArrayPush(pendingResolvers, entry);
            });
            entry.promise = promise;
            pendingArgs = args;
            pendingThis = self;
            if (timer !== null) utilClearTimeout(timer);
            timer = utilSetTimeout(onDebounceTimer, wait);
            return promise;
        }

        if (signal !== undefined) {
            try {
                signal.addEventListener("abort", () => {
                    signalAborted = true;
                    if (timer !== null) {
                        utilClearTimeout(timer);
                        timer = null;
                    }
                    settlePendingWith(makeUtilAbortError(signal), true, undefined);
                }, nullProtoOnceOptions());
            } catch {
                // A signal that cannot be subscribed was already validated;
                // aborted-state checks above still apply at call time.
            }
        }

        function debouncedCancel() {
            if (timer !== null) {
                utilClearTimeout(timer);
                timer = null;
            }
            settlePendingWith(makeUtilAbortError(undefined), true, undefined);
        }

        function debouncedFlush() {
            if (pendingResolvers.length > 0) {
                if (timer !== null) {
                    utilClearTimeout(timer);
                    timer = null;
                }
                executePending();
            }
            return undefined;
        }

        const fnName = readFunctionNameData(fn);
        try {
            objectDefineProperty(debounced, "name", nullProtoDescriptor({ value: fnName, configurable: true }));
        } catch {
            // Keep the wrapper's own name.
        }
        objectDefineProperty(debounced, "cancel", nullProtoDescriptor({ value: debouncedCancel, enumerable: true, configurable: true, writable: true }));
        objectDefineProperty(debounced, "flush", nullProtoDescriptor({ value: debouncedFlush, enumerable: true, configurable: true, writable: true }));
        objectDefineProperty(debounced, "ref", nullProtoDescriptor({
            value: () => {
                try {
                    if (timer !== null && timer !== undefined && typeof timer.ref === "function") timer.ref();
                } catch { /* ignore */ }
                return debounced;
            },
            enumerable: true, configurable: true, writable: true,
        }));
        objectDefineProperty(debounced, "unref", nullProtoDescriptor({
            value: () => {
                try {
                    if (timer !== null && timer !== undefined && typeof timer.unref === "function") timer.unref();
                } catch { /* ignore */ }
                return debounced;
            },
            enumerable: true, configurable: true, writable: true,
        }));
        objectDefineProperty(debounced, "pending", nullProtoDescriptor({
            get: () => (pendingResolvers.length > 0 ? pendingResolvers[pendingResolvers.length - 1].promise : null),
            enumerable: false, configurable: true,
        }));
        objectDefineProperty(debounced, "pendingCount", nullProtoDescriptor({
            get: () => pendingResolvers.length,
            enumerable: false, configurable: true,
        }));
        return debounced;
    }

    function throttleFn(fn, limit, interval, options) {
        if (typeof fn !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE",
                `The "fn" argument must be of type function.${formatArgTypeReceived(fn)}`);
        }
        // Node v26.14.0: `limit` is the maximum number of starts per
        // sliding `interval` window (verified locally), not a spacing
        // or concurrency cap. `concurrency`/`maxPending` are validated
        // extension options; `overflow` is only `"queue"` or `"drop"`.
        validateUtilSchedulingInteger(limit, "limit", 1, 9007199254740991);
        validateUtilSchedulingInteger(interval, "interval", 0, 2147483647);
        const opts = readSchedulingOptions(options);
        const concurrencyOpt = ownOpt(opts, "concurrency");
        let concurrency = Infinity;
        if (concurrencyOpt !== undefined && concurrencyOpt !== Infinity) {
            validateUtilSchedulingInteger(concurrencyOpt, "options.concurrency", 1, 9007199254740991);
            concurrency = concurrencyOpt;
        }
        const maxPendingOpt = ownOpt(opts, "maxPending");
        let maxPending = Infinity;
        if (maxPendingOpt !== undefined && maxPendingOpt !== Infinity) {
            validateUtilSchedulingInteger(maxPendingOpt, "options.maxPending", 0, 9007199254740991);
            maxPending = maxPendingOpt;
        }
        const overflowOpt = ownOpt(opts, "overflow");
        let overflow = "queue";
        if (overflowOpt !== undefined) {
            if (overflowOpt !== "queue" && overflowOpt !== "drop") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE",
                    `The property 'options.overflow' must be one of: 'queue', 'drop'. Received ${styleTextReceivedText(overflowOpt)}`);
            }
            overflow = overflowOpt;
        }
        const signal = ownOpt(opts, "signal");
        let signalAborted = false;
        if (signal !== undefined) {
            if (!isRealAbortSignal(signal)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "signal is not of type AbortSignal.");
            }
            if (readSignalAbortedState(signal)) throw makeUtilAbortError(signal);
        }
        let activeCount = 0;
        let starts = [];
        let queue = [];
        let queueHead = 0;
        let pumpTimer = null;

        function queuedCount() {
            return queue.length - queueHead;
        }

        function pruneStarts(now) {
            if (interval === 0) {
                starts = [];
                return;
            }
            let cut = 0;
            while (cut < starts.length && starts[cut] <= now - interval) cut += 1;
            if (cut > 0) starts = bootProtos.arraySliceIntrinsic(starts, cut);
        }

        function makeThrottledError() {
            const err = new makeError("The call was dropped by the throttled function");
            defineDataProp(err, "code", "ERR_THROTTLED");
            return err;
        }

        function drainQueueWith(makeErrorForEntry) {
            const pending = [];
            for (let i = queueHead; i < queue.length; i++) inspectArrayPush(pending, queue[i]);
            queue = [];
            queueHead = 0;
            for (let i = 0; i < pending.length; i++) pending[i].reject(makeErrorForEntry());
        }

        function executeEntry(entry) {
            activeCount += 1;
            inspectArrayPush(starts, dateNow());
            let result;
            try {
                result = reflectApplyIntrinsic(fn, entry.self, entry.args);
            } catch (err) {
                activeCount -= 1;
                entry.reject(err);
                return;
            }
            adoptPromiseResult(result,
                (value) => {
                    activeCount -= 1;
                    entry.resolve(value);
                    pumpQueue();
                },
                (err) => {
                    activeCount -= 1;
                    entry.reject(err);
                    pumpQueue();
                });
        }

        function pumpQueue() {
            if (signal !== undefined && readSignalAbortedState(signal)) signalAborted = true;
            if (signalAborted) {
                if (pumpTimer !== null) {
                    utilClearTimeout(pumpTimer);
                    pumpTimer = null;
                }
                if (queuedCount() > 0) drainQueueWith(() => makeUtilAbortError(signal));
                return;
            }
            while (queuedCount() > 0) {
                if (activeCount >= concurrency) return;
                const now = dateNow();
                pruneStarts(now);
                if (starts.length >= limit) {
                    if (pumpTimer === null) {
                        const delay = starts[0] + interval - now;
                        pumpTimer = utilSetTimeout(() => {
                            pumpTimer = null;
                            pumpQueue();
                        }, delay > 0 ? delay : 0);
                    }
                    return;
                }
                const entry = queue[queueHead];
                queue[queueHead] = undefined;
                queueHead += 1;
                if (queueHead === queue.length) {
                    queue = [];
                    queueHead = 0;
                } else if (queueHead > 1024 && queueHead * 2 >= queue.length) {
                    queue = bootProtos.arraySliceIntrinsic(queue, queueHead);
                    queueHead = 0;
                }
                executeEntry(entry);
            }
        }

        function throttled(...args) {
            const self = this;
            if (signal !== undefined && (signalAborted || readSignalAbortedState(signal))) {
                signalAborted = true;
                return bootPromiseReject(makeUtilAbortError(signal));
            }
            let entry = null;
            const promise = new utilPromiseCtor((resolve, reject) => {
                entry = { args, self, resolve, reject, promise: null };
            });
            entry.promise = promise;
            pruneStarts(dateNow());
            const immediate = queuedCount() === 0 && activeCount < concurrency && starts.length < limit;
            if (!immediate) {
                if (overflow === "drop") {
                    entry.reject(makeThrottledError());
                    return promise;
                }
                if (queuedCount() >= maxPending) {
                    entry.reject(makeThrottledError());
                    return promise;
                }
            }
            inspectArrayPush(queue, entry);
            pumpQueue();
            return promise;
        }

        function throttledCancel() {
            if (pumpTimer !== null) {
                utilClearTimeout(pumpTimer);
                pumpTimer = null;
            }
            drainQueueWith(() => makeUtilAbortError(undefined));
        }

        const fnName = readFunctionNameData(fn);
        try {
            objectDefineProperty(throttled, "name", nullProtoDescriptor({ value: fnName, configurable: true }));
        } catch {
            // Keep the wrapper's own name.
        }
        objectDefineProperty(throttled, "cancel", nullProtoDescriptor({ value: throttledCancel, enumerable: true, configurable: true, writable: true }));
        objectDefineProperty(throttled, "hasImmediateCapacity", nullProtoDescriptor({
            value: () => {
                if (signal !== undefined && readSignalAbortedState(signal)) {
                    signalAborted = true;
                    return false;
                }
                if (signalAborted) return false;
                pruneStarts(dateNow());
                return queuedCount() === 0 && activeCount < concurrency && starts.length < limit;
            },
            enumerable: true, configurable: true, writable: true,
        }));
        objectDefineProperty(throttled, "ref", nullProtoDescriptor({
            value: () => {
                try {
                    if (pumpTimer !== null && pumpTimer !== undefined && typeof pumpTimer.ref === "function") pumpTimer.ref();
                } catch { /* ignore */ }
                return throttled;
            },
            enumerable: true, configurable: true, writable: true,
        }));
        objectDefineProperty(throttled, "unref", nullProtoDescriptor({
            value: () => {
                try {
                    if (pumpTimer !== null && pumpTimer !== undefined && typeof pumpTimer.unref === "function") pumpTimer.unref();
                } catch { /* ignore */ }
                return throttled;
            },
            enumerable: true, configurable: true, writable: true,
        }));
        objectDefineProperty(throttled, "pending", nullProtoDescriptor({
            get: () => (queuedCount() > 0 ? queue[queue.length - 1].promise : null),
            enumerable: false, configurable: true,
        }));
        objectDefineProperty(throttled, "pendingCount", nullProtoDescriptor({
            get: () => queuedCount(),
            enumerable: false, configurable: true,
        }));
        objectDefineProperty(throttled, "activeCount", nullProtoDescriptor({
            get: () => activeCount,
            enumerable: false, configurable: true,
        }));
        if (signal !== undefined) {
            try {
                signal.addEventListener("abort", () => {
                    signalAborted = true;
                    if (pumpTimer !== null) {
                        utilClearTimeout(pumpTimer);
                        pumpTimer = null;
                    }
                    drainQueueWith(() => makeUtilAbortError(signal));
                }, nullProtoOnceOptions());
            } catch {
                // Brand already validated; call-time checks still apply.
            }
        }
        return throttled;
    }

    // ---------------------------------------------------------------------
    // MIMEType / MIMEParams (NUTIL-10)
    // ---------------------------------------------------------------------
    const mimeParamsState = new makeWeakMap();
    const mimeTypeState = new makeWeakMap();

    function mimeIsTokenChar(code) {
        if (code >= 48 && code <= 57) return true;
        if (code >= 65 && code <= 90) return true;
        if (code >= 97 && code <= 122) return true;
        switch (code) {
            case 33: case 35: case 36: case 37: case 38: case 39: case 42: case 43:
            case 45: case 46: case 94: case 95: case 96: case 124: case 126:
                return true;
            default:
                return false;
        }
    }

    function mimeIsToken(text) {
        if (text.length === 0) return false;
        for (let i = 0; i < text.length; i++) {
            if (!mimeIsTokenChar(inspectCharCodeAt(text, i))) return false;
        }
        return true;
    }

    const MIME_PARAMS_MAX_ENTRIES = 1024;
    // Total input entries a constructor call will process (R3 Security
    // L2): a 10^7-element duplicate array fails fast instead of being
    // copied/scanned in full.
    const MIME_PARAMS_MAX_INPUT_ENTRIES = 4096;

    function mimeValidateParamName(normalizedName) {
        if (!mimeIsToken(normalizedName)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE",
                `The "name" argument must be a valid MIME parameter name. Received '${normalizedName}'`);
        }
    }

    function mimeValidateParamValue(value) {
        // WHATWG HTTP quoted-string token code points only: TAB, printable
        // ASCII (0x20-0x7E), and obs-text (0x80-0xFF). CR/LF/NUL/other C0,
        // DEL, and >0xFF code points are header-injection vectors.
        for (let i = 0; i < value.length; i++) {
            const code = inspectCharCodeAt(value, i);
            if (code === 0x09) continue;
            if (code >= 0x20 && code <= 0x7e) continue;
            if (code >= 0x80 && code <= 0xff) continue;
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE",
                `The "value" argument must be a valid MIME parameter value. Received code point ${code}`);
        }
    }

    function mimeSerializeValue(value) {
        if (mimeIsToken(value)) return value;
        const parts = ["\""];
        let segStart = 0;
        for (let i = 0; i < value.length; i++) {
            const ch = inspectStringSlice(value, i, i + 1);
            if (ch === "\"" || ch === "\\") {
                if (i > segStart) inspectArrayPush(parts, inspectStringSlice(value, segStart, i));
                inspectArrayPush(parts, "\\" + ch);
                segStart = i + 1;
            }
        }
        if (segStart < value.length) inspectArrayPush(parts, inspectStringSlice(value, segStart));
        inspectArrayPush(parts, "\"");
        return inspectArrayJoin(parts, "");
    }

    function mimeParamsStateOf(params) {
        return weakMapGet(mimeParamsState, params);
    }

    function mimeParamsEntriesList(params) {
        const state = mimeParamsStateOf(params);
        return state === undefined ? [] : state.entries;
    }

    function mimeParamsIndexOf(params) {
        const state = mimeParamsStateOf(params);
        return state === undefined ? null : state.index;
    }

    // Append a validated pair preserving first-wins order semantics.
    // Returns false when the name already exists; throws past the cap
    // when `throwOnCap` is set (external set/constructor paths).
    function mimeParamsAppend(params, name, value, throwOnCap) {
        const state = mimeParamsStateOf(params);
        if (state === undefined) return false;
        if (bootProtos.mapHasIntrinsic(state.index, name)) return false;
        if (state.entries.length >= MIME_PARAMS_MAX_ENTRIES) {
            if (throwOnCap) {
                throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE",
                    `MIMEParams exceeds the maximum of ${MIME_PARAMS_MAX_ENTRIES} entries`);
            }
            return false;
        }
        bootProtos.mapSetIntrinsic(state.index, name, state.entries.length);
        inspectArrayPush(state.entries, [name, value]);
        return true;
    }

    function mimeParamsSerialize(params) {
        const entries = mimeParamsEntriesList(params);
        const parts = [];
        for (let i = 0; i < entries.length; i++) {
            inspectArrayPush(parts, entries[i][0] + "=" + mimeSerializeValue(entries[i][1]));
        }
        return inspectArrayJoin(parts, ";");
    }

    function mimeNormalizeParamName(name) {
        return stringToLowerCase(stringCoerce(name));
    }

    class MIMEParams {
        constructor(entries) {
            weakMapSet(mimeParamsState, this, { entries: [], index: new makeMap() });
            if (entries !== undefined) {
                // Single-pass validate+append (R3 Security L2): no
                // intermediate pairs copy, and array inputs larger than
                // the input cap are rejected in O(1) before any scan.
                if (entries instanceof MIMEParams) {
                    const sourceEntries = mimeParamsEntriesList(entries);
                    for (let i = 0; i < sourceEntries.length; i++) {
                        const name = mimeNormalizeParamName(sourceEntries[i][0]);
                        const value = stringCoerce(sourceEntries[i][1]);
                        mimeValidateParamName(name);
                        mimeValidateParamValue(value);
                        mimeParamsAppend(this, name, value, true);
                    }
                } else if (arrayIsArray(entries)) {
                    if (entries.length > MIME_PARAMS_MAX_INPUT_ENTRIES) {
                        throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE",
                            `MIMEParams accepts at most ${MIME_PARAMS_MAX_INPUT_ENTRIES} input entries`);
                    }
                    for (let i = 0; i < entries.length; i++) {
                        const pair = entries[i];
                        if (pair === null || typeof pair !== "object" || pair.length !== 2) {
                            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "MIMEParams entries must be [name, value] pairs");
                        }
                        const name = mimeNormalizeParamName(pair[0]);
                        const value = stringCoerce(pair[1]);
                        mimeValidateParamName(name);
                        mimeValidateParamValue(value);
                        mimeParamsAppend(this, name, value, true);
                    }
                }
            }
        }

        get(name) {
            const key = mimeNormalizeParamName(name);
            const index = mimeParamsIndexOf(this);
            if (index === null || !bootProtos.mapHasIntrinsic(index, key)) return null;
            const entries = mimeParamsEntriesList(this);
            return entries[bootProtos.mapGetIntrinsic(index, key)][1];
        }

        has(name) {
            const key = mimeNormalizeParamName(name);
            const index = mimeParamsIndexOf(this);
            return index !== null && bootProtos.mapHasIntrinsic(index, key);
        }

        set(name, value) {
            const key = mimeNormalizeParamName(name);
            const val = stringCoerce(value);
            mimeValidateParamName(key);
            mimeValidateParamValue(val);
            const index = mimeParamsIndexOf(this);
            const entries = mimeParamsEntriesList(this);
            if (index !== null && bootProtos.mapHasIntrinsic(index, key)) {
                entries[bootProtos.mapGetIntrinsic(index, key)][1] = val;
                return this;
            }
            mimeParamsAppend(this, key, val, true);
            return this;
        }

        delete(name) {
            const key = mimeNormalizeParamName(name);
            const index = mimeParamsIndexOf(this);
            if (index === null || !bootProtos.mapHasIntrinsic(index, key)) return false;
            const entries = mimeParamsEntriesList(this);
            const at = bootProtos.mapGetIntrinsic(index, key);
            bootProtos.arraySpliceIntrinsic(entries, at, 1);
            bootProtos.mapDeleteIntrinsic(index, key);
            for (let i = at; i < entries.length; i++) {
                bootProtos.mapSetIntrinsic(index, entries[i][0], i);
            }
            return true;
        }

        entries() {
            const entries = mimeParamsEntriesList(this);
            const copy = [];
            for (let i = 0; i < entries.length; i++) inspectArrayPush(copy, [entries[i][0], entries[i][1]]);
            return fnCallBind(inspectArrayValuesFn)(copy);
        }

        keys() {
            const entries = mimeParamsEntriesList(this);
            const copy = [];
            for (let i = 0; i < entries.length; i++) inspectArrayPush(copy, entries[i][0]);
            return fnCallBind(inspectArrayValuesFn)(copy);
        }

        values() {
            const entries = mimeParamsEntriesList(this);
            const copy = [];
            for (let i = 0; i < entries.length; i++) inspectArrayPush(copy, entries[i][1]);
            return fnCallBind(inspectArrayValuesFn)(copy);
        }

        [symbolIterator]() {
            return this.entries();
        }

        toString() {
            return mimeParamsSerialize(this);
        }

        toJSON() {
            return mimeParamsSerialize(this);
        }
    }

    function mimeTypeStateOf(self) {
        const state = weakMapGet(mimeTypeState, self);
        if (state === undefined) throw new makeTypeError("Illegal invocation");
        return state;
    }

    class MIMEType {
        constructor(input) {
            const text = stringCoerce(input);
            if (text.length > 16384) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", `The MIME type "${text}" is too long`);
            }
            const trimmed = stringTrim(text);
            let essenceEnd = trimmed.length;
            for (let i = 0; i < trimmed.length; i++) {
                if (inspectCharCodeAt(trimmed, i) === 59) { essenceEnd = i; break; }
            }
            const essenceRaw = stringToLowerCase(stringTrim(inspectStringSlice(trimmed, 0, essenceEnd)));
            const slash = stringIndexOf(essenceRaw, "/");
            const typePart = slash === -1 ? essenceRaw : inspectStringSlice(essenceRaw, 0, slash);
            const subtypePart = slash === -1 ? "" : inspectStringSlice(essenceRaw, slash + 1);
            if (!mimeIsToken(typePart)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_MIME_SYNTAX",
                    `The MIME syntax for a type in "${text}" is invalid`);
            }
            if (slash === -1 || !mimeIsToken(subtypePart)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_MIME_SYNTAX",
                    `The MIME syntax for a subtype in "${text}" is invalid`);
            }
            const params = new MIMEParams();
            if (essenceEnd < trimmed.length) {
                const rest = inspectStringSlice(trimmed, essenceEnd + 1);
                const segments = [];
                let segmentStart = 0;
                let inQuotes = false;
                for (let i = 0; i <= rest.length; i++) {
                    const atEnd = i === rest.length;
                    const code = atEnd ? 59 : inspectCharCodeAt(rest, i);
                    if (!atEnd && code === 92 && inQuotes) { i += 1; continue; }
                    if (!atEnd && code === 34) inQuotes = !inQuotes;
                    if (atEnd || (code === 59 && !inQuotes)) {
                        inspectArrayPush(segments, inspectStringSlice(rest, segmentStart, i));
                        segmentStart = i + 1;
                    }
                }
                const paramEntries = mimeParamsEntriesList(params);
                void paramEntries;
                for (let si = 0; si < segments.length; si++) {
                    const segment = stringTrim(segments[si]);
                    if (segment.length === 0) continue;
                    const eq = stringIndexOf(segment, "=");
                    if (eq === -1) continue;
                    const paramName = stringToLowerCase(stringTrim(inspectStringSlice(segment, 0, eq)));
                    let paramValue = stringTrim(inspectStringSlice(segment, eq + 1));
                    if (!mimeIsToken(paramName) || paramValue.length === 0) continue;
                    if (paramValue.length >= 2
                        && inspectCharCodeAt(paramValue, 0) === 34
                        && inspectCharCodeAt(paramValue, paramValue.length - 1) === 34) {
                        let unquoted = "";
                        const inner = inspectStringSlice(paramValue, 1, paramValue.length - 1);
                        for (let i = 0; i < inner.length; i++) {
                            const ch = inspectStringSlice(inner, i, i + 1);
                            if (ch === "\\" && i + 1 < inner.length) {
                                i += 1;
                                unquoted += inspectStringSlice(inner, i, i + 1);
                            } else {
                                unquoted += ch;
                            }
                        }
                        paramValue = unquoted;
                    }
                    if (paramValue.length === 0) continue;
                    // WHATWG MIME Sniffing §4.4: parameters whose value
                    // contains code points outside the HTTP quoted-string
                    // set (CRLF, NUL, C0, DEL, >0xFF) are ignored during
                    // parsing, so raw control bytes can never survive
                    // into `toString()` (R3 Security M1).
                    try {
                        mimeValidateParamValue(paramValue);
                    } catch {
                        continue;
                    }
                    mimeParamsAppend(params, paramName, paramValue, false);
                }
            }
            weakMapSet(mimeTypeState, this, {
                type: typePart,
                subtype: subtypePart,
                essence: typePart + "/" + subtypePart,
                params,
            });
        }

        get type() { return mimeTypeStateOf(this).type; }
        set type(value) {
            const state = mimeTypeStateOf(this);
            const text = stringToLowerCase(stringCoerce(value));
            if (!mimeIsToken(text)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_MIME_SYNTAX",
                    `The MIME syntax for a type in "${text}" is invalid`);
            }
            state.type = text;
            state.essence = text + "/" + state.subtype;
        }
        get subtype() { return mimeTypeStateOf(this).subtype; }
        set subtype(value) {
            const state = mimeTypeStateOf(this);
            const text = stringToLowerCase(stringCoerce(value));
            if (!mimeIsToken(text)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_MIME_SYNTAX",
                    `The MIME syntax for a subtype in "${text}" is invalid`);
            }
            state.subtype = text;
            state.essence = state.type + "/" + text;
        }
        get essence() { return mimeTypeStateOf(this).essence; }
        get params() { return mimeTypeStateOf(this).params; }

        toString() {
            const state = mimeTypeStateOf(this);
            const serialized = mimeParamsSerialize(state.params);
            return serialized.length > 0 ? state.essence + ";" + serialized : state.essence;
        }

        toJSON() {
            return this.toString();
        }

        static parse(input) {
            try {
                return new MIMEType(input);
            } catch {
                return null;
            }
        }
    }
    objectDefineProperty(MIMEType.prototype, utilSymbolToStringTag, nullProtoDescriptor({
        value: "MIMEType",
        writable: false,
        enumerable: false,
        configurable: true,
    }));
    objectDefineProperty(MIMEParams.prototype, utilSymbolToStringTag, nullProtoDescriptor({
        value: "MIMEParams",
        writable: false,
        enumerable: false,
        configurable: true,
    }));


    const utilMod = objectFreeze({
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
        _errnoException: errnoExceptionFn,
        _exceptionWithHostPort: exceptionWithHostPortFn,
        _extend: extendFn,
        MIMEParams,
        MIMEType,
        convertProcessSignalToExitCode: convertProcessSignalToExitCodeFn,
        debounce: debounceFn,
        diff: diffFn,
        getCallSites: getCallSitesFn,
        getSystemErrorMap,
        getSystemErrorMessage,
        getSystemErrorName,
        isArray: isArrayFn,
        isPartialDeepStrictEqual: isPartialDeepStrictEqualFn,
        markPromiseAsHandled: markPromiseAsHandledFn,
        setTraceSigInt: setTraceSigIntFn,
        throttle: throttleFn,
        toUSVString: toUSVStringFn,
        transferableAbortController: transferableAbortControllerFn,
        transferableAbortSignal: transferableAbortSignalFn,
    });
