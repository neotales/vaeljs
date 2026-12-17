function createVaelTest(host, intrinsics) {
    "use strict";

    // The `test` built-in module.
    //
    // `test(name, fn)` queues a callback, and `run()` executes the queue in
    // registration order. The CLI calls `run()` after the entry module
    // settles, so tests registered after a top-level await are included. A
    // callback may return a Promise; it is awaited and a rejection is a
    // failure. A callback that returns a generator object is rejected rather
    // than silently skipped. A test registered without a callback is pending
    // and fails the run. An unhandled rejection that occurs while the module
    // or the runner is active is recorded and fails the run.
    //
    // `test.skip(name, fn?)`, `test.todo(name)`, and the `{ skip }` option mark
    // tests as skipped without running them. A run in which every registered
    // test was skipped still reports skipped tests; the CLI treats a vacuous
    // all-skipped file as a failure.
    //
    // This is not Node's `node:test`. There are no subtests, hooks, mocks,
    // snapshots, tags, filters, retries, or parallel execution, and `test()`
    // returns `undefined` rather than a Promise. Tests share one realm per
    // file; the CLI gives each file its own Runtime. The runner is not a
    // sandbox, and a callback that blocks the isolate forever cannot be
    // interrupted.
    //
    // The bookkeeping below uses bootstrap-captured intrinsics supplied by the
    // host (or, when absent, intrinsics captured when this factory runs) and
    // avoids mutable prototypes for the queue and failure list, so replacing
    // array methods or globals after bootstrap cannot drop a registration.
    // Native Promises are observed through the host's native Promise
    // observation hook, and non-native thenables are assimilated recursively
    // with first-settlement, cycle, and depth guards. Replacing
    // Promise.resolve, Promise.prototype.then, constructor, or Symbol.species
    // does not turn a pending test into a pass.
    const bag = intrinsics === null || intrinsics === undefined ? null : intrinsics;
    const fromBag = (name, fallback) => {
        if (bag !== null) {
            const value = bag[name];
            if (value !== undefined) return value;
        }
        return typeof fallback === "function" ? fallback() : fallback;
    };
    const makeTypeError = fromBag("TypeError", () => TypeError);
    const makeRangeError = fromBag("RangeError", () => RangeError);
    const NativeError = fromBag("Error", () => Error);
    const NativeString = fromBag("String", () => String);
    const NativePromise = fromBag("Promise", () => Promise);
    const NativeSymbol = fromBag("Symbol", () => Symbol);
    const isInteger = fromBag("isInteger", () => Number.isInteger);
    const arrayIsArray = fromBag("arrayIsArray", () => Array.isArray);
    const defineProperty = fromBag("defineProperty", () => Object.defineProperty);
    const freeze = fromBag("freeze", () => Object.freeze);
    const objectKeys = fromBag("objectKeys", () => Object.keys);
    const reflectApply = fromBag("reflectApply", () => Reflect.apply);
    const rawStringSlice = fromBag("stringSlice", () =>
        Function.prototype.call.bind(String.prototype.slice),
    );
    const rawArrayJoin = fromBag("arrayJoin", () =>
        Function.prototype.call.bind(Array.prototype.join),
    );
    const rawStringIndexOf = fromBag("stringIndexOf", () =>
        Function.prototype.call.bind(String.prototype.indexOf),
    );
    const stringCharCodeAt = fromBag("stringCharCodeAt", () =>
        Function.prototype.call.bind(String.prototype.charCodeAt),
    );
    const functionHasInstance = fromBag("functionHasInstance", () =>
        Function.prototype[NativeSymbol.hasInstance],
    );
    const testObjectToString = fromBag("objectToString", () =>
        Function.prototype.call.bind(Object.prototype.toString),
    );
    const toWellFormed =
        bag !== null
            ? bag.stringToWellFormed
            : typeof String.prototype.toWellFormed === "function"
              ? Function.prototype.call.bind(String.prototype.toWellFormed)
              : undefined;
    const promiseConstructorDescriptor = {
        __proto__: null,
        value: NativePromise,
        writable: false,
        enumerable: false,
        configurable: false,
    };
    function sealPromise(executor) {
        const promise = new NativePromise(executor);
        try {
            defineProperty(promise, "constructor", promiseConstructorDescriptor);
        } catch {
            // An own constructor is defense in depth; observation still uses the host hook.
        }
        return promise;
    }
    let nativePromiseResolve = fromBag("promiseResolve", () => null);
    if (typeof nativePromiseResolve !== "function") {
        nativePromiseResolve = NativePromise.resolve.bind(NativePromise);
    }
    let symbolFor = fromBag("symbolFor", () => null);
    if (typeof symbolFor !== "function") {
        symbolFor = function (description) {
            return NativeSymbol.for(description);
        };
    }

    if (
        !host ||
        typeof host.isNativePromise !== "function" ||
        typeof host.observePromise !== "function" ||
        typeof host.print !== "function"
    ) {
        throw new makeTypeError(
            "vael:test host requires isNativePromise, observePromise, and print hooks",
        );
    }

    const coreIsPromise = host.isNativePromise;
    const observePromiseOp = host.observePromise;
    const testPrint = host.print;
    const testCreateTimer = host.createTimer;
    const testCancelTimer = host.cancelTimer;
    const hasTimers =
        typeof testCreateTimer === "function" && typeof testCancelTimer === "function";
    const testSetUnhandledRejectionHandler = host.setUnhandledRejectionHandler;
    const testEventLoopHasMoreWork = host.eventLoopHasMoreWork;
    const testActiveWorkIds = host.activeWorkIds;
    const testFlushUnhandled = host.flushUnhandledRejections;
    const ownHas = fromBag("hasOwn", () =>
        Function.prototype.call.bind(Object.prototype.hasOwnProperty),
    );

    const OBSERVE_PENDING = NativeSymbol("test.pending");
    const OBSERVE_FULFILLED = NativeSymbol("test.fulfilled");
    const OBSERVE_REJECTED = NativeSymbol("test.rejected");
    const OBSERVE_FAILED = NativeSymbol("test.inspection-failed");
    const nodeTestResult = symbolFor("vael.internal.nodeTestResult");

    const TEST_MAX = 10000;
    const TEST_DEFAULT_TIMEOUT_MS = 30000;
    const TEST_MAX_TEXT = 2000;
    const TEST_MAX_NAME = 64;
    const TEST_MAX_CODE = 64;
    const TEST_MAX_LABEL = 200;
    const TEST_MAX_FAILURES = 1000;
    const TEST_MAX_FAILURE_CHARS = 1024 * 1024;
    const TEST_MAX_DIAGNOSTIC_BYTES = 1024 * 1024;
    const TEST_MAX_UNHANDLED_LINES = 100;
    const TEST_SETTLE_ROUNDS = 100;
    const TEST_MAX_SETTLE_MS = 60000;
    const TEST_MAX_CHAIN = 1000;

    let testQueueLength = 0;
    const testQueue = [];
    let testCursor = 0;
    let testRegistered = 0;
    let testRunning = false;
    let testTotal = 0;
    let testPassed = 0;
    let testFailed = 0;
    let testPending = 0;
    let testSkipped = 0;
    let testUnhandled = 0;
    let testUnsettled = 0;
    let testUnsettledRecorded = false;
    let testReported = 0;
    let testSuppressedFailures = 0;
    let testFailureChars = 0;
    let testDiagnosticBytes = 0;
    let testDiagnosticTruncated = false;
    let testSuppressedUnhandled = 0;
    let testUnhandledOverflow = false;
    let testSawStrict = false;
    let testSawOptOut = false;
    let testStrictIntroducedWork = false;
    const testFailures = [];
    let testHandlerInstalled = false;

    function stringSlice(text, start, end) {
        return rawStringSlice(text, start, end);
    }

    function arrayJoin(array, separator) {
        return rawArrayJoin(array, separator);
    }

    function stringIndexOf(text, needle) {
        return rawStringIndexOf(text, needle);
    }

    function tagOf(value) {
        return testObjectToString(value);
    }

    function applyWellFormed(text) {
        return toWellFormed(text);
    }

    function callThen(then, receiver, onFulfilled, onRejected) {
        return reflectApply(then, receiver, [onFulfilled, onRejected]);
    }

    function defineField(object, key, value) {
        defineProperty(object, key, {
            __proto__: null,
            value,
            enumerable: true,
            configurable: true,
            writable: true,
        });
    }

    function append(array, value) {
        defineField(array, array.length, value);
    }

    function contains(array, value) {
        for (let index = 0; index < array.length; index += 1) {
            if (array[index] === value) return true;
        }
        return false;
    }

    function hasBrand(value, constructor) {
        try {
            return reflectApply(functionHasInstance, constructor, [value]) === true;
        } catch {
            return false;
        }
    }

    function isErrorLike(value) {
        if (hasBrand(value, NativeError)) return true;
        if (
            value === null ||
            (typeof value !== "object" && typeof value !== "function")
        ) {
            return false;
        }
        try {
            return (
                typeof value.message === "string" ||
                typeof value.name === "string" ||
                typeof value.stack === "string"
            );
        } catch {
            return false;
        }
    }

    function testChargeDiagnostic(text) {
        const bytes = utf8ByteLength(text) + 1;
        if (testDiagnosticBytes + bytes > TEST_MAX_DIAGNOSTIC_BYTES) {
            if (!testDiagnosticTruncated) {
                testDiagnosticTruncated = true;
                try {
                    testPrint("# diagnostics truncated\n", false);
                } catch {
                    // A closed descriptor must not hide the counts.
                }
            }
            return false;
        }
        testDiagnosticBytes += bytes;
        return true;
    }

    function testEmit(text, isError) {
        try {
            testPrint(testWellFormed(text), isError === true);
        } catch {
            // A closed descriptor must not hide the counts.
        }
    }

    function testWrite(text, isError) {
        if (!testChargeDiagnostic(text)) return;
        testEmit(text, isError);
    }

    function testPrintLine(text) {
        testWrite(`${text}\n`, false);
    }

    /**
     * TAP verdict and the final summary are not diagnostic text. Exhausting
     * the diagnostic budget must not suppress them.
     */
    function testPrintVerdict(text) {
        testEmit(`${text}\n`, false);
    }

    function testWellFormed(text) {
        try {
            if (typeof toWellFormed === "function") return applyWellFormed(text);
        } catch {
            // Fall through to the raw text.
        }
        return text;
    }

    function testText(value) {
        try {
            return NativeString(value);
        } catch {
            return "unprintable text";
        }
    }

    function isControlCode(code) {
        return (
            code < 0x20 ||
            code === 0x7f ||
            (code >= 0x80 && code <= 0x9f) ||
            code === 0x2028 ||
            code === 0x2029 ||
            code === 0x061c ||
            code === 0x200e ||
            code === 0x200f ||
            (code >= 0x202a && code <= 0x202e) ||
            (code >= 0x2066 && code <= 0x2069)
        );
    }

    function utf8ByteLength(text) {
        let bytes = 0;
        for (let index = 0; index < text.length; index += 1) {
            const code = stringCharCodeAt(text, index);
            if (code < 0x80) bytes += 1;
            else if (code < 0x800) bytes += 2;
            else if (code >= 0xd800 && code <= 0xdbff) {
                const next = index + 1 < text.length ? stringCharCodeAt(text, index + 1) : 0;
                if (next >= 0xdc00 && next <= 0xdfff) {
                    bytes += 4;
                    index += 1;
                } else bytes += 3;
            } else bytes += 3;
        }
        return bytes;
    }

    function testOneLine(text, limit) {
        return testTapEscape(testText(text), limit);
    }

    /**
     * One TAP-safe escaping routine for labels, reasons, failure text, and
     * diagnostics. Backslashes are escaped before `#`, so a literal backslash
     * cannot change the meaning of a following `#`. C0/C1/DEL/ESC/CR/LF and
     * bidi controls are stripped to spaces.
     */
    function testTapEscape(text, limit) {
        const value = testText(text);
        let out = "";
        let count = 0;
        for (let index = 0; index < value.length; index += 1) {
            if (count >= limit) return `${out}...`;
            const code = stringCharCodeAt(value, index);
            if (code === 92) {
                out += "\\\\";
                count += 2;
                continue;
            }
            if (code === 35) {
                out += "\\#";
                count += 2;
                continue;
            }
            if (isControlCode(code)) {
                if (out.length === 0 || stringCharCodeAt(out, out.length - 1) !== 32) out += " ";
                count += 1;
                continue;
            }
            out += stringSlice(value, index, index + 1);
            count += 1;
        }
        return out;
    }

    function testEscapeLabel(text) {
        return testTapEscape(text, TEST_MAX_LABEL);
    }

    function testLabel(name) {
        return testTapEscape(name, TEST_MAX_LABEL);
    }

    function testError(code, message, kind) {
        const error =
            kind === "TypeError" ? new makeTypeError(message) : new NativeError(message);
        defineField(error, "code", code);
        return error;
    }

    function testDescribeError(error) {
        try {
            if (isErrorLike(error)) {
                let name = "Error";
                let code = "";
                let message = "";
                try {
                    if (typeof error.name === "string" && error.name) {
                        name = testOneLine(error.name, TEST_MAX_NAME);
                    }
                } catch {
                    // Keep the fallback name.
                }
                try {
                    if (typeof error.code === "string" && error.code) {
                        code = ` [${testOneLine(error.code, TEST_MAX_CODE)}]`;
                    }
                } catch {
                    // Keep the fallback code.
                }
                try {
                    message = testOneLine(error.message, TEST_MAX_TEXT);
                } catch {
                    message = "<message unreadable>";
                }
                return `${name}${code}: ${message}`;
            }
            if (typeof error === "string") {
                return `thrown string: ${testOneLine(error, TEST_MAX_TEXT)}`;
            }
            return `thrown ${typeof error}: ${testOneLine(testText(error), TEST_MAX_TEXT)}`;
        } catch {
            return "thrown value";
        }
    }

    function testPrintIndented(text) {
        const value = testText(text);
        let start = 0;
        let printed = 0;
        for (let index = 0; index <= value.length; index += 1) {
            if (index !== value.length && value[index] !== "\n") continue;
            const line = stringSlice(value, start, index);
            if (printed + line.length + 1 > TEST_MAX_TEXT) break;
            printed += line.length + 1;
            testPrintLine(`  ${line}`);
            start = index + 1;
        }
    }

    function testPrintStack(error) {
        let stack = "";
        try {
            if (!isErrorLike(error) || typeof error.stack !== "string") return;
            stack = error.stack;
        } catch {
            return;
        }
        if (stack.length > TEST_MAX_TEXT * 4) {
            stack = stringSlice(stack, 0, TEST_MAX_TEXT * 4);
        }
        let start = 0;
        let printed = 0;
        for (let index = 0; index <= stack.length && printed < 20; index += 1) {
            if (index !== stack.length && stack[index] !== "\n") continue;
            const line = stringSlice(stack, start, index);
            if (stringSlice(line, 0, 5) === "    at " || stringSlice(line, 0, 3) === "  at ") {
                testPrintLine(`  ${testTapEscape(line, TEST_MAX_TEXT)}`);
                printed += 1;
            }
            start = index + 1;
        }
    }

    function testFunctionKind(value) {
        try {
            const tag = tagOf(value);
            if (tag === "[object GeneratorFunction]" || tag === "[object AsyncGeneratorFunction]") {
                return "generator";
            }
        } catch {
            // A proxy or a broken prototype is handled by the runtime check.
        }
        return "ordinary";
    }

    function testGeneratorObject(value) {
        if (value === null || (typeof value !== "object" && typeof value !== "function")) {
            return false;
        }
        try {
            const tag = tagOf(value);
            return tag === "[object Generator]" || tag === "[object AsyncGenerator]";
        } catch {
            return false;
        }
    }

    function testThen(value) {
        if (value === null || (typeof value !== "object" && typeof value !== "function")) {
            return null;
        }
        const then = value.then;
        return typeof then === "function" ? then : null;
    }

    function testSettledWrapper(status, value) {
        const wrapper = { __proto__: null };
        defineField(wrapper, "status", status);
        defineField(wrapper, "value", value);
        return wrapper;
    }

    /**
     * Call a non-native thenable's `then` once and capture its first settlement.
     *
     * The wrapper is a non-thenable object, so native Promise resolution never
     * assimilates the payload. A nested native Promise is left for
     * `testResolveValue`, which observes it through the host instead of mutable
     * `Promise.prototype.then`. A second resolve/reject or a throw after the
     * first settlement is ignored.
     */
    function testCallThenable(value, then) {
        return sealPromise(function (resolve) {
            let settled = false;
            const settle = function (status, payload) {
                if (settled) return;
                settled = true;
                resolve(testSettledWrapper(status, payload));
            };
            try {
                callThen(
                    then,
                    value,
                    function (fulfilled) {
                        settle("fulfilled", fulfilled);
                    },
                    function (rejected) {
                        settle("rejected", rejected);
                    },
                );
            } catch (error) {
                settle("rejected", error);
            }
        });
    }

    function testCycleError(name) {
        return testError(
            "VAEL_TEST_CYCLE",
            `test "${name}" produced a cyclic thenable chain`,
            "Error",
        );
    }

    function testChainError(name) {
        return testError(
            "VAEL_TEST_CHAIN",
            `test "${name}" exceeded the ${TEST_MAX_CHAIN}-step thenable chain limit`,
            "Error",
        );
    }

    function testObserveError(name, error) {
        let detail = "";
        try {
            detail = `: ${testDescribeError(error)}`;
        } catch {
            // The class name is still useful without a detail.
        }
        return testError(
            "VAEL_TEST_OBSERVE",
            `could not inspect the Promise returned by "${name}"${detail}`,
            "Error",
        );
    }

    /**
     * Reduce a test result to a non-thenable wrapper in constant stack depth.
     *
     * A genuine native Promise is observed through the host's native Promise
     * observation hook, which attaches settlement handlers without reading
     * `then`, `constructor`, or `Symbol.species`. A non-native thenable has
     * its `then` read once, is called once, and its first settlement is
     * captured without letting native resolution assimilate the payload.
     * A synchronous thenable chain is drained by a trampoline: while `step`
     * is on the stack, a fulfilled settlement stores the next task and
     * returns instead of recursing. Cycles and chains longer than
     * `TEST_MAX_CHAIN` fail rather than starving the timeout.
     */
    function testResolveValue(value, seen, depth, name, firstThen) {
        return sealPromise(function (resolve, reject) {
            let inStep = false;
            let nextTask = null;
            function continueStep(current, nextDepth, thenOverride) {
                if (inStep) {
                    nextTask = { current, nextDepth, thenOverride };
                    return;
                }
                runLoop(current, nextDepth, thenOverride);
            }
            function runLoop(current, nextDepth, thenOverride) {
                inStep = true;
                try {
                    let task = { current, nextDepth, thenOverride };
                    while (true) {
                        step(task.current, task.nextDepth, task.thenOverride);
                        if (nextTask === null) break;
                        task = nextTask;
                        nextTask = null;
                    }
                } finally {
                    inStep = false;
                }
            }
            function step(current, nextDepth, thenOverride) {
                if (nextDepth > TEST_MAX_CHAIN) {
                    reject(testChainError(name));
                    return;
                }
                // Check identity before reading `then` again. A stateful getter can
                // return a function on the first read and undefined or throw on the
                // second; reading it first would turn a cycle into a pass or mask the
                // cycle with the getter's later error. Plain objects are never added to
                // `seen`, so an ordinary value that is encountered again is not a cycle.
                if (contains(seen, current)) {
                    reject(testCycleError(name));
                    return;
                }
                if (coreIsPromise(current)) {
                    append(seen, current);
                    try {
                        observePromiseOp(
                            current,
                            function (fulfilled) {
                                continueStep(fulfilled, nextDepth + 1, undefined);
                            },
                            function (reason) {
                                reject(reason);
                            },
                        );
                    } catch (error) {
                        reject(testObserveError(name, error));
                    }
                    return;
                }
                let then = thenOverride;
                if (then === undefined) {
                    try {
                        then = testThen(current);
                    } catch (error) {
                        reject(error);
                        return;
                    }
                }
                if (then === null) {
                    resolve(testSettledWrapper("fulfilled", current));
                    return;
                }
                append(seen, current);
                let settled = false;
                const settle = function (status, payload) {
                    if (settled) return;
                    settled = true;
                    if (status === "rejected") reject(payload);
                    else if (inStep) {
                        nextTask = {
                            current: payload,
                            nextDepth: nextDepth + 1,
                            thenOverride: undefined,
                        };
                    } else {
                        runLoop(payload, nextDepth + 1, undefined);
                    }
                };
                try {
                    callThen(
                        then,
                        current,
                        function (fulfilled) {
                            settle("fulfilled", fulfilled);
                        },
                        function (rejected) {
                            settle("rejected", rejected);
                        },
                    );
                } catch (error) {
                    settle("rejected", error);
                }
            }
            runLoop(value, depth, firstThen);
        });
    }

    function observePromise(promise) {
        const observation = {
            __proto__: null,
            status: OBSERVE_PENDING,
            value: undefined,
            error: undefined,
            promise: null,
        };
        observation.promise = sealPromise(function (resolve) {
            let settled = false;
            const settle = function (status, value, error) {
                if (settled) return;
                settled = true;
                observation.status = status;
                observation.value = value;
                observation.error = error;
                resolve(undefined);
            };
            try {
                observePromiseOp(
                    promise,
                    function (value) {
                        settle(OBSERVE_FULFILLED, value, undefined);
                    },
                    function (reason) {
                        settle(OBSERVE_REJECTED, reason, undefined);
                    },
                );
            } catch (error) {
                settle(OBSERVE_FAILED, undefined, error);
            }
        });
        return observation;
    }

    function testTimeoutError(name, milliseconds) {
        return testError(
            "VAEL_TEST_TIMEOUT",
            `test "${name}" did not settle within ${milliseconds} ms`,
            "Error",
        );
    }

    function testTimeoutUnavailable(name) {
        return testError(
            "VAEL_TEST_NO_TIMER",
            `cannot enforce the test timeout for "${name}": timer support is unavailable`,
            "Error",
        );
    }

    function testDrainError() {
        return testError(
            "VAEL_TEST_DRAIN_FAILED",
            "cannot drain queued work: timer creation failed and the host has no flushUnhandledRejections hook, so unhandled rejections cannot be observed reliably",
            "Error",
        );
    }

    /**
     * Fail closed when a drain timer cannot be created on a host without
     * a synchronous unhandled-rejection flush hook: that drain cannot
     * prove a zero unhandled count, so it must never silently finish and
     * report success. Routes through `onError` when one is supplied;
     * otherwise records a failure so the run cannot pass falsely.
     * Returns whether `onError` handled the failure (callers must then
     * not also invoke their done callback).
     */
    function testDrainFailClosed(onError) {
        const error = testDrainError();
        if (typeof onError === "function") {
            onError(error);
            return true;
        }
        testFailed += 1;
        const detail = testDescribeError(error);
        if (testRecordFailure(detail)) {
            testPrintLine(`# ${detail}`);
        }
        return false;
    }

    /**
     * Bound one assimilation chain by one timeout when host timers exist.
     *
     * The source promise is observed directly through the host hook, so no
     * intermediate observation Promise is allocated and a timed-out test does
     * not retain an async observation frame. A non-timer build fails closed
     * with `VAEL_TEST_NO_TIMER` as soon as an async result is returned.
     */
    function testWithTimeout(promise, milliseconds, name, onTimeout) {
        if (!hasTimers) {
            throw testTimeoutUnavailable(name);
        }
        return sealPromise(function (resolve, reject) {
            let settled = false;
            let timer;
            const clearTimer = function () {
                if (timer === undefined) return;
                const current = timer;
                timer = undefined;
                try {
                    testCancelTimer(current);
                } catch {
                    // The timer already fired or was cleaned up.
                }
            };
            try {
                timer = testCreateTimer(
                    function () {
                        if (settled) return;
                        settled = true;
                        timer = undefined;
                        if (onTimeout !== null) {
                            try {
                                onTimeout();
                            } catch {
                                // A context abort listener must not change the verdict.
                            }
                        }
                        reject(testTimeoutError(name, milliseconds));
                    },
                    milliseconds,
                    undefined,
                    false,
                    true,
                    false,
                );
            } catch {
                reject(testTimeoutUnavailable(name));
                return;
            }
            try {
                observePromiseOp(
                    promise,
                    function (value) {
                        if (settled) return;
                        settled = true;
                        clearTimer();
                        resolve(value);
                    },
                    function (error) {
                        if (settled) return;
                        settled = true;
                        clearTimer();
                        reject(error);
                    },
                );
            } catch (error) {
                clearTimer();
                reject(testObserveError(name, error));
            }
        });
    }

    function yieldTurn(done) {
        const turned = sealPromise(function (resolve) {
            resolve(undefined);
        });
        try {
            observePromiseOp(turned, function () { done(); }, function () { done(); });
        } catch {
            done();
        }
    }

    function testDrain(milliseconds, done, onError, twoTick) {
        const finish = function () {
            if (typeof testFlushUnhandled === "function") testFlushUnhandled();
            done();
        };
        if (!hasTimers) {
            yieldTurn(finish);
            return;
        }
        const isIdle =
            typeof testEventLoopHasMoreWork === "function" &&
            !testEventLoopHasMoreWork();
        // The microtask-only shortcut is only safe when a host flush hook
        // can synchronously deliver queued rejections (Lite/QuickJS). On V8
        // (`deno_core`) `flushUnhandledRejections` is undefined and the
        // host runs a microtask checkpoint *before* its separate
        // rejection-dispatch phase, so finishing inside that checkpoint
        // would snapshot a zero unhandled count for rejections that are
        // already queued. Those hosts must cross a real event-loop turn
        // (see the matching host-timer turn in `testSettle` below) so
        // `dispatch_rejections` runs before the summary is built.
        if (
            isIdle &&
            typeof testFlushUnhandled === "function" &&
            typeof testEventLoopHasMoreWork === "function"
        ) {
            yieldTurn(finish);
            return;
        }
        const delay =
            milliseconds === undefined ? (isIdle ? 0 : 1) : milliseconds;
        let drainFailed = false;
        // On V8 (`deno_core`, no flush hook) one timer is not enough:
        // `poll_event_loop` runs Step 2b (timers + microtask checkpoint)
        // BEFORE Step 2e (`dispatch_rejections`). If Timer #1 already
        // expired before Tick #1 Step 2b (e.g. a busy loop after `run()`
        // or Rosetta delay), a single timer would finish in that
        // checkpoint, before Step 2e ever runs, snapshotting 0 unhandled.
        // Chaining Timer #2 (delay 1) synchronously inside Timer #1's
        // callback guarantees `expiry >= now + 1 > now` for the fixed
        // `processTimers(now)` timestamp, so Tick #1 returns after the
        // callback, Step 2e dispatches rejections, and only Tick #2
        // fires Timer #2 -> `finish`. Hosts with a flush hook keep the
        // existing single-timer fast path.
        //
        // Callers that already run a second host-timer turn after this
        // drain (the `testSettle` idle probe below) pass
        // `twoTick === false`, keeping the exact single 1 ms timer per
        // settle round so the `settle.ms` budget is not widened; the
        // probe then provides Timer #2 across Step 2e. Callers with no
        // following turn pass `true`. Omitting the flag keeps the
        // two-timer boundary.
        const useTwoTimers =
            twoTick !== false && typeof testFlushUnhandled !== "function";
        const waited = sealPromise(function (resolve) {
            try {
                if (useTwoTimers) {
                    testCreateTimer(
                        function onFirstTick() {
                            try {
                                testCreateTimer(
                                    function onSecondTick() {
                                        resolve(undefined);
                                    },
                                    1,
                                    undefined,
                                    false,
                                    true,
                                    false,
                                );
                            } catch {
                                drainFailed =
                                    hasTimers &&
                                    typeof testFlushUnhandled !== "function";
                                resolve(undefined);
                            }
                        },
                        delay,
                        undefined,
                        false,
                        true,
                        false,
                    );
                } else {
                    testCreateTimer(
                        function () {
                            resolve(undefined);
                        },
                        delay,
                        undefined,
                        false,
                        true,
                        false,
                    );
                }
            } catch {
                // Fail closed on hosts without a flush hook (V8): the
                // microtask fallback below cannot dispatch queued
                // rejections, so finishing there would falsely report
                // zero unhandled. Hosts with a flush hook can still
                // deliver them synchronously in `finish`.
                drainFailed =
                    hasTimers && typeof testFlushUnhandled !== "function";
                resolve(undefined);
            }
        });
        // Yield one microtask after the timer turn so the probe timer op
        // drops out of pending work before any subsequent
        // `testEventLoopHasMoreWork()` check (e.g. in `testSettle`).
        const finishAfterTurn = function () {
            if (drainFailed && testDrainFailClosed(onError)) return;
            yieldTurn(finish);
        };
        try {
            observePromiseOp(
                waited,
                function () { finishAfterTurn(); },
                function () { finishAfterTurn(); },
            );
        } catch {
            finishAfterTurn();
        }
    }

    /**
     * Wait for a bounded number of event-loop turns and report whether the
     * runtime still sees pending work. `false` means the verdict is unsafe:
     * a detached timer, async op, dynamic import, or rejection event may
     * still change the result after the summary was built.
     */
    function testSettle(budgetMs, done, onError) {
        const rounds = budgetMs === undefined ? TEST_SETTLE_ROUNDS : budgetMs;
        if (typeof testEventLoopHasMoreWork !== "function") {
            // No idle probe follows this drain, so it must cross the
            // dispatch boundary itself.
            testDrain(undefined, function () { done(true); }, onError, true);
            return;
        }
        let round = 0;
        const turn = function () {
            if (round >= rounds) {
                if (typeof testFlushUnhandled === "function") testFlushUnhandled();
                done(false);
                return;
            }
            round += 1;
            const after = function () {
                if (!testEventLoopHasMoreWork()) {
                    if (!hasTimers) {
                        if (typeof testFlushUnhandled === "function") testFlushUnhandled();
                        done(true);
                        return;
                    }
                    // A node:timers callback runs as a microtask of an async op.
                    // That op can leave the pending set before the callback's
                    // rejection is queued, and the ref'd hold op is created only
                    // inside that continuation. A same-turn microtask can observe
                    // idle before the continuation runs. One host timer turn lets
                    // dispatch_rejections record it before this verdict is idle.
                    const finishIdle = function () {
                        // The probe op can still be pending inside its own callback.
                        // One microtask lets that op drop out before the idle check.
                        yieldTurn(function () {
                            if (typeof testFlushUnhandled === "function") testFlushUnhandled();
                            if (testEventLoopHasMoreWork()) {
                                turn();
                                return;
                            }
                            done(true);
                        });
                    };
                    try {
                        testCreateTimer(finishIdle, 0, undefined, false, true, false);
                    } catch {
                        // Same fail-closed rule as `testDrain`: without
                        // a flush hook this probe cannot prove the run
                        // idle, so route the failure instead of silently
                        // continuing on a microtask.
                        if (
                            typeof testFlushUnhandled !== "function" &&
                            testDrainFailClosed(onError)
                        ) {
                            return;
                        }
                        yieldTurn(finishIdle);
                    }
                    return;
                }
                turn();
            };
            if (hasTimers) testDrain(undefined, after, onError, false);
            else yieldTurn(after);
        };
        turn();
    }

    function testIsBlank(name) {
        for (let index = 0; index < name.length; index += 1) {
            const character = name[index];
            if (
                character !== " " &&
                character !== "\t" &&
                character !== "\n" &&
                character !== "\r"
            ) {
                return false;
            }
        }
        return true;
    }

    function parseRegistrationOptions(options) {
        if (options === undefined) {
            return { timeout: hasTimers ? TEST_DEFAULT_TIMEOUT_MS : undefined, skip: null, settle: true };
        }
        if (options === null || typeof options !== "object") {
            throw new makeTypeError("test options must be an object");
        }
        const keys = objectKeys(options);
        let hasSkip = false;
        let hasSettle = false;
        for (let index = 0; index < keys.length; index += 1) {
            const key = keys[index];
            if (key === "skip") hasSkip = true;
            else if (key === "settle") hasSettle = true;
            else if (key !== "timeout") {
                throw new makeTypeError(`unknown test option \`${NativeString(key)}\``);
            }
        }
        let skip = null;
        if (hasSkip) {
            const skipValue = options.skip;
            if (typeof skipValue === "string") skip = skipValue;
            else if (skipValue === true) skip = "";
            else if (skipValue !== false && skipValue !== undefined) {
                throw new makeTypeError("test option skip must be a boolean or string");
            }
        }
        let settle = true;
        if (hasSettle) {
            const settleValue = options.settle;
            if (typeof settleValue !== "boolean") {
                throw new makeTypeError("test option settle must be a boolean");
            }
            settle = settleValue;
        }
        const timeout = options.timeout;
        if (timeout === undefined) {
            return { timeout: hasTimers ? TEST_DEFAULT_TIMEOUT_MS : undefined, skip, settle };
        }
        if (!isInteger(timeout) || timeout <= 0 || timeout > 2147483647) {
            throw makeRangeError("test timeout must be a positive integer of milliseconds");
        }
        if (!hasTimers) {
            throw testError(
                "VAEL_TEST_NO_TIMER",
                "test `timeout` option is not supported in this runtime: timer support is unavailable",
                "Error",
            );
        }
        return { timeout, skip, settle };
    }

    function testRunOptions(options) {
        if (options === undefined) {
            return {
                throwOnFailure: true,
                settle: false,
                settleMs: TEST_SETTLE_ROUNDS,
                filter: null,
            };
        }
        if (options === null || typeof options !== "object") {
            throw new makeTypeError("run options must be an object");
        }
        const keys = objectKeys(options);
        for (let index = 0; index < keys.length; index += 1) {
            const key = keys[index];
            if (
                key !== "throwOnFailure" &&
                key !== "settle" &&
                key !== "settleMs" &&
                key !== "filter"
            ) {
                throw new makeTypeError(`unknown run option \`${NativeString(key)}\``);
            }
        }
        let filter = null;
        if (options.filter !== undefined) {
            if (typeof options.filter !== "string") {
                throw new makeTypeError("run option filter must be a string");
            }
            filter = options.filter;
        }
        const throwOnFailure = options.throwOnFailure;
        if (throwOnFailure !== undefined && typeof throwOnFailure !== "boolean") {
            throw new makeTypeError("run option throwOnFailure must be a boolean");
        }
        let settle = false;
        let settleMs = TEST_SETTLE_ROUNDS;
        if (options.settle !== undefined) {
            const settleValue = options.settle;
            if (typeof settleValue === "boolean") {
                settle = settleValue;
            } else if (
                settleValue !== null &&
                typeof settleValue === "object" &&
                !arrayIsArray(settleValue)
            ) {
                const settleKeys = objectKeys(settleValue);
                for (let index = 0; index < settleKeys.length; index += 1) {
                    if (settleKeys[index] !== "ms") {
                        throw new makeTypeError(
                            `unknown run option settle.${NativeString(settleKeys[index])}`,
                        );
                    }
                }
                const ms = settleValue.ms;
                if (
                    ms !== undefined &&
                    (!isInteger(ms) || ms <= 0 || ms > TEST_MAX_SETTLE_MS)
                ) {
                    throw makeRangeError(
                        `run option settle.ms must be an integer between 1 and ${TEST_MAX_SETTLE_MS}`,
                    );
                }
                settle = true;
                if (ms !== undefined) settleMs = ms;
            } else {
                throw new makeTypeError("run option settle must be a boolean or { ms }");
            }
        }
        if (options.settleMs !== undefined) {
            const value = options.settleMs;
            if (!isInteger(value) || value <= 0 || value > TEST_MAX_SETTLE_MS) {
                throw makeRangeError(
                    `run option settleMs must be an integer between 1 and ${TEST_MAX_SETTLE_MS}`,
                );
            }
            settleMs = value;
            if (options.settle === undefined) settle = true;
        }
        return {
            throwOnFailure: throwOnFailure === undefined ? true : throwOnFailure,
            settle,
            settleMs,
            filter,
        };
    }

    function testSummaryObject() {
        const summary = { __proto__: null };
        defineField(summary, "total", testTotal);
        defineField(summary, "passed", testPassed);
        defineField(summary, "failed", testFailed);
        defineField(summary, "pending", testPending);
        defineField(summary, "skipped", testSkipped);
        defineField(summary, "unhandled", testUnhandled);
        defineField(summary, "unhandledOverflow", testUnhandledOverflow ? 1 : 0);
        defineField(summary, "unsettled", testUnsettled);
        const failures = [];
        for (let index = 0; index < testFailures.length; index += 1) {
            append(failures, testFailures[index]);
        }
        defineField(summary, "failures", failures);
        defineField(summary, "suppressed", testSuppressedFailures);
        return summary;
    }

    function testPrintSummary() {
        const parts = [`${testTotal} test${testTotal === 1 ? "" : "s"}`];
        append(parts, `${testPassed} passed`);
        append(parts, `${testFailed} failed`);
        if (testPending > 0) append(parts, `${testPending} pending`);
        if (testSkipped > 0) append(parts, `${testSkipped} skipped`);
        if (testUnhandled > 0) append(parts, `${testUnhandled} unhandled`);
        if (testUnhandledOverflow) append(parts, "rejection overflow");
        if (testUnsettled > 0) append(parts, `${testUnsettled} unsettled`);
        testPrintVerdict(`# ${arrayJoin(parts, ", ")}`);
        if (testUnhandledOverflow) {
            // Printed directly so a full diagnostic budget cannot hide overflow.
            testPrintLine(
                "# rejection overflow: retained unhandled count is a lower bound",
            );
        }
        if (testSuppressedFailures > 0) {
            testPrintLine(`# ${testSuppressedFailures} further failure line(s) suppressed`);
        }
    }

    function testRecordFailure(line) {
        const bytes = utf8ByteLength(line);
        if (
            testFailures.length >= TEST_MAX_FAILURES ||
            testFailureChars + bytes > TEST_MAX_FAILURE_CHARS
        ) {
            testSuppressedFailures += 1;
            return false;
        }
        append(testFailures, line);
        testFailureChars += bytes;
        return true;
    }

    function testUnhandledRejection(promise, reason, count, overflow) {
        try {
            if (overflow === true) {
                if (!testUnhandledOverflow) {
                    testUnhandledOverflow = true;
                    const line = "unhandled rejection tracking overflowed; exact count unavailable";
                    testRecordFailure(line);
                    testPrintLine(`# ${line}`);
                }
                return true;
            }
            const amount =
                typeof count === "number" && count > 0 ? count : 1;
            testUnhandled += amount;
            if (amount === 1 && testUnhandled <= TEST_MAX_UNHANDLED_LINES) {
                const line = `unhandled rejection: ${testDescribeError(reason)}`;
                if (testRecordFailure(line)) {
                    testPrintLine(`# ${line}`);
                }
            } else if (testUnhandled > TEST_MAX_UNHANDLED_LINES) {
                testSuppressedUnhandled += amount;
            } else {
                const line = `unhandled rejection: ${amount} further rejection(s) (${testDescribeError(reason)})`;
                if (testRecordFailure(line)) {
                    testPrintLine(`# ${line}`);
                }
            }
        } catch {
            // The count is already recorded, so the run still fails.
        }
        // Tell the host the rejection was observed. The runner reports it as a
        // failure; letting the process abort here would hide every later test.
        return true;
    }

    function testEnsureHandler() {
        if (testHandlerInstalled) return;
        testHandlerInstalled = true;
        try {
            if (typeof testSetUnhandledRejectionHandler === "function") {
                testSetUnhandledRejectionHandler(testUnhandledRejection);
            }
        } catch {
            // If the runtime has no handler slot, an unhandled rejection keeps
            // its normal behaviour rather than being silently discarded.
        }
    }

    /** Thrown by `run()` after one or more tests failed, were pending, or left an unhandled rejection. */
    class TestFailureError extends NativeError {
        constructor(message, failures) {
            super(message);
            defineField(this, "name", "TestFailureError");
            defineField(this, "code", "VAEL_TEST_FAILURES");
            defineField(this, "failures", failures);
        }
    }

    function makeSignal() {
        const listeners = [];
        const signal = {
            __proto__: null,
            aborted: false,
            reason: undefined,
            addEventListener: function (type, listener) {
                if (type === "abort" && typeof listener === "function") {
                    append(listeners, listener);
                }
            },
            removeEventListener: function (type, listener) {
                if (type !== "abort") return;
                for (let index = 0; index < listeners.length; index += 1) {
                    if (listeners[index] === listener) {
                        listeners[index] = undefined;
                    }
                }
            },
        };
        return {
            signal,
            abort: function (reason) {
                if (signal.aborted) return;
                signal.aborted = true;
                signal.reason = reason;
                for (let index = 0; index < listeners.length; index += 1) {
                    const listener = listeners[index];
                    if (typeof listener !== "function") continue;
                    try {
                        reflectApply(listener, signal, [{ type: "abort", target: signal }]);
                    } catch {
                        // An abort listener must not alter the verdict.
                    }
                }
            },
        };
    }

    function registerEntry(name, fn, options, forcedSkip, forcedTodo, isPending) {
        if (testRunning) {
            throw testError(
                "VAEL_TEST_DURING_RUN",
                "cannot register a test while tests are running",
                "Error",
            );
        }
        if (typeof name !== "string" || testIsBlank(name)) {
            throw new makeTypeError("test name must be a non-empty string");
        }
        let timeout;
        let skip = null;
        let settle = true;
        if (!isPending) {
            if (typeof fn !== "function" && forcedSkip === null && !forcedTodo) {
                throw new makeTypeError("test callback must be a function");
            }
            if (typeof fn === "function" && testFunctionKind(fn) === "generator") {
                throw testError(
                    "VAEL_TEST_UNSUPPORTED",
                    `test "${testLabel(name)}" must be a sync or async function, not a generator function`,
                    "TypeError",
                );
            }
            if (forcedSkip !== null || forcedTodo) {
                const parsed = parseRegistrationOptions(options);
                skip = forcedSkip === null ? null : forcedSkip;
                settle = parsed.settle;
                timeout = parsed.timeout;
            } else {
                const parsed = parseRegistrationOptions(options);
                timeout = parsed.timeout;
                skip = parsed.skip;
                settle = parsed.settle;
            }
        }
        if (testRegistered >= TEST_MAX) {
            throw testError(
                "VAEL_TEST_LIMIT",
                `cannot register more than ${TEST_MAX} tests in one runtime`,
                "Error",
            );
        }
        testRegistered += 1;
        const entry = { __proto__: null };
        defineField(entry, "name", name);
        defineField(entry, "skip", forcedTodo ? "" : skip);
        defineField(entry, "fn", forcedSkip !== null || forcedTodo || isPending ? undefined : fn);
        defineField(entry, "pending", isPending === true);
        defineField(entry, "todo", forcedTodo === true);
        defineField(entry, "timeout", timeout);
        defineField(entry, "settle", settle);
        defineField(
            entry,
            "nodeResult",
            options !== undefined &&
                options !== null &&
                typeof options === "object" &&
                options[nodeTestResult] === true,
        );
        freeze(entry);
        defineProperty(testQueue, testQueueLength, {
            __proto__: null,
            value: entry,
            enumerable: true,
            configurable: true,
            writable: true,
        });
        testQueueLength += 1;
    }

    /**
     * Register a test. Sync and async callbacks are both accepted; a returned
     * thenable is awaited. With no callback the test is registered as pending,
     * which fails the run. A generator function is rejected at registration.
     *
     * @throws {TypeError} for a bad name, callback, or options.
     * @throws {RangeError} for an invalid `timeout` value.
     * @throws {Error} with code `VAEL_TEST_DURING_RUN` when called during a run.
     * @throws {Error} with code `VAEL_TEST_LIMIT` past `MAX_TESTS`.
     */
    function test(name, fn, options) {
        if (arguments.length < 1 || arguments.length > 3) {
            throw new makeTypeError("test expects one to three arguments");
        }
        registerEntry(name, fn, options, null, false, arguments.length === 1);
    }

    test.skip = function skip(name, fn, options) {
        if (arguments.length < 1 || arguments.length > 3) {
            throw new makeTypeError("test.skip expects one to three arguments");
        }
        if (arguments.length >= 2 && fn !== undefined && typeof fn !== "function") {
            throw new makeTypeError("test callback must be a function");
        }
        let reason = "";
        if (options !== undefined) {
            parseRegistrationOptions(options);
            if (options !== null && typeof options === "object" && typeof options.skip === "string") {
                reason = options.skip;
            }
        }
        registerEntry(name, fn, options, reason, false, false);
    };

    test.todo = function todo(name) {
        if (arguments.length !== 1) {
            throw new makeTypeError("test.todo expects exactly one argument");
        }
        registerEntry(name, undefined, undefined, "", true, false);
    };

    /**
     * Run every queued test in registration order and return cumulative counts.
     *
     * A failing test does not stop later tests. Failures, pending tests,
     * unhandled rejections, and an unsettled event loop are printed and
     * retained. `options.throwOnFailure` defaults to true and throws whenever
     * the cumulative report has any failure, including one retained from an
     * earlier call. The host passes false so it can read the report after a
     * failing run. `options.settle` defaults to false and is intended for the
     * host's final pass: a bounded event-loop settle check is only meaningful
     * after the entry module has finished, because a call made from top-level
     * await sees its own pending module evaluation. When host timers exist, a
     * callback that never settles is failed after its timeout (30 seconds by
     * default).
     */
    function activeWorkIds() {
        if (typeof testActiveWorkIds === "function") {
            try {
                const ids = testActiveWorkIds();
                if (arrayIsArray(ids)) return ids;
            } catch {
                // Fall through to the boolean probe.
            }
        }
        return typeof testEventLoopHasMoreWork === "function" && testEventLoopHasMoreWork()
            ? ["job"]
            : [];
    }

    function captureWorkIds(ids) {
        const map = { __proto__: null };
        if (!arrayIsArray(ids)) return map;
        for (let index = 0; index < ids.length; index += 1) {
            const id = ids[index];
            if (typeof id !== "string" && typeof id !== "number") continue;
            defineProperty(map, NativeString(id), {
                __proto__: null,
                value: true,
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }
        return map;
    }

    function introducedWork(beforeMap, afterIds) {
        if (!arrayIsArray(afterIds)) return false;
        for (let index = 0; index < afterIds.length; index += 1) {
            const id = afterIds[index];
            if (typeof id !== "string" && typeof id !== "number") continue;
            if (!ownHas(beforeMap, NativeString(id))) return true;
        }
        return false;
    }

    function run(options) {
        const runOptions = testRunOptions(options);
        const throwOnFailure = runOptions.throwOnFailure;
        const settleMs = runOptions.settleMs;
        const filter = runOptions.filter;
        if (testRunning) {
            throw testError(
                "VAEL_TEST_ALREADY_RUNNING",
                "tests are already running",
                "Error",
            );
        }
        testRunning = true;
        return sealPromise(function (resolve, reject) {
            const start = testCursor;
            const end = testQueueLength;
            let failedRun = false;
            function finishSuccess() {
                if (failedRun) return;
                failedRun = true;
                testRunning = false;
                const summary = testSummaryObject();
                if (runOptions.settle) {
                    if (testSuppressedUnhandled > 0) {
                        testPrintLine(
                            `# ${testSuppressedUnhandled} further unhandled rejection line(s) suppressed`,
                        );
                    }
                    testPrintSummary();
                }
                if (
                    throwOnFailure &&
                    (testFailed > 0 ||
                        testPending > 0 ||
                        testUnhandled > 0 ||
                        testUnsettled > 0 ||
                        testUnhandledOverflow)
                ) {
                    reject(
                        new TestFailureError(
                            `${testFailed} failed, ${testPending} pending, ${testUnhandled} unhandled, ${testUnsettled} unsettled of ${testTotal} total (${testPassed} passed)`,
                            summary.failures,
                        ),
                    );
                    return;
                }
                resolve(summary);
            }
            function finishError(err) {
                if (failedRun) return;
                failedRun = true;
                testRunning = false;
                reject(err);
            }
            function noteUnsettled(settled) {
                const optOutOnly = testSawOptOut && !testSawStrict;
                if (
                    !settled &&
                    !optOutOnly &&
                    !testUnsettledRecorded &&
                    (testStrictIntroducedWork || !testSawOptOut)
                ) {
                    testUnsettledRecorded = true;
                    testUnsettled = 1;
                    const detail = hasTimers
                        ? `unsettled work: pending event-loop work remained after ${settleMs} ms`
                        : `unsettled work: pending job queue work remained after ${settleMs} rounds`;
                    testRecordFailure(detail);
                    testPrintLine(`# ${detail}`);
                }
            }
            function afterQueue() {
                testCursor = 0;
                testQueueLength = 0;
                testQueue.length = 0;
                if (runOptions.settle) {
                    testSettle(
                        settleMs,
                        function (settled) {
                            noteUnsettled(settled);
                            finishSuccess();
                        },
                        function (error) {
                            finishError(error);
                        },
                    );
                } else {
                    testDrain(
                        undefined,
                        function () {
                            finishSuccess();
                        },
                        function (error) {
                            finishError(error);
                        },
                        true,
                    );
                }
            }
            function afterEntry(entrySettle, beforeIds) {
                if (entrySettle === false) {
                    testSawOptOut = true;
                } else {
                    testSawStrict = true;
                    if (introducedWork(beforeIds, activeWorkIds())) testStrictIntroducedWork = true;
                }
            }
            let nextRunning = false;
            let nextQueued;
            function next(index) {
                if (nextRunning) {
                    nextQueued = index;
                    return;
                }
                nextRunning = true;
                try {
                    let current = index;
                    while (current !== undefined && !failedRun) {
                        nextQueued = undefined;
                        runAt(current);
                        current = nextQueued;
                    }
                } finally {
                    nextRunning = false;
                }
            }
            function runAt(index) {
                if (failedRun) return;
                if (index >= end) {
                    afterQueue();
                    return;
                }
                const entry = testQueue[index];
                defineProperty(testQueue, index, {
                    __proto__: null,
                    value: null,
                    enumerable: true,
                    configurable: true,
                    writable: true,
                });
                const entryName = entry.name;
                const entryFn = entry.fn;
                const entryPending = entry.pending;
                const entrySkip = entry.skip;
                const entryTodo = entry.todo;
                const entryTimeout = entry.timeout;
                const entrySettle = entry.settle;
                const entryNodeResult = entry.nodeResult;
                let name = testLabel(entryName);
                testReported += 1;
                const runIndex = testReported;
                testTotal += 1;
                if (filter !== null && stringIndexOf(entryName, filter) === -1) {
                    testSkipped += 1;
                    testPrintVerdict(`ok ${runIndex} - ${name} # SKIP filter`);
                    next(index + 1);
                    return;
                }
                if (entryTodo || entrySkip !== null) {
                    testSkipped += 1;
                    const directive = entryTodo ? "# TODO" : "# SKIP";
                    const reason =
                        typeof entrySkip === "string" && entrySkip.length > 0
                            ? ` ${testOneLine(entrySkip, TEST_MAX_NAME)}`
                            : "";
                    testPrintVerdict(`ok ${runIndex} - ${name} ${directive}${reason}`);
                    next(index + 1);
                    return;
                }
                if (entryPending) {
                    testPending += 1;
                    const detail = `${name}: pending; no callback was supplied`;
                    testRecordFailure(detail);
                    testPrintVerdict(`not ok ${runIndex} - ${name} # PENDING`);
                    testPrintLine(`  ${detail}`);
                    next(index + 1);
                    return;
                }
                const countBefore = captureWorkIds(activeWorkIds());
                let signalState = null;
                const failEntry = function (error) {
                    testFailed += 1;
                    const description = testDescribeError(error);
                    const detail = `${name}: ${description}`;
                    const recorded = testRecordFailure(detail);
                    testPrintVerdict(`not ok ${runIndex} - ${name}`);
                    if (recorded) {
                        testPrintIndented(description);
                        testPrintStack(error);
                    }
                    afterEntry(entrySettle, countBefore);
                    next(index + 1);
                };
                const passEntry = function () {
                    testPassed += 1;
                    testPrintVerdict(`ok ${runIndex} - ${name}`);
                    afterEntry(entrySettle, countBefore);
                    next(index + 1);
                };
                const acceptSettled = function (settled) {
                    try {
                        if (entryNodeResult) {
                            const verdict = settled.value;
                            switch (verdict.status) {
                                case "skip":
                                case "filtered":
                                case "todo":
                                    testSkipped += 1;
                                    testPrintVerdict(`ok ${runIndex} - ${name} # ${
                                        verdict.status === "todo" ? "TODO" :
                                            verdict.status === "filtered" ? "SKIP only filter" : "SKIP"}`);
                                    afterEntry(entrySettle, countBefore);
                                    next(index + 1);
                                    return;
                                case "fail":
                                    name = testLabel(verdict.failure.path);
                                    failEntry(verdict.failure.reason);
                                    return;
                                case "pass":
                                    break;
                                default:
                                    failEntry(new NativeError("Invalid managed node:test verdict"));
                                    return;
                            }
                        }
                        passEntry();
                    } catch (error) {
                        failEntry(error);
                    }
                };
                try {
                    const context = { __proto__: null };
                    signalState = makeSignal();
                    defineField(context, "name", testLabel(entryName));
                    defineField(context, "signal", signalState.signal);
                    defineField(context, "diagnostic", function (message) {
                        testPrintLine(`# ${testOneLine(message, TEST_MAX_TEXT)}`);
                    });
                    const result = reflectApply(entryFn, undefined, [context]);
                    if (testGeneratorObject(result)) {
                        throw testError(
                            "VAEL_TEST_UNSUPPORTED",
                            `test "${name}" returned a generator object; the body did not run`,
                            "TypeError",
                        );
                    }
                    let firstThen;
                    const nativePromise = coreIsPromise(result);
                    if (!nativePromise) firstThen = testThen(result);
                    if (nativePromise || firstThen !== null) {
                        if (!hasTimers) throw testTimeoutUnavailable(name);
                        const timeoutPromise = testWithTimeout(
                            testResolveValue(result, [], 0, name, firstThen),
                            entryTimeout === undefined ? TEST_DEFAULT_TIMEOUT_MS : entryTimeout,
                            name,
                            function () {
                                if (signalState !== null) {
                                    signalState.abort(testTimeoutError(name, entryTimeout));
                                }
                            },
                        );
                        observePromiseOp(
                            timeoutPromise,
                            function (settled) {
                                if (signalState !== null) signalState.abort();
                                acceptSettled(settled);
                            },
                            function (error) {
                                if (signalState !== null) signalState.abort();
                                failEntry(error);
                            },
                        );
                        return;
                    }
                    if (signalState !== null) signalState.abort();
                    acceptSettled(testSettledWrapper("fulfilled", result));
                } catch (error) {
                    if (signalState !== null) signalState.abort();
                    failEntry(error);
                }
            }
            try {
                next(start);
            } catch (error) {
                finishError(error);
            }
        });
    }


    const testModule = freeze({
        test,
        run,
        MAX_TESTS: TEST_MAX,
        TestFailureError,
    });

    return {
        module: testModule,
        ensureHandler: testEnsureHandler,
    };
}
