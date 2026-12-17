    // -------------------------------------------------------------------------
    // node:assert & node:assert/strict
    // -------------------------------------------------------------------------
    const assertObjectIs = Object.is;
    const assertObjectToString = fnCallBind(Object.prototype.toString);
    const assertStringCoerce = stringCoerce;
    const assertErrorCtor = makeError;
    const assertRegExpCtor = RegExp;
    const assertErrorCtors = bootProtos.cloneErrorCtors;
    class AssertionError extends assertErrorCtor {
        constructor(options = {}) {
            const opts = options && typeof options === "object" ? options : {};
            const generated = opts.message === undefined;
            const op = opts.operator === undefined ? "" : assertStringCoerce(opts.operator);
            let msg;
            if (opts.message !== undefined) {
                msg = assertStringCoerce(opts.message);
            } else if (op === "fail") {
                msg = "Failed";
            } else {
                msg = `${inspectFn(opts.actual)} ${op || "=="} ${inspectFn(opts.expected)}`;
            }
            super(msg);
            this.name = "AssertionError";
            this.code = "ERR_ASSERTION";
            this.actual = opts.actual;
            this.expected = opts.expected;
            this.operator = op;
            this.generatedMessage = generated;
            if (bootErrorCaptureStackTrace !== null && typeof opts.stackStartFn === "function") {
                bootErrorCaptureStackTrace(this, opts.stackStartFn);
            }
        }
    }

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

    function strictEqualAssert(actual, expected, message) {
        if (!assertObjectIs(actual, expected)) {
            innerFail(actual, expected, message, "strictEqual", strictEqualAssert);
        }
    }

    function notStrictEqualAssert(actual, expected, message) {
        if (assertObjectIs(actual, expected)) {
            innerFail(actual, expected, message, "notStrictEqual", notStrictEqualAssert);
        }
    }

    function looseEqualAssert(actual, expected, message) {
        if (actual != expected && !(bootNumberIsNaN(actual) && bootNumberIsNaN(expected))) {
            innerFail(actual, expected, message, "==", looseEqualAssert);
        }
    }

    function notLooseEqualAssert(actual, expected, message) {
        if (actual == expected || (bootNumberIsNaN(actual) && bootNumberIsNaN(expected))) {
            innerFail(actual, expected, message, "!=", notLooseEqualAssert);
        }
    }

    function deepEqualAssert(actual, expected, message) {
        if (!isDeepLooseEqual(actual, expected)) {
            innerFail(actual, expected, message, "deepEqual", deepEqualAssert);
        }
    }

    function notDeepEqualAssert(actual, expected, message) {
        if (isDeepLooseEqual(actual, expected)) {
            innerFail(actual, expected, message, "notDeepEqual", notDeepEqualAssert);
        }
    }

    function deepStrictEqualAssert(actual, expected, message) {
        if (!isDeepStrictEqual(actual, expected)) {
            innerFail(actual, expected, message, "deepStrictEqual", deepStrictEqualAssert);
        }
    }

    function notDeepStrictEqualAssert(actual, expected, message) {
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

    function expectedExceptionMatches(actual, expected) {
        if (expected === undefined) return true;
        if (expected instanceof assertRegExpCtor) {
            return expected.test(assertStringCoerce(actual instanceof assertErrorCtor ? actual.message : actual));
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
            return expected(actual) === true;
        }
        if (typeof expected === "object" && expected !== null) {
            if (actual === null || typeof actual !== "object") return false;
            const keys = objectKeys(expected);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i];
                const expVal = expected[k];
                const actVal = actual[k];
                if (expVal instanceof assertRegExpCtor) {
                    if (!expVal.test(assertStringCoerce(actVal))) return false;
                } else if (!isDeepStrictEqual(actVal, expVal)) {
                    return false;
                }
            }
            return true;
        }
        return false;
    }

    function expectsError(stackStartFn, fn, error, message) {
        if (typeof fn !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"fn\" argument must be of type function");
        }
        let actualError = null;
        let threw = false;
        let errMatcher = error;
        let msg = message;
        if (typeof error === "string" || error instanceof assertErrorCtor) {
            msg = error;
            errMatcher = undefined;
        }
        try {
            fn();
        } catch (err) {
            threw = true;
            actualError = err;
        }
        if (!threw) {
            innerFail(undefined, errMatcher, msg || "Missing expected exception.", stackStartFn.name, stackStartFn);
        }
        if (errMatcher !== undefined && !expectedExceptionMatches(actualError, errMatcher)) {
            throw actualError;
        }
    }

    function expectsNoError(stackStartFn, fn, error, message) {
        if (typeof fn !== "function") {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"fn\" argument must be of type function");
        }
        let errMatcher = error;
        let msg = message;
        if (typeof error === "string") {
            msg = error;
            errMatcher = undefined;
        }
        try {
            fn();
        } catch (err) {
            if (errMatcher === undefined || expectedExceptionMatches(err, errMatcher)) {
                innerFail(err, undefined, msg || `Got unwanted exception: ${err && err.message ? err.message : assertStringCoerce(err)}`, stackStartFn.name, stackStartFn);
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

    async function rejectsAssert(fnOrPromise, error, message) {
        let errMatcher = error;
        let msg = message;
        if (typeof error === "string" || error instanceof assertErrorCtor) {
            msg = error;
            errMatcher = undefined;
        }
        let promise;
        if (typeof fnOrPromise === "function") {
            promise = bootPromiseResolve().then(() => fnOrPromise());
        } else if (fnOrPromise !== null && (typeof fnOrPromise === "object" || typeof fnOrPromise === "function") && typeof fnOrPromise.then === "function") {
            promise = bootPromiseResolve(fnOrPromise);
        } else {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"fn\" argument must be of type function or Promise");
        }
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
        if (errMatcher !== undefined && !expectedExceptionMatches(actualError, errMatcher)) {
            throw actualError;
        }
    }

    async function doesNotRejectAssert(fnOrPromise, error, message) {
        let errMatcher = error;
        let msg = message;
        if (typeof error === "string") {
            msg = error;
            errMatcher = undefined;
        }
        let promise;
        if (typeof fnOrPromise === "function") {
            promise = bootPromiseResolve().then(() => fnOrPromise());
        } else if (fnOrPromise !== null && (typeof fnOrPromise === "object" || typeof fnOrPromise === "function") && typeof fnOrPromise.then === "function") {
            promise = bootPromiseResolve(fnOrPromise);
        } else {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"fn\" argument must be of type function or Promise");
        }
        try {
            await promise;
        } catch (err) {
            if (errMatcher === undefined || expectedExceptionMatches(err, errMatcher)) {
                innerFail(err, undefined, msg || `Got unwanted rejection: ${err && err.message ? err.message : assertStringCoerce(err)}`, "doesNotReject", doesNotRejectAssert);
            }
            throw err;
        }
    }

    function matchAssert(string, regexp, message) {
        if (!(regexp instanceof assertRegExpCtor)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"regexp\" argument must be an instance of RegExp");
        }
        if (typeof string !== "string" || !regexp.test(string)) {
            innerFail(string, regexp, message || `The input did not match the regular expression ${regexp}`, "match", matchAssert);
        }
    }

    function doesNotMatchAssert(string, regexp, message) {
        if (!(regexp instanceof assertRegExpCtor)) {
            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "The \"regexp\" argument must be an instance of RegExp");
        }
        if (typeof string !== "string") {
            innerFail(string, regexp, message || "The \"string\" argument must be of type string", "doesNotMatch", doesNotMatchAssert);
        }
        if (regexp.test(string)) {
            innerFail(string, regexp, message || `The input was expected to not match the regular expression ${regexp}`, "doesNotMatch", doesNotMatchAssert);
        }
    }

    function ifErrorAssert(value) {
        if (value !== null && value !== undefined) {
            let msg = "ifError got unwanted exception: ";
            if (typeof value === "object" && typeof value.message === "string") {
                msg += value.message;
            } else {
                msg += inspectFn(value);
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
    defineDataProp(assertCallable, "strict", assertStrictCallable);
