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
        if (!/^async/.test(src)) return false;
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
        if (/^[A-Za-z_$]/.test(tail)) return true;
        return false;
    }

    function functionSourceBrand(value) {
        const raw = safeFunctionSource(value);
        if (raw.length === 0) return "none";
        const src = stringTrim(raw);
        if (/^async\s+function\s*\*/.test(src)) return "asyncGenerator";
        if (/^function\s*\*/.test(src)) return "generator";
        if (/^async\s+function\b/.test(src)) return "async";
        if (/^async\s*\*/.test(src)) return "asyncGenerator";
        if (/^\*/.test(src)) return "generator";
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
        if (!sourceBrand.includes(source)) return false;
        const proto = functionProtoBrand(value);
        if (proto !== "none" && !protoBrand.includes(proto)) return false;
        return true;
    }

    function isNativeErrorBrand(value) {
        if (errorIsError !== null) {
            try {
                return !!errorIsError(value);
            } catch {
                return false;
            }
        }
        if (value === null || typeof value !== "object") return false;
        try {
            if (hasOwn(value, utilSymbolToStringTag)) return false;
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
            try {
                if (getOwnPropertyDescriptor(value, utilSymbolToStringTag) !== undefined) return false;
                return objectToString(value) === "[object Arguments]";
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
            return matchesFunctionBrand(value, ["async", "asyncGenerator"], ["async", "asyncGenerator"]);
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
            return matchesFunctionBrand(value, ["generator", "asyncGenerator"], ["generator", "asyncGenerator"]);
        },
        isGeneratorObject(value) {
            if (value === null || typeof value !== "object") return false;
            try {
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
                for (let i = 0; i < arrayLength; i++) {
                    const has1 = hasOwn(val1, i);
                    const has2 = hasOwn(val2, i);
                    if (has1 !== has2) return false;
                    if (has1) {
                        const item1 = val1[i];
                        const item2 = val2[i];
                        if (!innerDeepEqual(item1, item2, strict, memos, doneMemos, ctx)) return false;
                    }
                }
            }

            const keys1 = getEnumerableKeys(val1, strict);
            const keys2 = getEnumerableKeys(val2, strict);
            if (keys1.length !== keys2.length) return false;
            for (let i = 0; i < keys1.length; i++) {
                const k = keys1[i];
                if (arr1 && typeof k === "string") {
                    const idxNum = Number(k);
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
                for (let li = 0; li < leftoverItems.length; li++) {
                    const item = leftoverItems[li];
                    let found = false;
                    for (let j = 0; j < unmatched.length; j++) {
                        if (matched[j]) continue;
                        if (innerDeepEqual(item, unmatched[j], strict, memos, doneMemos, ctx)) {
                            matched[j] = 1;
                            found = true;
                            break;
                        }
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
                for (let li = 0; li < leftoverEntries.length; li++) {
                    const k1 = leftoverEntries[li][0];
                    const v1 = leftoverEntries[li][1];
                    let found = false;
                    for (let j = 0; j < keys2.length; j++) {
                        if (matched[j]) continue;
                        if (innerDeepEqual(k1, keys2[j], strict, memos, doneMemos, ctx) && innerDeepEqual(v1, vals2[j], strict, memos, doneMemos, ctx)) {
                            matched[j] = 1;
                            found = true;
                            break;
                        }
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

    function iterativeDeepEqual(root1, root2, strict) {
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
            if (strict && getPrototypeOf(val1) !== getPrototypeOf(val2)) return false;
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
                for (let i = 0; i < arrayLength; i++) {
                    const has1 = hasOwn(val1, i);
                    const has2 = hasOwn(val2, i);
                    if (has1 !== has2) return false;
                    if (has1) deepArrayPush(children, [val1[i], val2[i]]);
                }
            }
            const keys1 = getEnumerableKeys(val1, strict);
            const keys2 = getEnumerableKeys(val2, strict);
            if (keys1.length !== keys2.length) return false;
            for (let i = 0; i < keys1.length; i++) {
                const k = keys1[i];
                if (arr1 && typeof k === "string") {
                    const idxNum = Number(k);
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

    function isDeepStrictEqual(val1, val2) {
        try {
            return innerDeepEqual(val1, val2, true, new makeWeakMap(), new makeWeakMap(), { stack: [], depth: 0, doneCount: 0, nodes: 0 });
        } catch (e) {
            if (e instanceof makeRangeError && typeof e.message === "string" && stringIndexOf(e.message, "call stack") !== -1) {
                return iterativeDeepEqual(val1, val2, true);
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

    function escapeInspectString(s) {
        let out = "";
        for (let i = 0; i < s.length; i++) {
            const code = s.charCodeAt(i);
            if (code === 92) out += "\\\\";
            else if (code === 39) out += "\\'";
            else if (code === 8) out += "\\b";
            else if (code === 9) out += "\\t";
            else if (code === 10) out += "\\n";
            else if (code === 11) out += "\\v";
            else if (code === 12) out += "\\f";
            else if (code === 13) out += "\\r";
            else if (code < 0x20 || code === 0x7f || (code >= 0x80 && code <= 0x9f)) {
                const hex = code.toString(16).toUpperCase();
                out += "\\x" + (hex.length === 1 ? "0" + hex : hex);
            } else if (code >= 0xd800 && code <= 0xdbff) {
                const next = i + 1 < s.length ? s.charCodeAt(i + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    out += s[i] + s[i + 1];
                    i++;
                } else {
                    const hex = code.toString(16).toUpperCase();
                    out += "\\u" + "0000".slice(hex.length) + hex;
                }
            } else if (code >= 0xdc00 && code <= 0xdfff) {
                const hex = code.toString(16).toUpperCase();
                out += "\\u" + "0000".slice(hex.length) + hex;
            } else {
                out += s[i];
            }
        }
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

    function formatPropertyFromDescriptor(desc, target, opts, seen, depth, budget) {
        const hasGet = typeof desc.get === "function";
        const hasSet = typeof desc.set === "function";
        if (hasGet || hasSet) {
            if (!opts.getters) {
                if (hasGet && hasSet) return "[Getter/Setter]";
                return hasGet ? "[Getter]" : "[Setter]";
            }
            if (hasGet) {
                try {
                    const value = reflectApplyIntrinsic(desc.get, target, []);
                    return `[Getter: ${formatValue(value, opts, seen, depth, budget)}]`;
                } catch (err) {
                    let message;
                    try {
                        message = stringCoerce(err && err.message ? err.message : err);
                    } catch {
                        message = "Error";
                    }
                    return `[Getter: <Inspection threw (${message})>]`;
                }
            }
            return "[Setter]";
        }
        return formatValue(desc.value, opts, seen, depth, budget);
    }

    const INSPECT_MAX_NODES = 10000;
    function formatValue(val, opts, seen, depth, budget) {
        if (budget === undefined || budget === null) budget = { nodes: 0 };
        budget.nodes += 1;
        if (budget.nodes > INSPECT_MAX_NODES) return "[Object]";
        if (val === null) return "null";
        if (val === undefined) return "undefined";
        const t = typeof val;
        if (t === "string") {
            const maxLen = opts.maxStringLength;
            let rendered;
            if (typeof maxLen === "number" && maxLen >= 0 && val.length > maxLen) {
                rendered =
                    escapeInspectString(val.slice(0, maxLen)) +
                    `... ${val.length - maxLen} more characters`;
            } else {
                rendered = escapeInspectString(val);
            }
            return `'${rendered}'`;
        }
        if (t === "number") return utilObjectIs(val, -0) ? "-0" : stringCoerce(val);
        if (t === "boolean") return val ? "true" : "false";
        if (t === "bigint") return `${val}n`;
        if (t === "symbol") {
            try {
                return escapeInspectString(symbolToString(val));
            } catch {
                return "Symbol()";
            }
        }
        if (isProxyInspectValue(val)) {
            return opts.showProxy ? "Proxy [Object]" : "Proxy(Object)";
        }

        if (t === "function") {
            const nameDesc = findDataDescriptor(val, "name");
            const name =
                nameDesc !== undefined &&
                hasOwn(nameDesc, "value") &&
                typeof nameDesc.value === "string"
                    ? nameDesc.value
                    : "";
            const suffix = name.length > 0 ? `: ${escapeInspectString(name)}` : " (anonymous)";
            return `[Function${suffix}]`;
        }

        if (seen.has(val)) {
            return `[Circular *${seen.get(val)}]`;
        }

        if (opts.customInspect !== false) {
            const customDesc = findDataDescriptor(val, inspectCustomSymbol);
            if (customDesc && hasOwn(customDesc, "value") && typeof customDesc.value === "function") {
                try {
                    const custom = reflectApplyIntrinsic(customDesc.value, val, [depth, opts, inspectFn]);
                    if (typeof custom === "string") return custom;
                    return formatValue(custom, opts, seen, depth, budget);
                } catch (err) {
                    let message;
                    try {
                        message = stringCoerce(err && err.message ? err.message : err);
                    } catch {
                        message = "Error";
                    }
                    return `<Inspection threw (${message})>`;
                }
            }
        }

        if (utilTypesMod.isDate(val)) {
            const ms = dateGetTime(val);
            if (bootNumberIsNaN(ms)) return "Invalid Date";
            try {
                return dateToISOString(val);
            } catch {
                return "Invalid Date";
            }
        }
        if (utilTypesMod.isRegExp(val)) {
            return `/${regExpSource(val)}/${readRegExpInternalFlags(val)}`;
        }
        if (utilTypesMod.isNativeError(val)) {
            const rawName = readErrorStringField(val, "name");
            const rawMessage = readErrorStringField(val, "message");
            const rawStack = readErrorStringField(val, "stack");
            const name = escapeInspectString(
                typeof rawName === "string" && rawName.length > 0 ? rawName : "Error",
            );
            const message = typeof rawMessage === "string" ? escapeInspectString(rawMessage) : "";
            const stack = typeof rawStack === "string" ? escapeInspectString(rawStack) : "";
            const header = message.length > 0 ? `${name}: ${message}` : name;
            if (stack.length > 0) {
                if (stack.startsWith(header)) return stack;
                return `${header}\n${stack}`;
            }
            return header;
        }
        if (utilTypesMod.isPromise(val)) {
            return "Promise { <pending> }";
        }
        {
            const bufView = readViewSlice(val);
            if (bufView !== null && val instanceof Buffer) {
                const maxArr = opts.maxArrayLength ?? 50;
                const hexBytes = [];
                const limit = utilMathMin(bufView.length, maxArr);
                for (let i = 0; i < limit; i++) {
                    hexBytes.push(bufView[i].toString(16).padStart(2, "0"));
                }
                const more = bufView.length > limit ? ` ... ${bufView.length - limit} more bytes` : "";
                return `<Buffer ${hexBytes.join(" ")}${more}>`;
            }
        }

        const maxDepth = opts.depth === null ? Infinity : (opts.depth ?? 2);
        const ctorName = safeCtorName(val);

        if (depth >= maxDepth) {
            if (arrayIsArray(val)) return "[Array]";
            if (utilTypesMod.isMap(val)) return `Map(${mapSize(val)}) [Object]`;
            if (utilTypesMod.isSet(val)) return `Set(${setSize(val)}) [Object]`;
            return ctorName && ctorName !== "Object" ? `[${ctorName}]` : "[Object]";
        }

        const id = seen.size + 1;
        seen.set(val, id);
        try {
            if (arrayIsArray(val)) {
                let length = 0;
                try {
                    length = val.length;
                } catch {
                    length = 0;
                }
                if (length === 0) return "[]";
                const maxArr = opts.maxArrayLength ?? 100;
                const limit = utilMathMin(length, maxArr);
                const items = [];
                for (let i = 0; i < limit; i++) {
                    let desc;
                    try {
                        desc = getOwnPropertyDescriptor(val, i);
                    } catch {
                        items.push("<Inspection threw>");
                        continue;
                    }
                    if (desc === undefined) {
                        items.push("<1 empty item>");
                    } else {
                        items.push(formatPropertyFromDescriptor(desc, val, opts, seen, depth + 1, budget));
                    }
                }
                if (length > limit) {
                    items.push(`... ${length - limit} more item${length - limit === 1 ? "" : "s"}`);
                }
                return `[ ${items.join(", ")} ]`;
            }

            if (utilTypesMod.isSet(val)) {
                const size = setSize(val);
                if (size === 0) return "Set(0) {}";
                const items = [];
                const setLimit = opts.maxArrayLength ?? 100;
                setForEach(val, (item) => {
                    if (items.length >= setLimit) return;
                    if (budget && budget.nodes > INSPECT_MAX_NODES) return;
                    items.push(formatValue(item, opts, seen, depth + 1, budget));
                });
                const setMore = size > items.length ? ` ... ${size - items.length} more items` : "";
                return `Set(${size}) { ${items.join(", ")}${items.length > 0 && setMore ? "," : ""}${setMore} }`;
            }

            if (utilTypesMod.isMap(val)) {
                const size = mapSize(val);
                if (size === 0) return "Map(0) {}";
                const items = [];
                const mapLimit = opts.maxArrayLength ?? 100;
                mapForEach(val, (v, k) => {
                    if (items.length >= mapLimit) return;
                    if (budget && budget.nodes > INSPECT_MAX_NODES) return;
                    items.push(`${formatValue(k, opts, seen, depth + 1, budget)} => ${formatValue(v, opts, seen, depth + 1, budget)}`);
                });
                const mapMore = size > items.length ? ` ... ${size - items.length} more items` : "";
                return `Map(${size}) { ${items.join(", ")}${items.length > 0 && mapMore ? "," : ""}${mapMore} }`;
            }

            let keys;
            let syms;
            try {
                keys = opts.showHidden ? utilObjectGetOwnPropertyNames(val) : objectKeys(val);
            } catch {
                return "[Object: unreadable]";
            }
            if (opts.sorted) {
                bootArraySort(keys, typeof opts.sorted === "function" ? opts.sorted : undefined);
            }
            try {
                syms = utilObjectGetOwnPropertySymbols(val).filter((s) => {
                    if (opts.showHidden) return true;
                    const desc = getOwnPropertyDescriptor(val, s);
                    return desc !== undefined && desc.enumerable;
                });
            } catch {
                syms = [];
            }
            const parts = [];
            const keyLimit = opts.maxArrayLength ?? 100;
            const keyCount = keys.length > keyLimit ? keyLimit : keys.length;
            for (let i = 0; i < keyCount; i++) {
                const k = keys[i];
                const keyStr = /^[a-zA-Z_$][a-zA-Z0-9_$]*$/.test(k)
                    ? k
                    : `'${escapeInspectString(k)}'`;
                const desc = findDataDescriptor(val, k);
                if (desc === undefined) continue;
                parts.push(`${keyStr}: ${formatPropertyFromDescriptor(desc, val, opts, seen, depth + 1, budget)}`);
            }
            for (let i = 0; i < syms.length && parts.length < keyLimit + 100; i++) {
                const s = syms[i];
                const desc = findDataDescriptor(val, s);
                if (desc === undefined) continue;
                let symText;
                try {
                    symText = escapeInspectString(symbolToString(s));
                } catch {
                    symText = "Symbol()";
                }
                parts.push(`${symText}: ${formatPropertyFromDescriptor(desc, val, opts, seen, depth + 1, budget)}`);
            }
            const prefix = ctorName && ctorName !== "Object" ? `${ctorName} ` : "";
            const keyMore = keys.length > keyCount ? ` ... ${keys.length - keyCount} more keys` : "";
            return parts.length === 0 ? `${prefix}{}` : `${prefix}{ ${parts.join(", ")}${keyMore ? "," : ""}${keyMore} }`;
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
                showHidden: !!showHiddenOrOpts,
                depth: depth === undefined ? 2 : depth,
                colors: !!color,
            };
        }
        try {
            return formatValue(object, opts, new makeMap(), 0, { nodes: 0 });
        } catch (err) {
            let message;
            try {
                message = stringCoerce(err && err.message ? err.message : err);
            } catch {
                message = "Error";
            }
            return `<Inspection threw (${message})>`;
        }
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
                        replacement = stringCoerce(args[i++]);
                        break;
                    case 100: { // %d
                        const v = args[i++];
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
                        const v = args[i++];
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
                        const v = args[i++];
                        if (typeof v === "symbol") {
                            replacement = "NaN";
                        } else {
                            const n = parseFloat(v);
                            replacement = utilObjectIs(n, -0) ? "-0" : stringCoerce(n);
                        }
                        break;
                    }
                    case 106: // %j
                        try {
                            replacement = jsonStringify(args[i++]);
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
            return new utilPromiseCtor((resolve, reject) => {
                args.push((err, ...values) => {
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
        objectDefineProperty(fn, promisifyCustomSymbol, {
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
            utilPromiseCtor.resolve()
                .then(() => reflectApplyIntrinsic(original, this, args))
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
        utilObjectSetPrototypeOf(callbackified, getPrototypeOf(original));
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
            return reflectApplyIntrinsic(fn, this, args);
        }
        utilObjectSetPrototypeOf(deprecated, getPrototypeOf(fn));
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
        objectDefineProperty(ctor, "super_", {
            value: superCtor,
            writable: true,
            configurable: true,
        });
        utilObjectSetPrototypeOf(ctor.prototype, superCtor.prototype);
    }

    function parseArgsFn(config = {}) {
        if (config === null || typeof config !== "object") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "config must be an object");
        }
        const args = config.args !== undefined ? bootArrayFrom(config.args) : processMod.argv.slice(2);
        const options = config.options && typeof config.options === "object" ? config.options : {};
        const strict = config.strict !== undefined ? !!config.strict : true;
        const allowPositionals = config.allowPositionals !== undefined ? !!config.allowPositionals : !strict;
        const allowNegative = !!config.allowNegative;
        const returnTokens = !!config.tokens;

        const shortMap = new makeMap();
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
            const arg = stringCoerce(args[i]);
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
                        recordOption(longName, rawName, i, stringCoerce(args[++i]), false);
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
                        recordOption(name, `-${ch}`, i, stringCoerce(args[++i]), false);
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
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", `Unknown style format: ${stringCoerce(name)}`);
            }
            result = `\x1b[${pair[0]}m${result}\x1b[${pair[1]}m`;
        }
        return result;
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
            if (end > start) parts.push(stringSlice(str, start, end));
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
                    if (next >= 0x20 && next <= 0x7e) {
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
        return parts.join("");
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
        const target = stringCoerce(section).toUpperCase();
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
    });
