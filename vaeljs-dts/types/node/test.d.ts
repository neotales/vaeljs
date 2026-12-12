/**
 * Node-compatible test registration, hooks, subtests, and function mocking.
 * @since Unreleased
 */
declare module "node:test" {
  export interface TestOptions {
    skip?: boolean | string;
    todo?: boolean | string;
    only?: boolean;
    /** Deadline in milliseconds; zero disables it. */
    timeout?: number;
    concurrency?: boolean | number;
    signal?: AbortSignal;
  }
  export type HookOptions = Pick<TestOptions, "timeout">;
  export type TestFn = (context: TestContext, done: (error?: unknown) => void) => unknown;
  export interface TestContext {
    readonly name: string;
    readonly signal: AbortSignal;
    readonly assert: typeof import("node:assert/strict").default;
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
  }
  export type SuiteFn = (context: SuiteContext) => undefined;
  export interface RegisterSuite {
    /** @example
     * ```ts
     * import { describe } from "node:test";
     * describe("optional", { skip: true }, () => {});
     * ```
     */
    (name: string, options?: TestOptions, fn?: SuiteFn): void;
    /** @example
     * ```ts
     * import test, { describe } from "node:test";
     * describe("parser", () => { test("accepts text", (t) => t.assert.ok(true)); });
     * ```
     */
    (name: string, fn: SuiteFn): void;
    /** @example
     * ```ts
     * import { suite } from "node:test";
     * suite(function parser() {});
     * ```
     */
    (fn: SuiteFn): void;
    /** @example
     * ```ts
     * import { suite } from "node:test";
     * suite({ timeout: 100 }, function parser() {});
     * ```
     */
    (options: TestOptions, fn: SuiteFn): void;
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
    /** @example
     * ```ts
     * import { mock } from "node:test";
     * const service = { value: () => 1 };
     * mock.method(service, "value", () => 2).mock.restore();
     * ```
     */
    restore(): void;
  }
  export interface MockTracker {
    /** @example
     * ```ts
     * import { mock } from "node:test";
     * const fn = mock.fn(() => 1);
     * console.log(fn());
     * ```
     */
    fn<F extends (...args: any[]) => any>(original?: F, implementation?: F, options?: { times?: number }): Mocked<F>;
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
      object: T, key: K, implementation?: F, options?: { times?: number },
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
