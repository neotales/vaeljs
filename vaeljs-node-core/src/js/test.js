    const nodeTestMod = (() => {
        const error = (code, message) => makeNodeError(makeError, code, message);
        const mockContext = new WeakMap();

        class MockTracker {
            #contexts = new Set();

            fn(original = function () {}, implementation = original, options = {}) {
                if (implementation && typeof implementation === "object") {
                    options = implementation;
                    implementation = original;
                }
                if (typeof original !== "function" || typeof implementation !== "function") {
                    throw new TypeError("Mock implementation must be a function");
                }
                let current = implementation;
                let calls = [];
                let times = options.times ?? Infinity;
                if (times !== Infinity && (!bootNumberIsSafeInteger(times) || times < 1)) {
                    throw new RangeError("Invalid mock call limit");
                }
                const once = new Map();
                let restore = () => {};
                const context = {
                    get calls() { return calls.slice(); },
                    callCount: () => calls.length,
                    resetCalls() { calls = []; },
                    mockImplementation(fn) {
                        if (typeof fn !== "function") throw new TypeError("Expected a function");
                        current = fn;
                    },
                    mockImplementationOnce(fn, index = calls.length) {
                        if (typeof fn !== "function") throw new TypeError("Expected a function");
                        if (!bootNumberIsSafeInteger(index) || index < calls.length) throw new RangeError("Invalid call index");
                        once.set(index, fn);
                    },
                    restore() {
                        current = original;
                        once.clear();
                        restore();
                        restore = () => {};
                    },
                };
                const call = (receiver, args, newTarget) => {
                    const index = calls.length;
                    const fn = once.get(index) ?? current;
                    const record = { arguments: args, this: receiver, target: newTarget,
                        result: undefined, error: undefined, stack: new Error() };
                    once.delete(index);
                    calls.push(record);
                    if (--times === 0) context.restore();
                    try {
                        record.result = newTarget === undefined ? Reflect.apply(fn, receiver, args)
                            : Reflect.construct(fn, args, newTarget);
                        if (newTarget !== undefined) record.this = record.result;
                        return record.result;
                    } catch (err) {
                        record.error = err;
                        throw err;
                    }
                };
                const wrapper = new Proxy(original, {
                    apply: (_target, receiver, args) => call(receiver, args),
                    construct: (_target, args, newTarget) => call(undefined, args, newTarget),
                    get: (target, key) => key === "mock" ? context : target[key],
                });
                this.#contexts.add(context);
                mockContext.set(wrapper, (fn) => { restore = fn; });
                return wrapper;
            }

            #replace(object, key, implementation, options, kind) {
                let owner = object;
                let descriptor;
                while (owner !== null && !(descriptor = getOwnPropertyDescriptor(owner, key))) {
                    owner = getPrototypeOf(owner);
                }
                if (!descriptor || typeof descriptor[kind] !== "function") throw new TypeError("No function to mock");
                if (implementation !== undefined && typeof implementation !== "function") {
                    options = implementation;
                    implementation = undefined;
                }
                const previous = getOwnPropertyDescriptor(object, key);
                const wrapper = this.fn(descriptor[kind], implementation, options);
                try {
                    objectDefineProperty(object, key, {
                        ...descriptor, configurable: previous ? descriptor.configurable : true, [kind]: wrapper,
                    });
                } catch (failure) {
                    this.#contexts.delete(wrapper.mock);
                    throw failure;
                }
                mockContext.get(wrapper)(() => {
                    if (previous) objectDefineProperty(object, key, previous);
                    else delete object[key];
                });
                return wrapper;
            }

            method(object, key, fn, options) { return this.#replace(object, key, fn, options, "value"); }
            getter(object, key, fn, options) { return this.#replace(object, key, fn, options, "get"); }
            setter(object, key, fn, options) { return this.#replace(object, key, fn, options, "set"); }
            restoreAll() {
                for (const context of Array.from(this.#contexts).reverse()) context.restore();
            }
            reset() {
                this.restoreAll();
                this.#contexts.clear();
            }
        }
        const mock = new MockTracker();

        const hooks = () => ({ before: [], after: [], beforeEach: [], afterEach: [] });
        const root = { hooks: hooks(), children: [] };
        let currentSuite = root;
        let rootStarted = false;
        let scheduled = false;
        let rootNumber = 0;
        let rootBefore;
        let lastContext;
        let total = 0;
        let failed = 0;
        let skipped = 0;
        let todos = 0;
        const startTimer = timersMod?.setTimeout;
        const stopTimer = timersMod?.clearTimeout;
        const queueTurn = (fn) => startTimer ? startTimer(fn, 0) : scheduleMicrotask(fn);

        function ownOptions(options, keys) {
            const result = objectCreate(null);
            if (options != null) {
                for (const key of keys) {
                    if (hasOwn(options, key)) result[key] = options[key];
                }
            }
            return result;
        }

        function addHook(node, kind, fn, options = {}) {
            if (typeof fn !== "function") throw new TypeError("Hook must be a function");
            node.hooks[kind].push({ fn, options: ownOptions(options, ["timeout"]) });
        }
        const before = (fn, opts) => addHook(currentSuite, "before", fn, opts);
        const after = (fn, opts) => addHook(currentSuite, "after", fn, opts);
        const beforeEach = (fn, opts) => addHook(currentSuite, "beforeEach", fn, opts);
        const afterEach = (fn, opts) => addHook(currentSuite, "afterEach", fn, opts);

        function newNode(name, options, fn, flag) {
            if (typeof name === "function") { fn = name; name = undefined; }
            if (name !== null && typeof name === "object") { fn = options; options = name; name = undefined; }
            if (typeof options === "function") { fn = options; options = undefined; }
            if (fn !== undefined && typeof fn !== "function") throw new TypeError("Test must be a function");
            if (name !== undefined && typeof name !== "string") throw new TypeError("Test name must be a string");
            options = ownOptions(options, ["skip", "todo", "only", "timeout", "concurrency", "signal"]);
            if (flag !== undefined) options[flag] = true;
            if (fn === undefined && !options.skip) options.todo ??= true;
            if (options.signal !== undefined && (typeof options.signal?.addEventListener !== "function"
                || typeof options.signal?.removeEventListener !== "function")) {
                throw new TypeError("Test signal must be an AbortSignal");
            }
            validateTimeout(options.timeout);
            width(options.concurrency);
            let resolve;
            const completion = new Promise((done) => { resolve = done; });
            return { __proto__: null, name: name || fn?.name || "<anonymous>", options, fn, hooks: hooks(),
                children: [], completion, resolve, diagnostics: [], setupFailed: false, setupError: undefined,
                result: undefined, reported: false, late: undefined };
        }

        function validateTimeout(value) {
            if (value !== undefined && (!numberIsFinite(value) || value < 0 || value > 2147483647)) {
                throw new RangeError("Invalid test timeout");
            }
        }

        function width(value) {
            if (value === true) return 32;
            if (value === false || value === undefined) return 1;
            if (!bootNumberIsSafeInteger(value) || value < 1) throw new RangeError("Invalid test concurrency");
            return value;
        }

        async function deadline(fn, context, timeout, controller, onDuplicate, cancelable = false) {
            validateTimeout(timeout);
            if (timeout && !startTimer) throw error("ERR_NOT_IMPLEMENTED", "Test timeouts require timers");
            let timer;
            let onAbort;
            try {
                if (cancelable && context.signal.aborted) throw context.signal.reason;
                const wait = [bootPromiseResolve().then(() => invoke(fn, context, onDuplicate))];
                if (cancelable) wait.push(new Promise((_, reject) => {
                    onAbort = () => reject(context.signal.reason);
                    context.signal.addEventListener("abort", onAbort, { once: true });
                }));
                if (timeout && startTimer) wait.push(new Promise((_, reject) => {
                    timer = startTimer(() => {
                        const reason = error("ERR_TEST_FAILURE", `Test timed out after ${timeout}ms`);
                        controller.abort(reason);
                        reject(reason);
                    }, timeout);
                }));
                return await Promise.race(wait);
            } finally {
                if (timer !== undefined) stopTimer(timer);
                if (onAbort) context.signal.removeEventListener("abort", onAbort);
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
                    bootPromiseResolve(returned).catch(() => {});
                    reject(error("ERR_TEST_FAILURE", "Test returned a promise and also accepts a callback"));
                } else if (calls) (failure == null ? resolve : reject)(failure);
            });
        }

        function wantsOnly(node) {
            return node.options.only || node.children.some(wantsOnly);
        }

        function settleSkipped(node) {
            for (const child of node.children) settleSkipped(child);
            node.resolve();
        }

        async function runHooks(list, context, controller, timeout, onDuplicate) {
            for (const { fn, options } of list) {
                await deadline(fn, context, options.timeout ?? timeout, controller, onDuplicate);
            }
        }

        function failedResult(node, nesting, number, path, reason) {
            for (const child of node.children) settleSkipped(child);
            return {
                failure: { path, reason }, status: "fail", context: undefined,
                events: [{ type: "test:fail", data: { name: node.name, nesting, testNumber: number,
                    skip: undefined, todo: undefined, details: { error: reason } } }],
            };
        }

        async function execute(node, parents, nesting, number, path, rootNode, filtered = false, parentSignal) {
            const { name, options } = node;
            const events = [];
            const started = Date.now();
            const controller = nodeTestNewController();
            let skip = filtered ? "only filter" : options.skip || undefined;
            const shouldRun = skip === undefined;
            let todo = options.todo || undefined;
            let failure;
            let completed = false;
            let plan;
            let assertions = 0;
            let open = true;
            let active = 0;
            let cursor = 0;
            let childFailure;
            let childrenBefore;
            const results = [];
            const tracker = new MockTracker();
            const timeout = options.timeout ?? (startTimer ? 30000 : 0);
            const reject = (reason) => { failure ??= { path, reason }; };
            const onDuplicate = (reason) => {
                if (!completed) reject(reason);
                else if (skip === undefined && todo === undefined) {
                    if (managed() && !rootNode.reported) rootNode.late ??= { path, reason };
                    else lateFailure(path, reason);
                }
            };

            function pump() {
                const hasOnly = node.children.some(wantsOnly);
                while (active < width(options.concurrency) && cursor < node.children.length) {
                    const index = cursor++;
                    const child = node.children[index];
                    active++;
                    childrenBefore ??= runHooks(node.hooks.before, context, controller, timeout, onDuplicate);
                    const childPath = `${path} > ${child.name}`;
                    const task = childrenBefore.then(() =>
                        execute(child, [...parents, node], nesting + 1, index + 1,
                            childPath, rootNode, hasOnly && !wantsOnly(child), controller.signal))
                        .catch((reason) => failedResult(child, nesting + 1, index + 1, childPath, reason));
                    results.push(task);
                    task.then((result) => {
                        active--;
                        assertions++;
                        if (result.status === "fail") childFailure ??= result.failure;
                        child.resolve();
                        pump();
                    });
                }
            }

            function subtest(flag, name, options, fn) {
                if (!open) throw error("ERR_TEST_FAILURE", "Cannot add a subtest after its parent finished");
                const child = newNode(name, options, fn, flag);
                node.children.push(child);
                if (active === 0) scheduleMicrotask(pump);
                return child.completion;
            }
            const testChild = (name, opts, fn) => subtest(undefined, name, opts, fn);
            for (const flag of ["skip", "only", "todo"]) {
                testChild[flag] = (name, opts, fn) => subtest(flag, name, opts, fn);
            }
            const context = {
                name,
                signal: controller.signal,
                mock: tracker,
                assert: new Proxy(assertStrictCallable, {
                    apply: (target, receiver, args) => { assertions++; return Reflect.apply(target, receiver, args); },
                    get: (target, key) => typeof target[key] !== "function" || key === "AssertionError"
                        ? target[key] : (...args) => { assertions++; return Reflect.apply(target[key], target, args); },
                }),
                plan(expected) {
                    if (!bootNumberIsSafeInteger(expected) || expected < 0) throw new RangeError("Invalid assertion plan");
                    plan = expected;
                },
                skip(reason = true) { skip = reason; },
                todo(reason = true) { todo = reason; },
                diagnostic(message) { node.diagnostics.push(String(message)); },
                before: (fn, opts) => addHook(node, "before", fn, opts),
                after: (fn, opts) => addHook(node, "after", fn, opts),
                beforeEach: (fn, opts) => addHook(node, "beforeEach", fn, opts),
                afterEach: (fn, opts) => addHook(node, "afterEach", fn, opts),
                test: testChild,
            };
            const listeners = [];
            for (const signal of [parentSignal, options.signal]) {
                if (signal === undefined) continue;
                const abort = () => controller.abort(signal.reason);
                if (signal.aborted) abort();
                else {
                    signal.addEventListener("abort", abort, { once: true });
                    listeners.push([signal, abort]);
                }
            }
            if (shouldRun && !node.setupFailed) {
                try {
                    for (const parent of parents) {
                        if (parent === root) {
                            rootBefore ??= runHooks(root.hooks.before, context, controller, timeout, onDuplicate);
                            await rootBefore;
                        }
                        await runHooks(parent.hooks.beforeEach, context, controller, timeout, onDuplicate);
                    }
                    if (node.fn) await deadline(node.fn, context, timeout, controller, onDuplicate, true);
                    childrenBefore ??= runHooks(node.hooks.before, context, controller, timeout, onDuplicate);
                    await childrenBefore;
                } catch (reason) {
                    reject(reason);
                }
            } else if (shouldRun) reject(node.setupError);
            open = false;
            if (skip !== undefined || failure !== undefined) {
                for (; cursor < node.children.length; cursor++) settleSkipped(node.children[cursor]);
            } else pump();
            for (let i = 0; i < results.length; i++) await results[i];
            if (shouldRun) {
                for (const list of [node.hooks.after, ...parents.slice().reverse().map((parent) => parent.hooks.afterEach)]) {
                    try { await runHooks(list, context, controller, timeout, onDuplicate); } catch (reason) { reject(reason); }
                }
                failure ??= childFailure;
                if (plan !== undefined && plan !== assertions) {
                    reject(error("ERR_TEST_FAILURE", `Planned ${plan} assertions but ran ${assertions}`));
                }
            }
            for (const [signal, abort] of listeners) signal.removeEventListener("abort", abort);
            tracker.reset();
            controller.abort();
            const hasChildren = results.length !== 0;
            if (hasChildren) {
                events.push({ type: "test:start", data: { name, nesting, hasChildren } });
                for (const result of results) {
                    for (const event of (await result).events) events.push(event);
                }
                events.push({ type: "test:plan", data: { count: results.length, nesting: nesting + 1 } });
            }
            for (const message of node.diagnostics) events.push({ type: "test:diagnostic", data: { message, nesting } });
            events.push({ type: failure ? "test:fail" : "test:pass",
                data: { name, nesting, testNumber: number, skip, todo,
                    details: { error: failure?.reason, duration_ms: Date.now() - started } } });
            completed = true;
            const status = filtered ? "filtered" : skip !== undefined ? "skip" : todo !== undefined ? "todo"
                : failure ? "fail" : "pass";
            return { events, status, failure, context };
        }

        const reporting = [];
        let reportingSignal;
        let finished = false;
        async function* reportEvents() {
            while (!finished || reporting.length) {
                if (reporting.length) yield reporting.shift();
                else await new Promise((resolve) => { reportingSignal = resolve; });
            }
        }
        let reporter;
        let reporterFailed = false;
        const stdout = processMod.stdout.write.bind(processMod.stdout);
        const stderr = processMod.stderr.write.bind(processMod.stderr);
        function runnerFailure(reason) {
            processMod.exitCode = 1;
            let message = "unprintable failure";
            try { message = String(reason).replace(/[\x00-\x1f\x7f-\x9f\u2028\u2029]/g, " "); } catch {}
            try { stderr(`node:test runner failed: ${message}\n`); } catch { /* Exit status still records failure. */ }
        }
        function emit(events, end = false) {
            finished = end;
            if (reporterFailed) return reporter;
            for (const event of events) reporting.push(event);
            reportingSignal?.();
            reporter ??= (async () => {
                for await (const chunk of testReportersMod.tap(reportEvents())) stdout(chunk);
            })().catch((reason) => {
                reporterFailed = true;
                reporting.length = 0;
                runnerFailure(reason);
            });
            return reporter;
        }

        const managed = () => typeof host.nodeTestManaged === "function" && host.nodeTestManaged();
        let entryPending = host.nodeTestOnEntryDone?.(() => {
            entryPending = false;
            scheduleFinish();
        }) ?? false;
        let finishScheduled = false;
        let drained = true;
        const lateFailures = [];

        function recordRoot(result) {
            total++;
            if (result.status === "fail") failed++;
            else if (result.status === "skip" || result.status === "filtered") skipped++;
            else if (result.status === "todo") todos++;
            if (!managed()) emit(result.events);
        }

        function lateFailure(path, reason) {
            if (managed()) {
                const result = { status: "fail", failure: { path, reason } };
                try {
                    host.nodeTestRegister(path, () => result);
                } catch {
                    // If the native harness is already settling, it cannot
                    // accept another entry. Its rejection handler still
                    // observes detached failures during that drain.
                    const late = error("ERR_TEST_FAILURE", `${path}: ${reason}`);
                    defineDataProp(late, "cause", reason);
                    bootPromiseReject(late);
                }
            } else if (!drained) {
                lateFailures.push({ path, reason });
            } else {
                runnerFailure(`${path}: ${reason}`);
            }
        }

        function scheduleFinish() {
            if (entryPending || finishScheduled || drained) return;
            finishScheduled = true;
            queueTurn(() => {
                finishScheduled = false;
                if (scheduled || rootStarted || root.children.length || drained) return;
                finishRoot().catch(runnerFailure);
            });
        }

        async function finishRoot() {
            rootStarted = true;
            const afterHooks = root.hooks.after.splice(0);
            const context = lastContext;
            lastContext = undefined;
            if (context && afterHooks.length) {
                const controller = nodeTestNewController();
                const path = "root after hook";
                let hookFailure;
                let completed = false;
                try {
                    await runHooks(afterHooks, { ...context, signal: controller.signal }, controller,
                        startTimer ? 30000 : 0, (reason) => {
                            if (completed) lateFailure(path, reason);
                            else hookFailure ??= { reason };
                        });
                } catch (reason) {
                    hookFailure ??= { reason };
                } finally {
                    completed = true;
                    controller.abort();
                }
                if (hookFailure) lateFailure(path, hookFailure.reason);
            }
            for (const { path, reason } of lateFailures.splice(0)) {
                recordRoot(failedResult({ name: path, children: [] }, 0, ++rootNumber, path, reason));
            }
            drained = true;
            rootStarted = false;
            if (!managed()) {
                if (failed) processMod.exitCode = 1;
                await emit([
                    { type: "test:plan", data: { count: total } },
                    ...[`tests ${total}`, `pass ${total - failed - skipped - todos}`, `fail ${failed}`,
                        `skipped ${skipped}`, `todo ${todos}`].map(
                        (message) => ({ type: "test:diagnostic", data: { message } }),
                    ),
                ], true);
            }
            if (root.children.length) scheduleRoot();
        }

        async function runRoot() {
            scheduled = false;
            rootStarted = true;
            const batch = root.children.splice(0);
            const hasOnly = batch.some(wantsOnly);
            if (drained) {
                // A later entry evaluation may register a new batch in this runtime.
                drained = false;
                reporter = undefined;
                reporterFailed = false;
                finished = false;
                total = 0;
                failed = 0;
                skipped = 0;
                todos = 0;
                rootNumber = 0;
                rootBefore = undefined;
            }
            for (const node of batch) {
                const number = ++rootNumber;
                const result = await execute(node, [root], 0, number, node.name, node, hasOnly && !wantsOnly(node))
                    .catch((reason) => failedResult(node, 0, number, node.name, reason));
                lastContext = result.context ?? lastContext;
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
                runRoot().catch((reason) => {
                    for (const node of root.children.splice(0)) {
                        node.result = { status: "fail", failure: { path: node.name, reason } };
                        node.resolve();
                    }
                    runnerFailure(reason);
                });
            });
        }

        function register(suite, flag, name, options, fn) {
            const parent = currentSuite;
            const node = newNode(name, options, fn, flag);
            parent.children.push(node);
            if (suite && node.fn && !node.options.skip) {
                currentSuite = node;
                try {
                    const result = node.fn({ name: node.name });
                    if (result && typeof result.then === "function") {
                        bootPromiseResolve(result).catch(() => {});
                        throw error("ERR_TEST_FAILURE", "Suite registration must be synchronous");
                    }
                } catch (reason) {
                    node.setupFailed = true;
                    node.setupError = reason;
                } finally {
                    currentSuite = parent;
                }
                node.fn = undefined;
            }
            if (parent === root) {
                if (managed()) {
                    host.nodeTestRegister(node.name, async () => {
                        await node.completion;
                        node.reported = true;
                        if (node.late && node.result.status === "pass") {
                            return { status: "fail", failure: node.late };
                        }
                        return node.result;
                    });
                }
                scheduleRoot();
            }
            return suite ? undefined : node.completion;
        }

        function entry(suite) {
            const call = (name, options, fn) => register(suite, undefined, name, options, fn);
            for (const flag of ["skip", "only", "todo"]) {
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
        return test;
    })();
