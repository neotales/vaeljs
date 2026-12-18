/**
 * Node-compatible test registration, hooks, subtests, and function mocking.
 * @since Unreleased
 */
declare module "node:test" {
  export interface TestOptions {
    skip?: boolean | string;
    todo?: boolean | string;
    only?: boolean;
    /**
     * Deadline in milliseconds. There is no default timeout.
     * `Infinity` disables the timer; `0` schedules a 0ms timer.
     * Finite timeouts need timers (timer-less builds throw
     * `ERR_NOT_IMPLEMENTED` when one is set).
     */
    timeout?: number;
    concurrency?: boolean | number;
    signal?: AbortSignal;
    /** Expected assertion+subtest count; checked at test end. */
    plan?: number;
    /**
     * Expect this test to fail: `true` accepts any failure, a string or
     * `RegExp` is matched against the failure message, and a function is
     * called with the failure reason.
     */
    expectFailure?: boolean | string | RegExp | ((error: unknown) => boolean);
    /** Tags attached to the test (also exposed as `context.tags`). */
    tags?: string[];
  }
  export type HookOptions = Pick<TestOptions, "timeout">;
  export type TestFn = (context: TestContext, done: (error?: unknown) => void) => unknown;
  export interface TestContext extends TestContextExtras {
    readonly name: string;
    readonly signal: AbortSignal;
    readonly assert: typeof import("node:assert/strict").default & {
      /** Assert `value` matches the stored snapshot for this test. */
      snapshot(value: unknown, message?: string): void;
      /** Assert the contents of the file at `path` match the stored snapshot. */
      fileSnapshot(path: string): void;
    };
    readonly mock: MockTracker;
    test: TestRegistration;
    /** @example
     * ```ts
     * import test from "node:test";
     * test("optional", (t) => { t.skip("fixture unavailable"); });
     * ```
     */
    skip(message?: string): void;
    /** @example
     * ```ts
     * import test from "node:test";
     * test("pending case", (t) => { t.todo("not implemented"); });
     * ```
     */
    todo(message?: string): void;
    /** @example
     * ```ts
     * import test from "node:test";
     * test("trace", (t) => t.diagnostic("finished setup"));
     * ```
     */
    diagnostic(message: string): void;
    /** Checks the number of calls through `t.assert` plus completed subtests when this test finishes.
     * @example
     * ```ts
     * import test from "node:test";
     * test("counted assertion", (t) => { t.plan(1); t.assert.ok(true); });
     * ```
     */
    plan(count: number): void;
    before: Hook;
    after: Hook;
    beforeEach: Hook;
    afterEach: Hook;
  }
  export interface TestContextExtras {
    /**
     * Mark this test as `only` for its parent's remaining subtests.
     * @example
     * ```ts
     * import test from "node:test";
     * test("only this", (t) => {
     *   t.runOnly();
     * });
     * ```
     */
    runOnly(only?: boolean): void;
    /**
     * Emit a structured log event for the current test.
     * @example
     * ```ts
     * import test from "node:test";
     * test("logged", (t) => {
     *   t.log("details", { step: 1 });
     * });
     * ```
     */
    log(...args: unknown[]): void;
    /** Failure reason once the test has failed, otherwise `null`. */
    readonly error: unknown;
    /** Whether the test has passed. */
    readonly passed: boolean;
    /** Retry attempt number (retries are not performed; always `0`). */
    readonly attempt: number;
    /** Tags declared via `options.tags`. */
    readonly tags: string[];
    /** Worker id when running under a worker harness (otherwise `undefined`). */
    readonly workerId: number | undefined;
    /** Slash-joined full test path. */
    readonly fullName: string;
    /** Path of the file that registered the test, when known. */
    readonly filePath: string;
    /**
     * Wait for `promise` to settle before continuing.
     * @example
     * ```ts
     * import test from "node:test";
     * test("waits", async (t) => {
     *   await t.waitFor(Promise.resolve());
     * });
     * ```
     */
    waitFor(promise: Promise<unknown>): Promise<void>;
  }
  export interface RegisterTest<Result = Promise<void>> {
    /** @example
     * ```ts
     * import test from "node:test";
     * test("bounded", { timeout: 100 }, (t) => t.assert.ok(true));
     * ```
     */
    (name: string, options?: TestOptions, fn?: TestFn): Result;
    /** @example
     * ```ts
     * import test from "node:test";
     * test("named", (t) => t.assert.ok(true));
     * ```
     */
    (name: string, fn: TestFn): Result;
    /** @example
     * ```ts
     * import test from "node:test";
     * test(function named(t) { t.assert.ok(true); });
     * ```
     */
    (fn: TestFn): Result;
    /** @example
     * ```ts
     * import test from "node:test";
     * test({ timeout: 100 }, (t) => t.assert.ok(true));
     * ```
     */
    (options: TestOptions, fn: TestFn): Result;
  }
  export interface TestRegistration<Result = Promise<void>> extends RegisterTest<Result> {
    skip: RegisterTest<Result>;
    todo: RegisterTest<Result>;
    only: RegisterTest<Result>;
  }
  export interface SuiteContext {
    readonly name: string;
    /** Abort signal for the suite (aborted when the suite finishes). */
    readonly signal: AbortSignal;
    /** Path of the file that registered the suite, when known. */
    readonly filePath: string;
    /** Slash-joined full suite path. */
    readonly fullName: string;
    /** Whether the suite has passed. */
    readonly passed: boolean;
    /** Retry attempt number (always `0`). */
    readonly attempt: number;
    /**
     * @example
     * ```ts
     * import { describe } from "node:test";
     * describe("suite", (ctx) => {
     *   ctx.diagnostic("suite ready");
     * });
     * ```
     */
    diagnostic(message: string): void;
    /**
     * @example
     * ```ts
     * import { describe } from "node:test";
     * describe("suite", (ctx) => {
     *   ctx.log("suite details");
     * });
     * ```
     */
    log(...args: unknown[]): void;
  }
  /**
   * Suite callback. May be async: children registered after an `await`
   * belong to the suite on engines with async-context propagation
   * (QuickJS/Lite bare-`await` continuations are UP-QJS-09 limited).
   */
  export type SuiteFn = (context: SuiteContext) => void | Promise<void>;
  export interface RegisterSuite {
    /** @example
     * ```ts
     * import { describe } from "node:test";
     * describe("optional", { skip: true }, () => {});
     * ```
     */
    (name: string, options?: TestOptions, fn?: SuiteFn): Promise<void>;
    /** @example
     * ```ts
     * import test, { describe } from "node:test";
     * describe("parser", () => { test("accepts text", (t) => t.assert.ok(true)); });
     * ```
     */
    (name: string, fn: SuiteFn): Promise<void>;
    /** @example
     * ```ts
     * import { suite } from "node:test";
     * suite(function parser() {});
     * ```
     */
    (fn: SuiteFn): Promise<void>;
    /** @example
     * ```ts
     * import { suite } from "node:test";
     * suite({ timeout: 100 }, function parser() {});
     * ```
     */
    (options: TestOptions, fn: SuiteFn): Promise<void>;
  }
  export interface SuiteRegistration extends RegisterSuite {
    skip: RegisterSuite;
    todo: RegisterSuite;
    only: RegisterSuite;
  }
  export type Hook = (fn: TestFn, options?: HookOptions) => void;
  export type Mocked<F extends (...args: any[]) => any> = F & { mock: MockContext<F> };
  export interface MockCall<F extends (...args: any[]) => any> {
    arguments: Parameters<F>;
    this: unknown;
    target: Function | undefined;
    result: ReturnType<F> | undefined;
    error: unknown;
    stack: Error;
  }
  export interface MockContext<F extends (...args: any[]) => any> {
    readonly calls: MockCall<F>[];
    /** @example
     * ```ts
     * import { mock } from "node:test";
     * const fn = mock.fn(() => 1);
     * fn();
     * console.log(fn.mock.callCount());
     * ```
     */
    callCount(): number;
    /** @example
     * ```ts
     * import { mock } from "node:test";
     * const fn = mock.fn(() => 1);
     * fn.mock.mockImplementation(() => 2);
     * ```
     */
    mockImplementation(fn: F): void;
    /** @example
     * ```ts
     * import { mock } from "node:test";
     * const fn = mock.fn(() => 1);
     * fn.mock.mockImplementationOnce(() => 2);
     * ```
     */
    mockImplementationOnce(fn: F, index?: number): void;
    /** @example
     * ```ts
     * import { mock } from "node:test";
     * const fn = mock.fn(() => 1);
     * fn();
     * fn.mock.resetCalls();
     * ```
     */
    resetCalls(): void;
    /**
     * Make the mock return `value` on subsequent calls.
     * @example
     * ```ts
     * import { mock } from "node:test";
     * const fn = mock.fn(() => 1);
     * fn.mock.mockReturnValue(7);
     * console.log(fn());
     * ```
     */
    mockReturnValue(value: ReturnType<F>): void;
    /**
     * Make the mock return a promise resolving to `value`.
     * @example
     * ```ts
     * import { mock } from "node:test";
     * const fn = mock.fn(async () => 1);
     * fn.mock.mockResolvedValue(7);
     * console.log(await fn());
     * ```
     */
    mockResolvedValue(value: Awaited<ReturnType<F>>): void;
    /**
     * Make the mock return a promise rejecting with `reason`.
     * @example
     * ```ts
     * import { mock } from "node:test";
     * const fn = mock.fn(async () => 1);
     * fn.mock.mockRejectedValue(new Error("nope"));
     * await fn().catch((e) => console.log(e.message));
     * ```
     */
    mockRejectedValue(reason: unknown): void;
    /**
     * Make the mock throw `reason` on subsequent calls.
     * @example
     * ```ts
     * import { mock } from "node:test";
     * const fn = mock.fn(() => 1);
     * fn.mock.mockThrownValue(new Error("boom"));
     * try { fn(); } catch { console.log("threw"); }
     * ```
     */
    mockThrownValue(reason: unknown): void;
    /** @example
     * ```ts
     * import { mock } from "node:test";
     * const service = { value: () => 1 };
     * mock.method(service, "value", () => 2).mock.restore();
     * ```
     */
    restore(): void;
  }
  export interface MockFunctionOptions {
    times?: number;
  }
  export interface MockMethodOptions extends MockFunctionOptions {
    getter?: boolean;
    setter?: boolean;
  }
  /** Fake-timers controller exposed as `mock.timers`. */
  export interface MockTimers {
    /**
     * Replace the selected globals with fake timers.
     * @example
     * ```ts
     * import { mock } from "node:test";
     * mock.timers.enable({ apis: ["setTimeout"] });
     * setTimeout(() => console.log("fake"), 100);
     * mock.timers.tick(100);
     * mock.timers.reset();
     * ```
     */
    enable(options?: { apis?: string[] }): void;
    /**
     * Advance the fake clock by `ms`, firing due timers in order.
     * @example
     * ```ts
     * import { mock } from "node:test";
     * mock.timers.enable({ apis: ["setTimeout"] });
     * let fired = false;
     * setTimeout(() => { fired = true; }, 50);
     * mock.timers.tick(50);
     * console.log(fired);
     * mock.timers.reset();
     * ```
     */
    tick(milliseconds: number): void;
    /**
     * Set the fake clock to an absolute epoch-milliseconds time.
     * @example
     * ```ts
     * import { mock } from "node:test";
     * mock.timers.enable({ apis: ["Date"] });
     * mock.timers.setTime(1700000000000);
     * console.log(Date.now());
     * mock.timers.reset();
     * ```
     */
    setTime(milliseconds: number): void;
    /**
     * Fire every pending timer (bounded).
     * @example
     * ```ts
     * import { mock } from "node:test";
     * mock.timers.enable({ apis: ["setTimeout"] });
     * setTimeout(() => console.log("ran"), 10);
     * mock.timers.runAll();
     * mock.timers.reset();
     * ```
     */
    runAll(): void;
    /**
     * Restore the real globals and drop pending fake timers.
     * @example
     * ```ts
     * import { mock } from "node:test";
     * mock.timers.enable({ apis: ["setTimeout"] });
     * mock.timers.reset();
     * console.log(typeof setTimeout);
     * ```
     */
    reset(): void;
  }
  export interface MockTracker {
    /** Fake-timers controller (replaces globals such as `setTimeout`). */
    readonly timers: MockTimers;
    /** @example
     * ```ts
     * import { mock } from "node:test";
     * const fn = mock.fn(() => 1);
     * console.log(fn());
     * ```
     */
    fn<F extends (...args: any[]) => any>(original?: F, implementation?: F, options?: MockFunctionOptions): Mocked<F>;
    fn(options: MockFunctionOptions): Mocked<(...args: any[]) => any>;
    /** @example
     * ```ts
     * import test from "node:test";
     * test("mock method", (t) => {
     *   const service = { value: () => 1 };
     *   t.mock.method(service, "value", () => 2);
     *   t.assert.equal(service.value(), 2);
     * });
     * ```
     */
    method<T extends object, K extends keyof T, F extends Extract<T[K], (...args: any[]) => any>>(
      object: T, key: K, implementation?: F, options?: MockMethodOptions,
    ): Mocked<F>;
    /** @example
     * ```ts
     * import test from "node:test";
     * test("mock getter", (t) => {
     *   const service = { get value() { return 1; } };
     *   t.mock.getter(service, "value", () => 2);
     *   t.assert.equal(service.value, 2);
     * });
     * ```
     */
    getter<T extends object, K extends keyof T>(object: T, key: K, fn?: () => T[K]): Mocked<() => T[K]>;
    /** @example
     * ```ts
     * import test from "node:test";
     * test("record assignment", (t) => {
     *   const service = { set value(_value: number) {} };
     *   const setter = t.mock.setter(service, "value");
     *   service.value = 2;
     *   t.assert.equal(setter.mock.callCount(), 1);
     * });
     * ```
     */
    setter<T extends object, K extends keyof T>(object: T, key: K, fn?: (value: T[K]) => void): Mocked<(value: T[K]) => void>;
    /**
     * Replace a data (or accessor-descriptor) property with a new value.
     * Restored by `restoreAll()` / `reset()`. Returns the target object,
     * mirroring Node.
     * @example
     * ```ts
     * import { mock } from "node:test";
     * const config = { retries: 1 };
     * mock.property(config, "retries", 5);
     * console.log(config.retries);
     * mock.restoreAll();
     * ```
     */
    property<T extends object, K extends keyof T>(
      object: T,
      key: K,
      value: T[K] | PropertyDescriptor,
      options?: { enumerable?: boolean; writable?: boolean },
    ): T;
    /** @example
     * ```ts
     * import { mock } from "node:test";
     * const service = { value: () => 1 };
     * mock.method(service, "value", () => 2);
     * mock.restoreAll();
     * ```
     */
    restoreAll(): void;
    /** Restore implementations and stop tracking the existing mocks.
     * @example
     * ```ts
     * import { mock } from "node:test";
     * mock.fn(() => 1);
     * mock.reset();
     * ```
     */
    reset(): void;
  }
  /** Snapshot configuration object exposed as the `snapshot` export. */
  export interface Snapshot {
    /**
     * @example
     * ```ts
     * import { snapshot } from "node:test";
     * snapshot.setDefaultSnapshotSerializers([() => "custom"]);
     * ```
     */
    setDefaultSnapshotSerializers(serializers: Array<(value: unknown) => string | undefined>): void;
    /**
     * @example
     * ```ts
     * import { snapshot } from "node:test";
     * snapshot.setResolveSnapshotPath((testPath) => testPath + ".snapshots.json");
     * ```
     */
    setResolveSnapshotPath(fn: (testPath: string, key: string) => string): void;
  }
  export const snapshot: Snapshot;

