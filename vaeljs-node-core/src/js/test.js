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
        const root = { hooks: hooks(), children: [], options: {} };
        let currentSuite = root;
        let rootStarted = false;
        let scheduled = false;
        let rootNumber = 0;
        let rootBefore;
        let rootAfter = 0;
        let total = 0;
        let failed = 0;
        let skipped = 0;
        let todos = 0;
        const startTimer = timersMod?.setTimeout;
        const stopTimer = timersMod?.clearTimeout;
        const queueTurn = (fn) => startTimer ? startTimer(fn, 0) : scheduleMicrotask(fn);

        function addHook(node, kind, fn, options = {}) {
            if (typeof fn !== "function") throw new TypeError("Hook must be a function");
            node.hooks[kind].push({ fn, options });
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
            options = { ...options, ...(flag === undefined ? {} : { [flag]: true }) };
            if (fn === undefined && !options.skip) options.todo ??= true;
            validateTimeout(options.timeout);
            width(options.concurrency);
            let resolve;
            const completion = new Promise((done) => { resolve = done; });
            return { name: name || fn?.name || "<anonymous>", options, fn, hooks: hooks(),
                children: [], completion, resolve, diagnostics: [] };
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

        async function deadline(fn, context, timeout, controller, cancelable = false) {
            validateTimeout(timeout);
            if (timeout && !startTimer) throw error("ERR_NOT_IMPLEMENTED", "Test timeouts require timers");
            let timer;
            let onAbort;
            try {
                if (cancelable && context.signal.aborted) throw context.signal.reason;
                const wait = [bootPromiseResolve().then(() => invoke(fn, context))];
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

        function invoke(fn, context) {
            if (fn.length < 2) return fn(context);
            return new Promise((resolve, reject) => {
                let called = false;
                let sync = true;
                let failure;
                const done = (reason) => {
                    if (called) {
                        failure = error("ERR_TEST_FAILURE", "Test callback was called more than once");
                        if (!sync) reject(failure);
                        return;
                    }
                    called = true;
                    failure = reason;
                    if (!sync) (reason == null ? resolve : reject)(reason);
                };
                const returned = fn(context, done);
                sync = false;
                if (returned && typeof returned.then === "function") {
                    bootPromiseResolve(returned).catch(() => {});
                    reject(error("ERR_TEST_FAILURE", "Test returned a promise and also accepts a callback"));
                } else if (called) (failure == null ? resolve : reject)(failure);
            });
        }

        function wantsOnly(node) {
            return node.options.only || node.children.some(wantsOnly);
        }

        function settleSkipped(node) {
            for (const child of node.children) settleSkipped(child);
            node.resolve();
        }

        async function runHooks(list, context, controller, timeout) {
            for (const { fn, options } of list) await deadline(fn, context, options.timeout ?? timeout, controller);
        }

        function failedResult(node, nesting, number, failure) {
            for (const child of node.children) settleSkipped(child);
            return {
                failed: true, failure,
                events: [{ type: "test:fail", data: { name: node.name, nesting, testNumber: number,
                    details: { error: failure } } }],
            };
        }

        async function execute(node, parents, nesting, number, filtered = false, parentSignal) {
            const { name, options } = node;
            const events = [];
            const started = Date.now();
            const controller = nodeTestNewController();
            const abort = () => controller.abort(parentSignal.reason);
            let skip = filtered ? "only filter" : options.skip || undefined;
            const shouldRun = skip === undefined;
            let todo = options.todo || undefined;
            let failure;
            let hasFailure = false;
            let plan;
            let assertions = 0;
            let open = true;
            let active = 0;
            let cursor = 0;
            let childFailed = false;
            let childrenBefore;
            const results = [];
            const tracker = new MockTracker();
            const timeout = options.timeout ?? (startTimer ? 30000 : 0);

            function pump() {
                const hasOnly = node.children.some(wantsOnly);
                while (active < width(options.concurrency) && cursor < node.children.length) {
                    const index = cursor++;
                    const child = node.children[index];
                    active++;
                    childrenBefore ??= runHooks(node.hooks.before, context, controller, timeout);
                    const task = childrenBefore.then(() =>
                        execute(child, [...parents, node], nesting + 1, index + 1,
                            hasOnly && !wantsOnly(child), controller.signal))
                        .catch((reason) => failedResult(child, nesting + 1, index + 1, reason));
                    results.push(task);
                    task.then((result) => {
                        active--;
                        childFailed ||= result.failed;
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
            if (parentSignal?.aborted) abort();
            else if (parentSignal) parentSignal.addEventListener("abort", abort, { once: true });
            const reject = (reason) => {
                if (!hasFailure) failure = reason;
                hasFailure = true;
            };
            if (shouldRun && !node.setupFailed) {
                try {
                    for (const parent of parents) {
                        if (parent === root) {
                            rootBefore ??= runHooks(root.hooks.before, context, controller, timeout);
                            await rootBefore;
                        }
                        await runHooks(parent.hooks.beforeEach, context, controller, timeout);
                    }
                    if (node.fn) await deadline(node.fn, context, timeout, controller, true);
                    childrenBefore ??= runHooks(node.hooks.before, context, controller, timeout);
                    await childrenBefore;
                } catch (reason) {
                    reject(reason);
                }
            } else if (shouldRun) reject(node.setupError);
            open = false;
            if (skip !== undefined || hasFailure) {
                for (; cursor < node.children.length; cursor++) settleSkipped(node.children[cursor]);
            } else pump();
            for (let i = 0; i < results.length; i++) await results[i];
            if (shouldRun) {
                for (const list of [node.hooks.after, ...parents.slice().reverse().map((parent) => parent.hooks.afterEach)]) {
                    try { await runHooks(list, context, controller, timeout); } catch (reason) { reject(reason); }
                }
                if (plan !== undefined && plan !== assertions) {
                    reject(error("ERR_TEST_FAILURE", `Planned ${plan} assertions but ran ${assertions}`));
                }
                if (childFailed) reject(error("ERR_TEST_FAILURE", "Subtests failed"));
            }
            if (parentSignal) parentSignal.removeEventListener("abort", abort);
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
            events.push({ type: hasFailure ? "test:fail" : "test:pass",
                data: { name, nesting, testNumber: number, skip, todo,
                    details: { error: failure, duration_ms: Date.now() - started } } });
            return { events, failed: hasFailure && skip === undefined && todo === undefined, failure, context, controller };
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
        const stdout = processMod.stdout.write.bind(processMod.stdout);
        function emit(events, end = false) {
            finished = end;
            for (const event of events) reporting.push(event);
            reportingSignal?.();
            reporter ??= (async () => {
                for await (const chunk of testReportersMod.tap(reportEvents())) stdout(chunk);
            })();
            return reporter;
        }

        const managed = () => typeof host.nodeTestManaged === "function" && host.nodeTestManaged();
        async function runRoot() {
            scheduled = false;
            rootStarted = true;
            const batch = root.children.splice(0);
            const hasOnly = batch.some(wantsOnly);
            const standalone = !managed();
            if (standalone && finished) {
                // A later entry evaluation may register a new batch in this runtime.
                reporter = undefined;
                finished = false;
                total = 0;
                failed = 0;
                skipped = 0;
                todos = 0;
                rootNumber = 0;
                rootBefore = undefined;
                rootAfter = 0;
            }
            for (const node of batch) {
                const number = ++rootNumber;
                const result = await execute(node, [root], 0, number, hasOnly && !wantsOnly(node))
                    .catch((reason) => failedResult(node, 0, number, reason));
                total++;
                // Promise-returning tests can register another root before the queue drains.
                if (result.context && root.children.length === 0 && node === batch[batch.length - 1]) {
                    try {
                        await runHooks(root.hooks.after.slice(rootAfter), result.context, result.controller, startTimer ? 30000 : 0);
                    } catch (reason) {
                        result.failed = true;
                        result.failure = reason;
                        const last = result.events[result.events.length - 1];
                        last.type = "test:fail";
                        last.data.skip = last.data.todo = undefined;
                        last.data.details.error = reason;
                    }
                    rootAfter = root.hooks.after.length;
                }
                const verdict = result.events[result.events.length - 1].data;
                if (result.failed) failed++;
                else if (verdict.skip !== undefined) skipped++;
                else if (verdict.todo !== undefined) todos++;
                node.result = result;
                node.resolve();
                if (standalone) emit(result.events);
            }
            rootStarted = false;
            if (root.children.length) scheduleRoot();
            else if (standalone) {
                // Let `await test(...); test(...)` register its next batch
                // before committing the final TAP plan.
                queueTurn(() => {
                    if (scheduled || rootStarted || finished || root.children.length) return;
                    if (failed) processMod.exitCode = 1;
                    emit([
                        { type: "test:plan", data: { count: total } },
                        ...[`tests ${total}`, `pass ${total - failed - skipped - todos}`, `fail ${failed}`,
                            `skipped ${skipped}`, `todo ${todos}`].map(
                            (message) => ({ type: "test:diagnostic", data: { message } }),
                        ),
                    ], true);
                });
            }
        }

        function scheduleRoot() {
            if (scheduled || rootStarted) return;
            scheduled = true;
            queueTurn(() => {
                runRoot().catch((reason) => {
                    for (const node of root.children.splice(0)) {
                        node.result = { failed: true, failure: reason };
                        node.resolve();
                    }
                    processMod.exitCode = 1;
                    stdout(`node:test runner failed: ${String(reason).replace(/[\r\n]/g, " ")}\n`);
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
                        if (node.result.failed) throw node.result.failure;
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
