    // -------------------------------------------------------------------------
    // node:assert & node:assert/strict
    // -------------------------------------------------------------------------
    const assertObjectIs = Object.is;
    const assertObjectToString = bootProtos.objectToString;
    const assertStringCoerce = stringCoerce;
    const assertErrorCtor = makeError;
    const assertRegExpCtor = RegExp;
    const assertGetOwnPropertySymbols = Object.getOwnPropertySymbols;
    const assertErrorCtors = bootProtos.cloneErrorCtors;
    function assertInspect(value) {
        try {
            return inspectFn(value, {
                __proto__: null,
                customInspect: false,
                getters: false,
                depth: 8,
                maxArrayLength: 100,
                maxStringLength: 1000,
                sorted: true,
            });
        } catch {
            return inspectFn(value, {
                __proto__: null,
                customInspect: false,
                getters: false,
                depth: 8,
                maxArrayLength: 100,
                maxStringLength: 1000,
            });
        }
    }

    function truncateAssertionSide(text) {
        return text.length > 512 ? `${stringSlice(text, 0, 512)}...` : text;
    }

    function safeStringCoerce(val) {
        try {
            return assertStringCoerce(val);
        } catch {
            return assertInspect(val);
        }
    }

    class AssertionErrorImpl extends assertErrorCtor {
        constructor(options = {}) {
            const opts = options && typeof options === "object" ? options : {};
            const messageOpt = ownOpt(opts, "message");
            const operatorOpt = ownOpt(opts, "operator");
            const actualOpt = ownOpt(opts, "actual");
            const expectedOpt = ownOpt(opts, "expected");
            const generated = messageOpt === undefined;
            const op = operatorOpt === undefined ? "" : assertStringCoerce(operatorOpt);
            let msg;
            if (messageOpt !== undefined) {
                msg = assertStringCoerce(messageOpt);
            } else if (op === "fail") {
                msg = "Failed";
            } else {
                msg = `${truncateAssertionSide(assertInspect(actualOpt))} ${op || "=="} ${truncateAssertionSide(assertInspect(expectedOpt))}`;
            }
            super(msg);
            const nameDesc = objectCreate(null);
            nameDesc.value = "AssertionError";
            nameDesc.writable = true;
            nameDesc.enumerable = false;
            nameDesc.configurable = true;
            objectDefineProperty(this, "name", nameDesc);
            this.code = "ERR_ASSERTION";
            this.actual = actualOpt;
            this.expected = expectedOpt;
            this.operator = op;
            this.generatedMessage = generated;
            this.diff = ownOpt(opts, "diff");
            if (bootErrorCaptureStackTrace !== null && typeof ownOpt(opts, "stackStartFn") === "function") {
                bootErrorCaptureStackTrace(this, ownOpt(opts, "stackStartFn"));
            }
        }

        toString() {
            return `${this.name} [${this.code}]: ${this.message}`;
        }
    }

    function AssertionError(options) {
        if (!new.target) {
            throw makeNodeError(
                makeTypeError,
                "ERR_CONSTRUCT_CALL_REQUIRED",
                "AssertionError must be called with new",
            );
        }
        return new AssertionErrorImpl(options);
    }
    AssertionError.prototype = AssertionErrorImpl.prototype;

    function innerFail(actual, expected, message, operator, stackStartFn) {
        if (message instanceof assertErrorCtor) {
            throw message;
        }
        throw new AssertionError({
            message,
            actual,
            expected,
            operator,
            stackStartFn,
        });
    }

    function okAssert(value, message) {
        if (!value) {
            innerFail(value, true, message === undefined ? "The expression evaluated to a falsy value" : message, "==", okAssert);
        }
    }

    function assertMinArgs(argsLength) {
        if (argsLength < 2) {
            throw makeNodeError(
                makeTypeError,
                "ERR_MISSING_ARGS",
                "The \"actual\" and \"expected\" arguments must be specified",
            );
        }
    }

    function strictEqualAssert(actual, expected, message) {
        assertMinArgs(arguments.length);
        if (!assertObjectIs(actual, expected)) {
            innerFail(actual, expected, message, "strictEqual", strictEqualAssert);
        }
    }

    function notStrictEqualAssert(actual, expected, message) {
        assertMinArgs(arguments.length);
        if (assertObjectIs(actual, expected)) {
            innerFail(actual, expected, message, "notStrictEqual", notStrictEqualAssert);
        }
    }

    function looseEqualAssert(actual, expected, message) {
        assertMinArgs(arguments.length);
        if (actual != expected && !(bootNumberIsNaN(actual) && bootNumberIsNaN(expected))) {
            innerFail(actual, expected, message, "==", looseEqualAssert);
        }
    }

    function notLooseEqualAssert(actual, expected, message) {
        assertMinArgs(arguments.length);
        if (actual == expected || (bootNumberIsNaN(actual) && bootNumberIsNaN(expected))) {
            innerFail(actual, expected, message, "!=", notLooseEqualAssert);
        }
    }

    function deepEqualAssert(actual, expected, message) {
        assertMinArgs(arguments.length);
        if (!isDeepLooseEqual(actual, expected)) {
            innerFail(actual, expected, message, "deepEqual", deepEqualAssert);
        }
    }

    function notDeepEqualAssert(actual, expected, message) {
        assertMinArgs(arguments.length);
        if (isDeepLooseEqual(actual, expected)) {
            innerFail(actual, expected, message, "notDeepEqual", notDeepEqualAssert);
        }
    }

    function deepStrictEqualAssert(actual, expected, message) {
        assertMinArgs(arguments.length);
        if (!isDeepStrictEqual(actual, expected)) {
            innerFail(actual, expected, message, "deepStrictEqual", deepStrictEqualAssert);
        }
    }

    function notDeepStrictEqualAssert(actual, expected, message) {
        assertMinArgs(arguments.length);
        if (isDeepStrictEqual(actual, expected)) {
            innerFail(actual, expected, message, "notDeepStrictEqual", notDeepStrictEqualAssert);
        }
    }

    function isErrorConstructor(expected) {
        if (typeof expected !== "function") return false;
        let ctor = expected;
        let guard = 0;
        try {
            while (typeof ctor === "function" && guard++ < 64) {
                if (
                    ctor === makeError ||
                    ctor === makeTypeError ||
                    ctor === makeRangeError ||
                    ctor === assertErrorCtors.SyntaxError ||
                    ctor === assertErrorCtors.ReferenceError ||
                    ctor === assertErrorCtors.EvalError ||
                    ctor === assertErrorCtors.URIError
                ) {
                    return true;
                }
                ctor = getPrototypeOf(ctor);
            }
        } catch {
            return true;
        }
        let proto;
        try {
            proto = expected.prototype;
        } catch {
            return true;
        }
        if (proto === null || (typeof proto !== "object" && typeof proto !== "function")) {
            return false;
        }
        const toTag = assertObjectToString;
        let cur = proto;
        guard = 0;
        try {
            while (cur !== null && guard++ < 32) {
                if (typeof makeError.isError === "function") {
                    try {
                        if (makeError.isError(cur)) return true;
                    } catch {
                        return true;
                    }
                }
                if (toTag(cur) === "[object Error]") return true;
                const nameDesc = getOwnPropertyDescriptor(cur, "name");
                const messageDesc = getOwnPropertyDescriptor(cur, "message");
                if (
                    nameDesc &&
                    hasOwn(nameDesc, "value") &&
                    nameDesc.value === "Error" &&
                    messageDesc &&
                    hasOwn(messageDesc, "value") &&
                    typeof messageDesc.value === "string"
                ) {
                    return true;
                }
                cur = getPrototypeOf(cur);
            }
        } catch {
            return true;
        }
        return false;
    }

    function expectedExceptionMatches(actual, expected, validatorOut) {
        if (expected === undefined) return true;
        if (expected instanceof assertRegExpCtor) {
            return bootProtos.regExpTest(expected, safeStringCoerce(actual instanceof assertErrorCtor ? actual.message : actual));
        }
        if (typeof expected === "function") {
            if (expected.prototype !== undefined) {
                try {
                    if (actual instanceof expected) return true;
                } catch {
                    // fall through to class/predicate handling
                }
            }
            if (isErrorConstructor(expected)) return false;
            const validatorResult = expected(actual);
            if (validatorOut) validatorOut.result = validatorResult;
            return validatorResult === true;
        }
        if (typeof expected === "object" && expected !== null) {
            if (actual === null || typeof actual !== "object") return false;
            const keys = objectKeys(expected);
            if (expected instanceof assertErrorCtor) {
                if (bootProtos.arrayIndexOfIntrinsic(keys, "name") === -1) bootProtos.arrayPushIntrinsic(keys, "name");
                if (bootProtos.arrayIndexOfIntrinsic(keys, "message") === -1) bootProtos.arrayPushIntrinsic(keys, "message");
            }
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                const expVal = expected[k];
                const actVal = actual[k];
                if (expVal instanceof assertRegExpCtor) {
                    if (!bootProtos.regExpTest(expVal, safeStringCoerce(actVal))) return false;
                } else if (!isDeepStrictEqual(actVal, expVal)) {
                    return false;
                }
            }
            return true;
        }
        return false;
    }

    function validateErrorMatcher(error, message) {
        if (error === undefined || error === null) return;
        if (typeof error === "string") {
            if (message !== undefined) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_TYPE",
                    "The \"error\" argument must be of type function or an instance of Error, RegExp, or Object",
                );
            }
            return;
        }
        if (typeof error === "function") return;
        if (typeof error === "object") {
            if (
                !(error instanceof assertErrorCtor)
                && !(error instanceof assertRegExpCtor)
                && objectKeys(error).length === 0
            ) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_ARG_VALUE",
                    "The argument 'error' may not be an empty object",
                );
            }
            return;
        }
        throw makeNodeError(
            makeTypeError,
            "ERR_INVALID_ARG_TYPE",
            "The \"error\" argument must be of type function or an instance of Error, RegExp, or Object",
        );
    }

    function operatorForStackFn(stackStartFn) {
        try {
            if (stackStartFn === throwsAssert) return "throws";
            if (stackStartFn === doesNotThrowAssert) return "doesNotThrow";
        } catch {
            // fall through
        }
        return stackStartFn && stackStartFn.name ? stackStartFn.name : "throws";
    }

    function expectedMismatchError(actual, expected, operator, stackStartFn, validatorOut, customMessage) {
        let msg = customMessage;
        if (msg === undefined) {
            const actualMessage = actual instanceof assertErrorCtor
                ? actual.message
                : safeStringCoerce(actual);
            if (expected instanceof assertRegExpCtor) {
                msg = `The error is expected to match "${safeStringCoerce(expected)}". Received "${actualMessage}"`;
            } else if (typeof expected === "function" && isErrorConstructor(expected)) {
                const expectedName = expected.name || "Error";
                let actualName = "Error";
                try {
                    if (actual && actual.constructor && typeof actual.constructor.name === "string") {
                        actualName = actual.constructor.name;
                    }
                } catch { /* keep default */ }
                msg = `The error is expected to be an instance of "${expectedName}". Received "${actualName}"\n\nError message:\n\n${actualMessage}`;
            } else if (typeof expected === "function") {
                const received = validatorOut ? validatorOut.result : undefined;
                msg = `The validation function is expected to return "true". Received ${truncateAssertionSide(assertInspect(received))}`;
            } else {
                msg = `The error is expected to match properties ${truncateAssertionSide(assertInspect(expected))}. Received ${truncateAssertionSide(assertInspect(actual))}`;
            }
        }
        return new AssertionError({
            actual,
            expected,
            operator,
            message: msg,
            stackStartFn,
        });
    }

    function throwAmbiguousString(error) {
        throw makeNodeError(
            makeTypeError,
            "ERR_AMBIGUOUS_ARGUMENT",
            "The \"error/message\" argument is ambiguous. The error message is identical to the message.",
        );
    }

    function expectsError(stackStartFn, fn, error, message) {
        if (typeof fn !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"fn\" argument must be of type function");
        }
        validateErrorMatcher(error, message);
        let actualError = null;
        let threw = false;
        let errMatcher = error;
        let msg = message;
        if (typeof error === "string") {
            msg = error;
            errMatcher = undefined;
        }
        try {
            fn();
        } catch (err) {
            threw = true;
            actualError = err;
        }
        const operator = operatorForStackFn(stackStartFn);
        if (!threw) {
            innerFail(undefined, errMatcher, msg || "Missing expected exception.", operator, stackStartFn);
        }
        if (
            typeof error === "string"
            && message === undefined
            && actualError instanceof assertErrorCtor
            && actualError.message === error
        ) {
            throwAmbiguousString(error);
        }
        if (errMatcher !== undefined && errMatcher !== null) {
            const validatorOut = {};
            if (!expectedExceptionMatches(actualError, errMatcher, validatorOut)) {
                throw expectedMismatchError(actualError, errMatcher, operator, stackStartFn, validatorOut, msg);
            }
        }
    }

    function expectsNoError(stackStartFn, fn, error, message) {
        if (typeof fn !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"fn\" argument must be of type function");
        }
        validateErrorMatcher(error, message);
        let errMatcher = error;
        let msg = message;
        if (typeof error === "string") {
            msg = error;
            errMatcher = undefined;
        }
        try {
            fn();
        } catch (err) {
            const operator = operatorForStackFn(stackStartFn);
            if (
                typeof error === "string"
                && message === undefined
                && err instanceof assertErrorCtor
                && err.message === error
            ) {
                throwAmbiguousString(error);
            }
            if (errMatcher === undefined || errMatcher === null || expectedExceptionMatches(err, errMatcher)) {
                innerFail(err, undefined, msg || `Got unwanted exception: ${err && err.message ? err.message : safeStringCoerce(err)}`, operator, stackStartFn);
            }
            throw err;
        }
    }

    function throwsAssert(fn, error, message) {
        expectsError(throwsAssert, fn, error, message);
    }

    function doesNotThrowAssert(fn, error, message) {
        expectsNoError(doesNotThrowAssert, fn, error, message);
    }

    function waitForActual(fnOrPromise) {
        if (typeof fnOrPromise === "function") {
            const result = fnOrPromise();
            if (
                result === null
                || (typeof result !== "object" && typeof result !== "function")
                || typeof result.then !== "function"
                || typeof result.catch !== "function"
            ) {
                throw makeNodeError(
                    makeTypeError,
                    "ERR_INVALID_RETURN_VALUE",
                    "Expected `fn` to return a promise",
                );
            }
            return result;
        }
        if (
            fnOrPromise !== null
            && (typeof fnOrPromise === "object" || typeof fnOrPromise === "function")
            && typeof fnOrPromise.then === "function"
            && typeof fnOrPromise.catch === "function"
        ) {
            return fnOrPromise;
        }
        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"fn\" argument must be of type function or Promise");
    }

    async function rejectsAssert(fnOrPromise, error, message) {
        validateErrorMatcher(error, message);
        let errMatcher = error;
        let msg = message;
        if (typeof error === "string") {
            msg = error;
            errMatcher = undefined;
        }
        const promise = waitForActual(fnOrPromise);
        let rejected = false;
        let actualError;
        try {
            await promise;
        } catch (err) {
            rejected = true;
            actualError = err;
        }
        if (!rejected) {
            innerFail(undefined, errMatcher, msg || "Missing expected rejection.", "rejects", rejectsAssert);
        }
        if (
            typeof error === "string"
            && message === undefined
            && actualError instanceof assertErrorCtor
            && actualError.message === error
        ) {
            throwAmbiguousString(error);
        }
        if (errMatcher !== undefined && errMatcher !== null) {
            const validatorOut = {};
            if (!expectedExceptionMatches(actualError, errMatcher, validatorOut)) {
                throw expectedMismatchError(actualError, errMatcher, "rejects", rejectsAssert, validatorOut, msg);
            }
        }
    }

    async function doesNotRejectAssert(fnOrPromise, error, message) {
        validateErrorMatcher(error, message);
        let errMatcher = error;
        let msg = message;
        if (typeof error === "string") {
            msg = error;
            errMatcher = undefined;
        }
        const promise = waitForActual(fnOrPromise);
        try {
            await promise;
        } catch (err) {
            if (
                typeof error === "string"
                && message === undefined
                && err instanceof assertErrorCtor
                && err.message === error
            ) {
                throwAmbiguousString(error);
            }
            if (errMatcher === undefined || errMatcher === null || expectedExceptionMatches(err, errMatcher)) {
                innerFail(err, undefined, msg || `Got unwanted rejection: ${err && err.message ? err.message : safeStringCoerce(err)}`, "doesNotReject", doesNotRejectAssert);
            }
            throw err;
        }
    }

    function matchAssert(string, regexp, message) {
        if (!(regexp instanceof assertRegExpCtor)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"regexp\" argument must be an instance of RegExp");
        }
        if (typeof string !== "string") {
            innerFail(string, regexp, message || `The "string" argument must be of type string. Received type ${typeof string} (${truncateAssertionSide(assertInspect(string))})`, "match", matchAssert);
        }
        if (!bootProtos.regExpTest(regexp, string)) {
            innerFail(string, regexp, message || `The input did not match the regular expression ${regexp}`, "match", matchAssert);
        }
    }

    function doesNotMatchAssert(string, regexp, message) {
        if (!(regexp instanceof assertRegExpCtor)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"regexp\" argument must be an instance of RegExp");
        }
        if (typeof string !== "string") {
            innerFail(string, regexp, message || `The "string" argument must be of type string. Received type ${typeof string} (${truncateAssertionSide(assertInspect(string))})`, "doesNotMatch", doesNotMatchAssert);
        }
        if (bootProtos.regExpTest(regexp, string)) {
            innerFail(string, regexp, message || `The input was expected to not match the regular expression ${regexp}`, "doesNotMatch", doesNotMatchAssert);
        }
    }

    function ifErrorAssert(value) {
        if (value !== null && value !== undefined) {
            let msg = "ifError got unwanted exception: ";
            if (typeof value === "object" && typeof value.message === "string") {
                msg += value.message;
            } else {
                msg += truncateAssertionSide(assertInspect(value));
            }
            const err = new AssertionError({
                actual: value,
                expected: null,
                operator: "ifError",
                message: msg,
                stackStartFn: ifErrorAssert,
            });
            err.cause = value;
            throw err;
        }
    }

    function failAssert(message) {
        if (message instanceof assertErrorCtor) throw message;
        innerFail(undefined, undefined, message === undefined ? "Failed" : assertStringCoerce(message), "fail", failAssert);
    }

    // Brand-check helpers (internal-slot based, never spoofable instanceof
    // on the expected side alone).
    function assertIsMapBrand(value) {
        if (value === null || typeof value !== "object") return false;
        try { bootProtos.mapSizeGet(value); return true; } catch { return false; }
    }
    function assertIsSetBrand(value) {
        if (value === null || typeof value !== "object") return false;
        try { bootProtos.setSizeGet(value); return true; } catch { return false; }
    }
    function assertIsDateBrand(value) {
        if (value === null || typeof value !== "object") return false;
        try { bootProtos.dateGetTimeIntrinsic(value); return true; } catch { return false; }
    }
    function assertIsRegExpBrand(value) {
        if (value === null || typeof value !== "object") return false;
        try { bootProtos.regExpSourceGet(value); return true; } catch { return false; }
    }
    const assertNumValueOf = bootProtos.numberValueOfIntrinsic;
    const assertStrValueOf = bootProtos.stringValueOfIntrinsic;
    const assertBoolValueOf = bootProtos.booleanValueOfIntrinsic;
    const assertSymValueOf = bootProtos.symbolValueOfIntrinsic;
    const assertBigIntValueOf = bootProtos.bigintValueOfIntrinsic;
    function assertBoxedKind(value) {
        try { return { kind: "number", value: assertNumValueOf(value) }; } catch { /* not number */ }
        try { return { kind: "string", value: assertStrValueOf(value) }; } catch { /* not string */ }
        try { return { kind: "boolean", value: assertBoolValueOf(value) }; } catch { /* not boolean */ }
        try { return { kind: "symbol", value: assertSymValueOf(value) }; } catch { /* not symbol */ }
        try { return { kind: "bigint", value: assertBigIntValueOf(value) }; } catch { /* not bigint */ }
        return null;
    }
    let cachedAssertUtilTypes = undefined;
    function getAssertUtilTypes() {
        if (cachedAssertUtilTypes !== undefined) return cachedAssertUtilTypes;
        cachedAssertUtilTypes = null;
        try {
            if (typeof utilTypesMod !== "undefined" && utilTypesMod !== null) {
                cachedAssertUtilTypes = utilTypesMod;
            } else if (typeof deps !== "undefined" && deps && typeof deps._getBuiltin === "function") {
                cachedAssertUtilTypes = deps._getBuiltin("node:util/types");
            }
        } catch {
            cachedAssertUtilTypes = null;
        }
        return cachedAssertUtilTypes;
    }
    function assertIsNativeErrorBrand(value) {
        if (value === null || typeof value !== "object") return false;
        const types = getAssertUtilTypes();
        if (types && typeof types.isNativeError === "function") {
            try { return !!types.isNativeError(value); } catch { return false; }
        }
        try { return assertObjectToString(value) === "[object Error]"; } catch { return false; }
    }
    function isAssertProxy(value) {
        try {
            return typeof host.utilIsProxy === "function" && !!host.utilIsProxy(value);
        } catch {
            return false;
        }
    }
    const assertMapEntriesFn = bootProtos.mapEntriesIntrinsic;
    const assertSetValuesFn = bootProtos.setValuesIntrinsic;
    const assertArrayPush = bootProtos.arrayPushIntrinsic;
    function collectMapEntries(map) {
        const out = [];
        const iter = assertMapEntriesFn(map);
        for (;;) {
            const step = bootProtos.mapIterProtoNext(iter);
            if (step.done) break;
            assertArrayPush(out, step.value);
        }
        return out;
    }
    function collectSetValues(set) {
        const out = [];
        const iter = assertSetValuesFn(set);
        for (;;) {
            const step = bootProtos.setIterProtoNext(iter);
            if (step.done) break;
            assertArrayPush(out, step.value);
        }
        return out;
    }

    function isPartialDeepEqual(actual, expected, seen, ctx) {
        if (ctx === undefined || ctx === null) {
            ctx = { doneMemos: new makeWeakMap(), depth: 0, nodes: 0, doneCount: 0 };
        }
        if (assertObjectIs(actual, expected)) return true;
        if (
            actual === null || expected === null
            || typeof actual !== "object" || typeof expected !== "object"
        ) {
            return false;
        }
        if (isAssertProxy(actual) || isAssertProxy(expected)) return false;
        const trackable = ctx.doneMemos !== undefined;
        if (trackable) {
            const doneSet = weakMapGet(ctx.doneMemos, actual);
            if (doneSet !== undefined && bootProtos.setHasIntrinsic(doneSet, expected)) return true;
        }
        if (ctx.depth > 10000) throw new makeRangeError("Maximum deep equality depth exceeded");
        ctx.nodes += 1;
        if (ctx.nodes > 1000000) throw new makeRangeError("Maximum deep equality depth exceeded");
        // Coinductive seen-stack of {a, b, tainted} frames.
        for (let si = 0; si < seen.length; si++) {
            if (seen[si].a === actual && seen[si].b === expected) {
                for (let fi = 0; fi < seen.length; fi++) seen[fi].tainted = true;
                return true;
            }
        }
        const frame = { a: actual, b: expected, tainted: false };
        const seenIndex = seen.length;
        assertArrayPush(seen, frame);
        ctx.depth += 1;
        let result;
        try {
            result = isPartialDeepEqualInner(actual, expected, seen, ctx);
        } finally {
            ctx.depth -= 1;
            seen.length = seenIndex;
        }
        if (result && trackable && !frame.tainted && ctx.doneCount < 65536) {
            let doneSet = weakMapGet(ctx.doneMemos, actual);
            if (doneSet === undefined) {
                doneSet = new makeSet();
                weakMapSet(ctx.doneMemos, actual, doneSet);
            }
            if (!bootProtos.setHasIntrinsic(doneSet, expected)) {
                bootProtos.setAddIntrinsic(doneSet, expected);
                ctx.doneCount += 1;
            }
        }
        return result;
    }

    function isPartialDeepEqualInner(actual, expected, seen, ctx) {
        // Boxed primitives: both must be the same kind with equal value.
        const boxedExpected = assertBoxedKind(expected);
        const boxedActual = assertBoxedKind(actual);
        if (boxedExpected !== null || boxedActual !== null) {
            if (boxedExpected === null || boxedActual === null) return false;
            if (boxedExpected.kind !== boxedActual.kind) return false;
            return assertObjectIs(boxedActual.value, boxedExpected.value);
        }
        // Non-plain structures delegate to full strict equality, except
        // Map/Set which are subset-matched below.
        const expectedIsMap = assertIsMapBrand(expected);
        const expectedIsSet = assertIsSetBrand(expected);
        if (expectedIsMap || expectedIsSet) {
            if (expectedIsMap && !assertIsMapBrand(actual)) return false;
            if (expectedIsSet && !assertIsSetBrand(actual)) return false;
            if (expectedIsMap) {
                const actualEntries = collectMapEntries(actual);
                const expectedEntries = collectMapEntries(expected);
                if (expectedEntries.length > actualEntries.length) return false;
                const used = new makeUint8Array(actualEntries.length);
                for (let ei = 0; ei < expectedEntries.length; ei++) {
                    const eKey = expectedEntries[ei][0];
                    const eVal = expectedEntries[ei][1];
                    let matched = false;
                    for (let ai = 0; ai < actualEntries.length; ai++) {
                        if (used[ai]) continue;
                        if (isPartialDeepEqual(actualEntries[ai][0], eKey, seen, ctx)
                            && isPartialDeepEqual(actualEntries[ai][1], eVal, seen, ctx)) {
                            used[ai] = 1;
                            matched = true;
                            break;
                        }
                    }
                    if (!matched) return false;
                }
                return true;
            }
            // Set subset match.
            const actualValues = collectSetValues(actual);
            const expectedValues = collectSetValues(expected);
            if (expectedValues.length > actualValues.length) return false;
            const usedSet = new makeUint8Array(actualValues.length);
            for (let ei = 0; ei < expectedValues.length; ei++) {
                let matched = false;
                for (let ai = 0; ai < actualValues.length; ai++) {
                    if (usedSet[ai]) continue;
                    if (isPartialDeepEqual(actualValues[ai], expectedValues[ei], seen, ctx)) {
                        usedSet[ai] = 1;
                        matched = true;
                        break;
                    }
                }
                if (!matched) return false;
            }
            return true;
        }
        if (assertIsMapBrand(actual) || assertIsSetBrand(actual)) return false;
        // Errors/Dates/RegExps/TypedArrays/ArrayBuffers: require both sides
        // to really be that brand, then full strict equality.
        const expectedSpecial = assertIsDateBrand(expected) || assertIsRegExpBrand(expected)
            || assertIsNativeErrorBrand(expected)
            || isRealArrayBuffer(expected) || readViewSlice(expected) !== null;
        const actualSpecial = assertIsDateBrand(actual) || assertIsRegExpBrand(actual)
            || assertIsNativeErrorBrand(actual)
            || isRealArrayBuffer(actual) || readViewSlice(actual) !== null;
        if (expectedSpecial || actualSpecial) {
            if (!expectedSpecial || !actualSpecial) return false;
            return isDeepStrictEqual(actual, expected);
        }
        const actualIsArray = arrayIsArray(actual);
        const expectedIsArray = arrayIsArray(expected);
        if (expectedIsArray) {
            if (!actualIsArray) return false;
            const actualLength = actual.length;
            const expectedLength = expected.length;
            if (expectedLength > actualLength) return false;
            // Ordered subsequence match over snapshotted lengths, with
            // own-key (sparse-aware) iteration of the expected side.
            let cursor = 0;
            for (let i = 0; i < expectedLength; i++) {
                if (!hasOwn(expected, i)) continue;
                const expectedItem = expected[i];
                let matched = false;
                for (let j = cursor; j < actualLength; j++) {
                    if (!hasOwn(actual, j)) continue;
                    const actualItem = actual[j];
                    if (isPartialDeepEqual(actualItem, expectedItem, seen, ctx)) {
                        cursor = j + 1;
                        matched = true;
                        break;
                    }
                }
                if (!matched) return false;
            }
            // Non-index own keys of the expected array must also match.
            const expectedKeys = objectKeys(expected);
            for (let i = 0; i < expectedKeys.length; i++) {
                const k = expectedKeys[i];
                const idxNum = Number(k);
                if (numberIsInteger(idxNum) && idxNum >= 0 && idxNum < expectedLength && stringCoerce(idxNum) === k) continue;
                if (!hasOwn(actual, k)) return false;
                const eVal = expected[k];
                const aVal = actual[k];
                if (!isPartialDeepEqual(aVal, eVal, seen, ctx)) return false;
            }
            return true;
        }
        if (actualIsArray) return false;
        const expectedKeys = objectKeys(expected);
        for (let i = 0; i < expectedKeys.length; i++) {
            const k = expectedKeys[i];
            if (!hasOwn(actual, k)) return false;
            const eVal = expected[k];
            const aVal = actual[k];
            if (!isPartialDeepEqual(aVal, eVal, seen, ctx)) return false;
        }
        const expectedSyms = assertGetOwnPropertySymbols(expected);
        for (let i = 0; i < expectedSyms.length; i++) {
            const sym = expectedSyms[i];
            const desc = getOwnPropertyDescriptor(expected, sym);
            if (!desc || !desc.enumerable) continue;
            if (!hasOwn(actual, sym)) return false;
            const eVal = expected[sym];
            const aVal = actual[sym];
            if (!isPartialDeepEqual(aVal, eVal, seen, ctx)) return false;
        }
        return true;
    }

    function partialDeepStrictEqualAssert(actual, expected, message) {
        assertMinArgs(arguments.length);
        if (!isPartialDeepEqual(actual, expected, [], null)) {
            innerFail(actual, expected, message, "partialDeepStrictEqual", partialDeepStrictEqualAssert);
        }
    }

    function defineAssertHidden(target, key, value) {
        const desc = objectCreate(null);
        desc.value = value;
        desc.writable = true;
        desc.enumerable = false;
        desc.configurable = true;
        objectDefineProperty(target, key, desc);
    }

    function skipPrototypeStrictEqual(actual, expected) {
        return innerDeepEqual(actual, expected, true, new makeWeakMap(), new makeWeakMap(),
            { stack: [], depth: 0, doneCount: 0, nodes: 0, skipPrototype: true });
    }

    class Assert {
        constructor(options) {
            const opts = options && typeof options === "object" ? options : {};
            const strictMode = Boolean(ownOpt(opts, "strict"));
            defineAssertHidden(this, "_strictAssert", strictMode);
            defineAssertHidden(this, "_skipPrototype", Boolean(ownOpt(opts, "skipPrototype")));
            defineAssertHidden(this, "_diffOption", ownOpt(opts, "diff"));
            defineDataProp(this, "AssertionError", AssertionError);
            defineDataProp(this, "equal", strictMode ? strictEqualAssert : looseEqualAssert);
            defineDataProp(this, "notEqual", strictMode ? notStrictEqualAssert : notLooseEqualAssert);
        }

        // Forward with exact arguments.length preserved so missing-args
        // checks (ERR_MISSING_ARGS) fire identically to the bare functions.
        ok(...args) { return reflectApplyIntrinsic(okAssert, this, args); }
        strictEqual(...args) { return reflectApplyIntrinsic(strictEqualAssert, this, args); }
        notStrictEqual(...args) { return reflectApplyIntrinsic(notStrictEqualAssert, this, args); }
        deepStrictEqual(...args) {
            if (this._skipPrototype) {
                assertMinArgs(args.length);
                if (!skipPrototypeStrictEqual(args[0], args[1])) {
                    innerFail(args[0], args[1], args[2], "deepStrictEqual", deepStrictEqualAssert);
                }
                return undefined;
            }
            return reflectApplyIntrinsic(deepStrictEqualAssert, this, args);
        }
        notDeepStrictEqual(...args) {
            if (this._skipPrototype) {
                assertMinArgs(args.length);
                if (skipPrototypeStrictEqual(args[0], args[1])) {
                    innerFail(args[0], args[1], args[2], "notDeepStrictEqual", notDeepStrictEqualAssert);
                }
                return undefined;
            }
            return reflectApplyIntrinsic(notDeepStrictEqualAssert, this, args);
        }
        deepEqual(...args) {
            if (this._strictAssert) return this.deepStrictEqual(...args);
            return reflectApplyIntrinsic(deepEqualAssert, this, args);
        }
        notDeepEqual(...args) {
            if (this._strictAssert) return this.notDeepStrictEqual(...args);
            return reflectApplyIntrinsic(notDeepEqualAssert, this, args);
        }
        partialDeepStrictEqual(...args) { return reflectApplyIntrinsic(partialDeepStrictEqualAssert, this, args); }
        throws(...args) { return reflectApplyIntrinsic(throwsAssert, this, args); }
        doesNotThrow(...args) { return reflectApplyIntrinsic(doesNotThrowAssert, this, args); }
        rejects(...args) { return reflectApplyIntrinsic(rejectsAssert, this, args); }
        doesNotReject(...args) { return reflectApplyIntrinsic(doesNotRejectAssert, this, args); }
        match(...args) { return reflectApplyIntrinsic(matchAssert, this, args); }
        doesNotMatch(...args) { return reflectApplyIntrinsic(doesNotMatchAssert, this, args); }
        ifError(...args) { return reflectApplyIntrinsic(ifErrorAssert, this, args); }
        fail(...args) { return reflectApplyIntrinsic(failAssert, this, args); }
    }

    function assertStrictCallable(value, message) {
        okAssert(value, message);
    }
    defineDataProp(assertStrictCallable, "AssertionError", AssertionError);
    defineDataProp(assertStrictCallable, "ok", okAssert);
    defineDataProp(assertStrictCallable, "equal", strictEqualAssert);
    defineDataProp(assertStrictCallable, "notEqual", notStrictEqualAssert);
    defineDataProp(assertStrictCallable, "strictEqual", strictEqualAssert);
    defineDataProp(assertStrictCallable, "notStrictEqual", notStrictEqualAssert);
    defineDataProp(assertStrictCallable, "deepEqual", deepStrictEqualAssert);
    defineDataProp(assertStrictCallable, "notDeepEqual", notDeepStrictEqualAssert);
    defineDataProp(assertStrictCallable, "deepStrictEqual", deepStrictEqualAssert);
    defineDataProp(assertStrictCallable, "notDeepStrictEqual", notDeepStrictEqualAssert);
    defineDataProp(assertStrictCallable, "throws", throwsAssert);
    defineDataProp(assertStrictCallable, "doesNotThrow", doesNotThrowAssert);
    defineDataProp(assertStrictCallable, "rejects", rejectsAssert);
    defineDataProp(assertStrictCallable, "doesNotReject", doesNotRejectAssert);
    defineDataProp(assertStrictCallable, "match", matchAssert);
    defineDataProp(assertStrictCallable, "doesNotMatch", doesNotMatchAssert);
    defineDataProp(assertStrictCallable, "ifError", ifErrorAssert);
    defineDataProp(assertStrictCallable, "fail", failAssert);
    defineDataProp(assertStrictCallable, "partialDeepStrictEqual", partialDeepStrictEqualAssert);
    defineDataProp(assertStrictCallable, "Assert", Assert);
    defineDataProp(assertStrictCallable, "strict", assertStrictCallable);

    function assertCallable(value, message) {
        okAssert(value, message);
    }
    defineDataProp(assertCallable, "AssertionError", AssertionError);
    defineDataProp(assertCallable, "ok", okAssert);
    defineDataProp(assertCallable, "equal", looseEqualAssert);
    defineDataProp(assertCallable, "notEqual", notLooseEqualAssert);
    defineDataProp(assertCallable, "strictEqual", strictEqualAssert);
    defineDataProp(assertCallable, "notStrictEqual", notStrictEqualAssert);
    defineDataProp(assertCallable, "deepEqual", deepEqualAssert);
    defineDataProp(assertCallable, "notDeepEqual", notDeepEqualAssert);
    defineDataProp(assertCallable, "deepStrictEqual", deepStrictEqualAssert);
    defineDataProp(assertCallable, "notDeepStrictEqual", notDeepStrictEqualAssert);
    defineDataProp(assertCallable, "throws", throwsAssert);
    defineDataProp(assertCallable, "doesNotThrow", doesNotThrowAssert);
    defineDataProp(assertCallable, "rejects", rejectsAssert);
    defineDataProp(assertCallable, "doesNotReject", doesNotRejectAssert);
    defineDataProp(assertCallable, "match", matchAssert);
    defineDataProp(assertCallable, "doesNotMatch", doesNotMatchAssert);
    defineDataProp(assertCallable, "ifError", ifErrorAssert);
    defineDataProp(assertCallable, "fail", failAssert);
    defineDataProp(assertCallable, "partialDeepStrictEqual", partialDeepStrictEqualAssert);
    defineDataProp(assertCallable, "Assert", Assert);
    if (!(typeof isBuiltinBlocked === "function" && isBuiltinBlocked("node:assert/strict"))) {
        defineDataProp(assertCallable, "strict", assertStrictCallable);
    } else {
        defineDataProp(assertCallable, "strict", undefined);
    }
