/**
 * Sequential registration-based test runner and reporting API.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * The default per-test timeout is 30 seconds in builds with host timers
 * (enabled by default in `vjs` and native `vjs-lite`). Without host timers
 * (`wasm32` or builds without `timers`), an explicit `timeout` option throws
 * `VAEL_TEST_NO_TIMER` at registration and an async test result fails closed
 * with `VAEL_TEST_NO_TIMER` instead of hanging; synchronous tests still run.
 *
 * @example
 * ```ts
 * import assert from "vael:assert";
 * import test, { run } from "vael:test";
 *
 * test("addition works", () => {
 *   assert.strictEquals(2 + 2, 4);
 * });
 *
 * const report = await run({ throwOnFailure: false });
 * console.log(report.passed, report.total);
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:test" {
  /**
   * Maximum number of tests that can be registered in one runtime (`10_000`).
   *
   * @since 0.0.0-alpha.0
   */
  export const MAX_TESTS: 10000;

  /**
   * Error codes thrown by `vael:test` operations on `Error.code`.
   *
   * @since 0.0.0-alpha.0
   */
  export type TestErrorCode =
    | "VAEL_TEST_FAILURES"
    | "VAEL_TEST_DURING_RUN"
    | "VAEL_TEST_ALREADY_RUNNING"
    | "VAEL_TEST_LIMIT"
    | "VAEL_TEST_UNSUPPORTED"
    | "VAEL_TEST_NO_TIMER"
    | "VAEL_TEST_TIMEOUT"
    | "VAEL_TEST_CYCLE"
    | "VAEL_TEST_CHAIN"
    | "VAEL_TEST_OBSERVE";

  /**
   * Options accepted by `test(name, fn, options)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface TestOptions {
    /**
     * Per-test timeout in milliseconds (`1..=2_147_483_647`, default `30_000`
     * when host timers are available). A non-integer or out-of-range value
     * throws `RangeError`.
     *
     * Supported in `vjs` and native `vjs-lite` builds with `timers`; throws
     * `VAEL_TEST_NO_TIMER` when host timers are absent (such as `wasm32` or
     * builds without `timers`).
     *
     * @since 0.0.0-alpha.0
     */
    timeout?: number;

    /**
     * Skip this test without running its callback; `true` or a string reason
     * counts as skipped in `TestReport.skipped`.
     *
     * @since 0.0.0-alpha.0
     */
    skip?: boolean | string;

    /**
     * When `false`, exempts only unsettled work created while this test runs
     * from the final event-loop settle check (default: `true`). A sibling test
     * that does not opt out still fails the run if it leaves refed work.
     *
     * @since 0.0.0-alpha.0
     */
    settle?: boolean;
  }

  /**
   * Context passed to a test callback.
   *
   * A zero-argument callback remains assignable. `signal` is a minimal abort
   * controller surface, not a platform `AbortSignal`: it has `aborted`,
   * `reason`, `addEventListener("abort", listener)`, and
   * `removeEventListener`. It does not implement `throwIfAborted`, `any`, or
   * the event-target inheritance chain. The runner aborts it when the test
   * settles or times out.
   *
   * @since 0.0.0-alpha.0
   */
  export interface TestContext {
    /** The registered test name, TAP-escaped. @since 0.0.0-alpha.0 */
    readonly name: string;
    /**
     * Abort signal for this test. `aborted` becomes true when the test settles
     * or times out. Only the `"abort"` event is delivered, and listeners are
     * invoked as functions rather than through `EventTarget`.
     *
     * @since 0.0.0-alpha.0
     */
    readonly signal: {
      readonly aborted: boolean;
      readonly reason: unknown;
      addEventListener(type: "abort", listener: (event: { type: "abort"; target: unknown }) => void): void;
      removeEventListener(type: "abort", listener: (event: { type: "abort"; target: unknown }) => void): void;
    };
    /**
     * Write one TAP diagnostic line. Control characters are escaped and the
     * line is bounded by the diagnostic byte budget.
     *
     * @example
     * ```ts
     * import test from "vael:test";
     *
     * test("notes a detail", (ctx) => {
     *   ctx.diagnostic("checked the fixture");
     * });
     * ```
     * @since 0.0.0-alpha.0
     */
    diagnostic(message: unknown): void;
  }

  /**
   * Test callback. Zero-argument functions are assignable to this signature.
   *
   * @since 0.0.0-alpha.0
   */
  export type TestCallback = (ctx?: TestContext) => void | Promise<void>;

  /**
   * Options accepted by `run(options)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface RunOptions {
    /**
     * Throw `TestFailureError` (`code = "VAEL_TEST_FAILURES"`) if the cumulative
     * report contains any failure, pending test, unhandled rejection, or
     * unsettled event-loop work (default: `true`).
     *
     * @since 0.0.0-alpha.0
     */
    throwOnFailure?: boolean;

    /**
     * Run a bounded event-loop settle drain after tests finish (default: `false`).
     * Intended for the runtime's final pass after entry module evaluation.
     * An object form `{ ms }` selects the drain budget in milliseconds.
     *
     * @since 0.0.0-alpha.0
     */
    settle?: boolean | { readonly ms?: number };

    /**
     * Settle drain budget in milliseconds (`1..=60_000`, default `100`). Setting
     * this implies `settle: true` unless `settle` is explicitly `false`.
     *
     * @since 0.0.0-alpha.0
     */
    settleMs?: number;

    /**
     * Run only tests whose name contains this substring; non-matching tests are
     * reported as skipped (`# SKIP filter`).
     *
     * @since 0.0.0-alpha.0
     */
    filter?: string;
  }

  /**
   * Cumulative summary returned by `run(options)`.
   *
   * @since 0.0.0-alpha.0
   */
  export interface TestReport {
    /** Total number of registered tests executed. @since 0.0.0-alpha.0 */
    total: number;
    /** Count of passing tests. @since 0.0.0-alpha.0 */
    passed: number;
    /** Count of failing tests. @since 0.0.0-alpha.0 */
    failed: number;
    /** Count of pending tests (registered without a callback). @since 0.0.0-alpha.0 */
    pending: number;
    /** Count of skipped, filtered, or todo tests from the managed `node:test` adapter or `test.skip`/`test.todo`. */
    skipped: number;
    /** Count of unhandled Promise rejections observed during the run. @since 0.0.0-alpha.0 */
    unhandled: number;
    /** `1` when the bounded event-loop settle drain still reported work, otherwise `0`. @since 0.0.0-alpha.0 */
    unsettled: 0 | 1;
    /** Formatted failure messages for all retained failing/pending/unhandled items; bounded in count and bytes. @since 0.0.0-alpha.0 */
    failures: string[];
    /** Count of failure lines omitted after the retention budget was reached. @since 0.0.0-alpha.0 */
    suppressed: number;
  }

  /**
   * Error thrown by `run()` when `throwOnFailure` is `true` and any test
   * failed, was pending, or left unhandled/unsettled work.
   *
   * @since 0.0.0-alpha.0
   */
  export class TestFailureError extends Error {
    /** Error name (`"TestFailureError"`). @since 0.0.0-alpha.0 */
    override name: "TestFailureError";
    /** Machine-readable error code (`"VAEL_TEST_FAILURES"`). @since 0.0.0-alpha.0 */
    code: "VAEL_TEST_FAILURES";
    /** Formatted failure messages. @since 0.0.0-alpha.0 */
    failures: string[];

    /**
     * Construct a `TestFailureError`.
     *
     * @param message Summary failure message.
     * @param failures Individual formatted failure strings.
     * @example
     * ```ts
     * import { TestFailureError } from "vael:test";
     *
     * const err = new TestFailureError("1 test failed", ["math: expected 4, got 5"]);
     * console.log(err.code, err.failures.length); // "VAEL_TEST_FAILURES" 1
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor(message: string, failures: string[]);
  }

  /**
   * Register a pending test case (fails the run because no callback was supplied).
   *
   * @param name Non-blank test name.
   * @throws {TypeError} on invalid `name`.
   * @throws {Error} with `code` `"VAEL_TEST_DURING_RUN"` or `"VAEL_TEST_LIMIT"`.
   * @example
   * ```ts
   * import assert from "vael:assert";
   * import { test } from "vael:test";
   *
   * test("adds numbers", () => {
   *   assert.strictEquals(1 + 2, 3);
   * });
   * ```
   * @example
   * ```ts
   * import assert from "vael:assert";
   * import { test } from "vael:test";
   *
   * test("completes within timeout", async () => {
   *   const value = await Promise.resolve("ok");
   *   assert.strictEquals(value, "ok");
   * }, { timeout: 5000 });
   * ```
   * @example
   * ```ts
   * import { test } from "vael:test";
   *
   * // Register a pending test (marks the run failed until implemented)
   * test("todo: handle edge case");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function test(name: string): void;

  /**
   * Register a test case to execute on the next `run()`.
   *
   * Generator functions are rejected with `VAEL_TEST_UNSUPPORTED`.
   *
   * @param name Non-blank test name.
   * @param fn Synchronous or async test body.
   * @param options Optional registration options (`{ timeout, skip, settle }`).
   * @throws {TypeError} on invalid arguments or unknown options.
   * @throws {RangeError} when `timeout` is not a positive integer in range.
   * @throws {Error} with `code` `"VAEL_TEST_DURING_RUN"`, `"VAEL_TEST_LIMIT"`,
   * `"VAEL_TEST_UNSUPPORTED"`, or `"VAEL_TEST_NO_TIMER"`.
   * @example
   * ```ts
   * import assert from "vael:assert";
   * import { test } from "vael:test";
   *
   * test("async work resolves", async () => {
   *   const value = await Promise.resolve(123);
   *   assert.strictEquals(value, 123);
   * });
   * ```
   * @since 0.0.0-alpha.0
   */
  export function test(name: string, fn: TestCallback, options?: TestOptions): void;

  /**
   * Skip a test without executing its callback.
   *
   * @param name Non-blank test name.
   * @param fn Optional callback that is registered but never called.
   * @param options Optional registration options.
   * @throws {TypeError} on invalid arguments or unknown options.
   * @example
   * ```ts
   * import test from "vael:test";
   *
   * test.skip("only on windows", () => {});
   * ```
   * @since 0.0.0-alpha.0
   */
  export namespace test {
    /**
     * Register a skipped test that does not execute.
     *
     * @param name Non-blank test name.
     * @param fn Optional callback that is not called.
     * @param options Optional registration options.
     * @throws {TypeError} on invalid arguments or unknown options.
     * @example
     * ```ts
     * import test from "vael:test";
     *
     * test.skip("not applicable", () => {});
     * ```
     * @since 0.0.0-alpha.0
     */
    function skip(name: string, fn?: TestCallback, options?: TestOptions): void;

    /**
     * Register a todo test reported as `# TODO` without executing.
     *
     * @param name Non-blank test name.
     * @throws {TypeError} when `name` is invalid.
     * @example
     * ```ts
     * import test from "vael:test";
     *
     * test.todo("implement later");
     * ```
     * @since 0.0.0-alpha.0
     */
    function todo(name: string): void;
  }

  /**
   * Execute queued tests in registration order and return the cumulative
   * `TestReport`.
   *
   * @param options Optional `{ throwOnFailure, settle, settleMs }` flags.
   * @returns Promise resolving to the cumulative `TestReport`.
   * @throws {TypeError} on invalid options.
   * @throws {RangeError} when `settleMs` or `settle.ms` is out of range.
   * @throws {Error} with `code = "VAEL_TEST_ALREADY_RUNNING"` if re-entered.
   * @throws {TestFailureError} (`code = "VAEL_TEST_FAILURES"`) when `throwOnFailure`
   * is `true` and any failure, pending test, unhandled rejection, or unsettled
   * work was recorded.
   * @example
   * ```ts
   * import { run } from "vael:test";
   *
   * const report = await run({ throwOnFailure: false });
   * console.log(report.passed, report.failed);
   * ```
   * @since 0.0.0-alpha.0
   */
  export function run(options?: RunOptions): Promise<TestReport>;

  /**
   * Default export: the `test` registration function.
   *
   * @since 0.0.0-alpha.0
   */
  export default test;
}
