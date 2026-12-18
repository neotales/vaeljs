    const nodeTestMod = (() => {
        // The runner reaches every mutable intrinsic through the
        // bootstrap-captured bundles (`bootProtos`, `bootPromise*`,
        // `stringReplace`, captured constructors) instead of live prototype
        // lookups, so guest code replacing `Array.prototype.push`,
        // `Promise.prototype.then`, `String.prototype.replace`, etc. cannot
        // silently drop tests or forge TAP output (NTEST-01/02). The lazy
        // factory destructure already binds the captured globals
        // (`Promise`, `Array`, `Date`, `Reflect`, ...) for this scope.
        const error = (code, message) => makeNodeError(makeError, code, message);
        const arrPush = bootProtos.arrayPushIntrinsic;
        const arrSlice = bootProtos.arraySliceIntrinsic;
        const arrSplice = bootProtos.arraySpliceIntrinsic;
        const arrJoin = bootProtos.arrayJoinIntrinsic;
        function arrIncludes(arr, value) {
            return bootProtos.arrayIndexOfIntrinsic(arr, value) !== -1;
        }
        function joinCallArgs(args) {
            const parts = [];
            for (let i = 0; i < args.length; i++) arrPush(parts, stringCoerce(args[i]));
            return arrJoin(parts, " ");
        }
        const setAddBound = bootProtos.setAddIntrinsic;
        const setHasBound = bootProtos.setHasIntrinsic;
        const setDeleteBound = bootProtos.setDeleteIntrinsic;
        const setSizeGet = bootProtos.setSizeGet;
        const setValuesBound = bootProtos.setValuesIntrinsic;
        const setIterNext = bootProtos.setIterProtoNext;
        const mapGetBound = bootProtos.mapGetIntrinsic;
        const mapSetBound = bootProtos.mapSetIntrinsic;
        const mapHasBound = bootProtos.mapHasIntrinsic;
        const mapDeleteBound = bootProtos.mapDeleteIntrinsic;
        const mapEntriesBound = bootProtos.mapEntriesIntrinsic;
        const mapIterNext = bootProtos.mapIterProtoNext;
        const dateNowBoot = () => bootProtos.dateNow();
        const NativeProxyCtor = bootProtos.NativeProxy;
        function bootRace(values) {
            return new bootProtos.NativePromise((resolve, reject) => {
                for (let i = 0; i < values.length; i++) {
                    bootPromiseThen(values[i], resolve, reject);
                }
            });
        }
        const MAX_TRACKED_MOCKS = 10000;
        const MAX_MOCK_CALLS = 1000000;
        const MAX_MOCK_TIMERS = 100000;
        const MAX_TIMER_FIRES = 100000;
        const MAX_REPORTING_EVENTS = 100000;
        const MAX_CAPTURE_EVENTS = 100000;
        const MAX_DIAGNOSTICS = 10000;
        const MAX_ONCE_QUEUE = 10000;
        const MAX_LATE_FAILURES = 10000;
        const mockContext = new WeakMap();
        const mockRestoreClosures = new WeakMap();
        const weakMapGetBound = bootProtos.weakMapGet !== undefined
            ? fnCallBind(bootProtos.weakMapGet) : null;

        function weakGet(map, key) {
            return weakMapGetBound !== null ? weakMapGetBound(map, key) : map.get(key);
        }

        function isRealSignal(signal) {
            if (signal === null || typeof signal !== "object") return false;
            const checker = deps._isRealAbortSignal;
            if (typeof checker === "function") {
                try {
                    return checker(signal) === true;
                } catch {
                    return false;
                }
            }
            try {
                return bootProtos.objectToString(signal) === "[object AbortSignal]";
            } catch {
                return false;
            }
        }

        class MockTimers {
            #enabled = false;
            #queue = [];
            #nextId = 1;
            #virtualNow = 0;
            #originals = null;
            #apis = null;

            enable(options) {
                if (this.#enabled) return;
                let apis = ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "setImmediate", "clearImmediate", "Date"];
                if (options !== undefined && options !== null) {
                    if (typeof options !== "object") {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options must be an object");
                    }
                    const wanted = options.apis;
                    if (wanted !== undefined) {
                        if (!arrayIsArray(wanted)) {
                            throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "options.apis must be an array");
                        }
                        apis = arrSlice(wanted);
                    }
                }
                const originals = objectCreate(null);
                const self = this;
                const installs = objectCreate(null);
                if (arrIncludes(apis, "setTimeout")) {
                    installs.setTimeout = function (cb, ms, ...args) { return self.#schedule(cb, ms, args, false, "timeout"); };
                }
                if (arrIncludes(apis, "clearTimeout")) {
                    installs.clearTimeout = function (handle) { self.#clear(handle); };
                }
                if (arrIncludes(apis, "setInterval")) {
                    installs.setInterval = function (cb, ms, ...args) { return self.#schedule(cb, ms, args, true, "interval"); };
                }
                if (arrIncludes(apis, "clearInterval")) {
                    installs.clearInterval = function (handle) { self.#clear(handle); };
                }
                if (arrIncludes(apis, "setImmediate")) {
                    installs.setImmediate = function (cb, ...args) { return self.#schedule(cb, 0, args, false, "immediate"); };
                }
                if (arrIncludes(apis, "clearImmediate")) {
                    installs.clearImmediate = function (handle) { self.#clear(handle); };
                }
                if (arrIncludes(apis, "Date")) {
                    installs.Date = self.#makeFakeDate();
                }
                const installKeys = objectKeys(installs);
                for (let ki = 0; ki < installKeys.length; ki++) {
                    const key = installKeys[ki];
                    const desc = getOwnPropertyDescriptor(bootProtos.globalObject, key);
                    originals[key] = desc && hasOwn(desc, "value") ? desc.value : bootProtos.globalObject[key];
                    defineDataProp(bootProtos.globalObject, key, installs[key]);
                }
                this.#originals = originals;
                this.#apis = installs;
                this.#virtualNow = dateNowBoot();
                this.#enabled = true;
            }

            #makeFakeDate() {
                const self = this;
                const RealDate = Date;
                const FakeDate = class extends RealDate {
                    constructor(...args) {
                        super(...(args.length > 0 ? args : [self.#virtualNow]));
                    }
                    static now() {
                        return self.#virtualNow;
                    }
                };
                return FakeDate;
            }

            #schedule(cb, ms, args, interval, kind) {
                if (typeof cb !== "function" && typeof cb !== "string") {
                    throw new TypeError("Callback must be a function");
                }
                if (this.#queue.length >= MAX_MOCK_TIMERS) {
                    throw new RangeError("Mock timer queue limit exceeded");
                }
                let delay = Number(ms);
                if (!numberIsFinite(delay) || delay < 0) delay = 0;
                delay = Math.floor(delay);
                const id = this.#nextId++;
                const handle = {
                    __mockTimerId: id,
                    unref() { return handle; },
                    ref() { return handle; },
                    hasRef() { return true; },
                    refresh() { return handle; },
                    [Symbol.toPrimitive]() { return id; },
                };
                const entry = {
                    id, handle, cb, args, interval, kind,
                    due: this.#virtualNow + (kind === "immediate" ? 0 : delay),
                    delay, cleared: false,
                };
                arrPush(this.#queue, entry);
                return handle;
            }

            #clear(handle) {
                const id = handle !== null && typeof handle === "object" ? handle.__mockTimerId : handle;
                for (let i = 0; i < this.#queue.length; i++) {
                    if (this.#queue[i].id === id) this.#queue[i].cleared = true;
                }
            }

            #earliest(limit) {
                let best = null;
                for (let i = 0; i < this.#queue.length; i++) {
                    const entry = this.#queue[i];
                    if (entry.cleared || entry.due > limit) continue;
                    if (best === null || entry.due < best.due || (entry.due === best.due && entry.id < best.id)) {
                        best = entry;
                    }
                }
                return best;
            }

            #fire(entry) {
                this.#virtualNow = entry.due;
                if (entry.interval) {
                    entry.due += entry.delay > 0 ? entry.delay : 1;
                } else {
                    entry.cleared = true;
                }
                if (typeof entry.cb === "function") {
                    reflectApplyIntrinsic(entry.cb, undefined, entry.args);
                }
            }

            #compact() {
                const alive = [];
                for (let i = 0; i < this.#queue.length; i++) {
                    if (!this.#queue[i].cleared) arrPush(alive, this.#queue[i]);
                }
                this.#queue = alive;
            }

            tick(ms) {
                const delta = Number(ms);
                if (!numberIsFinite(delta) || delta < 0) {
                    throw new RangeError("tick requires a non-negative finite number of milliseconds");
                }
                const target = this.#virtualNow + delta;
                let fired = 0;
                let entry;
                while ((entry = this.#earliest(target)) !== null) {
                    if (++fired > MAX_TIMER_FIRES) throw new RangeError("Mock timer firing limit exceeded");
                    this.#fire(entry);
                }
                this.#virtualNow = target;
                this.#compact();
            }

            setTime(ms) {
                const value = ms instanceof Date ? ms.getTime() : Number(ms);
                if (!numberIsFinite(value)) throw new RangeError("setTime requires a finite timestamp");
                this.#virtualNow = value;
            }

            runAll() {
                let fired = 0;
                let entry;
                while ((entry = this.#earliest(Infinity)) !== null) {
                    if (++fired > MAX_TIMER_FIRES) throw new RangeError("Mock timer firing limit exceeded");
                    this.#fire(entry);
                }
                this.#compact();
            }

            reset() {
                if (this.#originals !== null) {
                    const originalKeys = objectKeys(this.#originals);
                    for (let ki = 0; ki < originalKeys.length; ki++) {
                        defineDataProp(bootProtos.globalObject, originalKeys[ki], this.#originals[originalKeys[ki]]);
                    }
                }
                this.#originals = null;
                this.#apis = null;
                this.#queue = [];
                this.#enabled = false;
            }
        }

        class MockTracker {
            #contexts = new makeSet();
            #timers = new MockTimers();

            get timers() {
                return this.#timers;
            }

            #assertCapacity() {
                if (setSizeGet(this.#contexts) >= MAX_TRACKED_MOCKS) {
                    throw new RangeError("Mock tracker limit exceeded");
                }
            }

            fn(original, implementation, options) {
                // Options-only form: `mock.fn({ times: 2 })` (NTEST-24).
                if (original !== undefined && original !== null
                    && typeof original === "object") {
                    options = original;
                    original = undefined;
                    implementation = undefined;
                } else if (implementation && typeof implementation === "object") {
                    options = implementation;
                    implementation = original;
                }
                if (original === undefined) original = function () {};
                if (implementation === undefined) implementation = original;
                if (options === undefined || options === null) options = {};
                if (typeof original !== "function" || typeof implementation !== "function") {
                    throw new TypeError("Mock implementation must be a function");
                }
                this.#assertCapacity();
                let current = implementation;
                let calls = [];
                let times = options.times ?? Infinity;
                if (times !== Infinity && (!bootNumberIsSafeInteger(times) || times < 1)) {
                    throw new RangeError("Invalid mock call limit");
                }
                const once = new makeMap();
                let restore = () => {};
                // Internal restore closure kept private (REV-11) so replacing
                // `wrapper.mock.restore` cannot bypass `tracker.reset()`.
                const internalRestore = () => {
                    let failure;
                    let failed = false;
                    try {
                        restore();
                    } catch (err) {
                        failed = true;
                        failure = err;
                    }
                    restore = () => {};
                    current = original;
                    const it = mapEntriesBound(once);
                    let step;
                    const keys = [];
                    while (!(step = mapIterNext(it)).done) arrPush(keys, step.value[0]);
                    for (let ki = 0; ki < keys.length; ki++) mapDeleteBound(once, keys[ki]);
                    if (failed) throw failure;
                };
                const context = {
                    get calls() { return arrSlice(calls); },
                    callCount: () => calls.length,
                    resetCalls() { calls = []; },
                    mockImplementation(fn) {
                        if (typeof fn !== "function") throw new TypeError("Expected a function");
                        current = fn;
                    },
                    mockImplementationOnce(fn, index = calls.length) {
                        if (typeof fn !== "function") throw new TypeError("Expected a function");
                        if (!bootNumberIsSafeInteger(index) || index < calls.length) throw new RangeError("Invalid call index");
                        if (bootProtos.mapSizeGet(once) >= MAX_ONCE_QUEUE && !mapHasBound(once, index)) {
                            throw new RangeError("Mock once queue limit exceeded");
                        }
                        mapSetBound(once, index, fn);
                    },
                    mockReturnValue(value) {
                        current = () => value;
                    },
                    mockResolvedValue(value) {
                        current = () => bootPromiseResolve(value);
                    },
                    mockRejectedValue(reason) {
                        current = () => bootPromiseReject(reason);
                    },
                    mockThrownValue(reason) {
                        current = () => { throw reason; };
                    },
                    restore: internalRestore,
                };
                weakMapSet(mockRestoreClosures, context, internalRestore);
                const call = (receiver, args, newTarget) => {
                    const index = calls.length;
                    const onceFn = mapGetBound(once, index);
                    const fn = onceFn ?? current;
                    const record = { arguments: args, this: receiver, target: newTarget,
                        result: undefined, error: undefined, stack: new Error() };
                    mapDeleteBound(once, index);
                    if (calls.length < MAX_MOCK_CALLS) arrPush(calls, record);
                    if (times !== Infinity && --times === 0) {
                        try { internalRestore(); } catch { /* surfaced via implementation path */ }
                    }
                    try {
                        record.result = newTarget === undefined
                            ? reflectApplyIntrinsic(fn, receiver, args)
                            : Reflect.construct(fn, args, newTarget);
                        if (newTarget !== undefined) record.this = record.result;
                        return record.result;
                    } catch (err) {
                        record.error = err;
                        throw err;
                    }
                };
                const wrapper = new NativeProxyCtor(original, {
                    apply: (_target, receiver, args) => call(receiver, args),
                    construct: (_target, args, newTarget) => call(undefined, args, newTarget),
                    get: (target, key) => key === "mock" ? context : target[key],
                });
                setAddBound(this.#contexts, context);
                weakMapSet(mockContext, wrapper, (fn) => { restore = fn; });
                return wrapper;
            }

            #replace(object, key, implementation, options, kind) {
                let owner = object;
                let descriptor;
                while (owner !== null && owner !== undefined
                    && !(descriptor = getOwnPropertyDescriptor(owner, key))) {
                    owner = getPrototypeOf(owner);
                }
                if (!descriptor || typeof descriptor[kind] !== "function") throw new TypeError("No function to mock");
                if (implementation !== undefined && typeof implementation !== "function") {
                    options = implementation;
                    implementation = undefined;
                }
                this.#assertCapacity();
                const previous = getOwnPropertyDescriptor(object, key);
                const wrapper = this.fn(descriptor[kind], implementation, options);
                try {
                    const desc = objectCreate(null);
                    if (hasOwn(descriptor, "value")) desc.value = descriptor.value;
                    if (hasOwn(descriptor, "get")) desc.get = descriptor.get;
                    if (hasOwn(descriptor, "set")) desc.set = descriptor.set;
                    if (hasOwn(descriptor, "writable")) desc.writable = descriptor.writable;
                    desc.enumerable = descriptor.enumerable;
                    desc.configurable = previous ? descriptor.configurable : true;
                    desc[kind] = wrapper;
                    objectDefineProperty(object, key, desc);
                } catch (failure) {
                    setDeleteBound(this.#contexts, wrapper.mock);
                    throw failure;
                }
                weakGet(mockContext, wrapper)(() => {
                    if (previous) objectDefineProperty(object, key, previous);
                    else delete object[key];
                });
                return wrapper;
            }

            method(object, key, fn, options) {
                // `{ getter: true }` / `{ setter: true }` routing (NTEST-25).
                let impl = fn;
                let opts = options;
                if (impl !== undefined && typeof impl !== "function"
                    && impl !== null && typeof impl === "object") {
                    if (opts === undefined) opts = impl;
                    impl = undefined;
                }
                const wantsGetter = opts !== undefined && opts !== null && opts.getter === true;
                const wantsSetter = opts !== undefined && opts !== null && opts.setter === true;
                if (wantsGetter && wantsSetter) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "Cannot specify both getter and setter");
                }
                const kind = wantsGetter ? "get" : wantsSetter ? "set" : "value";
                return this.#replace(object, key, impl, opts, kind);
            }
            getter(object, key, fn, options) { return this.#replace(object, key, fn, options, "get"); }
            setter(object, key, fn, options) { return this.#replace(object, key, fn, options, "set"); }

            property(object, key, value, options) {
                this.#assertCapacity();
                let descriptor;
                if (value !== null && typeof value === "object"
                    && (hasOwn(value, "value") || hasOwn(value, "get") || hasOwn(value, "set")
                        || hasOwn(value, "writable") || hasOwn(value, "enumerable") || hasOwn(value, "configurable"))) {
                    descriptor = objectCreate(null);
                    if (hasOwn(value, "value")) descriptor.value = value.value;
                    if (hasOwn(value, "get")) descriptor.get = value.get;
                    if (hasOwn(value, "set")) descriptor.set = value.set;
                    if (hasOwn(value, "writable")) descriptor.writable = value.writable;
                    if (hasOwn(value, "enumerable")) descriptor.enumerable = value.enumerable;
                    if (hasOwn(value, "configurable")) descriptor.configurable = value.configurable;
                } else {
                    descriptor = objectCreate(null);
                    descriptor.value = value;
                    descriptor.writable = true;
                    descriptor.enumerable = true;
                    descriptor.configurable = true;
                }
                if (options && typeof options === "object" && options.enumerable !== undefined) {
                    descriptor.enumerable = options.enumerable;
                }
                if (options && typeof options === "object" && options.writable !== undefined && hasOwn(descriptor, "value")) {
                    descriptor.writable = options.writable;
                }
                const previous = getOwnPropertyDescriptor(object, key);
                objectDefineProperty(object, key, descriptor);
                const internalRestore = () => {
                    if (previous) objectDefineProperty(object, key, previous);
                    else delete object[key];
                };
                const context = { restore: internalRestore };
                weakMapSet(mockRestoreClosures, context, internalRestore);
                setAddBound(this.#contexts, context);
                return object;
            }

            restoreAll() {
                // Isolate per-mock failures (NTEST-04): a restore that throws
                // (frozen target, non-configurable redefinition) must not
                // leave earlier mocks installed; surface the first failure
                // after the remainder have been restored.
                const list = [];
                const iterator = setValuesBound(this.#contexts);
                let step;
                while (!(step = setIterNext(iterator)).done) arrPush(list, step.value);
                let firstFailure;
                let hasFailure = false;
                for (let i = list.length - 1; i >= 0; i--) {
                    try {
                        const internal = weakGet(mockRestoreClosures, list[i]);
                        if (typeof internal === "function") internal();
                        else list[i].restore();
                    } catch (err) {
                        if (!hasFailure) {
                            hasFailure = true;
                            firstFailure = err;
                        }
                    }
                }
                if (hasFailure) throw firstFailure;
            }
            reset() {
                let firstFailure;
                let hasFailure = false;
                try {
                    this.restoreAll();
                } catch (err) {
                    hasFailure = true;
                    firstFailure = err;
                }
                try {
                    this.#timers.reset();
                } catch (err) {
                    if (!hasFailure) {
                        hasFailure = true;
                        firstFailure = err;
                    }
                }
                // Stop tracking even when a restore failed.
                const contexts = this.#contexts;
                const iterator = setValuesBound(contexts);
                let step;
                const list = [];
                while (!(step = setIterNext(iterator)).done) arrPush(list, step.value);
                for (let ci = 0; ci < list.length; ci++) setDeleteBound(contexts, list[ci]);
                if (hasFailure) throw firstFailure;
            }
        }
        const mock = new MockTracker();

        // --- Minimal assert fallback when `node:assert/strict` is blocked
        // (NTEST-03): keep `node:test` usable instead of crashing every test.
        function fallbackAssertionError(message) {
            const err = makeNodeError(makeError, "ERR_ASSERTION", message);
            defineDataProp(err, "name", "AssertionError");
            return err;
        }
        function makeFallbackAssert() {
            const assertFn = (value, message) => {
                if (!value) throw fallbackAssertionError(message !== undefined ? stringCoerce(message) : "Assertion failed");
            };
            const check = (cond, message) => { if (!cond) throw fallbackAssertionError(message || "Assertion failed"); };
            assertFn.ok = assertFn;
            assertFn.equal = (a, b, message) => check(a == b, message || `${stringCoerce(a)} == ${stringCoerce(b)}`);
            assertFn.notEqual = (a, b, message) => check(a != b, message || "Values are equal");
            assertFn.strictEqual = (a, b, message) => check(Object.is(a, b), message || "Values are not strictly equal");
            assertFn.notStrictEqual = (a, b, message) => check(!Object.is(a, b), message || "Values are strictly equal");
            assertFn.deepEqual = assertFn.deepStrictEqual = (a, b, message) => {
                check(isDeepStrictEqual(a, b), message || "Values are not deep equal");
            };
            assertFn.notDeepEqual = assertFn.notDeepStrictEqual = (a, b, message) => {
                check(!isDeepStrictEqual(a, b), message || "Values are deep equal");
            };
            assertFn.fail = (message) => { throw fallbackAssertionError(message !== undefined ? stringCoerce(message) : "Fail"); };
            assertFn.ifError = (err) => { if (err) throw err; };
            const fallbackMatcherMatches = (err, matcher) => {
                if (matcher === undefined) return true;
                const errMessage = (err && err.message) !== undefined ? err.message : err;
                if (matcher instanceof RegExp) {
                    return bootProtos.regExpTest(matcher, stringCoerce(errMessage));
                }
                if (typeof matcher === "string") {
                    return stringCoerce(errMessage) === matcher;
                }
                if (typeof matcher === "function") {
                    let isErrorCtor = false;
                    try {
                        isErrorCtor = matcher === makeError
                            || (matcher.prototype !== null && matcher.prototype !== undefined
                                && (matcher.prototype instanceof makeError || matcher.prototype === makeError.prototype));
                    } catch { isErrorCtor = false; }
                    if (isErrorCtor) return err instanceof matcher;
                    return matcher(err) === true;
                }
                if (matcher !== null && typeof matcher === "object") {
                    const keys = objectKeys(matcher);
                    for (let i = 0; i < keys.length; i++) {
                        const key = keys[i];
                        const expected = matcher[key];
                        const actual = err !== null && err !== undefined ? err[key] : undefined;
                        if (expected instanceof RegExp) {
                            if (!bootProtos.regExpTest(expected, stringCoerce(actual))) return false;
                        } else if (!Object.is(expected, actual) && !isDeepStrictEqual(expected, actual)) {
                            return false;
                        }
                    }
                    return true;
                }
                return false;
            };
            assertFn.throws = (fn, matcher, message) => {
                let threw = false;
                try { fn(); } catch (err) {
                    threw = true;
                    if (matcher !== undefined && !fallbackMatcherMatches(err, matcher)) {
                        throw fallbackAssertionError(message || "Error matcher failed");
                    }
                }
                check(threw, message || "Missing expected exception");
            };
            assertFn.rejects = async (fn, matcher, message) => {
                let threw = false;
                let rejection;
                try { await fn(); } catch (err) { threw = true; rejection = err; }
                if (threw && matcher !== undefined && !fallbackMatcherMatches(rejection, matcher)) {
                    throw fallbackAssertionError(message || "Error matcher failed");
                }
                check(threw, message || "Missing expected rejection");
            };
            assertFn.match = (value, regexp, message) => {
                check(typeof value === "string" && bootProtos.regExpTest(regexp, value), message || "String did not match");
            };
            assertFn.doesNotMatch = (value, regexp, message) => {
                check(typeof value === "string" && !bootProtos.regExpTest(regexp, value), message || "String matched");
            };
            assertFn.AssertionError = class AssertionError extends Error {
                constructor(o) { super(o && o.message ? o.message : "Assertion failed"); this.name = "AssertionError"; this.code = "ERR_ASSERTION"; }
            };
            return assertFn;
        }
        const assertTarget = assertStrictCallable !== undefined && assertStrictCallable !== null
            && typeof assertStrictCallable === "function"
            ? assertStrictCallable
            : makeFallbackAssert();

        // --- Minimal TAP fallback when `node:test/reporters` is blocked.
        async function* fallbackTap(source) {
            yield "TAP version 13\n";
            for await (const { type, data } of source) {
                const indent = bootProtos.stringRepeatIntrinsic("    ", data.nesting ?? 0);
                const clean = (v) => stringReplace(stringReplace(stringCoerce(v), /[\x00-\x1f\x7f-\x9f\u2028\u2029]/g, " "), /[\\#]/g, "\\$&");
                if (type === "test:start") yield `${indent}# Subtest: ${clean(data.name)}\n`;
                else if (type === "test:pass" || type === "test:fail") {
                    yield `${indent}${type === "test:pass" ? "ok" : "not ok"} ${data.testNumber} - ${clean(data.name)}\n`;
                } else if (type === "test:plan") yield `${indent}1..${data.count}\n`;
                else if (type === "test:diagnostic" || type === "test:log" || type === "test:stdout" || type === "test:stderr") {
                    yield `${indent}# ${clean(data.message)}\n`;
                }
            }
        }

        function resolveReporterFn(name) {
            if (testReportersMod !== undefined && testReportersMod !== null
                && typeof testReportersMod[name] === "function") {
                return testReportersMod[name];
            }
            return fallbackTap;
        }

        // --- Async-context tracking of the current test (NTEST-12) ----------
        let testAls = null;
        try {
            if (nodeTestAsyncHooksMod !== undefined && nodeTestAsyncHooksMod !== null
                && typeof nodeTestAsyncHooksMod.AsyncLocalStorage === "function") {
                testAls = new nodeTestAsyncHooksMod.AsyncLocalStorage();
            }
        } catch {
            testAls = null;
        }

        const hooks = () => ({ before: [], after: [], beforeEach: [], afterEach: [] });
        const root = objectCreate(null);
        root.name = "<root>";
        root.fullName = "<root>";
        root.hooks = hooks();
        root.children = [];
        root.hasOnly = false;
        root.isTestNode = false;
        root.parent = null;
        root.diagnostics = [];
        let currentSuiteNode = root;
        let syncCurrentNode = null;
        let rootStarted = false;
        let scheduled = false;
        let rootNumber = 0;
        let rootBeforePromise;
        let rootBeforeRan = false;
        // Starts undrained so a hooks-only file (no tests at all) still runs
        // its root before/after hooks from `finishRoot` (NTEST-19).
        let drained = false;
        let finishingRoot = false;
        let finishTimer = null;
        let finishIdleSince = 0;
        let entryPending = false;
        let managedOverride;

        // Summary counters over every executed node (NTEST-16).
        let testsCount = 0;
        let suitesCount = 0;
        let passCount = 0;
        let failCount = 0;
        let cancelledCount = 0;
        let skippedCount = 0;
        let todoCount = 0;
        let reportedRootCount = 0;
        const runStartTime = dateNowBoot();

        const startTimer = timersMod !== null && timersMod !== undefined
            && typeof timersMod.setTimeout === "function" ? timersMod.setTimeout : undefined;
        const stopTimer = timersMod !== null && timersMod !== undefined
            && typeof timersMod.clearTimeout === "function" ? timersMod.clearTimeout : undefined;
        const queueTurn = (fn) => startTimer ? startTimer(fn, 0) : scheduleMicrotask(fn);
        let activeRunTimeout;

        const rootController = nodeTestNewController();
        const rootDiagnostics = [];

        function managedEffective() {
            if (managedOverride !== undefined) return managedOverride;
            return typeof host.nodeTestManaged === "function" && host.nodeTestManaged();
        }

        const windowsDriveAbsoluteRe = /^[A-Za-z]:[\\/]/;
        // Captured once at module load. On POSIX a leading "//" is an
        // ordinary absolute path (Node's pathToFileURL collapses it to
        // "/"), never a UNC host; only on Windows is "//" UNC. The
        // `typeof` guards keep the regex-extracted helper usable in
        // isolation, where these bindings may be absent.
        const isWindowsHost = (typeof processMod !== "undefined" && processMod !== null && processMod.platform === "win32")
            || (typeof osMeta !== "undefined" && osMeta !== null && osMeta.platform === "win32");
        const fileUrlDrivePrefixRe = /^\/[A-Za-z]:[\\/]/;
        const stackPathPrefixRe = /^(?:file:\/\/|\\\\|\/|[A-Za-z]:[\\/])/;
        const digitsOnlyRe = /^\d+$/;

        function stripWindowsExtendedPrefix(p) {
            if (stringStartsWith(p, "\\\\?\\") || stringStartsWith(p, "\\\\?/")) {
                const rest = stringSlice(p, 4);
                if (stringStartsWith(rest, "UNC\\") || stringStartsWith(rest, "UNC/")) {
                    return "\\\\" + stringSlice(rest, 4);
                }
                return rest;
            }
            if (stringStartsWith(p, "//?/") || stringStartsWith(p, "//?\\")) {
                const rest = stringSlice(p, 4);
                if (stringStartsWith(rest, "UNC/") || stringStartsWith(rest, "UNC\\")) {
                    // Normalize to the backslash form (as for `\\?\UNC\`
                    // above) so extended UNC stays unambiguously UNC on
                    // every platform, including POSIX.
                    return "\\\\" + stringSlice(rest, 4);
                }
                return rest;
            }
            return p;
        }

        function normalizeCapturedStackPath(p) {
            if (stringStartsWith(p, "file://")) {
                let rest = stringSlice(p, "file://".length);
                try {
                    rest = bootDecodeURIComponent(rest);
                } catch {
                    // Keep the raw path when decoding is not safe.
                }
                if (bootProtos.regExpTest(fileUrlDrivePrefixRe, rest)) {
                    return stringSlice(rest, 1);
                }
                if (!stringStartsWith(rest, "/")) {
                    const firstSlash = stringIndexOf(rest, "/");
                    const host = firstSlash === -1 ? rest : stringSlice(rest, 0, firstSlash);
                    if (stringToLowerCase(host) === "localhost") {
                        return firstSlash === -1 ? "/" : stringSlice(rest, firstSlash);
                    }
                    return "//" + rest;
                }
                return rest;
            }
            return stripWindowsExtendedPrefix(p);
        }

        function encodeFileUrlPath(p) {
            return stringReplace(
                stringReplace(
                    stringReplace(
                        stringReplace(p, /%/g, "%25"),
                        /#/g,
                        "%23",
                    ),
                    /\?/g,
                    "%3F",
                ),
                / /g,
                "%20",
            );
        }

        function pathToFileUrl(filePath, cwd) {
            const raw = stringCoerce(filePath);
            if (stringStartsWith(raw, "file://")) return raw;
            let p = stripWindowsExtendedPrefix(raw);
            const isUnc = stringStartsWith(p, "\\\\") || (isWindowsHost && stringStartsWith(p, "//"));
            const isWindowsDrive = bootProtos.regExpTest(windowsDriveAbsoluteRe, p);
            const isPosixAbsolute = stringStartsWith(p, "/");
            if (!isUnc && !isWindowsDrive && !isPosixAbsolute) {
                const cwdText = stripWindowsExtendedPrefix(stringCoerce(cwd));
                p = stringEndsWith(cwdText, "/") || stringEndsWith(cwdText, "\\")
                    ? cwdText + p
                    : `${cwdText}/${p}`;
            }
            const joinedIsUnc = stringStartsWith(p, "\\\\") || (isWindowsHost && stringStartsWith(p, "//"));
            const joinedIsWindowsDrive = bootProtos.regExpTest(windowsDriveAbsoluteRe, p);
            if (joinedIsWindowsDrive || joinedIsUnc) {
                p = stringReplace(p, /\\/g, "/");
            }
            let encoded = encodeFileUrlPath(p);
            if (!joinedIsWindowsDrive && !joinedIsUnc) {
                // POSIX: a literal `\` is a valid filename character, but
                // WHATWG URL parsing treats a raw `\` as `/` in file: URLs,
                // so percent-encode it (after encodeFileUrlPath, so the
                // `%` of `%5C` is not itself re-encoded to `%25`), matching
                // Node's url.pathToFileURL("/tmp/a\\b.mjs").href.
                encoded = stringReplace(encoded, /\\/g, "%5C");
                // POSIX-only in effect (a leading "//" is UNC, hence
                // excluded, on Windows): Node's pathToFileURL collapses
                // redundant leading slashes, e.g. "//tmp/a.mjs" ->
                // "file:///tmp/a.mjs". Without this, "file://" + "//tmp/..."
                // would parse "tmp" as the URL host and fileURLToPath
                // would throw ERR_INVALID_FILE_URL_HOST.
                encoded = stringReplace(encoded, /^\/+/, "/");
            }
            if (joinedIsWindowsDrive) return "file:///" + encoded;
            if (joinedIsUnc) return "file:" + encoded;
            return "file://" + encoded;
        }

        function captureFilePath() {
            try {
                const stack = new Error().stack;
                if (typeof stack !== "string") return "";
                const lines = bootProtos.stringSplitIntrinsic(stack, "\n");
                const marker = "test.js";
                for (let i = 0; i < lines.length; i++) {
                    const line = lines[i];
                    if (stringIndexOf(line, marker) !== -1) continue;
                    let trimmed = stringTrim(line);
                    if (stringEndsWith(trimmed, ")")) {
                        trimmed = stringSlice(trimmed, 0, trimmed.length - 1);
                    }
                    const colColon = bootProtos.stringLastIndexOfIntrinsic(trimmed, ":");
                    if (colColon === -1) continue;
                    if (!bootProtos.regExpTest(digitsOnlyRe, stringSlice(trimmed, colColon + 1))) continue;
                    const beforeCol = stringSlice(trimmed, 0, colColon);
                    const lineColon = bootProtos.stringLastIndexOfIntrinsic(beforeCol, ":");
                    if (lineColon === -1) continue;
                    if (!bootProtos.regExpTest(digitsOnlyRe, stringSlice(beforeCol, lineColon + 1))) continue;
                    let p = stringSlice(beforeCol, 0, lineColon);
                    const paren = stringIndexOf(p, "(");
                    if (paren !== -1) {
                        p = stringSlice(p, paren + 1);
                    } else if (stringStartsWith(p, "at ")) {
                        p = stringSlice(p, 3);
                        if (stringStartsWith(p, "async ")) p = stringSlice(p, "async ".length);
                    }
                    if (!bootProtos.regExpTest(stackPathPrefixRe, p)) continue;
                    return normalizeCapturedStackPath(p);
                }
            } catch {
                // Best-effort only.
            }
            return "";
        }

        function pushDiagnosticTo(node, message) {
            if (node.diagnostics.length < MAX_DIAGNOSTICS) arrPush(node.diagnostics, message);
            if (node === root && rootDiagnostics.length < MAX_DIAGNOSTICS) {
                arrPush(rootDiagnostics, message);
            }
        }

        function makeSuiteContext(node, controller) {
            const ctx = {
                get name() { return node.name; },
                get signal() { return controller.signal; },
                get filePath() { return node.filePath || ""; },
                get fullName() { return node.fullName || node.name; },
                get passed() { return node.passedFlag === true; },
                get attempt() { return 0; },
                diagnostic(message) { pushDiagnosticTo(node, stringCoerce(message)); },
                log(...args) {
                    pushDiagnosticTo(node, joinCallArgs(args));
                },
            };
            return ctx;
        }

        const rootContext = makeSuiteContext(root, rootController);

        function ownOptions(options, keys) {
            const result = objectCreate(null);
            if (options != null) {
                for (let ki = 0; ki < keys.length; ki++) {
                    const key = keys[ki];
                    if (hasOwn(options, key)) result[key] = options[key];
                }
            }
            return result;
        }

        function validateTimeout(value) {
            if (value === undefined) return undefined;
            if (value === Infinity) return undefined;
            if (typeof value !== "number" || !numberIsFinite(value) || value < 0) {
                throw new RangeError("Invalid test timeout");
            }
            return value;
        }

        function normalizeTimeout(value) {
            return validateTimeout(value);
        }

        function directiveValue(value) {
            return value === undefined || value === false ? undefined : value;
        }

        function appendChild(parent, child) {
            arrPush(parent.children, child);
            child.parent = parent;
            if (child.hasOnly) {
                let p = parent;
                while (p !== null && p !== undefined && p !== root) {
                    if (p.hasOnly) break;
                    p.hasOnly = true;
                    p = p.parent;
                }
                root.hasOnly = true;
            }
        }

        function addHook(node, kind, fn, options = {}) {
            if (typeof fn !== "function") throw new TypeError("Hook must be a function");
            const opts = ownOptions(options, ["timeout"]);
            opts.timeout = normalizeTimeout(opts.timeout);
            arrPush(node.hooks[kind], { fn, options: opts });
        }

        function currentAsyncNode() {
            if (testAls !== null) {
                try {
                    const store = testAls.getStore();
                    if (store !== null && typeof store === "object" && store.isTestNode === true) return store;
                } catch {
                    // Fall through to synchronous tracking.
                }
            }
            return null;
        }

        function registrationParent() {
            return currentAsyncNode() ?? syncCurrentNode ?? currentSuiteNode;
        }

        const before = (fn, opts) => addHook(registrationParent(), "before", fn, opts);
        const after = (fn, opts) => addHook(registrationParent(), "after", fn, opts);
        const beforeEach = (fn, opts) => addHook(registrationParent(), "beforeEach", fn, opts);
        const afterEach = (fn, opts) => addHook(registrationParent(), "afterEach", fn, opts);

        function newNode(name, options, fn, flag) {
            if (typeof name === "function") { fn = name; name = undefined; }
            if (name !== null && typeof name === "object") { fn = options; options = name; name = undefined; }
            if (typeof options === "function") { fn = options; options = undefined; }
            if (fn !== undefined && typeof fn !== "function") throw new TypeError("Test must be a function");
            if (name !== undefined && typeof name !== "string") throw new TypeError("Test name must be a string");
            options = ownOptions(options, ["skip", "todo", "only", "timeout", "concurrency", "signal", "plan", "expectFailure", "tags"]);
            if (flag !== undefined) options[flag] = true;
            if (options.signal !== undefined && !isRealSignal(options.signal)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "signal is not of type AbortSignal.");
            }
            options.timeout = normalizeTimeout(options.timeout);
            if (options.plan !== undefined
                && (!bootNumberIsSafeInteger(options.plan) || options.plan < 0)) {
                throw new RangeError("Invalid assertion plan");
            }
            if (options.tags !== undefined) {
                if (!arrayIsArray(options.tags)) {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "tags must be an array of strings");
                }
                const tagsCopy = [];
                for (let i = 0; i < options.tags.length; i++) {
                    if (typeof options.tags[i] !== "string") {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "tags must be an array of strings");
                    }
                    arrPush(tagsCopy, options.tags[i]);
                }
                options.tags = tagsCopy;
            }
            if (options.expectFailure !== undefined
                && typeof options.expectFailure !== "boolean"
                && typeof options.expectFailure !== "string"
                && typeof options.expectFailure !== "function"
                && !(options.expectFailure instanceof RegExp)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_VALUE", "expectFailure must be a boolean, string, RegExp, or function");
            }
            widthValidate(options.concurrency);
            let resolve;
            const completion = new Promise((done) => { resolve = done; });
            const node = objectCreate(null);
            node.name = name || fn?.name || "<anonymous>";
            node.options = options;
            node.fn = fn;
            node.hooks = hooks();
            node.children = [];
            node.completion = completion;
            node.resolve = resolve;
            node.diagnostics = [];
            node.setupFailed = false;
            node.setupError = undefined;
            node.result = undefined;
            node.reported = false;
            node.late = undefined;
            node.isSuite = false;
            node.isTestNode = true;
            node.hasOnly = options.only === true;
            node.parent = null;
            node.tags = options.tags !== undefined ? arrSlice(options.tags) : [];
            node.expectFailure = options.expectFailure;
            node.fullName = "";
            node.filePath = captureFilePath();
            node.contextObj = undefined;
            node.suiteContext = undefined;
            node.buildPromise = undefined;
            node.suiteController = undefined;
            node.nesting = 0;
            node.pathStr = "";
            node.passedFlag = false;
            node.executing = false;
            node.onlySnapshot = null;
            return node;
        }

        function widthValidate(value) {
            if (value === true || value === false || value === undefined) return;
            if (!bootNumberIsSafeInteger(value) || value < 1) throw new RangeError("Invalid test concurrency");
        }

        function width(value) {
            if (value === true) return Infinity;
            if (value === false || value === undefined) return 1;
            return value;
        }

        function rootWidth() {
            try {
                const os = osMod;
                if (os && typeof os.availableParallelism === "function") {
                    const n = os.availableParallelism();
                    if (typeof n === "number" && n > 1) return Math.max(1, Math.floor(n) - 1);
                }
            } catch {
                // Fall through.
            }
            return 1;
        }
        void rootWidth;

        async function deadline(fn, context, timeout, controller, onDuplicate, cancelable = false, node = null) {
            const effectiveTimeout = normalizeTimeout(timeout);
            if (effectiveTimeout !== undefined && !startTimer) {
                throw error("ERR_NOT_IMPLEMENTED", "Test timeouts require timers");
            }
            let timer;
            let onAbort;
            try {
                if (cancelable && context.signal.aborted) throw context.signal.reason;
                const wait = [bootPromiseThen(bootPromiseResolve(), () => {
                    const prevSync = syncCurrentNode;
                    if (node !== null) syncCurrentNode = node;
                    try {
                        return invoke(fn, context, onDuplicate);
                    } finally {
                        syncCurrentNode = prevSync;
                    }
                })];
                if (cancelable) arrPush(wait, new bootProtos.NativePromise((_, reject) => {
                    onAbort = () => reject(context.signal.reason);
                    try { context.signal.addEventListener("abort", onAbort, { once: true }); } catch { /* branded internal signal */ }
                }));
                if (effectiveTimeout !== undefined && startTimer) arrPush(wait, new bootProtos.NativePromise((_, reject) => {
                    timer = startTimer(() => {
                        const reason = error("ERR_TEST_FAILURE", `Test timed out after ${effectiveTimeout}ms`);
                        try { controller.abort(reason); } catch { /* best-effort */ }
                        reject(reason);
                    }, effectiveTimeout);
                }));
                return await bootRace(wait);
            } finally {
                if (timer !== undefined) {
                    try { stopTimer(timer); } catch { /* best-effort */ }
                }
                if (onAbort) {
                    try { context.signal.removeEventListener("abort", onAbort); } catch { /* best-effort */ }
                }
            }
        }

        function invoke(fn, context, onDuplicate) {
            if (fn.length < 2) return fn(context);
            return new Promise((resolve, reject) => {
                let calls = 0;
                let sync = true;
                let failure;
                const done = (reason) => {
                    if (++calls > 1) {
                        if (calls > 2) return;
                        failure = error("ERR_TEST_FAILURE", "Test callback was called more than once");
                        defineDataProp(failure, "failureType", "multipleCallbackInvocations");
                        onDuplicate(failure);
                        if (!sync) reject(failure);
                        return;
                    }
                    failure = reason;
                    if (!sync) (reason == null ? resolve : reject)(reason);
                };
                const returned = fn(context, done);
                sync = false;
                if (returned && typeof returned.then === "function") {
                    bootPromiseThen(bootPromiseResolve(returned), () => {}, () => {});
                    reject(error("ERR_TEST_FAILURE", "Test returned a promise and also accepts a callback"));
                } else if (calls) (failure == null ? resolve : reject)(failure);
            });
        }

        function settleSkipped(node) {
            for (let i = 0; i < node.children.length; i++) settleSkipped(node.children[i]);
            node.resolve();
        }

        async function runHooks(list, context, controller, timeout, onDuplicate, node = null) {
            for (let i = 0; i < list.length; i++) {
                const hookEntry = list[i];
                await deadline(hookEntry.fn, context, hookEntry.options.timeout ?? timeout, controller, onDuplicate, false, node);
            }
        }

        function ensureRootBefore() {
            if (rootBeforePromise === undefined) {
                rootBeforePromise = runHooks(
                    root.hooks.before, rootContext, rootController, undefined,
                    (reason) => lateFailure("root before hook", reason), root,
                );
                // Mark handled so hook-only files do not raise unhandled rejections.
                bootPromiseThen(rootBeforePromise, () => { rootBeforeRan = true; }, () => { rootBeforeRan = true; });
            }
            return rootBeforePromise;
        }

        // --- Event streaming (NTEST-08/09) -----------------------------------
        let reporting = [];
        let reportHead = 0;
        let reportingSignal;
        let finished = false;
        let reporterStarted = false;
        let reporterFailed = false;
        let reporterPromise;
        let reviveSkipHeader = false;
        let captureActive = false;
        let captureEvents = null;
        let captureSignal = null;
        const rawStdoutWrite = processMod.stdout && typeof processMod.stdout.write === "function"
            ? bootFnBind(processMod.stdout.write, processMod.stdout) : null;
        const rawStderrWrite = processMod.stderr && typeof processMod.stderr.write === "function"
            ? bootFnBind(processMod.stderr.write, processMod.stderr) : null;
        const stdoutWrite = rawStdoutWrite !== null ? rawStdoutWrite : () => true;
        const stderrWrite = rawStderrWrite !== null ? rawStderrWrite : () => true;

        function selectedReporterName() {
            try {
                const env = processMod.env;
                const name = env && typeof env === "object" ? env.VAEL_NODE_TEST_REPORTER : undefined;
                if (name === "tap" || name === "spec" || name === "dot" || name === "junit" || name === "lcov") {
                    return name;
                }
            } catch {
                // Fall through to TAP.
            }
            return "tap";
        }

        function runnerFailure(reason) {
            try { processMod.exitCode = 1; } catch { /* exit code best-effort */ }
            let message = "unprintable failure";
            try { message = stringReplace(stringCoerce(reason), /[\x00-\x1f\x7f-\x9f\u2028\u2029]/g, " "); } catch {}
            try { stderrWrite(`node:test runner failed: ${message}\n`); } catch { /* Exit status still records failure. */ }
        }

        async function* reportEvents() {
            while (!finished || reportHead < reporting.length) {
                if (reportHead < reporting.length) {
                    const event = reporting[reportHead];
                    reporting[reportHead] = undefined;
                    reportHead++;
                    if (reportHead > 4096 && reportHead * 2 >= reporting.length) {
                        reporting = arrSlice(reporting, reportHead);
                        reportHead = 0;
                    }
                    yield event;
                } else {
                    await new Promise((resolve) => { reportingSignal = resolve; });
                }
            }
            reporting = [];
            reportHead = 0;
        }

        function ensureReporter() {
            if (reporterStarted || reporterFailed) return;
            reporterStarted = true;
            const reporterFn = resolveReporterFn(selectedReporterName());
            const skipHeader = reviveSkipHeader;
            reviveSkipHeader = false;
            reporterPromise = bootPromiseThen((async () => {
                let first = true;
                for await (const chunk of reporterFn(reportEvents())) {
                    if (first && skipHeader && chunk === "TAP version 13\n") {
                        first = false;
                        continue;
                    }
                    first = false;
                    stdoutWrite(chunk);
                }
            })(), undefined, (reason) => {
                reporterFailed = true;
                reporting = [];
                reportHead = 0;
                runnerFailure(reason);
            });
        }

        function pushEvent(event) {
            if (captureActive && captureEvents !== null) {
                if (captureEvents.length < MAX_CAPTURE_EVENTS) arrPush(captureEvents, event);
                captureSignal?.();
                return;
            }
            if (managedEffective()) return;
            if (reporterFailed) return;
            ensureReporter();
            if (reporting.length - reportHead < MAX_REPORTING_EVENTS) arrPush(reporting, event);
            reportingSignal?.();
        }

        function emitFinal(events) {
            if (!reporterFailed) {
                for (let i = 0; i < events.length; i++) {
                    if (reporting.length - reportHead < MAX_REPORTING_EVENTS) arrPush(reporting, events[i]);
                }
            }
            finished = true;
            ensureReporter();
            reportingSignal?.();
            return reporterPromise;
        }

        // --- Standalone stdout/stderr capture (NTEST-06) ----------------------
        let stdoutWrapped = false;
        let stdoutRestoreEntries = null;
        function currentOutputNode() {
            const node = currentAsyncNode() ?? syncCurrentNode;
            if (node !== null && node !== undefined && node !== root && node.executing === true) return node;
            return null;
        }
        function recordRestoreEntry(target, key, wrapper) {
            let descriptor = null;
            try {
                descriptor = getOwnPropertyDescriptor(target, key) ?? null;
            } catch {
                descriptor = null;
            }
            if (stdoutRestoreEntries === null) stdoutRestoreEntries = [];
            arrPush(stdoutRestoreEntries, { target, key, wrapper, descriptor });
        }
        function restoreStdoutWrappers() {
            if (stdoutRestoreEntries === null) return;
            const entries = stdoutRestoreEntries;
            stdoutRestoreEntries = null;
            stdoutWrapped = false;
            for (let i = 0; i < entries.length; i++) {
                const entry = entries[i];
                try {
                    const currentDesc = getOwnPropertyDescriptor(entry.target, entry.key);
                    const currentValue = currentDesc && hasOwn(currentDesc, "value")
                        ? currentDesc.value
                        : entry.target[entry.key];
                    // Restore only if our wrapper is still installed; never
                    // overwrite a subsequent user replacement (REV-5).
                    if (currentValue !== entry.wrapper) continue;
                    if (entry.descriptor) {
                        objectDefineProperty(entry.target, entry.key, entry.descriptor);
                    } else {
                        delete entry.target[entry.key];
                    }
                } catch {
                    // Best-effort restoration.
                }
            }
        }
        function maybeWrapStdout() {
            if (stdoutWrapped || managedEffective()) return;
            stdoutWrapped = true;
            try {
                const wrap = (stream, eventType) => {
                    if (!stream || typeof stream.write !== "function") return;
                    const original = stream.write;
                    const wrapper = function (...args) {
                        const node = currentOutputNode();
                        if (node !== null && !managedEffective()) {
                            const chunk = args[0];
                            let message = "";
                            try { message = stringCoerce(chunk); } catch { message = ""; }
                            pushEvent({ type: eventType, data: { nesting: node.nesting ?? 0, message } });
                            let cb;
                            for (let ai = 0; ai < args.length; ai++) {
                                if (typeof args[ai] === "function") { cb = args[ai]; break; }
                            }
                            if (cb) { try { cb(); } catch { /* user callback */ } }
                            return true;
                        }
                        return reflectApplyIntrinsic(original, stream, args);
                    };
                    recordRestoreEntry(stream, "write", wrapper);
                    stream.write = wrapper;
                };
                wrap(processMod.stdout, "test:stdout");
                wrap(processMod.stderr, "test:stderr");
                // The installed global console writes through host-captured
                // methods that bypass `process.stdout.write`, so wrap its
                // logging methods as well (NTEST-06).
                try {
                    const globalConsole = bootProtos.globalObject.console;
                    if (globalConsole && typeof globalConsole === "object") {
                        const wrapMethod = (name, eventType) => {
                            const original = globalConsole[name];
                            if (typeof original !== "function") return;
                            const wrapper = function (...args) {
                                const node = currentOutputNode();
                                if (node !== null && !managedEffective()) {
                                    pushEvent({ type: eventType, data: { nesting: node.nesting ?? 0, message: joinCallArgs(args) } });
                                    return undefined;
                                }
                                return reflectApplyIntrinsic(original, globalConsole, args);
                            };
                            recordRestoreEntry(globalConsole, name, wrapper);
                            globalConsole[name] = wrapper;
                        };
                        wrapMethod("log", "test:stdout");
                        wrapMethod("info", "test:stdout");
                        wrapMethod("debug", "test:stdout");
                        wrapMethod("warn", "test:stderr");
                        wrapMethod("error", "test:stderr");
                    }
                } catch {
                    // Console wrapping is best-effort.
                }
            } catch {
                // Best-effort: unwrapped streams still function.
            }
        }

        // --- Snapshot support (NTEST-14) ---------------------------------------
        const snapshotState = {
            serializers: [],
            resolvePath: null,
            memory: new makeMap(),
            counters: new makeMap(),
            fileCache: new makeMap(),
        };

        function snapshotAssertionError(message) {
            const err = makeNodeError(makeError, "ERR_ASSERTION", message);
            defineDataProp(err, "name", "AssertionError");
            return err;
        }

        function serializeSnapshotValue(value) {
            for (let si = 0; si < snapshotState.serializers.length; si++) {
                const serializer = snapshotState.serializers[si];
                try {
                    const out = serializer(value);
                    if (out !== undefined) return stringCoerce(out);
                } catch {
                    // Try the next serializer / default formatting.
                }
            }
            try {
                const json = JSON.stringify(value);
                return json === undefined ? stringCoerce(value) : json;
            } catch {
                return stringCoerce(value);
            }
        }

        function snapshotUpdateMode() {
            try {
                const env = processMod.env;
                if (env && env.VAEL_TEST_UPDATE_SNAPSHOTS === "1") return true;
                const argv = processMod.execArgv;
                if (arrayIsArray(argv) && arrIncludes(argv, "--test-update-snapshots")) return true;
                const args = processMod.argv;
                if (arrayIsArray(args) && arrIncludes(args, "--test-update-snapshots")) return true;
            } catch {
                // Fall through.
            }
            return false;
        }

        function loadSnapshotFs() {
            try {
                const fsMod = deps._getBuiltin("node:fs");
                if (fsMod && typeof fsMod.readFileSync === "function") return fsMod;
            } catch {
                // Blocked/unavailable fs.
            }
            return null;
        }

        function loadSnapshotStore(filePath) {
            const cached = mapGetBound(snapshotState.fileCache, filePath);
            if (cached !== undefined) return cached;
            const store = new makeMap();
            const fsMod = loadSnapshotFs();
            if (fsMod !== null) {
                try {
                    const text = stringCoerce(fsMod.readFileSync(filePath, "utf8"));
                    const parsed = JSON.parse(text);
                    if (parsed && typeof parsed === "object") {
                        const parsedKeys = objectKeys(parsed);
                        for (let ki = 0; ki < parsedKeys.length; ki++) mapSetBound(store, parsedKeys[ki], stringCoerce(parsed[parsedKeys[ki]]));
                    }
                } catch {
                    // Missing/unreadable snapshot file: empty store.
                }
            }
            mapSetBound(snapshotState.fileCache, filePath, store);
            return store;
        }

        function saveSnapshotStore(filePath, store) {
            const fsMod = loadSnapshotFs();
            if (fsMod === null || typeof fsMod.writeFileSync !== "function") return;
            const out = objectCreate(null);
            const iterator = mapEntriesBound(store);
            let step;
            while (!(step = mapIterNext(iterator)).done) out[stringCoerce(step.value[0])] = step.value[1];
            try {
                fsMod.writeFileSync(filePath, JSON.stringify(out, null, 2) + "\n", "utf8");
            } catch {
                // Persistence is best-effort in-memory if the write fails.
            }
        }

        function snapshotAssertion(node, value, isFile) {
            const counterKey = node.fullName || node.name;
            const next = (mapGetBound(snapshotState.counters, counterKey) ?? 0) + 1;
            mapSetBound(snapshotState.counters, counterKey, next);
            const key = `${counterKey} ${next}`;
            let serialized;
            if (isFile) {
                const fsMod = loadSnapshotFs();
                if (fsMod === null) throw error("ERR_INVALID_STATE", "Cannot read snapshot file (node:fs unavailable)");
                serialized = stringCoerce(fsMod.readFileSync(stringCoerce(value), "utf8"));
            } else {
                serialized = serializeSnapshotValue(value);
            }
            let filePath = null;
            if (snapshotState.resolvePath !== null) {
                try {
                    const resolved = snapshotState.resolvePath(node.filePath || "", key);
                    if (typeof resolved === "string" && resolved.length > 0) filePath = resolved;
                } catch {
                    filePath = null;
                }
            }
            if (filePath === null && node.filePath) filePath = node.filePath + ".snapshot";
            const update = snapshotUpdateMode();
            if (filePath !== null) {
                const store = loadSnapshotStore(filePath);
                if (update) {
                    mapSetBound(store, key, serialized);
                    saveSnapshotStore(filePath, store);
                    return;
                }
                if (!mapHasBound(store, key)) {
                    throw error(
                        "ERR_INVALID_STATE",
                        `Invalid state: Cannot read snapshot file '${filePath}'. Missing snapshots can be generated by rerunning the command with the --test-update-snapshots flag.`,
                    );
                }
                const expected = mapGetBound(store, key);
                if (expected !== serialized) {
                    throw snapshotAssertionError(`Snapshot mismatch for '${key}':\nexpected: ${expected}\nactual: ${serialized}`);
                }
                return;
            }
            // In-memory fallback when no file path can be resolved.
            if (update || !mapHasBound(snapshotState.memory, key)) {
                mapSetBound(snapshotState.memory, key, serialized);
                return;
            }
            const expected = mapGetBound(snapshotState.memory, key);
            if (expected !== serialized) {
                throw snapshotAssertionError(`Snapshot mismatch for '${key}':\nexpected: ${expected}\nactual: ${serialized}`);
            }
        }

        const snapshotApi = objectCreate(null);
        snapshotApi.setDefaultSnapshotSerializers = (serializers) => {
            if (!arrayIsArray(serializers)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "serializers must be an array of functions");
            }
            for (let i = 0; i < serializers.length; i++) {
                if (typeof serializers[i] !== "function") {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "serializers must be an array of functions");
                }
            }
            snapshotState.serializers = arrSlice(serializers);
        };
        snapshotApi.setResolveSnapshotPath = (fn) => {
            if (typeof fn !== "function") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "resolveSnapshotPath must be a function");
            }
            snapshotState.resolvePath = fn;
        };
        objectFreeze(snapshotApi);

        function failedResult(node, nesting, number, path, reason, filtered = false) {
            for (let i = 0; i < node.children.length; i++) settleSkipped(node.children[i]);
            if (!filtered) {
                pushEvent({
                    type: "test:fail",
                    data: { name: node.name, nesting, testNumber: number, skip: undefined, todo: undefined,
                        details: { error: reason } },
                });
            }
            return { failure: { path, reason }, status: "fail", context: undefined };
        }

        function isTimeoutFailure(reason) {
            if (!reason || typeof reason !== "object") return false;
            if (reason.code !== "ERR_TEST_FAILURE") return false;
            const message = reason.message !== undefined ? stringCoerce(reason.message) : "";
            return stringIndexOf(message, "timed out") !== -1;
        }

        function expectFailureMatches(expectation, reason) {
            if (expectation === true) return true;
            if (expectation === false || expectation === undefined) return false;
            const message = reason !== null && typeof reason === "object" && reason.message !== undefined
                ? stringCoerce(reason.message)
                : stringCoerce(reason);
            if (typeof expectation === "string") return stringIndexOf(message, expectation) !== -1;
            if (expectation instanceof RegExp) {
                try { return bootProtos.regExpTest(expectation, message) === true; } catch { return false; }
            }
            if (typeof expectation === "function") {
                try { return reflectApplyIntrinsic(expectation, undefined, [reason]) === true; } catch { return false; }
            }
            return false;
        }

        async function execute(node, parents, nesting, number, path, rootNode, filtered = false, parentSignal) {
            const prevSync = syncCurrentNode;
            syncCurrentNode = node;
            const invokeInner = () => executeInner(node, parents, nesting, number, path, rootNode, filtered, parentSignal);
            let pending;
            try {
                pending = testAls !== null ? testAls.run(node, invokeInner) : invokeInner();
            } catch (err) {
                syncCurrentNode = prevSync;
                throw err;
            }
            return bootPromiseThen(pending,
                (value) => { syncCurrentNode = prevSync; return value; },
                (err) => { syncCurrentNode = prevSync; throw err; });
        }

        async function executeInner(node, parents, nesting, number, path, rootNode, filtered, parentSignal) {
            const { name, options } = node;
            node.executing = true;
            node.nesting = nesting;
            node.pathStr = path;
            const started = dateNowBoot();
            const controller = nodeTestNewController();
            const isFiltered = filtered === true;
            let skip = isFiltered ? "only filter" : directiveValue(options.skip);
            const shouldRun = !isFiltered && skip === undefined;
            let todo = directiveValue(options.todo);
            let failure;
            let completed = false;
            let plan = options.plan;
            let planSet = options.plan !== undefined;
            let assertions = 0;
            let open = true;
            let active = 0;
            let cursor = 0;
            let childFailure;
            let childrenBefore;
            const results = [];
            let pumpScheduled = false;
            const tracker = new MockTracker();
            const timeout = options.timeout ?? activeRunTimeout;
            const reject = (reason) => { if (failure === undefined) failure = { path, reason }; };
            const onDuplicate = (reason) => {
                if (!completed) reject(reason);
                else if (skip === undefined && todo === undefined) {
                    if (managedEffective() && !rootNode.reported) rootNode.late ??= { path, reason };
                    else lateFailure(path, reason);
                }
            };

            function pump() {
                pumpScheduled = false;
                if (childrenBefore === undefined) {
                    childrenBefore = runHooks(
                        node.hooks.before,
                        node.isSuite ? (node.suiteContext ?? makeSuiteContext(node, controller)) : context,
                        controller, undefined, onDuplicate, node,
                    );
                }
                if (node.onlySnapshot === null) node.onlySnapshot = node.hasOnly === true;
                const limit = width(options.concurrency);
                while (active < limit && cursor < node.children.length) {
                    const index = cursor++;
                    const child = node.children[index];
                    active++;
                    const childPath = `${path} > ${child.name}`;
                    const childFiltered = node.onlySnapshot && !child.hasOnly;
                    const childParents = arrSlice(parents);
                    arrPush(childParents, node);
                    const task = bootPromiseThen(childrenBefore, () =>
                        execute(child, childParents, nesting + 1, index + 1,
                            childPath, rootNode, childFiltered, controller.signal),
                        (reason) => failedResult(child, nesting + 1, index + 1, childPath, reason, childFiltered));
                    arrPush(results, task);
                    bootPromiseThen(task, (result) => {
                        active--;
                        assertions++;
                        if (result.status === "fail") childFailure ??= result.failure;
                        child.resolve();
                        if (cursor < node.children.length) pump();
                    }, () => { active--; });
                }
            }

            function subtest(flag, nameArg, optionsArg, fnArg) {
                if (!open) throw error("ERR_TEST_FAILURE", "Cannot add a subtest after its parent finished");
                const child = newNode(nameArg, optionsArg, fnArg, flag);
                child.fullName = node === root ? child.name : `${node.fullName} > ${child.name}`;
                appendChild(node, child);
                if (active === 0 && !pumpScheduled) {
                    pumpScheduled = true;
                    scheduleMicrotask(pump);
                }
                return child.completion;
            }
            const testChild = (nameArg, opts, fnArg) => subtest(undefined, nameArg, opts, fnArg);
            const testFlags = ["skip", "only", "todo"];
            for (let fi = 0; fi < testFlags.length; fi++) {
                const flag = testFlags[fi];
                testChild[flag] = (nameArg, opts, fnArg) => subtest(flag, nameArg, opts, fnArg);
            }

            const assertWrapper = new NativeProxyCtor(assertTarget, {
                apply: (target, receiver, args) => { assertions++; return reflectApplyIntrinsic(target, receiver, args); },
                get: (target, key) => {
                    if (key === "snapshot") {
                        return (value) => { assertions++; snapshotAssertion(node, value, false); };
                    }
                    if (key === "fileSnapshot") {
                        return (value) => { assertions++; snapshotAssertion(node, value, true); };
                    }
                    const value = target[key];
                    if (typeof value !== "function" || key === "AssertionError") return value;
                    return (...args) => { assertions++; return reflectApplyIntrinsic(value, target, args); };
                },
            });

            const context = {
                get name() { return name; },
                get signal() { return controller.signal; },
                get filePath() { return node.filePath || ""; },
                get fullName() { return node.fullName || name; },
                get passed() { return completed && failure === undefined && skip === undefined; },
                get attempt() { return 0; },
                get tags() { return arrSlice(node.tags); },
                get workerId() { return undefined; },
                get error() { return failure !== undefined ? failure.reason : null; },
                mock: tracker,
                assert: assertWrapper,
                plan(expected) {
                    if (planSet) throw error("ERR_TEST_FAILURE", "cannot set plan more than once");
                    if (!bootNumberIsSafeInteger(expected) || expected < 0) throw new RangeError("Invalid assertion plan");
                    plan = expected;
                    planSet = true;
                },
                skip(reason = true) { skip = reason; },
                todo(reason = true) { todo = reason; },
                diagnostic(message) {
                    const text = stringCoerce(message);
                    pushDiagnosticTo(node, text);
                    if (!isFiltered && node.diagnostics.length < MAX_DIAGNOSTICS) {
                        pushEvent({ type: "test:diagnostic", data: { message: text, nesting } });
                    }
                },
                log(...args) {
                    const text = joinCallArgs(args);
                    if (!isFiltered) {
                        pushEvent({ type: "test:log", data: { message: text, nesting } });
                    }
                },
                runOnly(only = true) {
                    node.options.only = only === true;
                    node.hasOnly = only === true;
                },
                async waitFor(promise) {
                    await bootPromiseResolve(promise);
                },
                before: (fn, opts) => addHook(node, "before", fn, opts),
                after: (fn, opts) => addHook(node, "after", fn, opts),
                beforeEach: (fn, opts) => addHook(node, "beforeEach", fn, opts),
                afterEach: (fn, opts) => addHook(node, "afterEach", fn, opts),
                test: testChild,
            };
            node.contextObj = context;

            const listeners = [];
            const signalList = [parentSignal, options.signal];
            for (let si = 0; si < signalList.length; si++) {
                const signal = signalList[si];
                if (signal === undefined) continue;
                const abort = () => { try { controller.abort(signal.reason); } catch { /* best-effort */ } };
                if (signal.aborted) abort();
                else {
                    try {
                        signal.addEventListener("abort", abort, { once: true });
                        arrPush(listeners, [signal, abort]);
                    } catch {
                        // Branded signals accept listeners; ignore exotic failures.
                    }
                }
            }

            if (!isFiltered) {
                pushEvent({ type: "test:start", data: { name, nesting, hasChildren: false } });
            }

            const suiteContext = node.isSuite
                ? (node.suiteContext ?? makeSuiteContext(node, controller))
                : null;
            if (node.isSuite && node.suiteContext === undefined) node.suiteContext = suiteContext;
            const hookContext = node.isSuite ? suiteContext : context;

            if (shouldRun) {
                try {
                    if (node.isSuite && node.buildPromise !== undefined) {
                        await node.buildPromise;
                    }
                    if (node.setupFailed) {
                        reject(node.setupError);
                    } else {
                        await ensureRootBefore();
                        if (!node.isSuite) {
                            // Ancestor `beforeEach` hooks (root first), exactly
                            // once per hook for this test (NTEST-10).
                            for (let pi = 0; pi < parents.length; pi++) {
                                await runHooks(parents[pi].hooks.beforeEach, context, controller, undefined, onDuplicate, node);
                            }
                        }
                        if (!node.isSuite && node.fn) {
                            await deadline(node.fn, context, timeout, controller, onDuplicate, true, node);
                        }
                        childrenBefore ??= runHooks(node.hooks.before, hookContext, controller, undefined, onDuplicate, node);
                        await childrenBefore;
                    }
                } catch (reason) {
                    reject(reason);
                }
            }
            open = false;
            if (skip !== undefined || failure !== undefined) {
                for (; cursor < node.children.length; cursor++) settleSkipped(node.children[cursor]);
            } else {
                pump();
            }
            let reportedCount = 0;
            for (let i = 0; i < results.length; i++) {
                const r = await results[i];
                if (r.status !== "filtered") reportedCount++;
            }
            if (shouldRun) {
                try {
                    await runHooks(node.hooks.after, hookContext, controller, undefined, onDuplicate, node);
                } catch (reason) {
                    reject(reason);
                }
                if (!node.isSuite) {
                    for (let pi = parents.length - 1; pi >= 0; pi--) {
                        try {
                            await runHooks(parents[pi].hooks.afterEach, context, controller, undefined, onDuplicate, node);
                        } catch (reason) {
                            reject(reason);
                        }
                    }
                }
                failure ??= childFailure;
                // Mock cleanup always runs (and controller abort in finally
                // semantics) even when a restore fails (NTEST-04).
                try {
                    tracker.reset();
                } catch (restoreErr) {
                    reject(restoreErr);
                }
                if (plan !== undefined && plan !== assertions) {
                    reject(error("ERR_TEST_FAILURE", `plan expected ${plan} assertions but received ${assertions}`));
                }
                if (node.expectFailure !== undefined) {
                    const expected = node.expectFailure;
                    if (failure !== undefined) {
                        if (expectFailureMatches(expected, failure.reason)) {
                            failure = undefined;
                        }
                    } else if (expected !== false) {
                        reject(error("ERR_TEST_FAILURE", "Test expected to fail but passed"));
                    }
                }
            }
            for (let li = 0; li < listeners.length; li++) {
                const signalAbort = listeners[li];
                try { signalAbort[0].removeEventListener("abort", signalAbort[1]); } catch { /* best-effort */ }
            }
            try { controller.abort(); } catch { /* best-effort */ }
            if (node.suiteController) {
                try { node.suiteController.abort(); } catch { /* best-effort */ }
            }

            completed = true;
            const status = isFiltered ? "filtered"
                : skip !== undefined ? "skip"
                : todo !== undefined ? "todo"
                : failure ? "fail" : "pass";
            node.passedFlag = status === "pass" || status === "todo";

            if (!isFiltered) {
                if (node.isSuite) {
                    suitesCount++;
                } else {
                    testsCount++;
                    if (status === "pass") passCount++;
                    else if (status === "fail") {
                        if (failure !== undefined && isTimeoutFailure(failure.reason)) cancelledCount++;
                        else failCount++;
                    }
                    else if (status === "skip") skippedCount++;
                    else if (status === "todo") todoCount++;
                }
                if (reportedCount > 0) {
                    pushEvent({ type: "test:plan", data: { count: reportedCount, nesting: nesting + 1 } });
                }
                const isFailureEvent = failure !== undefined && todo === undefined && skip === undefined;
                pushEvent({
                    type: isFailureEvent ? "test:fail" : "test:pass",
                    data: {
                        name, nesting, testNumber: number, skip, todo,
                        details: {
                            error: failure?.reason,
                            duration_ms: dateNowBoot() - started,
                            failureType: failure?.reason?.failureType,
                        },
                    },
                });
            }
            node.executing = false;
            return { status, failure, context };
        }

        const lateFailures = [];

        function recordRoot(result) {
            if (result.status !== "filtered") reportedRootCount++;
            if (result.status === "fail" && !managedEffective()) {
                try { processMod.exitCode = 1; } catch { /* best-effort */ }
            }
        }

        function lateFailure(path, reason) {
            if (managedEffective()) {
                const result = { status: "fail", failure: { path, reason } };
                try {
                    host.nodeTestRegister(path, () => result);
                } catch {
                    const late = error("ERR_TEST_FAILURE", `${path}: ${reason}`);
                    defineDataProp(late, "cause", reason);
                    bootPromiseReject(late);
                }
            } else if (!drained) {
                if (lateFailures.length < MAX_LATE_FAILURES) arrPush(lateFailures, { path, reason });
            } else {
                runnerFailure(`${path}: ${reason}`);
            }
        }

        function scheduleFinish() {
            if (finishScheduled || drained || finishingRoot) return;
            if (managedEffective()) {
                if (entryPending || scheduled || rootStarted || root.children.length) return;
                finishScheduled = true;
                queueTurn(() => {
                    finishScheduled = false;
                    if (scheduled || rootStarted || root.children.length || drained) return;
                    bootPromiseThen(finishRoot(), undefined, runnerFailure);
                });
                return;
            }
            // Standalone: keep the root open across a short idle grace so a
            // late registration (e.g. from `setTimeout`) joins the same TAP
            // document with continuing counters instead of starting a
            // second one (NTEST-11). The grace timer is ref'd, so the loop
            // stays alive until the runner actually finishes.
            if (finishTimer !== null) return;
            if (!startTimer) {
                bootPromiseThen(finishRoot(), undefined, runnerFailure);
                return;
            }
            finishIdleSince = dateNowBoot();
            const tick = () => {
                if (scheduled || rootStarted || root.children.length || entryPending) {
                    finishIdleSince = dateNowBoot();
                    finishTimer = startTimer(tick, 5);
                    return;
                }
                if (dateNowBoot() - finishIdleSince >= 100) {
                    finishTimer = null;
                    bootPromiseThen(finishRoot(), undefined, runnerFailure);
                    return;
                }
                finishTimer = startTimer(tick, 5);
            };
            finishTimer = startTimer(tick, 5);
        }
        let finishScheduled = false;

        async function finishRoot() {
            if (finishingRoot) return;
            finishingRoot = true;
            try {
                // Root hooks run even when every test was skipped or none ran
                // (NTEST-19), with the root context (NTEST-18).
                try {
                    await ensureRootBefore();
                } catch (reason) {
                    lateFailure("root before hook", reason);
                }
                const afterHooks = arrSplice(root.hooks.after, 0);
                if (afterHooks.length) {
                    let hookFailure;
                    let completedHooks = false;
                    try {
                        await runHooks(afterHooks, rootContext, rootController, undefined, (reason) => {
                            if (completedHooks) lateFailure("root after hook", reason);
                            else hookFailure ??= { reason };
                        }, root);
                    } catch (reason) {
                        hookFailure ??= { reason };
                    } finally {
                        completedHooks = true;
                    }
                    if (hookFailure) lateFailure("root after hook", hookFailure.reason);
                }
                root.passedFlag = failCount === 0;
                const lateList = arrSplice(lateFailures, 0);
                for (let li = 0; li < lateList.length; li++) {
                    const lateEntry = lateList[li];
                    testsCount++;
                    failCount++;
                    recordRoot(failedResult({ name: lateEntry.path, children: [] }, 0, ++rootNumber, lateEntry.path, lateEntry.reason));
                }
                drained = true;
                if (!managedEffective()) {
                    if (failCount > 0) {
                        try { processMod.exitCode = 1; } catch { /* best-effort */ }
                    }
                    const duration = dateNowBoot() - runStartTime;
                    const events = [];
                    const diagMessages = arrSplice(rootDiagnostics, 0);
                    for (let di = 0; di < diagMessages.length; di++) {
                        arrPush(events, { type: "test:diagnostic", data: { message: diagMessages[di], nesting: 0 } });
                    }
                    arrPush(events, { type: "test:plan", data: { count: reportedRootCount, nesting: 0 } });
                    const lines = [
                        `tests ${testsCount}`,
                        `suites ${suitesCount}`,
                        `pass ${passCount}`,
                        `fail ${failCount}`,
                        `cancelled ${cancelledCount}`,
                        `skipped ${skippedCount}`,
                        `todo ${todoCount}`,
                        `duration_ms ${duration}`,
                    ];
                    for (let li = 0; li < lines.length; li++) {
                        arrPush(events, { type: "test:diagnostic", data: { message: lines[li], nesting: 0 } });
                    }
                    await emitFinal(events);
                }
            } finally {
                finishingRoot = false;
                if (!managedEffective()) restoreStdoutWrappers();
                if (root.children.length) {
                    drained = false;
                    scheduleRoot();
                }
            }
        }

        async function runRoot() {
            scheduled = false;
            rootStarted = true;
            maybeWrapStdout();
            const batch = arrSplice(root.children, 0);
            const hasOnly = root.hasOnly === true;
            if (drained) {
                // Late batch after finalisation: merge into the existing
                // report — never reset counters or emit a second TAP header
                // (NTEST-11). If the reporter stream already ended, revive
                // it with the duplicate header suppressed.
                drained = false;
                if (finished) {
                    finished = false;
                    reporterStarted = false;
                    reviveSkipHeader = true;
                }
            }
            for (let bi = 0; bi < batch.length; bi++) {
                const node = batch[bi];
                const number = ++rootNumber;
                const result = await bootPromiseThen(
                    execute(node, [root], 0, number, node.name, node, hasOnly && !node.hasOnly),
                    undefined,
                    (reason) => failedResult(node, 0, number, node.name, reason, hasOnly && !node.hasOnly));
                node.result = { status: result.status, failure: result.failure };
                node.resolve();
                recordRoot(result);
            }
            rootStarted = false;
            if (root.children.length) scheduleRoot();
            else scheduleFinish();
        }

        function scheduleRoot() {
            if (scheduled || rootStarted) return;
            scheduled = true;
            queueTurn(() => {
                bootPromiseThen(runRoot(), undefined, (reason) => {
                    const drainedChildren = arrSplice(root.children, 0);
                    for (let ci = 0; ci < drainedChildren.length; ci++) {
                        const childNode = drainedChildren[ci];
                        childNode.result = { status: "fail", failure: { path: childNode.name, reason } };
                        childNode.resolve();
                    }
                    runnerFailure(reason);
                });
            });
        }

        function buildSuite(node, parent) {
            node.suiteController = nodeTestNewController();
            node.suiteContext = makeSuiteContext(node, node.suiteController);
            const prevSuite = currentSuiteNode;
            currentSuiteNode = node;
            let result;
            const invokeBuild = () => node.fn(node.suiteContext);
            try {
                result = testAls !== null ? testAls.run(node, invokeBuild) : invokeBuild();
            } catch (reason) {
                node.setupFailed = true;
                node.setupError = reason;
            } finally {
                currentSuiteNode = prevSuite;
            }
            if (!node.setupFailed && result && typeof result.then === "function") {
                node.buildPromise = bootPromiseThen(bootPromiseResolve(result), () => {}, (reason) => {
                    node.setupFailed = true;
                    node.setupError = reason;
                });
            }
            node.fn = undefined;
        }

        function register(suite, flag, name, options, fn, extraOptions) {
            const parent = registrationParent();
            let effectiveOptions = options;
            if (extraOptions !== undefined) {
                const merged = objectCreate(null);
                if (options !== null && typeof options === "object") {
                    const optionKeys = objectKeys(options);
                    for (let ki = 0; ki < optionKeys.length; ki++) merged[optionKeys[ki]] = options[optionKeys[ki]];
                }
                const extraKeys = objectKeys(extraOptions);
                for (let ki = 0; ki < extraKeys.length; ki++) merged[extraKeys[ki]] = extraOptions[extraKeys[ki]];
                effectiveOptions = merged;
            }
            const node = newNode(name, effectiveOptions, fn, flag);
            node.isSuite = suite;
            node.fullName = parent === root ? node.name : `${parent.fullName} > ${node.name}`;
            if (parent === root) node.fullName = node.name;
            appendChild(parent, node);
            if (suite && node.fn && directiveValue(node.options.skip) === undefined) {
                buildSuite(node, parent);
            } else if (suite) {
                node.fn = undefined;
            }
            if (parent === root) {
                if (managedEffective()) {
                    try {
                        host.nodeTestRegister(node.name, async () => {
                            await node.completion;
                            node.reported = true;
                            if (node.late && node.result.status === "pass") {
                                return { status: "fail", failure: node.late };
                            }
                            return node.result;
                        });
                    } catch {
                        // `vael:test` unavailable (blocked/disabled): fall
                        // back to standalone TAP instead of crashing (NTEST-03).
                        managedOverride = false;
                    }
                }
                scheduleRoot();
            }
            return node.completion;
        }

        function entry(suite) {
            const call = (name, options, fn) => register(suite, undefined, name, options, fn);
            const entryFlags = ["skip", "only", "todo"];
            for (let fi = 0; fi < entryFlags.length; fi++) {
                const flag = entryFlags[fi];
                call[flag] = (name, options, fn) => register(suite, flag, name, options, fn);
            }
            return call;
        }
        const test = entry(false);
        const suite = entry(true);
        test.test = test.it = test;
        test.suite = test.describe = suite;
        test.before = before;
        test.after = after;
        test.beforeEach = beforeEach;
        test.afterEach = afterEach;
        test.mock = mock;
        test.assert = assertTarget;
        test.snapshot = snapshotApi;
        test.getTestContext = () => {
            const node = currentAsyncNode() ?? (syncCurrentNode !== null && syncCurrentNode !== root ? syncCurrentNode : null);
            if (node === null || node === undefined || node === root) return undefined;
            if (node.isSuite) return node.suiteContext ?? undefined;
            return node.contextObj ?? undefined;
        };
        test.expectFailure = (name, options, fn) => register(false, undefined, name, options, fn, { expectFailure: true });

        function snapshotCounters() {
            return {
                tests: testsCount, suites: suitesCount, pass: passCount, fail: failCount,
                cancelled: cancelledCount, skipped: skippedCount, todo: todoCount,
                rootReported: reportedRootCount,
            };
        }

        // Serialized run() executions (REV-2): concurrent `run()` calls
        // chain instead of clobbering shared capture/timeout state.
        let runChain = bootPromiseResolve(undefined);
        function enqueueRunTask(task) {
            const result = bootPromiseThen(runChain, task, task);
            runChain = bootPromiseThen(result, () => {}, () => {});
            return result;
        }

        function run(options) {
            const opts = options ?? {};
            if (typeof opts !== "object") {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "run options must be an object");
            }
            if (opts.files !== undefined && !arrayIsArray(opts.files)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "files must be an array of strings");
            }
            // Copy synchronously during validation, before any async start:
            // guest mutation of the caller's array after `run()` returns
            // must not change which files execute.
            const files = opts.files === undefined ? undefined : arrSlice(opts.files);
            if (files !== undefined) {
                for (let i = 0; i < files.length; i++) {
                    if (typeof files[i] !== "string") {
                        throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "files must be an array of strings");
                    }
                }
            }
            const reporterOpt = opts.reporter;
            let reporterFn = null;
            if (reporterOpt !== undefined) {
                if (typeof reporterOpt === "function") reporterFn = reporterOpt;
                else if (typeof reporterOpt === "string") {
                    if (reporterOpt !== "tap" && reporterOpt !== "spec" && reporterOpt !== "dot"
                        && reporterOpt !== "junit" && reporterOpt !== "lcov") {
                        throw makeNodeError(makeRangeError, "ERR_OUT_OF_RANGE", `Unknown reporter: ${reporterOpt}`);
                    }
                    reporterFn = resolveReporterFn(reporterOpt);
                } else {
                    throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "reporter must be a string or function");
                }
            }
            const runSignal = opts.signal;
            if (runSignal !== undefined && !isRealSignal(runSignal)) {
                throw makeNodeError(makeTypeError, "ERR_INVALID_ARG_TYPE", "signal is not of type AbortSignal.");
            }
            const runTimeout = normalizeTimeout(opts.timeout);

            let executionPromise = null;

            // TestsStream internals live ONLY in this WeakMap (closure
            // state per stream): the stream instance exposes zero
            // `_`-prefixed properties for guest code to tamper with.
            const streamInternals = new WeakMap();

            function makeStream(startHook, onIteratorReturn) {
                let namedListeners = objectCreate(null);
                let dataListeners = [];
                let forwarders = [];
                let finishCallbacks = [];
                let buffered = [];
                let waiters = [];
                let done = false;
                let streamError = null;
                let iteratorActive = false;
                let started = false;

                function kick() {
                    if (started) return;
                    started = true;
                    if (typeof startHook === "function") startHook();
                }
                function notifyWaiters() {
                    const pending = waiters;
                    waiters = [];
                    for (let i = 0; i < pending.length; i++) {
                        try { pending[i](); } catch { /* waiter resolve */ }
                    }
                }
                function deliverItem(item) {
                    // Bounded buffering: retain history only when no live
                    // flowing `data` consumer would be starved by it (or
                    // an async iterator is actively draining), and never
                    // past MAX_CAPTURE_EVENTS. Flowing delivery is direct.
                    if (dataListeners.length === 0 || iteratorActive) {
                        if (buffered.length < MAX_CAPTURE_EVENTS) arrPush(buffered, item);
                    }
                    const listenersCopy = arrSlice(dataListeners);
                    for (let i = 0; i < listenersCopy.length; i++) {
                        try { listenersCopy[i](item); } catch { /* listener errors never break the runner */ }
                    }
                    const forwardersCopy = arrSlice(forwarders);
                    for (let i = 0; i < forwardersCopy.length; i++) {
                        try { forwardersCopy[i](item); } catch { /* forwarder errors never break the runner */ }
                    }
                    notifyWaiters();
                }
                function emitNamed(type, data) {
                    const listeners = namedListeners[type];
                    if (listeners === undefined) return;
                    const copy = arrSlice(listeners);
                    for (let i = 0; i < copy.length; i++) {
                        try { copy[i](data); } catch { /* listener errors never break the runner */ }
                    }
                }
                function finish(err) {
                    if (done) return;
                    done = true;
                    streamError = err ?? null;
                    if (err) emitNamed("error", err);
                    emitNamed("end", undefined);
                    const callbacks = arrSlice(finishCallbacks);
                    for (let i = 0; i < callbacks.length; i++) {
                        try { callbacks[i](); } catch { /* finish callbacks are best-effort */ }
                    }
                    notifyWaiters();
                }

                const stream = {
                    on(eventName, cb) {
                        if (typeof cb !== "function") return stream;
                        if (eventName === "data") {
                            arrPush(dataListeners, cb);
                        } else {
                            let list = namedListeners[eventName];
                            if (list === undefined) {
                                list = [];
                                namedListeners[eventName] = list;
                            }
                            arrPush(list, cb);
                        }
                        kick();
                        return stream;
                    },
                    addListener(eventName, cb) {
                        return stream.on(eventName, cb);
                    },
                    once(eventName, cb) {
                        if (typeof cb !== "function") return stream;
                        const wrapper = (arg) => {
                            stream.removeListener(eventName, wrapper);
                            cb(arg);
                        };
                        return stream.on(eventName, wrapper);
                    },
                    removeListener(eventName, cb) {
                        if (eventName === "data") {
                            const idx = bootProtos.arrayIndexOfIntrinsic(dataListeners, cb);
                            if (idx !== -1) arrSplice(dataListeners, idx, 1);
                        } else {
                            const list = namedListeners[eventName];
                            if (list !== undefined) {
                                const idx = bootProtos.arrayIndexOfIntrinsic(list, cb);
                                if (idx !== -1) arrSplice(list, idx, 1);
                            }
                        }
                        return stream;
                    },
                    off(eventName, cb) {
                        return stream.removeListener(eventName, cb);
                    },
                    resume() {
                        kick();
                        return stream;
                    },
                    pause() {
                        return stream;
                    },
                    pipe(dest) {
                        if (dest && typeof dest.write === "function") {
                            arrPush(forwarders, (item) => { dest.write(item); });
                        }
                        arrPush(finishCallbacks, () => {
                            try { if (dest && typeof dest.end === "function") dest.end(); } catch { /* best-effort */ }
                        });
                        kick();
                        return dest;
                    },
                    compose(...transforms) {
                        if (transforms.length === 0) return stream;
                        for (let ti = 0; ti < transforms.length; ti++) {
                            const transform = transforms[ti];
                            const isDuplex = transform !== null
                                && (typeof transform === "object" || typeof transform === "function")
                                && typeof transform.write === "function"
                                && typeof transform.end === "function"
                                && (typeof transform[Symbol.asyncIterator] === "function"
                                    || typeof transform.on === "function");
                            if (typeof transform !== "function" && !isDuplex) {
                                throw makeNodeError(
                                    makeTypeError,
                                    "ERR_INVALID_ARG_TYPE",
                                    "transform must be a function or a Duplex/Transform stream",
                                );
                            }
                        }
                        // Pump cancellation (R4): breaking out of the
                        // composed stream signals every active duplex
                        // adapter and wakes pumpComposed's pending read.
                        const pumpCancelDone = { value: undefined, done: true };
                        let pumpCancelled = false;
                        let pumpCancelResolveFn = null;
                        const pumpCancelPromise = new bootProtos.NativePromise((resolve) => {
                            pumpCancelResolveFn = resolve;
                        });
                        const duplexCancelSignals = [];
                        function signalPumpCancel() {
                            if (pumpCancelled) return;
                            pumpCancelled = true;
                            if (pumpCancelResolveFn !== null) {
                                const resolve = pumpCancelResolveFn;
                                pumpCancelResolveFn = null;
                                resolve(pumpCancelDone);
                            }
                            for (let si = 0; si < duplexCancelSignals.length; si++) {
                                duplexCancelSignals[si]();
                            }
                        }
                        // Adapt a Duplex/Transform into an async iterable
                        // INCREMENTALLY (REV R3): a writer pump runs
                        // concurrently with the reader below, piping every
                        // source item into `write` (honouring `false`
                        // backpressure via `drain`), calling `end` on
                        // normal source completion or `destroy(err)` when
                        // either side fails. Output chunks are yielded as
                        // they arrive — never buffered until both sides
                        // finish. The on-only readable side feeds a
                        // closure-private linked queue (head/tail, bounded
                        // by MAX_CAPTURE_EVENTS) using only captured
                        // intrinsics — no pollutable `.push()`/`for...of`.
                        async function* duplexIterable(source, transform) {
                            let qHead = null;
                            let qTail = null;
                            let qLen = 0;
                            let readableEnded = false;
                            let terminalError = null;
                            let aborted = false;
                            let writerDone = false;
                            let readerDone = false;
                            let queueWaitResolve = null;
                            let abortResolveFn = null;
                            const abortPromise = new bootProtos.NativePromise((resolve) => {
                                abortResolveFn = resolve;
                            });
                            // Termination race for a pending reader
                            // `next()`: `error` rejects, `close`/abort
                            // resolves with the `terminationDone` sentinel.
                            const terminationDone = { value: undefined, done: true };
                            let terminationResolveFn = null;
                            let terminationRejectFn = null;
                            const terminationPromise = new bootProtos.NativePromise((resolve, reject) => {
                                terminationResolveFn = resolve;
                                terminationRejectFn = reject;
                            });
                            bootPromiseThen(terminationPromise, () => {}, () => {});
                            function signalTerminationClose() {
                                if (terminationResolveFn !== null) {
                                    const resolve = terminationResolveFn;
                                    terminationResolveFn = null;
                                    terminationRejectFn = null;
                                    resolve(terminationDone);
                                }
                            }
                            function signalTerminationError(err) {
                                if (terminationRejectFn !== null) {
                                    const reject = terminationRejectFn;
                                    terminationResolveFn = null;
                                    terminationRejectFn = null;
                                    reject(err);
                                }
                            }
                            // Consumer cancellation from pumpComposed:
                            // registered in the compose-scope registry so
                            // a pending reader/queue wait wakes at once.
                            const externalCancelPromise = new bootProtos.NativePromise((resolve) => {
                                arrPush(duplexCancelSignals, () => resolve(terminationDone));
                            });
                            bootPromiseThen(externalCancelPromise, () => {
                                aborted = true;
                                signalAbort();
                            }, () => {});
                            function signalQueue() {
                                if (queueWaitResolve !== null) {
                                    const resolve = queueWaitResolve;
                                    queueWaitResolve = null;
                                    resolve();
                                }
                            }
                            function signalAbort() {
                                if (abortResolveFn !== null) {
                                    const resolve = abortResolveFn;
                                    abortResolveFn = null;
                                    resolve();
                                }
                                signalTerminationClose();
                                signalQueue();
                            }
                            let readablePaused = false;
                            let overflowError = null;
                            function maybePauseTransform() {
                                if (readablePaused) return;
                                if (typeof transform.pause !== "function") return;
                                readablePaused = true;
                                try { transform.pause(); } catch { /* best-effort backpressure */ }
                            }
                            function maybeResumeTransform() {
                                if (!readablePaused || qLen >= 64) return;
                                readablePaused = false;
                                if (typeof transform.resume !== "function") return;
                                try { transform.resume(); } catch { /* best-effort backpressure */ }
                            }
                            function transformAlreadyEnded() {
                                try {
                                    return transform.readableEnded === true
                                        || transform.destroyed === true
                                        || transform.closed === true;
                                } catch { return false; }
                            }
                            function enqueueChunk(chunk) {
                                if (terminalError !== null) return;
                                if (qLen >= MAX_CAPTURE_EVENTS) {
                                    // Never silently discard: fail the
                                    // composed stream explicitly, wake any
                                    // pending reader, and destroy the duplex.
                                    overflowError = new RangeError("Composed stream buffer limit exceeded");
                                    terminalError = overflowError;
                                    readableEnded = true;
                                    qHead = null;
                                    qTail = null;
                                    qLen = 0;
                                    signalTerminationError(terminalError);
                                    try {
                                        if (typeof transform.destroy === "function") transform.destroy(terminalError);
                                    } catch { /* terminal error already recorded */ }
                                    signalAbort();
                                    return;
                                }
                                const node = { value: chunk, next: null };
                                if (qTail !== null) qTail.next = node;
                                else qHead = node;
                                qTail = node;
                                qLen++;
                                if (qLen >= 256) maybePauseTransform();
                                signalQueue();
                            }
                            function removeTransformListener(eventName, cb) {
                                try {
                                    if (typeof transform.removeListener === "function") {
                                        transform.removeListener(eventName, cb);
                                    } else if (typeof transform.off === "function") {
                                        transform.off(eventName, cb);
                                    }
                                } catch { /* best-effort listener cleanup */ }
                            }
                            function addTransformListener(eventName, cb) {
                                try {
                                    if (typeof transform.on === "function") transform.on(eventName, cb);
                                } catch { /* best-effort stream hookup */ }
                            }
                            const onTransformData = (chunk) => { enqueueChunk(chunk); };
                            const onTransformEnd = () => {
                                readableEnded = true;
                                signalQueue();
                            };
                            const onTransformError = (err) => {
                                if (terminalError === null) terminalError = err;
                                readableEnded = true;
                                signalTerminationError(terminalError);
                                signalAbort();
                            };
                            const onTransformClose = () => {
                                readableEnded = true;
                                signalAbort();
                            };
                            function waitForDrain() {
                                return new bootProtos.NativePromise((resolve) => {
                                    let settled = false;
                                    const onDrain = () => finishWait();
                                    const onErr = (err) => {
                                        if (terminalError === null) terminalError = err;
                                        finishWait();
                                    };
                                    const onClose = () => finishWait();
                                    function cleanupDrain() {
                                        removeTransformListener("drain", onDrain);
                                        removeTransformListener("error", onErr);
                                        removeTransformListener("close", onClose);
                                    }
                                    function finishWait() {
                                        if (settled) return;
                                        settled = true;
                                        cleanupDrain();
                                        resolve();
                                    }
                                    let registered = false;
                                    try {
                                        if (typeof transform.once === "function") {
                                            transform.once("drain", onDrain);
                                            transform.once("error", onErr);
                                            transform.once("close", onClose);
                                            registered = true;
                                        } else if (typeof transform.on === "function") {
                                            transform.on("drain", onDrain);
                                            transform.on("error", onErr);
                                            transform.on("close", onClose);
                                            registered = true;
                                        }
                                    } catch { /* fall through to abort race */ }
                                    bootPromiseThen(abortPromise, finishWait, finishWait);
                                    if (!registered) scheduleMicrotask(finishWait);
                                });
                            }
                            // Source iterator (manual, so an early consumer
                            // break can `return()` it from the finally).
                            let sourceIter = null;
                            let sourceDone = false;
                            try {
                                if (source !== null && source !== undefined
                                    && typeof source[Symbol.asyncIterator] === "function") {
                                    sourceIter = source[Symbol.asyncIterator]();
                                } else if (source !== null && source !== undefined
                                    && typeof source[Symbol.iterator] === "function") {
                                    sourceIter = source[Symbol.iterator]();
                                } else {
                                    terminalError = makeTypeError("source is not iterable");
                                }
                            } catch (err) {
                                if (terminalError === null) terminalError = err;
                            }
                            // Writer pump: runs concurrently with the
                            // reader loop below. Never rejects — every
                            // failure lands in `terminalError`.
                            async function writerPump() {
                                try {
                                    if (sourceIter === null) {
                                        if (terminalError === null) {
                                            terminalError = makeTypeError("source is not iterable");
                                        }
                                    } else {
                                        while (true) {
                                            if (aborted || terminalError !== null) break;
                                            let sourceNext;
                                            try {
                                                sourceNext = sourceIter.next();
                                            } catch (err) {
                                                if (terminalError === null) terminalError = err;
                                                break;
                                            }
                                            let step;
                                            try {
                                                // Race the pending source
                                                // read against abort/cancel
                                                // (termination/external
                                                // cancel, both resolved by
                                                // `signalAbort`) so a source
                                                // whose `next()` never
                                                // settles cannot hang the
                                                // writer pump — and with it
                                                // the `finally` awaiting
                                                // `writerTask` below (R5).
                                                step = await bootRace([
                                                    bootPromiseResolve(sourceNext),
                                                    terminationPromise,
                                                    externalCancelPromise,
                                                ]);
                                            } catch (err) {
                                                // Swallow any late rejection
                                                // of the dangling source read.
                                                try {
                                                    if (sourceNext !== null && sourceNext !== undefined
                                                        && typeof sourceNext.then === "function") {
                                                        bootPromiseThen(bootPromiseResolve(sourceNext), () => {}, () => {});
                                                    }
                                                } catch { /* dangling read already abandoned */ }
                                                if (terminalError === null) terminalError = err;
                                                break;
                                            }
                                            if (step === terminationDone) {
                                                try {
                                                    if (sourceNext !== null && sourceNext !== undefined
                                                        && typeof sourceNext.then === "function") {
                                                        bootPromiseThen(bootPromiseResolve(sourceNext), () => {}, () => {});
                                                    }
                                                } catch { /* dangling read already abandoned */ }
                                                break;
                                            }
                                            if (step === null || typeof step !== "object") {
                                                throw makeTypeError("source iterator returned a non-object result");
                                            }
                                            if (step.done) {
                                                sourceDone = true;
                                                break;
                                            }
                                            if (aborted || terminalError !== null) break;
                                            let ok;
                                            try {
                                                ok = transform.write(step.value);
                                            } catch (err) {
                                                if (terminalError === null) terminalError = err;
                                                break;
                                            }
                                            if (ok === false) {
                                                await waitForDrain();
                                                if (aborted || terminalError !== null) break;
                                            }
                                        }
                                    }
                                    if (!aborted && terminalError === null) {
                                        try { transform.end(); } catch (err) {
                                            if (terminalError === null) terminalError = err;
                                        }
                                    }
                                } catch (err) {
                                    if (terminalError === null) terminalError = err;
                                } finally {
                                    writerDone = true;
                                    signalQueue();
                                    if (terminalError !== null && !aborted) {
                                        try {
                                            if (typeof transform.destroy === "function") {
                                                transform.destroy(terminalError);
                                            }
                                        } catch { /* terminal error already recorded */ }
                                        signalAbort();
                                    }
                                }
                            }
                            // Reader side: async iterator if available
                            // (pulled on demand — natural backpressure),
                            // else `on("data"/"end"/"error"/"close")`
                            // feeding the linked queue.
                            const hasAsyncIter = typeof transform[Symbol.asyncIterator] === "function";
                            let readerIter = null;
                            if (hasAsyncIter) {
                                try {
                                    readerIter = transform[Symbol.asyncIterator]();
                                } catch (err) {
                                    if (terminalError === null) terminalError = err;
                                }
                                addTransformListener("error", onTransformError);
                                addTransformListener("close", onTransformClose);
                            } else if (typeof transform.on === "function") {
                                addTransformListener("data", onTransformData);
                                addTransformListener("end", onTransformEnd);
                                addTransformListener("error", onTransformError);
                                addTransformListener("close", onTransformClose);
                            }
                            const writerTask = writerPump();
                            bootPromiseThen(writerTask, () => {}, () => {});
                            try {
                                if (hasAsyncIter) {
                                    if (readerIter !== null) {
                                        while (true) {
                                            if (aborted || terminalError !== null) break;
                                            let nextPromise;
                                            try {
                                                nextPromise = readerIter.next();
                                            } catch (err) {
                                                if (terminalError === null) terminalError = err;
                                                break;
                                            }
                                            let step;
                                            try {
                                                // Race the pending read
                                                // against error/close/abort
                                                // so a duplex that never
                                                // settles `next()` cannot
                                                // hang the composed stream.
                                                step = await bootRace([
                                                    nextPromise,
                                                    terminationPromise,
                                                    externalCancelPromise,
                                                ]);
                                            } catch (err) {
                                                // Swallow any late rejection
                                                // of the dangling read.
                                                bootPromiseThen(nextPromise, () => {}, () => {});
                                                if (terminalError === null) terminalError = err;
                                                break;
                                            }
                                            if (step === terminationDone) {
                                                bootPromiseThen(nextPromise, () => {}, () => {});
                                                break;
                                            }
                                            if (step === null || typeof step !== "object" || step.done) {
                                                readerDone = true;
                                                break;
                                            }
                                            yield step.value;
                                        }
                                    }
                                } else if (typeof transform.on === "function") {
                                    while (true) {
                                        if (overflowError !== null) break;
                                        if (qHead !== null) {
                                            const node = qHead;
                                            qHead = node.next;
                                            if (qHead === null) qTail = null;
                                            qLen--;
                                            maybeResumeTransform();
                                            yield node.value;
                                            continue;
                                        }
                                        if (aborted || terminalError !== null) break;
                                        if (readableEnded) {
                                            readerDone = true;
                                            break;
                                        }
                                        if (transformAlreadyEnded()) {
                                            readableEnded = true;
                                            readerDone = true;
                                            break;
                                        }
                                        // Wait for the real terminal event
                                        // (`end`/`close`/`error`): output
                                        // delayed past the writer's `end()`
                                        // must be delivered in full. There
                                        // is deliberately no timed grace.
                                        await new bootProtos.NativePromise((resolve) => {
                                            queueWaitResolve = resolve;
                                        });
                                    }
                                } else {
                                    await writerTask;
                                }
                            } finally {
                                // Capture cancellation/incomplete-read
                                // state before `aborted` is forced below:
                                // a finished writer (`writerDone`) must
                                // not keep the duplex alive when the
                                // consumer breaks while readable output
                                // is still unread/delayed (R5).
                                const cancelledExit = aborted;
                                const incompleteRead = !readerDone;
                                aborted = true;
                                signalAbort();
                                try {
                                    if ((!writerDone || incompleteRead || cancelledExit)
                                        && typeof transform.destroy === "function"
                                        && !transform.destroyed) {
                                        transform.destroy();
                                    }
                                } catch { /* best-effort duplex cleanup */ }
                                // Detach promptly: source/reader cleanup
                                // below may await a slow iterator, but
                                // listeners must not fire into a torn-down
                                // adapter in the meantime.
                                removeTransformListener("data", onTransformData);
                                removeTransformListener("end", onTransformEnd);
                                removeTransformListener("error", onTransformError);
                                removeTransformListener("close", onTransformClose);
                                if (sourceIter !== null && !sourceDone
                                    && typeof sourceIter.return === "function") {
                                    try {
                                        // Invoke `return()` immediately,
                                        // but never block this `finally`
                                        // on it (R5): a source whose
                                        // `next()` is permanently unsettled
                                        // may leave `return()` pending
                                        // behind it forever. Attach a
                                        // no-op rejection handler and race
                                        // against a microtask sentinel.
                                        const r = sourceIter.return();
                                        if (r !== null && r !== undefined && typeof r.then === "function") {
                                            bootPromiseThen(bootPromiseResolve(r), () => {}, () => {});
                                            await bootRace([
                                                bootPromiseResolve(r),
                                                bootPromiseResolve(undefined),
                                            ]);
                                        }
                                    } catch { /* best-effort source cleanup */ }
                                }
                                if (readerIter !== null && !readerDone
                                    && typeof readerIter.return === "function") {
                                    try {
                                        // Same non-blocking treatment as
                                        // the source (R5): invoke
                                        // immediately, swallow late
                                        // rejection, race a microtask.
                                        const r = readerIter.return();
                                        if (r !== null && r !== undefined && typeof r.then === "function") {
                                            bootPromiseThen(bootPromiseResolve(r), () => {}, () => {});
                                            await bootRace([
                                                bootPromiseResolve(r),
                                                bootPromiseResolve(undefined),
                                            ]);
                                        }
                                    } catch { /* best-effort reader cleanup */ }
                                }
                                // The writer pump never rejects; awaiting
                                // it here only settles its drain/source
                                // waits woken by the abort above.
                                try { await writerTask; } catch { /* already in terminalError */ }
                            }
                            if (terminalError !== null) throw terminalError;
                        }
                        let derivedCtl = null;
                        let pumpStarted = false;
                        async function pumpComposed() {
                            if (pumpStarted) return;
                            pumpStarted = true;
                            let activeIter = null;
                            let activeIterDone = false;
                            try {
                                let current = stream;
                                for (let ti = 0; ti < transforms.length; ti++) {
                                    const transform = transforms[ti];
                                    if (typeof transform === "function") {
                                        // Node compose semantics: the function
                                        // receives the (previous) stream itself
                                        // as its async-iterable source (tap,
                                        // spec, an async generator, ...).
                                        current = transform(current);
                                        const awaited = await bootRace([
                                            bootPromiseResolve(current),
                                            pumpCancelPromise,
                                        ]);
                                        if (awaited === pumpCancelDone) {
                                            if (current !== null && current !== undefined
                                                && typeof current[Symbol.asyncIterator] === "function") {
                                                const it = current[Symbol.asyncIterator]();
                                                try {
                                                    if (typeof it.return === "function") {
                                                        const r = it.return();
                                                        if (r !== null && r !== undefined && typeof r.then === "function") await r;
                                                    }
                                                } catch { /* best-effort transform cleanup */ }
                                            }
                                            derivedCtl.finish(null);
                                            return;
                                        }
                                        current = awaited;
                                    } else {
                                        current = duplexIterable(current, transform);
                                    }
                                    if (pumpCancelled) break;
                                }
                                if (pumpCancelled) {
                                    if (current !== null && current !== undefined
                                        && typeof current[Symbol.asyncIterator] === "function") {
                                        const it = current[Symbol.asyncIterator]();
                                        try {
                                            if (typeof it.return === "function") {
                                                const r = it.return();
                                                if (r !== null && r !== undefined && typeof r.then === "function") await r;
                                            }
                                        } catch { /* best-effort transform cleanup */ }
                                    }
                                    derivedCtl.finish(null);
                                    return;
                                }
                                if (current !== null && current !== undefined
                                    && typeof current[Symbol.asyncIterator] === "function") {
                                    activeIter = current[Symbol.asyncIterator]();
                                } else if (current !== null && current !== undefined
                                    && typeof current[Symbol.iterator] === "function") {
                                    activeIter = current[Symbol.iterator]();
                                } else if (current !== undefined) {
                                    derivedCtl.deliverItem(current);
                                }
                                if (activeIter !== null) {
                                    while (true) {
                                        if (pumpCancelled) break;
                                        let stepPromise;
                                        try {
                                            stepPromise = activeIter.next();
                                        } catch (err) {
                                            throw err;
                                        }
                                        let step;
                                        try {
                                            // Race the pending read against
                                            // consumer cancellation so an
                                            // early `break` wakes the pump
                                            // immediately (R4).
                                            step = await bootRace([
                                                bootPromiseResolve(stepPromise),
                                                pumpCancelPromise,
                                            ]);
                                        } catch (err) {
                                            bootPromiseThen(stepPromise, () => {}, () => {});
                                            throw err;
                                        }
                                        if (step === pumpCancelDone) {
                                            bootPromiseThen(stepPromise, () => {}, () => {});
                                            break;
                                        }
                                        if (step === null || typeof step !== "object" || step.done) {
                                            activeIterDone = true;
                                            break;
                                        }
                                        if (pumpCancelled) break;
                                        derivedCtl.deliverItem(step.value);
                                    }
                                    if (pumpCancelled && !activeIterDone) {
                                        // Runs the composed iterator's
                                        // cleanup (finally): duplex/source
                                        // teardown and listener removal.
                                        try {
                                            if (typeof activeIter.return === "function") {
                                                const r = activeIter.return();
                                                if (r !== null && r !== undefined && typeof r.then === "function") await r;
                                            }
                                        } catch { /* best-effort composed cleanup */ }
                                    }
                                }
                            } catch (err) {
                                if (pumpCancelled) {
                                    derivedCtl.finish(null);
                                    return;
                                }
                                derivedCtl.finish(err);
                                return;
                            }
                            // `end` only after the transform fully finishes.
                            derivedCtl.finish(null);
                        }
                        const derived = makeStream(
                            () => { bootPromiseThen(pumpComposed(), () => {}, () => {}); },
                            () => { signalPumpCancel(); },
                        );
                        derivedCtl = weakGet(streamInternals, derived);
                        return derived;
                    },
                    // Custom iterator (not an async generator) so that
                    // `return()` while `next()` awaits a waiter wakes
                    // promptly and can signal pump cancellation (R4)
                    // instead of queueing behind the pending await.
                    [Symbol.asyncIterator]() {
                        iteratorActive = true;
                        kick();
                        let cursor = 0;
                        let cancelled = false;
                        let finished = false;
                        let waiterResolve = null;
                        function wakeWaiter() {
                            if (waiterResolve !== null) {
                                const resolve = waiterResolve;
                                waiterResolve = null;
                                resolve();
                            }
                        }
                        function notifyReturn() {
                            cancelled = true;
                            wakeWaiter();
                            if (typeof onIteratorReturn === "function") {
                                try { onIteratorReturn(); } catch { /* cancellation hook is best-effort */ }
                            }
                        }
                        const iterator = {
                            async next() {
                                while (true) {
                                    if (cancelled || finished) {
                                        finished = true;
                                        return { value: undefined, done: true };
                                    }
                                    if (cursor < buffered.length) {
                                        const item = buffered[cursor++];
                                        return { value: item, done: false };
                                    }
                                    if (done) {
                                        finished = true;
                                        if (streamError) throw streamError;
                                        return { value: undefined, done: true };
                                    }
                                    await new bootProtos.NativePromise((resolve) => {
                                        waiterResolve = resolve;
                                        arrPush(waiters, resolve);
                                    });
                                    waiterResolve = null;
                                }
                            },
                            return(value) {
                                notifyReturn();
                                finished = true;
                                return bootPromiseResolve({ value, done: true });
                            },
                            throw(err) {
                                notifyReturn();
                                finished = true;
                                return bootPromiseReject(err);
                            },
                        };
                        return iterator;
                    },
                };

                weakMapSet(streamInternals, stream, {
                    kick,
                    deliverItem,
                    emitNamed,
                    finish,
                    isDone: () => done,
                });
                return stream;
            }

            function streamCtlOf(s) {
                return weakGet(streamInternals, s);
            }

            const stream = makeStream(() => startExecution());
            const streamCtl = streamCtlOf(stream);

            async function executeRun() {
                const prevCapture = captureActive;
                const prevEvents = captureEvents;
                const prevTimeout = activeRunTimeout;
                const collected = [];
                let loadFailures = 0;
                captureEvents = collected;
                captureActive = true;
                activeRunTimeout = runTimeout;
                const start = snapshotCounters();
                const startTime = dateNowBoot();
                let streamError = null;
                try {
                    if (files !== undefined && files.length > 0) {
                        for (let fi = 0; fi < files.length; fi++) {
                            const file = files[fi];
                            if (runSignal !== undefined && runSignal.aborted) break;
                            const known = new makeSet();
                            for (let ci = 0; ci < root.children.length; ci++) setAddBound(known, root.children[ci]);
                            try {
                                let specifier = stringCoerce(file);
                                if (!stringStartsWith(specifier, "file://")) {
                                    specifier = pathToFileUrl(specifier, stringCoerce(processMod.cwd()));
                                }
                                await import(specifier);
                            } catch (loadErr) {
                                // REV-1: a failed file load is a failed test.
                                loadFailures++;
                                arrPush(collected, {
                                    type: "test:fail",
                                    data: { name: file, nesting: 0, testNumber: 0, details: { error: loadErr } },
                                });
                                continue;
                            }
                            const importedChildren = arrSlice(root.children);
                            for (let ci = 0; ci < importedChildren.length; ci++) {
                                if (!setHasBound(known, importedChildren[ci])) await importedChildren[ci].completion;
                            }
                            let guard = 0;
                            while (root.children.length > 0 && guard++ < 1000) {
                                const pending = arrSlice(root.children);
                                scheduleRoot();
                                for (let pi = 0; pi < pending.length; pi++) await pending[pi].completion;
                            }
                        }
                    } else {
                        let guard = 0;
                        while (root.children.length > 0 && guard++ < 1000) {
                            const pending = arrSlice(root.children);
                            scheduleRoot();
                            for (let pi = 0; pi < pending.length; pi++) await pending[pi].completion;
                        }
                    }
                    const end = snapshotCounters();
                    const counts = {
                        tests: end.tests - start.tests + loadFailures,
                        suites: end.suites - start.suites,
                        passed: end.pass - start.pass,
                        failed: end.fail - start.fail + loadFailures,
                        cancelled: end.cancelled - start.cancelled,
                        skipped: end.skipped - start.skipped,
                        todo: end.todo - start.todo,
                        topLevel: end.rootReported - start.rootReported + loadFailures,
                    };
                    const duration = dateNowBoot() - startTime;
                    arrPush(collected, { type: "test:plan", data: { count: counts.topLevel, nesting: 0 } });
                    const diagLines = [
                        `tests ${counts.tests}`, `suites ${counts.suites}`,
                        `pass ${counts.passed}`, `fail ${counts.failed}`,
                        `cancelled ${counts.cancelled}`, `skipped ${counts.skipped}`,
                        `todo ${counts.todo}`, `duration_ms ${duration}`,
                    ];
                    for (let di = 0; di < diagLines.length; di++) {
                        arrPush(collected, { type: "test:diagnostic", data: { message: diagLines[di], nesting: 0 } });
                    }
                    arrPush(collected, {
                        type: "test:summary",
                        data: { success: counts.failed === 0, counts, duration_ms: duration },
                    });
                } catch (err) {
                    streamError = err;
                } finally {
                    captureActive = prevCapture;
                    captureEvents = prevEvents;
                    activeRunTimeout = prevTimeout;
                    captureSignal?.();
                }
                try {
                    for (let i = 0; i < collected.length; i++) {
                        streamCtl.emitNamed(collected[i].type, collected[i].data);
                    }
                    if (reporterFn !== null) {
                        const snapshotEvents = arrSlice(collected);
                        async function* eventsIterable() {
                            for (let i = 0; i < snapshotEvents.length; i++) yield snapshotEvents[i];
                        }
                        for await (const chunk of reporterFn(eventsIterable())) {
                            streamCtl.deliverItem(chunk);
                        }
                    } else {
                        for (let i = 0; i < collected.length; i++) {
                            streamCtl.deliverItem(collected[i]);
                        }
                    }
                } catch (err) {
                    if (streamError === null) streamError = err;
                }
                streamCtl.finish(streamError);
            }

            function startExecution() {
                if (executionPromise !== null) return executionPromise;
                executionPromise = enqueueRunTask(executeRun);
                bootPromiseThen(executionPromise, () => {}, () => {});
                return executionPromise;
            }

            // REV-2: start independently of consumption mode; attaching
            // `.on(...)`, `for await`, `compose()`, or `pipe()` in the same
            // synchronous turn still observes every event.
            scheduleMicrotask(() => { startExecution(); });
            return stream;
        }
        test.run = run;

        entryPending = typeof host.nodeTestOnEntryDone === "function"
            ? host.nodeTestOnEntryDone(() => {
                entryPending = false;
                scheduleFinish();
            }) === true
            : false;
        maybeWrapStdout();
        scheduleFinish();
        return test;
    })();