  /** Options accepted by `run()`. */
  export interface RunOptions {
    files?: string[];
    reporter?: string | ((source: AsyncIterable<TestEvent>) => AsyncIterable<string>);
    signal?: AbortSignal;
    timeout?: number;
    concurrency?: boolean | number;
  }
  /** Event emitted by the standalone runner / `run()` stream. */
  export interface TestEvent {
    type: string;
    data: Record<string, unknown>;
  }
  /** Transform accepted by `TestsStream.compose()`: a generator/reporter
   * function receiving the source stream as an async iterable, or a
   * Duplex/Transform stream. */
  export type TestStreamTransform =
    | ((source: AsyncIterable<TestEvent | string>) => AsyncIterable<unknown>)
    | {
        write(chunk: unknown): unknown;
        end(): void;
        on?(event: string, listener: (...args: never[]) => void): unknown;
        [Symbol.asyncIterator]?: () => AsyncIterator<unknown>;
      };
  /** Stream returned by `run()` (and by `TestsStream.compose()`): an
   * async iterable of test events (or reporter chunks) with EventEmitter-
   * style subscription and Node-compatible `compose()` piping. All
   * internal state is private; no `_`-prefixed properties are exposed. */
  export interface TestsStream extends AsyncIterable<TestEvent | string> {
    /**
     * Subscribe to `data`, `end`, `error`, or named test events.
     * @example
     * ```ts
     * const falls = run({ files: [] });
     * falls.on("data", (event) => console.log(event.type));
     * ```
     */
    on(event: "data", listener: (chunk: TestEvent | string) => void): this;
    /**
     * Subscribe to `data`, `end`, `error`, or named test events.
     * @example
     * ```ts
     * const falls = run({ files: [] });
     * falls.on("end", () => console.log("done"));
     * ```
     */
    on(event: string, listener: (...args: never[]) => void): this;
    /**
     * Alias for `on()`.
     * @example
     * ```ts
     * const falls = run({ files: [] });
     * falls.addListener("end", () => console.log("done"));
     * ```
     */
    addListener(event: string, listener: (...args: never[]) => void): this;
    /**
     * Subscribe for a single event delivery.
     * @example
     * ```ts
     * const falls = run({ files: [] });
     * falls.once("end", () => console.log("done"));
     * ```
     */
    once(event: string, listener: (...args: never[]) => void): this;
    /**
     * Remove a previously registered listener.
     * @example
     * ```ts
     * const falls = run({ files: [] });
     * const handler = () => {};
     * falls.removeListener("data", handler);
     * ```
     */
    removeListener(event: string, listener: (...args: never[]) => void): this;
    /**
     * Alias for `removeListener()`.
     * @example
     * ```ts
     * const falls = run({ files: [] });
     * const handler = () => {};
     * falls.off("data", handler);
     * ```
     */
    off(event: string, listener: (...args: never[]) => void): this;
    /**
     * Start or resume flowing delivery.
     * @example
     * ```ts
     * const falls = run({ files: [] });
     * falls.resume();
     * ```
     */
    resume(): this;
    /**
     * Pause flowing delivery.
     * @example
     * ```ts
     * const falls = run({ files: [] });
     * falls.pause();
     * ```
     */
    pause(): this;
    /**
     * Forward every event to a writable destination.
     * @example
     * ```ts
     * const falls = run({ files: [] });
     * falls.pipe(process.stdout);
     * ```
     */
    pipe(dest: { write(chunk: never): unknown; end?: () => void }): unknown;
    /**
     * Pipe this stream through reporter/generator/Duplex transforms;
     * the returned stream emits `end` only after the transform finishes.
     * @example
     * ```ts
     * import { tap } from "node:test/reporters";
     * const falls = run({ files: [] }).compose(tap);
     * for await (const chunk of falls) console.log(chunk);
     * ```
     */
    compose(...transforms: TestStreamTransform[]): TestsStream;
    /**
     * Iterate events with `for await`.
     * @example
     * ```ts
     * const falls = run({ files: [] });
     * for await (const event of falls) console.log(event.type);
     * ```
     */
    [Symbol.asyncIterator](): AsyncIterator<TestEvent | string>;
  }
  /**
   * Programmatic runner. Returns an async iterable of `TestEvent`s (or
   * reporter output chunks when `reporter` is given). With no `files`, it
   * drains tests registered on the root; summary diagnostics
   * (`tests/suites/pass/fail/cancelled/skipped/todo/duration_ms`) and a
   * `test:summary` event are emitted at the end.
       * @example
    * ```ts
    * import { run } from "node:test";
    * for await (const event of run({ files: [] })) {
    *   console.log(event.type);
    * }
    * ```
    */
  export function run(options?: RunOptions): TestsStream;
  /**
   * Return the context of the currently running test/suite, if any.
   * @example
   * ```ts
   * import test, { getTestContext } from "node:test";
   * test("ctx", () => {
   *   console.log(getTestContext()?.name);
   * });
   * ```
   */
  export function getTestContext(): TestContext | SuiteContext | undefined;
  /** Register a test that is skipped unless its condition holds (Node parity sugar for `test.skip`). */
  export const skip: RegisterTest;
  /** Register a todo test (sugar for `test.todo`). */
  export const todo: RegisterTest;
  /** Register an only-filtered test (sugar for `test.only`). */
  export const only: RegisterTest;
  /**
   * Register a test expected to fail.
   * @example
   * ```ts
   * import { expectFailure } from "node:test";
   * expectFailure("known failure", () => {
   *   throw new Error("expected");
   * });
   * ```
   */
  export function expectFailure(name: string, options?: TestOptions, fn?: TestFn): Promise<void>;
  /**
   * Register a test expected to fail.
   * @example
   * ```ts
   * import { expectFailure } from "node:test";
   * expectFailure("known failure", () => {
   *   throw new Error("expected");
   * });
   * ```
   */
  export function expectFailure(name: string, fn: TestFn): Promise<void>;
  /** The strict assert module used as `context.assert`. */
  export const assert: typeof import("node:assert/strict").default;

  export const test: TestRegistration & {
    test: typeof test;
    it: typeof it;
    describe: typeof describe;
    suite: typeof suite;
    mock: typeof mock;
    before: Hook;
    after: Hook;
    beforeEach: Hook;
    afterEach: Hook;
    run: typeof run;
    snapshot: typeof snapshot;
    getTestContext: typeof getTestContext;
    expectFailure: typeof expectFailure;
    assert: typeof assert;
  };
  export const it: typeof test;
  /** Register a suite and collect its children synchronously. */
  export const describe: SuiteRegistration;
  export const suite: typeof describe;
  export const before: Hook;
  export const after: Hook;
  export const beforeEach: Hook;
  export const afterEach: Hook;
  export const mock: MockTracker;
  export default test;
}
