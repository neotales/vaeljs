function installVaelResilience(host) {
    "use strict";

    const NativeError = Error;
    const NativeTypeError = TypeError;
    const NativeRangeError = RangeError;
    const NativeArray = Array;
    const NativeDate = Date;
    const NativePromise = Promise;
    const NativeSymbol = Symbol;
    const defineProperty = Object.defineProperty;
    const setPrototypeOf = Object.setPrototypeOf;
    const freeze = Object.freeze;
    const create = Object.create;
    const hasOwn =
        typeof Object.hasOwn === "function"
            ? Object.hasOwn
            : Function.prototype.call.bind(Object.prototype.hasOwnProperty);
    const arrayPush = Function.prototype.call.bind(Array.prototype.push);
    const arrayPop = Function.prototype.call.bind(Array.prototype.pop);
    const arraySlice = Function.prototype.call.bind(Array.prototype.slice);
    const arraySplice = Function.prototype.call.bind(Array.prototype.splice);
    const strTrim = Function.prototype.call.bind(String.prototype.trim);
    const strToUpperCase = Function.prototype.call.bind(String.prototype.toUpperCase);
    const strSplit = Function.prototype.call.bind(String.prototype.split);
    const strIndexOf = Function.prototype.call.bind(String.prototype.indexOf);
    const strSlice = Function.prototype.call.bind(String.prototype.slice);
    const charCodeAt = Function.prototype.call.bind(String.prototype.charCodeAt);
    const makeWeakSet = WeakSet;
    const weakSetHas = Function.prototype.call.bind(WeakSet.prototype.has);
    const weakSetAdd = Function.prototype.call.bind(WeakSet.prototype.add);
    const makeWeakMap = WeakMap;
    const weakMapGet = Function.prototype.call.bind(WeakMap.prototype.get);
    const weakMapSet = Function.prototype.call.bind(WeakMap.prototype.set);
    const toNativeString = String;
    const numberIsInteger = Number.isInteger;
    const numberIsFinite = Number.isFinite;
    const mathMin = Math.min;
    const mathMax = Math.max;
    const mathFloor = Math.floor;
    const mathCeil = Math.ceil;
    const mathRandom = Math.random;
    const promiseResolve = NativePromise.resolve.bind(NativePromise);
    const promiseReject = NativePromise.reject.bind(NativePromise);
    const promiseAllSettled = NativePromise.allSettled.bind(NativePromise);
    const promiseRace = NativePromise.race.bind(NativePromise);
    const promiseThen = Function.prototype.call.bind(NativePromise.prototype.then);
    const captureStackTrace = NativeError.captureStackTrace;
    const symbolIterator = NativeSymbol.iterator;
    const symbolDispose =
        typeof NativeSymbol.dispose === "symbol" ? NativeSymbol.dispose : null;

    if (!host || typeof host !== "object") {
        throw new NativeTypeError("vael:resilience host must be an object");
    }

    function resolveDep(hostKey, specifier) {
        if (typeof host[hostKey] === "object" && host[hostKey] !== null) {
            return host[hostKey];
        }
        if (typeof host.getModule === "function") {
            return host.getModule(specifier);
        }
        return null;
    }

    const errMod = resolveDep("error", "vael:error");
    const resMod = resolveDep("results", "vael:results");
    const concMod = resolveDep("concurrency", "vael:concurrency");

    if (
        !errMod ||
        typeof errMod !== "object" ||
        typeof errMod.CancelledError !== "function" ||
        typeof errMod.TimeoutError !== "function" ||
        typeof errMod.CancelledError.is !== "function" ||
        typeof errMod.TimeoutError.is !== "function"
    ) {
        throw new NativeTypeError(
            "vael:resilience host requires vael:error exports (CancelledError, TimeoutError)",
        );
    }

    if (
        !resMod ||
        typeof resMod.isResult !== "function" ||
        typeof resMod.isOk !== "function" ||
        typeof resMod.isFail !== "function" ||
        typeof resMod.ok !== "function" ||
        typeof resMod.fail !== "function"
    ) {
        throw new NativeTypeError(
            "vael:resilience host requires vael:results exports (isResult, isOk, isFail, ok, fail)",
        );
    }

    if (
        !concMod ||
        typeof concMod.CancellationSource !== "function" ||
        typeof concMod.ConcurrencyError !== "function" ||
        typeof concMod.sleep !== "function" ||
        typeof concMod.hasTimers !== "boolean"
    ) {
        throw new NativeTypeError(
            "vael:resilience host requires vael:concurrency exports (CancellationSource, ConcurrencyError, sleep, hasTimers)",
        );
    }

    const CancelledError = errMod.CancelledError;
    const TimeoutError = errMod.TimeoutError;
    const isCancelledError = CancelledError.is.bind(CancelledError);
    const isTimeoutError = TimeoutError.is.bind(TimeoutError);
    const isResult = resMod.isResult;
    const isOk = resMod.isOk;
    const ok = resMod.ok;
    const fail = resMod.fail;
    const CancellationSource = concMod.CancellationSource;
    const ConcurrencyError = concMod.ConcurrencyError;
    const concSleep = concMod.sleep;
    const hasTimers = concMod.hasTimers;

    const hostNowMs =
        typeof host.nowMs === "function" ? host.nowMs : () => NativeDate.now();

    const MAX_TIMER_MS = 2147483647;
    const MAX_BREAKER_WINDOW_SIZE = 100000;

    const policySpecs = new makeWeakSet();
    const policyPayloads = new makeWeakMap();
    const resilienceErrors = new makeWeakSet();
    const circuitBreakers = new makeWeakSet();
    const bulkheads = new makeWeakSet();
    const rateLimiters = new makeWeakSet();

    function noop() {}

    function defineOwnData(
        target,
        key,
        value,
        enumerable,
        writable,
        configurable = true,
    ) {
        defineProperty(target, key, {
            __proto__: null,
            value,
            enumerable,
            writable,
            configurable,
        });
    }

    function readOwn(obj, key) {
        return hasOwn(obj, key) ? obj[key] : undefined;
    }

    function assertOptionalOptions(options, name) {
        if (options !== undefined && options !== null && typeof options !== "object") {
            throw new NativeTypeError(name + " options must be an object when provided");
        }
    }

    function isPromiseLike(value) {
        if (
            value === null ||
            (typeof value !== "object" && typeof value !== "function") ||
            isResult(value)
        ) {
            return false;
        }
        try {
            return typeof value.then === "function";
        } catch {
            return false;
        }
    }

    function observeThenable(value) {
        try {
            promiseThen(promiseResolve(value), noop, noop);
        } catch {
            // Ignore observation errors on pathological thenables.
        }
    }

    function validateAbortSignal(signal) {
        if (
            signal === null ||
            typeof signal !== "object" ||
            typeof signal.aborted !== "boolean" ||
            typeof signal.addEventListener !== "function"
        ) {
            throw new NativeTypeError(
                "signal must implement AbortSignalLike (aborted, addEventListener)",
            );
        }
    }

    function toCancelError(reason) {
        if (reason instanceof NativeError) {
            return reason;
        }
        if (reason === undefined) {
            return new CancelledError();
        }
        return new CancelledError({ __proto__: null, reason });
    }

    function validateClock(clock, callerName) {
        if (clock === undefined) return SystemClock;
        if (clock === null || typeof clock !== "object" || typeof clock.nowMs !== "function") {
            throw new ResilienceError(
                "VAEL_RESILIENCE_INVALID_POLICY",
                callerName + " clock must implement { nowMs(): number }",
            );
        }
        return clock;
    }

    /**
     * Error raised by `vael:resilience` for invalid policy configuration or
     * rejected execution outcomes (`breaker_open`, `bulkhead_full`, etc.).
     */
    class ResilienceError extends NativeError {
        constructor(code, message, options) {
            if (typeof code !== "string" || code.length === 0) {
                throw new NativeTypeError("ResilienceError code must be a non-empty string");
            }
            assertOptionalOptions(options, "ResilienceError");
            const msg = message === undefined ? code : toNativeString(message);
            const hasCause = options != null && hasOwn(options, "cause");
            super(msg, hasCause ? { __proto__: null, cause: options.cause } : undefined);

            defineOwnData(this, "name", "ResilienceError", false, false);
            defineOwnData(this, "code", code, true, false, false);

            const reason = options != null ? readOwn(options, "reason") : undefined;
            if (reason !== undefined) {
                defineOwnData(this, "reason", reason, true, false);
            }

            if (typeof captureStackTrace === "function" && new.target !== undefined) {
                captureStackTrace(this, new.target);
            }
            setPrototypeOf(this, new.target.prototype);
            weakSetAdd(resilienceErrors, this);
        }
    }
    freeze(ResilienceError.prototype);
    freeze(ResilienceError);

    // -------------------------------------------------------------------------
    // Clocks: SystemClock, ManualClock
    // -------------------------------------------------------------------------

    let hasSystemNow = false;
    let lastSystemNowMs = 0;

    /** Monotonic-clamped system clock backed by `host.nowMs()` (or `Date.now()`). */
    const SystemClock = freeze({
        nowMs() {
            const raw = hostNowMs();
            if (typeof raw === "number" && numberIsFinite(raw)) {
                if (!hasSystemNow || raw > lastSystemNowMs) {
                    hasSystemNow = true;
                    lastSystemNowMs = raw;
                }
            }
            return lastSystemNowMs;
        },
    });

    /** Deterministic injectable clock whose time only moves via `advance()` or `set()`. */
    class ManualClock {
        #nowMs;

        constructor(initialMs) {
            const init = initialMs === undefined ? 0 : initialMs;
            if (typeof init !== "number" || !numberIsFinite(init) || init < 0) {
                throw new NativeRangeError(
                    "ManualClock initialMs must be a finite non-negative number",
                );
            }
            this.#nowMs = init;
        }

        nowMs() {
            return this.#nowMs;
        }

        advance(ms) {
            if (typeof ms !== "number" || !numberIsFinite(ms) || ms < 0) {
                throw new NativeRangeError(
                    "ManualClock.advance ms must be a finite non-negative number",
                );
            }
            this.#nowMs += ms;
        }

        set(ms) {
            if (typeof ms !== "number" || !numberIsFinite(ms) || ms < 0) {
                throw new NativeRangeError(
                    "ManualClock.set ms must be a finite non-negative number",
                );
            }
            if (ms < this.#nowMs) {
                throw new NativeRangeError("ManualClock.set cannot move backwards");
            }
            this.#nowMs = ms;
        }
    }
    freeze(ManualClock.prototype);

    // -------------------------------------------------------------------------
    // Delay strategies
    // -------------------------------------------------------------------------

    function assertNonNegativeFinite(value, label) {
        if (typeof value !== "number" || !numberIsFinite(value) || value < 0) {
            throw new ResilienceError(
                "VAEL_RESILIENCE_INVALID_POLICY",
                label + " must be a finite non-negative number",
            );
        }
    }

    function validateDelayConfig(delay) {
        if (delay === null || typeof delay !== "object") {
            throw new ResilienceError(
                "VAEL_RESILIENCE_INVALID_POLICY",
                "Delay config must be an object",
            );
        }
        const kind = readOwn(delay, "kind");
        if (kind === "fixed") {
            assertNonNegativeFinite(readOwn(delay, "ms"), "Delay.fixed ms");
            return;
        }
        if (kind === "exponential") {
            assertNonNegativeFinite(readOwn(delay, "baseMs"), "Delay.exponential baseMs");
            assertNonNegativeFinite(readOwn(delay, "maxMs"), "Delay.exponential maxMs");
            return;
        }
        if (kind === "jittered_exponential") {
            assertNonNegativeFinite(
                readOwn(delay, "baseMs"),
                "Delay.jitteredExponential baseMs",
            );
            assertNonNegativeFinite(
                readOwn(delay, "maxMs"),
                "Delay.jitteredExponential maxMs",
            );
            const rand = readOwn(delay, "random");
            if (rand !== undefined && typeof rand !== "function") {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Delay.jitteredExponential random must be a function",
                );
            }
            return;
        }
        throw new ResilienceError(
            "VAEL_RESILIENCE_INVALID_POLICY",
            "Unknown Delay kind: " + toNativeString(kind),
        );
    }

    function computeNextDelay(delay, previous) {
        if (delay.kind === "fixed") {
            return delay.ms;
        }
        if (delay.kind === "exponential") {
            const wait = previous === undefined ? delay.baseMs : previous * 2;
            return mathMin(wait, delay.maxMs);
        }
        // jittered_exponential: min(maxMs, randomBetween(baseMs, (previous ?? baseMs) * 3))
        const base = delay.baseMs;
        const ceiling = (previous === undefined ? base : previous) * 3;
        let drawn;
        if (ceiling <= base) {
            drawn = base;
        } else {
            const randFn = delay.random !== undefined ? delay.random : mathRandom;
            let r = randFn();
            if (typeof r !== "number" || !numberIsFinite(r) || r < 0) {
                r = 0;
            } else if (r > 1) {
                r = 1;
            }
            if (r === 0) {
                drawn = base;
            } else if (!numberIsFinite(ceiling)) {
                drawn = delay.maxMs;
            } else {
                const diff = ceiling - base;
                drawn = numberIsFinite(diff) ? base + diff * r : delay.maxMs;
            }
        }
        return mathMin(drawn, delay.maxMs);
    }

    /** Retry backoff delay builders matching `neotales-retry`. */
    const Delay = freeze({
        fixed(ms) {
            assertNonNegativeFinite(ms, "Delay.fixed ms");
            return freeze({ kind: "fixed", ms });
        },
        exponential(options) {
            if (options === null || typeof options !== "object") {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Delay.exponential expected an options object",
                );
            }
            const baseMs = readOwn(options, "baseMs");
            const maxMs = readOwn(options, "maxMs");
            assertNonNegativeFinite(baseMs, "Delay.exponential baseMs");
            assertNonNegativeFinite(maxMs, "Delay.exponential maxMs");
            return freeze({ kind: "exponential", baseMs, maxMs });
        },
        jitteredExponential(options) {
            if (options === null || typeof options !== "object") {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Delay.jitteredExponential expected an options object",
                );
            }
            const baseMs = readOwn(options, "baseMs");
            const maxMs = readOwn(options, "maxMs");
            const random = readOwn(options, "random");
            assertNonNegativeFinite(baseMs, "Delay.jitteredExponential baseMs");
            assertNonNegativeFinite(maxMs, "Delay.jitteredExponential maxMs");
            if (random !== undefined && typeof random !== "function") {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Delay.jitteredExponential random must be a function",
                );
            }
            if (random !== undefined) {
                return freeze({
                    kind: "jittered_exponential",
                    baseMs,
                    maxMs,
                    random,
                });
            }
            return freeze({ kind: "jittered_exponential", baseMs, maxMs });
        },
    });

    // -------------------------------------------------------------------------
    // Outcomes, classification, and events
    // -------------------------------------------------------------------------

    function defaultClassify(item) {
        return item.kind === "rejected" ? "unhandled" : "handled";
    }

    function outcomeEvent(outcome) {
        const attempt = outcome.attempt;
        switch (outcome.kind) {
            case "success":
                return { kind: "success", attempt, reason: "completed" };
            case "failure":
                return {
                    kind: "failure",
                    attempt,
                    reason:
                        outcome.class === "handled"
                            ? "handled_failure"
                            : "unhandled_failure",
                };
            case "cancelled":
                return { kind: "cancelled", attempt, reason: "caller_cancelled" };
            case "timed_out":
                return { kind: "timed_out", attempt, reason: "deadline" };
            case "rejected":
                return { kind: "rejected", attempt, reason: outcome.reason };
        }
    }

    function safeEmit(onEvent, event) {
        if (onEvent === undefined) return;
        try {
            onEvent(event);
        } catch {
            // Observer errors never alter resilience outcomes.
        }
    }

    function isHandledOutcome(classify, outcome) {
        if (outcome.kind === "success" || outcome.kind === "cancelled") {
            return false;
        }
        if (outcome.kind === "failure") {
            return outcome.class === "handled";
        }
        if (outcome.kind === "timed_out") {
            return classify({ kind: "timeout", timeoutMs: outcome.timeoutMs }) === "handled";
        }
        return classify({ kind: "rejected", reason: outcome.reason }) === "handled";
    }

    function stopsHedge(classify, outcome) {
        if (outcome.kind === "failure") {
            return outcome.class !== "handled";
        }
        if (outcome.kind === "timed_out") {
            return classify({ kind: "timeout", timeoutMs: outcome.timeoutMs }) !== "handled";
        }
        // Sibling-policy rejections and cancellations are not wins: keep
        // running healthy branches and fall back to lastNonWinOutcome only
        // after every branch has settled.
        if (outcome.kind === "rejected" || outcome.kind === "cancelled") {
            return false;
        }
        return true;
    }

    function makeCancelOutcome(signal, attempt) {
        return { kind: "cancelled", reason: signal.reason, attempt };
    }

    function isConvertibleOutcome(outcome) {
        return outcome.kind !== "success" && outcome.kind !== "cancelled";
    }

    /** Convert an `Outcome<T, E>` into a `Result<T, E | TimeoutError | CancelledError | ResilienceError>`. */
    function outcomeToResult(outcome) {
        if (outcome === null || typeof outcome !== "object") {
            throw new NativeTypeError("outcomeToResult expected an Outcome object");
        }
        switch (outcome.kind) {
            case "success":
                return ok(outcome.value);
            case "failure":
                return fail(outcome.error);
            case "timed_out":
                return fail(new TimeoutError({ __proto__: null, timeoutMs: outcome.timeoutMs }));
            case "cancelled":
                return fail(toCancelError(outcome.reason));
            case "rejected":
                return fail(
                    new ResilienceError(
                        "VAEL_RESILIENCE_REJECTED",
                        "Execution rejected: " + toNativeString(outcome.reason),
                        { __proto__: null, reason: outcome.reason },
                    ),
                );
            default:
                throw new NativeTypeError(
                    "outcomeToResult received unknown outcome kind: " +
                        toNativeString(outcome.kind),
                );
        }
    }

    // -------------------------------------------------------------------------
    // CircuitBreaker
    // -------------------------------------------------------------------------

    const breakerInternals = new makeWeakMap();

    /**
     * Isolate-local circuit breaker supporting `"consecutive"` (default) and
     * `"rate"` failure modes, single `half_open` probe admission, `isolate()`,
     * `reset()`, and `execute` / `executeSync`.
     */
    class CircuitBreaker {
        #phase;
        #mode;
        #threshold;
        #failureRateThreshold;
        #minimumCalls;
        #windowSize;
        #breakForMs;
        #clock;
        #consecutive;
        #openedAt;
        #probe;
        #isolated;
        #window;
        #windowPos;
        #windowCount;
        #windowFailures;
        #epoch;

        constructor(options) {
            if (options === null || typeof options !== "object") {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "CircuitBreaker expected an options object",
                );
            }
            const rawMode = readOwn(options, "mode");
            const mode = rawMode === undefined ? "consecutive" : rawMode;
            if (mode !== "consecutive" && mode !== "rate") {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "CircuitBreaker mode must be 'consecutive' or 'rate'",
                );
            }

            const breakForMs = readOwn(options, "breakForMs");
            assertNonNegativeFinite(breakForMs, "CircuitBreaker breakForMs");
            const clock = validateClock(readOwn(options, "clock"), "CircuitBreaker");

            this.#mode = mode;
            this.#breakForMs = breakForMs;
            this.#clock = clock;

            if (mode === "consecutive") {
                const threshold = readOwn(options, "threshold");
                if (typeof threshold !== "number" || !numberIsInteger(threshold) || threshold < 1) {
                    throw new ResilienceError(
                        "VAEL_RESILIENCE_INVALID_POLICY",
                        "CircuitBreaker threshold must be an integer >= 1",
                    );
                }
                this.#threshold = threshold;
                this.#failureRateThreshold = 0;
                this.#minimumCalls = 0;
                this.#windowSize = 0;
                this.#window = null;
            } else {
                const rate = readOwn(options, "failureRateThreshold");
                if (typeof rate !== "number" || !numberIsFinite(rate) || rate <= 0 || rate > 1) {
                    throw new ResilienceError(
                        "VAEL_RESILIENCE_INVALID_POLICY",
                        "CircuitBreaker failureRateThreshold must be in (0, 1]",
                    );
                }
                const minCalls = readOwn(options, "minimumCalls");
                if (typeof minCalls !== "number" || !numberIsInteger(minCalls) || minCalls < 1) {
                    throw new ResilienceError(
                        "VAEL_RESILIENCE_INVALID_POLICY",
                        "CircuitBreaker minimumCalls must be an integer >= 1",
                    );
                }
                const winSize = readOwn(options, "windowSize");
                if (
                    typeof winSize !== "number" ||
                    !numberIsInteger(winSize) ||
                    winSize < minCalls ||
                    winSize > MAX_BREAKER_WINDOW_SIZE
                ) {
                    throw new ResilienceError(
                        "VAEL_RESILIENCE_INVALID_POLICY",
                        "CircuitBreaker windowSize must be an integer between minimumCalls and " +
                            MAX_BREAKER_WINDOW_SIZE,
                    );
                }
                this.#threshold = 0;
                this.#failureRateThreshold = rate;
                this.#minimumCalls = minCalls;
                this.#windowSize = winSize;
                this.#window = new NativeArray(winSize);
            }

            this.#phase = "closed";
            this.#consecutive = 0;
            this.#openedAt = null;
            this.#probe = false;
            this.#isolated = false;
            this.#windowPos = 0;
            this.#windowCount = 0;
            this.#windowFailures = 0;
            this.#epoch = 0;

            weakSetAdd(circuitBreakers, this);
            weakMapSet(breakerInternals, this, {
                admit: () => this.#admit(),
                settle: (ticket, outcome, counts) => this.#settle(ticket, outcome, counts),
                releaseUnsettled: (ticket) => {
                    if (!ticket.settled && ticket.probe && ticket.epoch === this.#epoch) {
                        this.#probe = false;
                    }
                },
            });
        }

        get state() {
            return this.#phase;
        }

        reset() {
            this.#epoch += 1;
            this.#phase = "closed";
            this.#consecutive = 0;
            this.#openedAt = null;
            this.#probe = false;
            this.#isolated = false;
            this.#clearWindow();
        }

        isolate() {
            this.#epoch += 1;
            this.#isolated = true;
            this.#phase = "open";
            this.#probe = false;
            this.#consecutive = 0;
            this.#openedAt = this.#clock.nowMs();
            this.#clearWindow();
        }

        #clearWindow() {
            if (this.#window === null) return;
            this.#windowPos = 0;
            this.#windowCount = 0;
            this.#windowFailures = 0;
        }

        #recordWindow(failed) {
            const val = failed ? 1 : 0;
            if (this.#windowCount < this.#windowSize) {
                this.#window[this.#windowPos] = val;
                this.#windowCount += 1;
                this.#windowFailures += val;
            } else {
                const evicted = this.#window[this.#windowPos];
                this.#windowFailures = this.#windowFailures - evicted + val;
                this.#window[this.#windowPos] = val;
            }
            this.#windowPos = (this.#windowPos + 1) % this.#windowSize;
        }

        #admit() {
            const epoch = this.#epoch;
            if (this.#isolated) {
                return { kind: "rejected", probe: false, settled: true, epoch };
            }
            if (this.#phase === "closed") {
                return { kind: "allowed", probe: false, settled: false, epoch };
            }
            if (this.#phase === "open") {
                const nowMs = this.#clock.nowMs();
                const elapsed =
                    this.#openedAt !== null ? mathMax(0, nowMs - this.#openedAt) : 0;
                if (elapsed >= this.#breakForMs && !this.#probe) {
                    this.#phase = "half_open";
                    this.#probe = true;
                    return { kind: "probe", probe: true, settled: false, epoch };
                }
                return { kind: "rejected", probe: false, settled: true, epoch };
            }
            // half_open
            if (this.#probe) {
                return { kind: "rejected", probe: false, settled: true, epoch };
            }
            this.#probe = true;
            return { kind: "probe", probe: true, settled: false, epoch };
        }

        #settle(ticket, outcome, countsAsHandled) {
            ticket.settled = true;
            if (ticket.epoch !== this.#epoch) {
                return;
            }
            if (ticket.probe) {
                this.#probe = false;
            }
            if (this.#isolated) {
                return;
            }
            if (outcome.kind === "cancelled") {
                return;
            }
            if (outcome.kind === "success") {
                if (ticket.probe) {
                    this.#clearWindow();
                    this.#consecutive = 0;
                    this.#phase = "closed";
                    this.#openedAt = null;
                    return "breaker_closed";
                }
                if (this.#phase !== "closed") {
                    return;
                }
                if (this.#mode === "rate") {
                    this.#recordWindow(false);
                }
                this.#consecutive = 0;
                return;
            }
            if (!countsAsHandled) {
                return;
            }
            if (ticket.probe) {
                this.#phase = "open";
                this.#openedAt = this.#clock.nowMs();
                this.#consecutive = 0;
                this.#clearWindow();
                return "breaker_open";
            }
            if (this.#phase !== "closed") {
                return;
            }
            if (this.#mode === "consecutive") {
                this.#consecutive += 1;
                if (this.#consecutive >= this.#threshold) {
                    this.#phase = "open";
                    this.#openedAt = this.#clock.nowMs();
                    this.#consecutive = 0;
                    return "breaker_open";
                }
            } else {
                this.#recordWindow(true);
                if (
                    this.#windowCount >= this.#minimumCalls &&
                    this.#windowFailures / this.#windowCount >= this.#failureRateThreshold
                ) {
                    this.#phase = "open";
                    this.#openedAt = this.#clock.nowMs();
                    this.#clearWindow();
                    return "breaker_open";
                }
            }
        }

        execute(operation, options) {
            return new Pipeline([Policy.breaker(this)]).execute(operation, options);
        }

        executeSync(operation, options) {
            return new Pipeline([Policy.breaker(this)]).executeSync(operation, options);
        }
    }
    freeze(CircuitBreaker.prototype);

    // -------------------------------------------------------------------------
    // Bulkhead (with idempotent Permit)
    // -------------------------------------------------------------------------

    class Permit {
        #released;
        #onRelease;

        constructor(onRelease) {
            this.#released = false;
            this.#onRelease = onRelease;
        }

        get released() {
            return this.#released;
        }

        release() {
            if (this.#released) return;
            this.#released = true;
            const cb = this.#onRelease;
            this.#onRelease = null;
            if (cb !== null) cb();
        }
    }

    if (symbolDispose !== null) {
        defineOwnData(
            Permit.prototype,
            symbolDispose,
            function disposePermit() {
                this.release();
            },
            false,
            true,
        );
    }
    freeze(Permit.prototype);

    function subscribeAbortOnce(signal, onAbort) {
        const handler = () => onAbort();
        signal.addEventListener("abort", handler, { __proto__: null, once: true });
        return () => {
            if (typeof signal.removeEventListener === "function") {
                signal.removeEventListener("abort", handler);
            }
        };
    }

    /**
     * Concurrency bulkhead with `maxInFlight` slots, optional bounded FIFO
     * `maxQueue`, `tryAcquire()`, cancellable `acquire()`, and `execute`/`executeSync`.
     */
    class Bulkhead {
        #maxInFlight;
        #maxQueue;
        #inFlight;
        #waiters;

        constructor(options) {
            if (options === null || typeof options !== "object") {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Bulkhead expected an options object",
                );
            }
            const maxInFlight = readOwn(options, "maxInFlight");
            if (
                typeof maxInFlight !== "number" ||
                !numberIsInteger(maxInFlight) ||
                maxInFlight < 1
            ) {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Bulkhead maxInFlight must be an integer >= 1",
                );
            }
            const rawMaxQueue = readOwn(options, "maxQueue");
            const maxQueue = rawMaxQueue === undefined ? 0 : rawMaxQueue;
            if (
                typeof maxQueue !== "number" ||
                !numberIsInteger(maxQueue) ||
                maxQueue < 0
            ) {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Bulkhead maxQueue must be an integer >= 0",
                );
            }

            this.#maxInFlight = maxInFlight;
            this.#maxQueue = maxQueue;
            this.#inFlight = 0;
            this.#waiters = [];
            weakSetAdd(bulkheads, this);
        }

        get maxInFlight() {
            return this.#maxInFlight;
        }

        get maxQueue() {
            return this.#maxQueue;
        }

        get inFlight() {
            return this.#inFlight;
        }

        get queued() {
            return this.#waiters.length;
        }

        #releaseSlot() {
            if (this.#waiters.length > 0) {
                const waiter = this.#waiters[0];
                arraySplice(this.#waiters, 0, 1);
                waiter.unsub();
                waiter.resolve(new Permit(() => this.#releaseSlot()));
                return;
            }
            if (this.#inFlight > 0) {
                this.#inFlight -= 1;
            }
        }

        tryAcquire() {
            if (this.#inFlight < this.#maxInFlight) {
                this.#inFlight += 1;
                return new Permit(() => this.#releaseSlot());
            }
            return null;
        }

        acquire(options) {
            let signal;
            try {
                assertOptionalOptions(options, "Bulkhead.acquire");
                signal = options != null ? readOwn(options, "signal") : undefined;
                if (signal !== undefined) {
                    validateAbortSignal(signal);
                }
            } catch (err) {
                return promiseReject(err);
            }

            if (signal !== undefined && signal.aborted) {
                return promiseReject(toCancelError(signal.reason));
            }
            if (this.#inFlight < this.#maxInFlight) {
                this.#inFlight += 1;
                return promiseResolve(new Permit(() => this.#releaseSlot()));
            }
            if (this.#waiters.length >= this.#maxQueue) {
                return promiseReject(
                    new ResilienceError(
                        "VAEL_RESILIENCE_REJECTED",
                        "Bulkhead queue is full",
                        { __proto__: null, reason: "bulkhead_full" },
                    ),
                );
            }

            return new NativePromise((resolve, reject) => {
                const waiter = { resolve, reject, unsub: noop };
                arrayPush(this.#waiters, waiter);
                if (signal !== undefined) {
                    waiter.unsub = subscribeAbortOnce(signal, () => {
                        for (let i = 0; i < this.#waiters.length; i++) {
                            if (this.#waiters[i] === waiter) {
                                arraySplice(this.#waiters, i, 1);
                                break;
                            }
                        }
                        waiter.unsub = noop;
                        reject(toCancelError(signal.reason));
                    });
                }
            });
        }

        execute(operation, options) {
            return new Pipeline([Policy.bulkhead(this)]).execute(operation, options);
        }

        executeSync(operation, options) {
            return new Pipeline([Policy.bulkhead(this)]).executeSync(operation, options);
        }
    }
    freeze(Bulkhead.prototype);

    // -------------------------------------------------------------------------
    // RateLimiter
    // -------------------------------------------------------------------------

    /**
     * Token-bucket and fixed-window rate limiter with injectable `Clock`,
     * non-blocking `tryAcquire(cost?)`, and async waiting `acquire()`.
     */
    class RateLimiter {
        #algorithm;
        #capacity;
        #refill;
        #intervalMs;
        #limit;
        #windowMs;
        #clock;
        #tokens;
        #updatedMs;
        #count;
        #windowStartMs;

        constructor(options) {
            if (options === null || typeof options !== "object") {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "RateLimiter expected an options object",
                );
            }
            const algorithm = readOwn(options, "algorithm");
            const clock = validateClock(readOwn(options, "clock"), "RateLimiter");
            this.#clock = clock;

            if (algorithm === "token_bucket") {
                const capacity = readOwn(options, "capacity");
                const refill = readOwn(options, "refill");
                const intervalMs = readOwn(options, "intervalMs");
                if (typeof capacity !== "number" || !numberIsInteger(capacity) || capacity < 1) {
                    throw new ResilienceError(
                        "VAEL_RESILIENCE_INVALID_POLICY",
                        "RateLimiter capacity must be an integer >= 1",
                    );
                }
                if (typeof refill !== "number" || !numberIsInteger(refill) || refill < 0) {
                    throw new ResilienceError(
                        "VAEL_RESILIENCE_INVALID_POLICY",
                        "RateLimiter refill must be an integer >= 0",
                    );
                }
                if (
                    typeof intervalMs !== "number" ||
                    !numberIsFinite(intervalMs) ||
                    intervalMs <= 0
                ) {
                    throw new ResilienceError(
                        "VAEL_RESILIENCE_INVALID_POLICY",
                        "RateLimiter intervalMs must be a finite number > 0",
                    );
                }
                this.#algorithm = "token_bucket";
                this.#capacity = capacity;
                this.#refill = refill;
                this.#intervalMs = intervalMs;
                this.#limit = capacity;
                this.#windowMs = 0;
                this.#tokens = capacity;
                this.#updatedMs = clock.nowMs();
                this.#count = 0;
                this.#windowStartMs = 0;
            } else if (algorithm === "fixed_window") {
                const limit = readOwn(options, "limit");
                const windowMs = readOwn(options, "windowMs");
                if (typeof limit !== "number" || !numberIsInteger(limit) || limit < 1) {
                    throw new ResilienceError(
                        "VAEL_RESILIENCE_INVALID_POLICY",
                        "RateLimiter limit must be an integer >= 1",
                    );
                }
                if (
                    typeof windowMs !== "number" ||
                    !numberIsFinite(windowMs) ||
                    windowMs <= 0
                ) {
                    throw new ResilienceError(
                        "VAEL_RESILIENCE_INVALID_POLICY",
                        "RateLimiter windowMs must be a finite number > 0",
                    );
                }
                this.#algorithm = "fixed_window";
                this.#capacity = limit;
                this.#refill = 0;
                this.#intervalMs = 0;
                this.#limit = limit;
                this.#windowMs = windowMs;
                this.#tokens = 0;
                this.#updatedMs = 0;
                this.#count = 0;
                this.#windowStartMs = clock.nowMs();
            } else {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "RateLimiter algorithm must be 'token_bucket' or 'fixed_window'",
                );
            }
            weakSetAdd(rateLimiters, this);
        }

        static tokenBucket(options) {
            if (options === null || typeof options !== "object") {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "RateLimiter.tokenBucket expected an options object",
                );
            }
            return new RateLimiter({
                __proto__: null,
                algorithm: "token_bucket",
                capacity: readOwn(options, "capacity"),
                refill: readOwn(options, "refill"),
                intervalMs: readOwn(options, "intervalMs"),
                clock: readOwn(options, "clock"),
            });
        }

        static fixedWindow(options) {
            if (options === null || typeof options !== "object") {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "RateLimiter.fixedWindow expected an options object",
                );
            }
            return new RateLimiter({
                __proto__: null,
                algorithm: "fixed_window",
                limit: readOwn(options, "limit"),
                windowMs: readOwn(options, "windowMs"),
                clock: readOwn(options, "clock"),
            });
        }

        #validateCost(cost) {
            const c = cost === undefined ? 1 : cost;
            const maxCost =
                this.#algorithm === "token_bucket" ? this.#capacity : this.#limit;
            if (typeof c !== "number" || !numberIsInteger(c) || c < 1 || c > maxCost) {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "RateLimiter cost must be an integer between 1 and " + maxCost,
                );
            }
            return c;
        }

        #refillAt(nowMs) {
            if (this.#algorithm === "token_bucket") {
                const elapsed = mathMax(0, nowMs - this.#updatedMs);
                const intervals = mathFloor(elapsed / this.#intervalMs);
                if (intervals > 0) {
                    const added = intervals * this.#refill;
                    this.#tokens = mathMin(this.#capacity, this.#tokens + added);
                    this.#updatedMs = this.#updatedMs + intervals * this.#intervalMs;
                }
            } else {
                const elapsed = mathMax(0, nowMs - this.#windowStartMs);
                if (elapsed >= this.#windowMs) {
                    this.#windowStartMs = nowMs;
                    this.#count = 0;
                }
            }
        }

        tryAcquire(cost) {
            const c = this.#validateCost(cost);
            const nowMs = this.#clock.nowMs();
            this.#refillAt(nowMs);
            if (this.#algorithm === "token_bucket") {
                if (this.#tokens < c) return false;
                this.#tokens -= c;
                return true;
            }
            if (this.#count + c > this.#limit) return false;
            this.#count += c;
            return true;
        }

        async acquire(options) {
            assertOptionalOptions(options, "RateLimiter.acquire");
            const c = this.#validateCost(
                options != null ? readOwn(options, "cost") : undefined,
            );
            const signal = options != null ? readOwn(options, "signal") : undefined;
            if (signal !== undefined) {
                validateAbortSignal(signal);
            }
            const sleeper = options != null ? readOwn(options, "sleeper") : undefined;
            if (sleeper !== undefined && typeof sleeper !== "function") {
                throw new NativeTypeError("RateLimiter.acquire sleeper must be a function");
            }

            if (signal !== undefined && signal.aborted) {
                throw toCancelError(signal.reason);
            }

            while (!this.tryAcquire(c)) {
                const nowMs = this.#clock.nowMs();
                let waitMs;
                if (this.#algorithm === "token_bucket") {
                    if (this.#refill === 0) {
                        throw new ResilienceError(
                            "VAEL_RESILIENCE_INVALID_POLICY",
                            "RateLimiter cannot satisfy deficit when refill is 0",
                        );
                    }
                    const deficit = c - this.#tokens;
                    const intervalsNeeded = mathCeil(deficit / this.#refill);
                    const nextAt = this.#updatedMs + intervalsNeeded * this.#intervalMs;
                    waitMs = mathMax(0, nextAt - nowMs);
                } else {
                    waitMs = mathMax(0, this.#windowStartMs + this.#windowMs - nowMs);
                }

                await sleepWithFallback(waitMs, signal, sleeper);
                if (signal !== undefined && signal.aborted) {
                    throw toCancelError(signal.reason);
                }
            }
        }
    }
    freeze(RateLimiter.prototype);

    // -------------------------------------------------------------------------
    // Sleep helper shared by retry, timeout, hedge, rateLimit
    // -------------------------------------------------------------------------

    const neverAbortSignal = freeze({
        aborted: false,
        reason: undefined,
        addEventListener: noop,
        removeEventListener: noop,
    });

    async function sleepWithFallback(ms, signal, customSleeper) {
        if (signal !== undefined && signal.aborted) {
            throw toCancelError(signal.reason);
        }
        if (customSleeper !== undefined) {
            await customSleeper(ms, signal !== undefined ? signal : neverAbortSignal);
            return;
        }
        if (ms === 0 && !hasTimers) {
            await promiseResolve(undefined);
            return;
        }
        await concSleep(
            ms,
            signal !== undefined ? { __proto__: null, signal } : undefined,
        );
    }

    // -------------------------------------------------------------------------
    // Policy constructors
    // -------------------------------------------------------------------------

    function validateRetryConfig(config) {
        if (config === null || typeof config !== "object") {
            throw new ResilienceError(
                "VAEL_RESILIENCE_INVALID_POLICY",
                "RetryConfig must be an object",
            );
        }
        const maxAttempts = readOwn(config, "maxAttempts");
        if (
            typeof maxAttempts !== "number" ||
            !numberIsInteger(maxAttempts) ||
            maxAttempts < 1
        ) {
            throw new ResilienceError(
                "VAEL_RESILIENCE_INVALID_POLICY",
                "RetryConfig maxAttempts must be an integer >= 1",
            );
        }
        const delay = readOwn(config, "delay");
        validateDelayConfig(delay);

        const budgetMs = readOwn(config, "budgetMs");
        if (budgetMs !== undefined) {
            assertNonNegativeFinite(budgetMs, "RetryConfig budgetMs");
        }
        const shouldRetry = readOwn(config, "shouldRetry");
        if (shouldRetry !== undefined && typeof shouldRetry !== "function") {
            throw new ResilienceError(
                "VAEL_RESILIENCE_INVALID_POLICY",
                "RetryConfig shouldRetry must be a function",
            );
        }
        const onRetry = readOwn(config, "onRetry");
        if (onRetry !== undefined && typeof onRetry !== "function") {
            throw new ResilienceError(
                "VAEL_RESILIENCE_INVALID_POLICY",
                "RetryConfig onRetry must be a function",
            );
        }
        const clock = validateClock(readOwn(config, "clock"), "RetryConfig");
        const sleeper = readOwn(config, "sleeper");
        if (sleeper !== undefined && typeof sleeper !== "function") {
            throw new ResilienceError(
                "VAEL_RESILIENCE_INVALID_POLICY",
                "RetryConfig sleeper must be a function",
            );
        }

        return {
            maxAttempts,
            delay,
            budgetMs,
            shouldRetry,
            onRetry,
            clock,
            sleeper,
        };
    }

    function makePolicySpec(kind, payload) {
        const spec = freeze({ kind });
        weakSetAdd(policySpecs, spec);
        weakMapSet(policyPayloads, spec, payload);
        return spec;
    }

    /** Policy factory constructors for `Pipeline`. */
    const Policy = freeze({
        retry(config) {
            const normalized = validateRetryConfig(config);
            return makePolicySpec("retry", normalized);
        },
        timeout(timeoutMs) {
            assertNonNegativeFinite(timeoutMs, "Policy.timeout timeoutMs");
            if (timeoutMs > MAX_TIMER_MS) {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Policy.timeout timeoutMs must be <= " + MAX_TIMER_MS,
                );
            }
            return makePolicySpec("timeout", { timeoutMs });
        },
        breaker(breaker) {
            if (!weakSetHas(circuitBreakers, breaker)) {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Policy.breaker expected a CircuitBreaker instance",
                );
            }
            return makePolicySpec("breaker", { breaker });
        },
        bulkhead(bulkhead) {
            if (!weakSetHas(bulkheads, bulkhead)) {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Policy.bulkhead expected a Bulkhead instance",
                );
            }
            return makePolicySpec("bulkhead", { bulkhead });
        },
        rateLimit(limiter) {
            if (!weakSetHas(rateLimiters, limiter)) {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Policy.rateLimit expected a RateLimiter instance",
                );
            }
            return makePolicySpec("rate_limit", { limiter });
        },
        hedge(options) {
            if (options === null || typeof options !== "object") {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Policy.hedge expected an options object",
                );
            }
            const maxHedges = readOwn(options, "maxHedges");
            if (
                typeof maxHedges !== "number" ||
                !numberIsInteger(maxHedges) ||
                maxHedges < 1
            ) {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Policy.hedge maxHedges must be an integer >= 1",
                );
            }
            const delayMs = readOwn(options, "delayMs");
            assertNonNegativeFinite(delayMs, "Policy.hedge delayMs");
            return makePolicySpec("hedge", { maxHedges, delayMs });
        },
        fallback(createFn) {
            if (typeof createFn !== "function") {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Policy.fallback expected a creator function",
                );
            }
            return makePolicySpec("fallback", { createFn });
        },
    });

    // -------------------------------------------------------------------------
    // Pipeline execution (async & sync)
    // -------------------------------------------------------------------------

    function mapFallbackProduced(classify, produced, attempt) {
        if (isResult(produced)) {
            if (isOk(produced)) {
                return { kind: "success", value: produced.value, attempt };
            }
            const error = produced.error;
            return {
                kind: "failure",
                error,
                class: classify({ kind: "failure", error }),
                attempt,
            };
        }
        return { kind: "success", value: produced, attempt };
    }

    function parseExecOptions(options, callerName, isSync) {
        assertOptionalOptions(options, callerName);
        const idempotent =
            options != null ? Boolean(readOwn(options, "idempotent")) : false;
        const signal = options != null ? readOwn(options, "signal") : undefined;
        if (signal !== undefined) {
            validateAbortSignal(signal);
        }
        const rawClock = options != null ? readOwn(options, "clock") : undefined;
        const clock = rawClock !== undefined ? validateClock(rawClock, callerName) : undefined;
        const rawClassify = options != null ? readOwn(options, "classify") : undefined;
        if (rawClassify !== undefined && typeof rawClassify !== "function") {
            throw new NativeTypeError(callerName + " classify must be a function");
        }
        const classify = rawClassify !== undefined ? rawClassify : defaultClassify;
        const onEvent = options != null ? readOwn(options, "onEvent") : undefined;
        if (onEvent !== undefined && typeof onEvent !== "function") {
            throw new NativeTypeError(callerName + " onEvent must be a function");
        }
        const sleeper = options != null ? readOwn(options, "sleeper") : undefined;
        if (sleeper !== undefined && typeof sleeper !== "function") {
            throw new NativeTypeError(callerName + " sleeper must be a function");
        }
        return {
            idempotent,
            signal,
            clock,
            hasExplicitClock: clock !== undefined,
            classify,
            onEvent,
            sleeper,
            isSync,
        };
    }

    function checkDeadlinesExpired(deadlines) {
        if (deadlines.length === 0) return null;
        for (let i = 0; i < deadlines.length; i++) {
            const entry = deadlines[i];
            if (entry.clock.nowMs() >= entry.deadlineMs) {
                return entry.timeoutMs;
            }
        }
        return null;
    }

    function createLinkedSource(parentSignal) {
        const source = new CancellationSource();
        if (parentSignal === undefined) {
            return { source, unlink: noop };
        }
        if (parentSignal.aborted) {
            try {
                source.cancel(
                    parentSignal.reason !== undefined
                        ? parentSignal.reason
                        : new CancelledError(),
                );
            } catch {
                // Ignore listener errors.
            }
            return { source, unlink: noop };
        }
        const onParentAbort = () => {
            try {
                source.cancel(
                    parentSignal.reason !== undefined
                        ? parentSignal.reason
                        : new CancelledError(),
                );
            } catch {
                // Ignore listener errors.
            }
        };
        parentSignal.addEventListener("abort", onParentAbort, {
            __proto__: null,
            once: true,
        });
        return {
            source,
            unlink: () => {
                if (typeof parentSignal.removeEventListener === "function") {
                    parentSignal.removeEventListener("abort", onParentAbort);
                }
            },
        };
    }

    /**
     * Ordered policy composition pipeline (outermost policy at index `0`),
     * supporting both async `execute` and synchronous `executeSync`.
     */
    class Pipeline {
        #policies;

        constructor(policies) {
            if (
                policies === null ||
                policies === undefined ||
                typeof policies[symbolIterator] !== "function"
            ) {
                throw new ResilienceError(
                    "VAEL_RESILIENCE_INVALID_POLICY",
                    "Pipeline expected an iterable of PolicySpec items",
                );
            }
            const list = [];
            for (const spec of policies) {
                if (!weakSetHas(policySpecs, spec)) {
                    throw new ResilienceError(
                        "VAEL_RESILIENCE_INVALID_POLICY",
                        "Pipeline elements must be created with Policy.*",
                    );
                }
                arrayPush(list, {
                    kind: spec.kind,
                    payload: weakMapGet(policyPayloads, spec),
                });
            }
            this.#policies = list;
        }

        async execute(operation, options) {
            if (typeof operation !== "function") {
                throw new NativeTypeError("Pipeline.execute expected an operation function");
            }
            const opts = parseExecOptions(options, "Pipeline.execute", false);

            if (opts.signal !== undefined && opts.signal.aborted) {
                const outcome = makeCancelOutcome(opts.signal, 0);
                safeEmit(opts.onEvent, outcomeEvent(outcome));
                return outcome;
            }

            const rootLinked = createLinkedSource(opts.signal);
            const rootSource = rootLinked.source;

            const frame = {
                operation,
                idempotent: opts.idempotent,
                callerSignal: opts.signal,
                classify: opts.classify,
                onEvent: opts.onEvent,
                execClock: opts.clock !== undefined ? opts.clock : SystemClock,
                hasExplicitClock: opts.hasExplicitClock,
                execSleeper: opts.sleeper,
                attempts: 0,
                deadlines: [],
            };

            const policies = this.#policies;

            async function leaf(attemptSource) {
                if (opts.signal !== undefined && opts.signal.aborted) {
                    return makeCancelOutcome(opts.signal, frame.attempts);
                }
                if (attemptSource.signal.aborted) {
                    return makeCancelOutcome(attemptSource.signal, frame.attempts);
                }
                frame.attempts += 1;
                const attempt = frame.attempts;
                let res;
                try {
                    res = await operation(attemptSource.signal);
                } catch (err) {
                    if (opts.signal !== undefined && opts.signal.aborted) {
                        return makeCancelOutcome(opts.signal, attempt);
                    }
                    if (attemptSource.signal.aborted) {
                        const r = attemptSource.signal.reason;
                        if (isTimeoutError(r)) {
                            return { kind: "timed_out", timeoutMs: r.timeoutMs, attempt };
                        }
                        return makeCancelOutcome(attemptSource.signal, attempt);
                    }
                    throw err;
                }
                if (!isResult(res)) {
                    throw new NativeTypeError(
                        "Pipeline.execute operation must return a Result",
                    );
                }
                if (opts.signal !== undefined && opts.signal.aborted) {
                    return makeCancelOutcome(opts.signal, attempt);
                }
                if (isOk(res)) {
                    return { kind: "success", value: res.value, attempt };
                }
                const error = res.error;
                const cls = frame.classify({ kind: "failure", error });
                return { kind: "failure", error, class: cls, attempt };
            }

            async function dispatch(index, attemptSource, deadlines) {
                if (index >= policies.length) {
                    return leaf(attemptSource);
                }
                const entry = policies[index];
                const p = entry.payload;

                switch (entry.kind) {
                    case "retry": {
                        if (!frame.idempotent) {
                            return {
                                kind: "rejected",
                                reason: "not_idempotent",
                                attempt: frame.attempts,
                            };
                        }
                        const clock = frame.hasExplicitClock ? frame.execClock : p.clock;
                        const sleeper =
                            frame.execSleeper !== undefined ? frame.execSleeper : p.sleeper;
                        const startedMs = clock.nowMs();
                        let previousDelay;
                        let retryCount = 0;

                        while (true) {
                            if (opts.signal !== undefined && opts.signal.aborted) {
                                return makeCancelOutcome(opts.signal, frame.attempts);
                            }
                            if (attemptSource.signal.aborted) {
                                return makeCancelOutcome(attemptSource.signal, frame.attempts);
                            }
                            const expiredTimeout = checkDeadlinesExpired(deadlines);
                            if (expiredTimeout !== null) {
                                return {
                                    kind: "timed_out",
                                    timeoutMs: expiredTimeout,
                                    attempt: frame.attempts,
                                };
                            }

                            const outcome = await dispatch(index + 1, attemptSource, deadlines);
                            retryCount += 1;

                            if (!isHandledOutcome(frame.classify, outcome)) {
                                return outcome;
                            }
                            if (
                                outcome.kind === "failure" &&
                                p.shouldRetry !== undefined &&
                                !p.shouldRetry(outcome.error, retryCount)
                            ) {
                                return outcome;
                            }
                            if (retryCount >= p.maxAttempts) {
                                return outcome;
                            }
                            if (
                                p.budgetMs !== undefined &&
                                clock.nowMs() - startedMs >= p.budgetMs
                            ) {
                                return outcome;
                            }

                            const delayMs = computeNextDelay(p.delay, previousDelay);
                            previousDelay = delayMs;

                            // neotales-retry 0.1 fits gate: a wait that would
                            // end at or past the budget is never scheduled.
                            if (
                                p.budgetMs !== undefined &&
                                clock.nowMs() - startedMs + delayMs >= p.budgetMs
                            ) {
                                return outcome;
                            }

                            safeEmit(frame.onEvent, {
                                kind: outcome.kind,
                                attempt: frame.attempts,
                                reason: "retry",
                            });
                            if (p.onRetry !== undefined) {
                                try {
                                    p.onRetry(retryCount, delayMs);
                                } catch {
                                    // Observer error never halts retries.
                                }
                            }

                            await sleepWithFallback(delayMs, attemptSource.signal, sleeper);

                            if (opts.signal !== undefined && opts.signal.aborted) {
                                return makeCancelOutcome(opts.signal, frame.attempts);
                            }
                            if (attemptSource.signal.aborted) {
                                return makeCancelOutcome(attemptSource.signal, frame.attempts);
                            }
                            if (
                                p.budgetMs !== undefined &&
                                clock.nowMs() - startedMs >= p.budgetMs
                            ) {
                                return outcome;
                            }
                        }
                    }

                    case "timeout": {
                        const timeoutMs = p.timeoutMs;
                        const deadlineClock = frame.execClock;
                        const deadlineEntry = {
                            deadlineMs: deadlineClock.nowMs() + timeoutMs,
                            timeoutMs,
                            clock: deadlineClock,
                        };
                        arrayPush(deadlines, deadlineEntry);

                        const innerLinked = createLinkedSource(attemptSource.signal);
                        const innerSource = innerLinked.source;
                        const sleepLinked = createLinkedSource(attemptSource.signal);
                        const sleepCancelSource = sleepLinked.source;

                        const sleeperFn = frame.execSleeper;
                        if (sleeperFn === undefined && !hasTimers) {
                            arrayPop(deadlines);
                            innerLinked.unlink();
                            sleepLinked.unlink();
                            throw new ConcurrencyError(
                                "VAEL_CONCURRENCY_NO_TIMER",
                                "Timers are not available in this runtime",
                            );
                        }

                        const innerPromise = dispatch(index + 1, innerSource, deadlines);
                        promiseThen(innerPromise, noop, noop);

                        const timerPromise = sleepWithFallback(
                            timeoutMs,
                            sleepCancelSource.signal,
                            sleeperFn,
                        );
                        promiseThen(timerPromise, noop, noop);

                        try {
                            const raced = await promiseRace([
                                promiseThen(
                                    innerPromise,
                                    (outcome) => ({ kind: "inner", outcome }),
                                    (err) => ({ kind: "inner_err", err }),
                                ),
                                promiseThen(
                                    timerPromise,
                                    () => ({ kind: "timeout" }),
                                    (err) => ({ kind: "timer_err", err }),
                                ),
                            ]);

                            if (raced.kind === "inner") {
                                try {
                                    sleepCancelSource.cancel();
                                } catch {
                                    // Ignore listener errors.
                                }
                                const out = raced.outcome;
                                if (opts.signal !== undefined && opts.signal.aborted && isConvertibleOutcome(out)) {
                                    return makeCancelOutcome(opts.signal, out.attempt);
                                }
                                return out;
                            }

                            if (raced.kind === "inner_err") {
                                try {
                                    sleepCancelSource.cancel();
                                } catch {
                                    // Ignore listener errors.
                                }
                                throw raced.err;
                            }

                            if (raced.kind === "timer_err") {
                                if (opts.signal !== undefined && opts.signal.aborted) {
                                    return makeCancelOutcome(opts.signal, frame.attempts);
                                }
                                if (attemptSource.signal.aborted) {
                                    return makeCancelOutcome(attemptSource.signal, frame.attempts);
                                }
                                throw raced.err;
                            }

                            // Timeout won!
                            const timeoutErr = new TimeoutError({
                                __proto__: null,
                                timeoutMs,
                            });
                            try {
                                innerSource.cancel(timeoutErr);
                            } catch {
                                // Ignore listener errors.
                            }
                            if (opts.signal !== undefined && opts.signal.aborted) {
                                return makeCancelOutcome(opts.signal, frame.attempts);
                            }
                            return { kind: "timed_out", timeoutMs, attempt: frame.attempts };
                        } finally {
                            arrayPop(deadlines);
                            innerLinked.unlink();
                            sleepLinked.unlink();
                        }
                    }

                    case "breaker": {
                        const breaker = p.breaker;
                        const internal = weakMapGet(breakerInternals, breaker);
                        const ticket = internal.admit();
                        if (ticket.kind === "rejected") {
                            return {
                                kind: "rejected",
                                reason: "breaker_open",
                                attempt: frame.attempts,
                            };
                        }
                        if (ticket.kind === "probe") {
                            safeEmit(frame.onEvent, {
                                kind: "transition",
                                attempt: frame.attempts,
                                reason: "breaker_half_open",
                            });
                        }
                        try {
                            const outcome = await dispatch(index + 1, attemptSource, deadlines);
                            const counts = isHandledOutcome(frame.classify, outcome);
                            const transitionReason = internal.settle(ticket, outcome, counts);
                            if (transitionReason) {
                                safeEmit(frame.onEvent, {
                                    kind: "transition",
                                    attempt: outcome.attempt,
                                    reason: transitionReason,
                                });
                            }
                            return outcome;
                        } finally {
                            internal.releaseUnsettled(ticket);
                        }
                    }

                    case "bulkhead": {
                        const bulkhead = p.bulkhead;
                        let permit;
                        try {
                            permit = await bulkhead.acquire({
                                __proto__: null,
                                signal: attemptSource.signal,
                            });
                        } catch (err) {
                            if (weakSetHas(resilienceErrors, err) && err.reason === "bulkhead_full") {
                                return {
                                    kind: "rejected",
                                    reason: "bulkhead_full",
                                    attempt: frame.attempts,
                                };
                            }
                            if (attemptSource.signal.aborted || isCancelledError(err)) {
                                return makeCancelOutcome(attemptSource.signal, frame.attempts);
                            }
                            throw err;
                        }
                        try {
                            return await dispatch(index + 1, attemptSource, deadlines);
                        } finally {
                            permit.release();
                        }
                    }

                    case "rate_limit": {
                        const limiter = p.limiter;
                        if (!limiter.tryAcquire(1)) {
                            return {
                                kind: "rejected",
                                reason: "rate_limited",
                                attempt: frame.attempts,
                            };
                        }
                        return dispatch(index + 1, attemptSource, deadlines);
                    }

                    case "hedge": {
                        if (!frame.idempotent) {
                            return {
                                kind: "rejected",
                                reason: "not_idempotent",
                                attempt: frame.attempts,
                            };
                        }
                        if (attemptSource.signal.aborted) {
                            return makeCancelOutcome(attemptSource.signal, frame.attempts);
                        }
                        const maxHedges = p.maxHedges;
                        const delayMs = p.delayMs;
                        const sleeperFn = frame.execSleeper;
                        if (delayMs > 0 && sleeperFn === undefined && !hasTimers) {
                            throw new ConcurrencyError(
                                "VAEL_CONCURRENCY_NO_TIMER",
                                "Timers are not available in this runtime",
                            );
                        }

                        const hedgeSources = [];
                        const hedgeUnlinks = [];
                        const hedgePromises = [];
                        let settled = false;
                        let winnerOutcome = null;
                        let lastNonWinOutcome = null;
                        let inFlight = 0;
                        let started = 0;
                        let timerSource = null;
                        let timerUnlink = noop;

                        function cancelAllHedges(excludeSource) {
                            if (timerSource !== null) {
                                timerUnlink();
                                timerUnlink = noop;
                                try {
                                    timerSource.cancel();
                                } catch {
                                    // Ignore listener errors.
                                }
                                timerSource = null;
                            }
                            for (let i = 0; i < hedgeUnlinks.length; i++) {
                                hedgeUnlinks[i]();
                            }
                            for (let i = 0; i < hedgeSources.length; i++) {
                                const src = hedgeSources[i];
                                if (src === excludeSource) continue;
                                try {
                                    src.cancel(
                                        new CancelledError({
                                            __proto__: null,
                                            message: "Hedge winner settled",
                                        }),
                                    );
                                } catch {
                                    // Ignore listener errors.
                                }
                            }
                        }

                        return await new NativePromise((resolveHedge, rejectHedge) => {
                                let failedFatal = false;
                                let unsubParentCancel = noop;

                                unsubParentCancel = attemptSource.signal.onCancel((reason) => {
                                    if (settled || failedFatal) return;
                                    settled = true;
                                    cancelAllHedges(null);
                                    unsubParentCancel();
                                    resolveHedge({
                                        kind: "cancelled",
                                        reason,
                                        attempt: frame.attempts,
                                    });
                                });

                                function checkAllDone() {
                                    if (settled || failedFatal) return;
                                    if (inFlight === 0 && started >= maxHedges) {
                                        settled = true;
                                        cancelAllHedges(null);
                                        unsubParentCancel();
                                        resolveHedge(
                                            lastNonWinOutcome !== null
                                                ? lastNonWinOutcome
                                                : {
                                                      kind: "rejected",
                                                      reason: "not_idempotent",
                                                      attempt: frame.attempts,
                                                  },
                                        );
                                    }
                                }

                                function launchAttempt() {
                                    if (settled || failedFatal || started >= maxHedges) return;
                                    started += 1;
                                    inFlight += 1;
                                    const hLinked = createLinkedSource(attemptSource.signal);
                                    const hSource = hLinked.source;
                                    arrayPush(hedgeSources, hSource);
                                    arrayPush(hedgeUnlinks, hLinked.unlink);

                                    const branchDeadlines = arraySlice(deadlines);
                                    const hp = dispatch(index + 1, hSource, branchDeadlines);
                                    promiseThen(hp, noop, noop);
                                    arrayPush(hedgePromises, hp);
                                    promiseThen(
                                        hp,
                                        (outcome) => {
                                            inFlight -= 1;
                                            if (settled || failedFatal) return;
                                            let stop = false;
                                            try {
                                                stop = stopsHedge(frame.classify, outcome);
                                            } catch {
                                                // A throwing classifier on a losing or timed-out
                                                // branch must not discard this continuation.
                                                // Record the non-win and settle if every branch
                                                // has finished.
                                                lastNonWinOutcome = outcome;
                                                checkAllDone();
                                                return;
                                            }
                                            if (stop) {
                                                settled = true;
                                                winnerOutcome = outcome;
                                                cancelAllHedges(hSource);
                                                unsubParentCancel();
                                                resolveHedge(winnerOutcome);
                                                return;
                                            }
                                            lastNonWinOutcome = outcome;
                                            checkAllDone();
                                        },
                                        (err) => {
                                            inFlight -= 1;
                                            if (settled || failedFatal) return;
                                            failedFatal = true;
                                            cancelAllHedges(hSource);
                                            unsubParentCancel();
                                            rejectHedge(err);
                                        },
                                    );
                                }

                                async function scheduleRemaining() {
                                    while (!settled && !failedFatal && started < maxHedges) {
                                        const tLinked = createLinkedSource(attemptSource.signal);
                                        timerSource = tLinked.source;
                                        timerUnlink = tLinked.unlink;
                                        try {
                                            await sleepWithFallback(
                                                delayMs,
                                                timerSource.signal,
                                                sleeperFn,
                                            );
                                        } catch (err) {
                                            if (!settled && !failedFatal) {
                                                if (attemptSource.signal.aborted) {
                                                    settled = true;
                                                    cancelAllHedges(null);
                                                    unsubParentCancel();
                                                    resolveHedge(
                                                        makeCancelOutcome(
                                                            attemptSource.signal,
                                                            frame.attempts,
                                                        ),
                                                    );
                                                } else {
                                                    failedFatal = true;
                                                    cancelAllHedges(null);
                                                    unsubParentCancel();
                                                    rejectHedge(err);
                                                }
                                            }
                                            return;
                                        } finally {
                                            tLinked.unlink();
                                            if (timerSource === tLinked.source) {
                                                timerSource = null;
                                                timerUnlink = noop;
                                            }
                                        }
                                        if (settled || failedFatal || attemptSource.signal.aborted) {
                                            if (!settled && !failedFatal && attemptSource.signal.aborted) {
                                                settled = true;
                                                cancelAllHedges(null);
                                                unsubParentCancel();
                                                resolveHedge(
                                                    makeCancelOutcome(
                                                        attemptSource.signal,
                                                        frame.attempts,
                                                    ),
                                                );
                                            }
                                            return;
                                        }
                                        safeEmit(frame.onEvent, {
                                            kind: "transition",
                                            attempt: started,
                                            reason: "hedge",
                                        });
                                        launchAttempt();
                                    }
                                }

                                launchAttempt();
                                if (!settled && !failedFatal && started < maxHedges) {
                                    scheduleRemaining();
                                }
                            });
                    }

                    case "fallback": {
                        const outcome = await dispatch(index + 1, attemptSource, deadlines);
                        if (!isHandledOutcome(frame.classify, outcome)) {
                            return outcome;
                        }
                        const produced = await p.createFn(outcome);
                        const nextOutcome = mapFallbackProduced(
                            frame.classify,
                            produced,
                            outcome.attempt,
                        );
                        safeEmit(frame.onEvent, {
                            kind: nextOutcome.kind,
                            attempt: outcome.attempt,
                            reason: "fallback",
                        });
                        return nextOutcome;
                    }
                }
            }

            let finalOutcome;
            try {
                finalOutcome = await dispatch(0, rootSource, frame.deadlines);
            } finally {
                rootLinked.unlink();
            }
            safeEmit(frame.onEvent, outcomeEvent(finalOutcome));
            return finalOutcome;
        }

        executeSync(operation, options) {
            if (typeof operation !== "function") {
                throw new NativeTypeError(
                    "Pipeline.executeSync expected an operation function",
                );
            }
            const opts = parseExecOptions(options, "Pipeline.executeSync", true);

            if (opts.signal !== undefined && opts.signal.aborted) {
                const outcome = makeCancelOutcome(opts.signal, 0);
                safeEmit(opts.onEvent, outcomeEvent(outcome));
                return outcome;
            }

            const syncLinked = createLinkedSource(opts.signal);
            const rootSource = syncLinked.source;

            const frame = {
                operation,
                idempotent: opts.idempotent,
                callerSignal: opts.signal,
                classify: opts.classify,
                onEvent: opts.onEvent,
                execClock: opts.clock !== undefined ? opts.clock : SystemClock,
                hasExplicitClock: opts.hasExplicitClock,
                execSleeper: opts.sleeper,
                attempts: 0,
                deadlines: [],
            };

            const policies = this.#policies;

            function leafSync() {
                if (opts.signal !== undefined && opts.signal.aborted) {
                    return makeCancelOutcome(opts.signal, frame.attempts);
                }
                frame.attempts += 1;
                const attempt = frame.attempts;
                const res = operation(rootSource.signal);
                if (!isResult(res)) {
                    if (isPromiseLike(res)) {
                        observeThenable(res);
                        return {
                            kind: "rejected",
                            reason: "async_only",
                            attempt,
                        };
                    }
                    throw new NativeTypeError(
                        "Pipeline.executeSync operation must return a Result",
                    );
                }
                if (opts.signal !== undefined && opts.signal.aborted) {
                    return makeCancelOutcome(opts.signal, attempt);
                }
                if (isOk(res)) {
                    return { kind: "success", value: res.value, attempt };
                }
                const error = res.error;
                const cls = frame.classify({ kind: "failure", error });
                return { kind: "failure", error, class: cls, attempt };
            }

            function dispatchSync(index) {
                if (index >= policies.length) {
                    return leafSync();
                }
                const entry = policies[index];
                const p = entry.payload;

                switch (entry.kind) {
                    case "retry": {
                        if (!frame.idempotent) {
                            return {
                                kind: "rejected",
                                reason: "not_idempotent",
                                attempt: frame.attempts,
                            };
                        }
                        const clock = frame.hasExplicitClock ? frame.execClock : p.clock;
                        const syncSleeper = frame.execSleeper;
                        const startedMs = clock.nowMs();
                        let previousDelay;
                        let retryCount = 0;

                        while (true) {
                            if (opts.signal !== undefined && opts.signal.aborted) {
                                return makeCancelOutcome(opts.signal, frame.attempts);
                            }
                            const expiredTimeout = checkDeadlinesExpired(frame.deadlines);
                            if (expiredTimeout !== null) {
                                return {
                                    kind: "timed_out",
                                    timeoutMs: expiredTimeout,
                                    attempt: frame.attempts,
                                };
                            }

                            const outcome = dispatchSync(index + 1);
                            retryCount += 1;

                            if (!isHandledOutcome(frame.classify, outcome)) {
                                return outcome;
                            }
                            if (
                                outcome.kind === "failure" &&
                                p.shouldRetry !== undefined &&
                                !p.shouldRetry(outcome.error, retryCount)
                            ) {
                                return outcome;
                            }
                            if (retryCount >= p.maxAttempts) {
                                return outcome;
                            }
                            if (
                                p.budgetMs !== undefined &&
                                clock.nowMs() - startedMs >= p.budgetMs
                            ) {
                                return outcome;
                            }

                            const delayMs = computeNextDelay(p.delay, previousDelay);
                            previousDelay = delayMs;

                            if (
                                p.budgetMs !== undefined &&
                                clock.nowMs() - startedMs + delayMs >= p.budgetMs
                            ) {
                                return outcome;
                            }

                            if (delayMs > 0 && syncSleeper === undefined) {
                                throw new ResilienceError(
                                    "VAEL_RESILIENCE_INVALID_POLICY",
                                    "Synchronous retry with delay > 0ms requires a synchronous sleeper",
                                );
                            }

                            safeEmit(frame.onEvent, {
                                kind: outcome.kind,
                                attempt: frame.attempts,
                                reason: "retry",
                            });
                            if (p.onRetry !== undefined) {
                                try {
                                    p.onRetry(retryCount, delayMs);
                                } catch {
                                    // Observer error never halts retries.
                                }
                            }

                            if (syncSleeper !== undefined) {
                                syncSleeper(delayMs);
                            }

                            if (opts.signal !== undefined && opts.signal.aborted) {
                                return makeCancelOutcome(opts.signal, frame.attempts);
                            }
                            if (
                                p.budgetMs !== undefined &&
                                clock.nowMs() - startedMs >= p.budgetMs
                            ) {
                                return outcome;
                            }
                        }
                    }

                    case "timeout": {
                        const timeoutMs = p.timeoutMs;
                        const clock = frame.execClock;
                        const deadlineMs = clock.nowMs() + timeoutMs;
                        arrayPush(frame.deadlines, { deadlineMs, timeoutMs, clock });
                        let outcome;
                        try {
                            outcome = dispatchSync(index + 1);
                        } finally {
                            arrayPop(frame.deadlines);
                        }
                        if (opts.signal !== undefined && opts.signal.aborted && isConvertibleOutcome(outcome)) {
                            return makeCancelOutcome(opts.signal, outcome.attempt);
                        }
                        if (clock.nowMs() >= deadlineMs && isConvertibleOutcome(outcome)) {
                            return { kind: "timed_out", timeoutMs, attempt: outcome.attempt };
                        }
                        return outcome;
                    }

                    case "breaker": {
                        const breaker = p.breaker;
                        const internal = weakMapGet(breakerInternals, breaker);
                        const ticket = internal.admit();
                        if (ticket.kind === "rejected") {
                            return {
                                kind: "rejected",
                                reason: "breaker_open",
                                attempt: frame.attempts,
                            };
                        }
                        if (ticket.kind === "probe") {
                            safeEmit(frame.onEvent, {
                                kind: "transition",
                                attempt: frame.attempts,
                                reason: "breaker_half_open",
                            });
                        }
                        try {
                            const outcome = dispatchSync(index + 1);
                            const counts = isHandledOutcome(frame.classify, outcome);
                            const transitionReason = internal.settle(ticket, outcome, counts);
                            if (transitionReason) {
                                safeEmit(frame.onEvent, {
                                    kind: "transition",
                                    attempt: outcome.attempt,
                                    reason: transitionReason,
                                });
                            }
                            return outcome;
                        } finally {
                            internal.releaseUnsettled(ticket);
                        }
                    }

                    case "bulkhead": {
                        const permit = p.bulkhead.tryAcquire();
                        if (permit === null) {
                            return {
                                kind: "rejected",
                                reason: "bulkhead_full",
                                attempt: frame.attempts,
                            };
                        }
                        try {
                            return dispatchSync(index + 1);
                        } finally {
                            permit.release();
                        }
                    }

                    case "rate_limit": {
                        if (!p.limiter.tryAcquire(1)) {
                            return {
                                kind: "rejected",
                                reason: "rate_limited",
                                attempt: frame.attempts,
                            };
                        }
                        return dispatchSync(index + 1);
                    }

                    case "hedge": {
                        return {
                            kind: "rejected",
                            reason: "async_only",
                            attempt: frame.attempts,
                        };
                    }

                    case "fallback": {
                        const outcome = dispatchSync(index + 1);
                        if (!isHandledOutcome(frame.classify, outcome)) {
                            return outcome;
                        }
                        const produced = p.createFn(outcome);
                        if (!isResult(produced) && isPromiseLike(produced)) {
                            observeThenable(produced);
                            return {
                                kind: "rejected",
                                reason: "async_only",
                                attempt: outcome.attempt,
                            };
                        }
                        const nextOutcome = mapFallbackProduced(
                            frame.classify,
                            produced,
                            outcome.attempt,
                        );
                        safeEmit(frame.onEvent, {
                            kind: nextOutcome.kind,
                            attempt: outcome.attempt,
                            reason: "fallback",
                        });
                        return nextOutcome;
                    }
                }
            }

            let finalOutcome;
            try {
                finalOutcome = dispatchSync(0);
            } finally {
                syncLinked.unlink();
            }
            safeEmit(frame.onEvent, outcomeEvent(finalOutcome));
            return finalOutcome;
        }
    }
    freeze(Pipeline.prototype);

    // -------------------------------------------------------------------------
    // Standalone retry / retrySync (no `idempotent` flag required)
    // -------------------------------------------------------------------------

    /**
     * Standalone async-first retry runner (requires no `idempotent` flag).
     */
    async function retry(operation, options) {
        if (typeof operation !== "function") {
            throw new NativeTypeError("retry expected an operation function");
        }
        const cfg = validateRetryConfig(options);
        const signal = readOwn(options, "signal");
        if (signal !== undefined) {
            validateAbortSignal(signal);
        }
        if (signal !== undefined && signal.aborted) {
            throw toCancelError(signal.reason);
        }

        const linked = createLinkedSource(signal);
        const source = linked.source;
        const startedMs = cfg.clock.nowMs();
        let previousDelay;
        let attempt = 0;

        try {
            while (true) {
                if (source.signal.aborted) {
                    throw toCancelError(source.signal.reason);
                }
                attempt += 1;
                const res = await operation({ attempt, signal: source.signal });
                if (!isResult(res)) {
                    throw new NativeTypeError("retry operation must return a Result");
                }
                if (isOk(res)) {
                    return res;
                }
                if (attempt >= cfg.maxAttempts) {
                    return res;
                }
                if (cfg.shouldRetry !== undefined && !cfg.shouldRetry(res.error, attempt)) {
                    return res;
                }
                if (
                    cfg.budgetMs !== undefined &&
                    cfg.clock.nowMs() - startedMs >= cfg.budgetMs
                ) {
                    return res;
                }

                const delayMs = computeNextDelay(cfg.delay, previousDelay);
                previousDelay = delayMs;

                if (
                    cfg.budgetMs !== undefined &&
                    cfg.clock.nowMs() - startedMs + delayMs >= cfg.budgetMs
                ) {
                    return res;
                }

                if (cfg.onRetry !== undefined) {
                    try {
                        cfg.onRetry(attempt, delayMs);
                    } catch {
                        // Observer error never stops retry.
                    }
                }

                await sleepWithFallback(delayMs, source.signal, cfg.sleeper);

                if (source.signal.aborted) {
                    throw toCancelError(source.signal.reason);
                }
                if (
                    cfg.budgetMs !== undefined &&
                    cfg.clock.nowMs() - startedMs >= cfg.budgetMs
                ) {
                    return res;
                }
            }
        } finally {
            linked.unlink();
        }
    }

    /**
     * Synchronous counterpart to `retry` (requires no `idempotent` flag;
     * non-zero retry delays require a synchronous `sleeper`).
     */
    function retrySync(operation, options) {
        if (typeof operation !== "function") {
            throw new NativeTypeError("retrySync expected an operation function");
        }
        const cfg = validateRetryConfig(options);
        const signal = readOwn(options, "signal");
        if (signal !== undefined) {
            validateAbortSignal(signal);
        }
        if (signal !== undefined && signal.aborted) {
            throw toCancelError(signal.reason);
        }

        const linked = createLinkedSource(signal);
        const source = linked.source;
        const startedMs = cfg.clock.nowMs();
        let previousDelay;
        let attempt = 0;

        try {
            while (true) {
                if (source.signal.aborted) {
                    throw toCancelError(source.signal.reason);
                }
                attempt += 1;
                const res = operation({ attempt, signal: source.signal });
                if (!isResult(res)) {
                    if (isPromiseLike(res)) {
                        observeThenable(res);
                        throw new ResilienceError(
                            "VAEL_RESILIENCE_INVALID_POLICY",
                            "retrySync operation returned a PromiseLike; use retry() instead",
                        );
                    }
                    throw new NativeTypeError("retrySync operation must return a Result");
                }
                if (isOk(res)) {
                    return res;
                }
                if (attempt >= cfg.maxAttempts) {
                    return res;
                }
                if (cfg.shouldRetry !== undefined && !cfg.shouldRetry(res.error, attempt)) {
                    return res;
                }
                if (
                    cfg.budgetMs !== undefined &&
                    cfg.clock.nowMs() - startedMs >= cfg.budgetMs
                ) {
                    return res;
                }

                const delayMs = computeNextDelay(cfg.delay, previousDelay);
                previousDelay = delayMs;

                if (
                    cfg.budgetMs !== undefined &&
                    cfg.clock.nowMs() - startedMs + delayMs >= cfg.budgetMs
                ) {
                    return res;
                }

                if (delayMs > 0 && cfg.sleeper === undefined) {
                    throw new ResilienceError(
                        "VAEL_RESILIENCE_INVALID_POLICY",
                        "Synchronous retrySync with delay > 0ms requires a synchronous sleeper",
                    );
                }

                if (cfg.onRetry !== undefined) {
                    try {
                        cfg.onRetry(attempt, delayMs);
                    } catch {
                        // Observer error never stops retry.
                    }
                }

                if (cfg.sleeper !== undefined) {
                    cfg.sleeper(delayMs);
                }

                if (source.signal.aborted) {
                    throw toCancelError(source.signal.reason);
                }
                if (
                    cfg.budgetMs !== undefined &&
                    cfg.clock.nowMs() - startedMs >= cfg.budgetMs
                ) {
                    return res;
                }
            }
        } finally {
            linked.unlink();
        }
    }

    // -------------------------------------------------------------------------
    // vael:resilience/http helpers
    // -------------------------------------------------------------------------

    const DAYS_OF_WEEK = {
        __proto__: null,
        Sun: true,
        Mon: true,
        Tue: true,
        Wed: true,
        Thu: true,
        Fri: true,
        Sat: true,
    };

    const FULL_DAYS_OF_WEEK = {
        __proto__: null,
        Sunday: true,
        Monday: true,
        Tuesday: true,
        Wednesday: true,
        Thursday: true,
        Friday: true,
        Saturday: true,
    };

    const MONTHS = {
        __proto__: null,
        Jan: 0,
        Feb: 1,
        Mar: 2,
        Apr: 3,
        May: 4,
        Jun: 5,
        Jul: 6,
        Aug: 7,
        Sep: 8,
        Oct: 9,
        Nov: 10,
        Dec: 11,
    };

    function parseAsciiUint(str, minDigits, maxDigits) {
        if (str.length < minDigits || str.length > maxDigits) return null;
        let acc = 0;
        for (let i = 0; i < str.length; i++) {
            const c = charCodeAt(str, i);
            if (c < 48 || c > 57) return null;
            acc = acc * 10 + (c - 48);
        }
        return acc;
    }

    function parseHms(str) {
        if (str.length !== 8 || charCodeAt(str, 2) !== 58 || charCodeAt(str, 5) !== 58) {
            return null;
        }
        const h = parseAsciiUint(strSlice(str, 0, 2), 2, 2);
        const m = parseAsciiUint(strSlice(str, 3, 5), 2, 2);
        const s = parseAsciiUint(strSlice(str, 6, 8), 2, 2);
        if (h === null || m === null || s === null) return null;
        if (h > 23 || m > 59 || s > 59) return null;
        return { h, m, s };
    }

    function buildUtcMs(year, monthIdx, day, h, m, s) {
        if (day < 1 || day > 31) return null;
        const ms = NativeDate.UTC(year, monthIdx, day, h, m, s, 0);
        if (!numberIsFinite(ms)) return null;
        const check = new NativeDate(ms);
        if (
            check.getUTCFullYear() !== year ||
            check.getUTCMonth() !== monthIdx ||
            check.getUTCDate() !== day
        ) {
            return null;
        }
        return ms;
    }

    function parseHttpDate(str) {
        if (str.length > 64) return null;
        const commaIdx = strIndexOf(str, ",");
        if (commaIdx !== -1) {
            const dayName = strSlice(str, 0, commaIdx);
            const rest = strSlice(str, commaIdx + 1);
            if (rest.length === 0 || charCodeAt(rest, 0) !== 32) return null;
            const tail = strSlice(rest, 1);

            if (hasOwn(DAYS_OF_WEEK, dayName)) {
                // IMF-fixdate: "06 Nov 1994 08:49:37 GMT"
                const parts = strSplit(tail, " ");
                if (parts.length !== 5 || parts[4] !== "GMT") return null;
                const day = parseAsciiUint(parts[0], 2, 2);
                const monthIdx = hasOwn(MONTHS, parts[1]) ? MONTHS[parts[1]] : null;
                const year = parseAsciiUint(parts[2], 4, 4);
                const hms = parseHms(parts[3]);
                if (day === null || monthIdx === null || year === null || hms === null) {
                    return null;
                }
                return buildUtcMs(year, monthIdx, day, hms.h, hms.m, hms.s);
            }

            if (hasOwn(FULL_DAYS_OF_WEEK, dayName)) {
                // RFC 850: "06-Nov-94 08:49:37 GMT"
                const parts = strSplit(tail, " ");
                if (parts.length !== 3 || parts[2] !== "GMT") return null;
                const dateParts = strSplit(parts[0], "-");
                if (dateParts.length !== 3) return null;
                const day = parseAsciiUint(dateParts[0], 2, 2);
                const monthIdx = hasOwn(MONTHS, dateParts[1])
                    ? MONTHS[dateParts[1]]
                    : null;
                const yy = parseAsciiUint(dateParts[2], 2, 2);
                const hms = parseHms(parts[1]);
                if (day === null || monthIdx === null || yy === null || hms === null) {
                    return null;
                }
                const year = yy >= 70 ? 1900 + yy : 2000 + yy;
                return buildUtcMs(year, monthIdx, day, hms.h, hms.m, hms.s);
            }
            return null;
        }

        // ANSI C asctime: "Sun Nov  6 08:49:37 1994" (day may be space-padded)
        const rawParts = strSplit(str, " ");
        const parts = [];
        for (let i = 0; i < rawParts.length; i++) {
            if (rawParts[i].length > 0) arrayPush(parts, rawParts[i]);
        }
        if (parts.length !== 5) return null;
        if (!hasOwn(DAYS_OF_WEEK, parts[0])) return null;
        const monthIdx = hasOwn(MONTHS, parts[1]) ? MONTHS[parts[1]] : null;
        const day = parseAsciiUint(parts[2], 1, 2);
        const hms = parseHms(parts[3]);
        const year = parseAsciiUint(parts[4], 4, 4);
        if (monthIdx === null || day === null || hms === null || year === null) {
            return null;
        }
        return buildUtcMs(year, monthIdx, day, hms.h, hms.m, hms.s);
    }

    /** Return whether HTTP `status` is retryable (`408`, `429`, `500..=599`). */
    function retryStatus(status) {
        if (typeof status !== "number" || !numberIsInteger(status)) return false;
        return status === 408 || status === 429 || (status >= 500 && status <= 599);
    }

    /**
     * Parse an HTTP `Retry-After` header (delta-seconds or IMF-fixdate / RFC 850 /
     * asctime) into milliseconds clamped to `0..=maxMs`, or `null` if invalid/past.
     */
    function retryAfter(headerValue, options) {
        assertOptionalOptions(options, "retryAfter");
        if (headerValue === null || headerValue === undefined) {
            return null;
        }
        if (typeof headerValue !== "string") {
            throw new NativeTypeError(
                "retryAfter headerValue must be a string, null, or undefined",
            );
        }

        const rawNowMs = options != null ? readOwn(options, "nowMs") : undefined;
        let nowMs;
        if (rawNowMs !== undefined) {
            if (typeof rawNowMs !== "number" || !numberIsFinite(rawNowMs)) {
                throw new NativeRangeError("retryAfter nowMs must be a finite number");
            }
            nowMs = rawNowMs;
        } else {
            nowMs = NativeDate.now();
        }

        const rawMaxMs = options != null ? readOwn(options, "maxMs") : undefined;
        let maxMs = Infinity;
        if (rawMaxMs !== undefined) {
            if (
                typeof rawMaxMs !== "number" ||
                (rawMaxMs !== Infinity && (!numberIsFinite(rawMaxMs) || rawMaxMs < 0))
            ) {
                throw new NativeRangeError(
                    "retryAfter maxMs must be a non-negative number or Infinity",
                );
            }
            maxMs = rawMaxMs;
        }

        const trimmed = strTrim(headerValue);
        if (trimmed.length === 0) return null;

        // Check delta-seconds (digits only).
        const secs = parseAsciiUint(trimmed, 1, 15);
        if (secs !== null) {
            return mathMin(secs * 1000, maxMs);
        }

        const targetMs = parseHttpDate(trimmed);
        if (targetMs === null) return null;
        const delta = targetMs - nowMs;
        if (!numberIsFinite(delta)) {
            return targetMs > nowMs ? maxMs : null;
        }
        if (delta < 0) return null;
        return mathMin(delta, maxMs);
    }

    /**
     * Return whether an HTTP `method` may be safely retried (`GET`, `HEAD`,
     * `OPTIONS`, `TRACE` unconditionally; `PUT`, `DELETE` when `bodyRewindable`).
     */
    function mayRetryMethod(method, bodyRewindable) {
        if (typeof method !== "string") {
            throw new NativeTypeError("mayRetryMethod expected a method string");
        }
        const upper = strToUpperCase(strTrim(method));
        if (
            upper === "GET" ||
            upper === "HEAD" ||
            upper === "OPTIONS" ||
            upper === "TRACE"
        ) {
            return true;
        }
        if (upper === "PUT" || upper === "DELETE") {
            return Boolean(bodyRewindable);
        }
        return false;
    }

    // -------------------------------------------------------------------------
    // Frozen module bundle
    // -------------------------------------------------------------------------

    const resilienceMod = create(null);
    resilienceMod.Bulkhead = freeze(Bulkhead);
    resilienceMod.CircuitBreaker = freeze(CircuitBreaker);
    resilienceMod.Delay = Delay;
    resilienceMod.ManualClock = freeze(ManualClock);
    resilienceMod.Pipeline = freeze(Pipeline);
    resilienceMod.Policy = Policy;
    resilienceMod.RateLimiter = freeze(RateLimiter);
    resilienceMod.ResilienceError = ResilienceError;
    resilienceMod.SystemClock = SystemClock;
    resilienceMod.outcomeToResult = freeze(outcomeToResult);
    resilienceMod.retry = freeze(retry);
    resilienceMod.retrySync = freeze(retrySync);

    const httpMod = create(null);
    httpMod.mayRetryMethod = freeze(mayRetryMethod);
    httpMod.retryAfter = freeze(retryAfter);
    httpMod.retryStatus = freeze(retryStatus);

    const bundle = create(null);
    bundle["vael:resilience"] = freeze(resilienceMod);
    bundle["vael:resilience/http"] = freeze(httpMod);

    return freeze(bundle);
}
