/**
 * Node-compatible assertion utilities (`node:assert`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed. Exports a callable default `assert` function
 * with all assertion methods attached as properties, alongside named exports.
 *
 * @example
 * ```ts
 * import assert from "node:assert";
 *
 * assert(1 + 1 === 2);
 * assert.strictEqual(2 + 2, 4);
 * assert.deepStrictEqual({ a: [1, 2] }, { a: [1, 2] });
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:assert" {
  /**
   * Options accepted by `new AssertionError(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AssertionErrorOptions {
    /** Custom failure message (overrides generated diff message). @since 0.0.0-alpha.2 */
    message?: string;
    /** Observed value. @since 0.0.0-alpha.2 */
    actual?: unknown;
    /** Expected value. @since 0.0.0-alpha.2 */
    expected?: unknown;
    /** Assertion operator name (for example `"strictEqual"`). @since 0.0.0-alpha.2 */
    operator?: string;
    /** Stack trace starting function excluded from stack frames. @since 0.0.0-alpha.2 */
    stackStartFn?: (...args: any[]) => unknown;
  }

  /**
   * Error thrown when a `node:assert` assertion fails.
   *
   * Carries `code = "ERR_ASSERTION"`, `name = "AssertionError"`, `actual`,
   * `expected`, `operator`, and `generatedMessage`.
   *
   * @since 0.0.0-alpha.2
   */
  export class AssertionError extends Error {
    /** Error name (`"AssertionError"`). @since 0.0.0-alpha.2 */
    override name: "AssertionError";
    /** Machine-readable error code (`"ERR_ASSERTION"`). @since 0.0.0-alpha.2 */
    code: "ERR_ASSERTION";
    /** Observed value, when applicable. @since 0.0.0-alpha.2 */
    actual: unknown;
    /** Expected value, when applicable. @since 0.0.0-alpha.2 */
    expected: unknown;
    /** Assertion operator string. @since 0.0.0-alpha.2 */
    operator: string;
    /** Whether the message was auto-generated rather than user-provided. @since 0.0.0-alpha.2 */
    generatedMessage: boolean;
    /**
     * Construct an `AssertionError`.
     *
     * @param options Optional failure metadata.
     * @example
     * ```ts
     * import { AssertionError } from "node:assert";
     *
     * const err = new AssertionError({
     *   actual: 1,
     *   expected: 2,
     *   operator: "strictEqual",
     * });
     * console.log(err.code, err.name); // "ERR_ASSERTION", "AssertionError"
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: AssertionErrorOptions);
  }

  /**
   * Predicate or matcher accepted by `throws`, `doesNotThrow`, `rejects`, and `doesNotReject`.
   *
   * @since 0.0.0-alpha.2
   */
  export type AssertPredicate =
    | RegExp
    | (abstract new (...args: any[]) => any)
    | ((thrown: unknown) => boolean)
    | Record<string, unknown>;

  /**
   * Callable `assert` interface exposing all assertion helpers as properties.
   *
   * @since 0.0.0-alpha.2
   */
  export interface NodeAssert {
    /**
     * Assert that `value` is truthy.
     *
     * @param value Value tested for truthiness.
     * @param message Optional failure message or `Error` instance to throw.
     * @throws {AssertionError} when `value` is falsy.
     * @example
     * ```ts
     * import assert from "node:assert";
     *
     * const input: string | undefined = "vaeljs";
     * assert(input, "Expected non-empty input");
     * console.log(input.toUpperCase());
     * ```
     * @since 0.0.0-alpha.2
     */
    (value: unknown, message?: string | Error): asserts value;
    /** `AssertionError` constructor. @since 0.0.0-alpha.2 */
    readonly AssertionError: typeof AssertionError;
    /** Alias for `assert(value, message)`. @since 0.0.0-alpha.2 */
    readonly ok: typeof ok;
    /** Loose equality assertion (`==`). @since 0.0.0-alpha.2 */
    readonly equal: typeof equal;
    /** Loose inequality assertion (`!=`). @since 0.0.0-alpha.2 */
    readonly notEqual: typeof notEqual;
    /** Strict equality assertion (`Object.is`). @since 0.0.0-alpha.2 */
    readonly strictEqual: typeof strictEqual;
    /** Strict inequality assertion (`!Object.is`). @since 0.0.0-alpha.2 */
    readonly notStrictEqual: typeof notStrictEqual;
    /** Loose deep equality assertion. @since 0.0.0-alpha.2 */
    readonly deepEqual: typeof deepEqual;
    /** Loose deep inequality assertion. @since 0.0.0-alpha.2 */
    readonly notDeepEqual: typeof notDeepEqual;
    /** Strict deep equality assertion. @since 0.0.0-alpha.2 */
    readonly deepStrictEqual: typeof deepStrictEqual;
    /** Strict deep inequality assertion. @since 0.0.0-alpha.2 */
    readonly notDeepStrictEqual: typeof notDeepStrictEqual;
    /** Synchronous throw assertion. @since 0.0.0-alpha.2 */
    readonly throws: typeof throws;
    /** Synchronous non-throw assertion. @since 0.0.0-alpha.2 */
    readonly doesNotThrow: typeof doesNotThrow;
    /** Asynchronous rejection assertion. @since 0.0.0-alpha.2 */
    readonly rejects: typeof rejects;
    /** Asynchronous fulfillment assertion. @since 0.0.0-alpha.2 */
    readonly doesNotReject: typeof doesNotReject;
    /** Regular expression match assertion. @since 0.0.0-alpha.2 */
    readonly match: typeof match;
    /** Regular expression non-match assertion. @since 0.0.0-alpha.2 */
    readonly doesNotMatch: typeof doesNotMatch;
    /** Throw `value` if it is neither `null` nor `undefined`. @since 0.0.0-alpha.2 */
    readonly ifError: typeof ifError;
    /** Unconditional assertion failure helper. @since 0.0.0-alpha.2 */
    readonly fail: typeof fail;
    /** Strict-mode `assert` namespace (`node:assert/strict`). @since 0.0.0-alpha.2 */
    readonly strict: NodeAssert;
    /** Partial strict deep-equality assertion. @since 0.0.0-alpha.23 */
    readonly partialDeepStrictEqual: typeof partialDeepStrictEqual;
    /** Configurable `Assert` constructor. @since 0.0.0-alpha.23 */
    readonly Assert: typeof Assert;
  }

  /**
   * Options accepted by the `Assert` constructor.
   *
   * @since 0.0.0-alpha.23
   */
  export interface AssertOptions {
    /** Use strict-mode equality semantics. @since 0.0.0-alpha.23 */
    strict?: boolean;
    /** Ignore prototype differences in deep comparisons. @since 0.0.0-alpha.23 */
    skipPrototype?: boolean;
    /** Failure-message diff style recorded on `AssertionError.diff`. @since 0.0.0-alpha.23 */
    diff?: string;
  }

  /**
   * Configurable assertion object (`new assert.Assert(options)`).
   *
   * @example
   * ```ts
   * import { Assert } from "node:assert";
   *
   * const strictAssert = new Assert({ strict: true });
   * strictAssert.strictEqual(1, 1);
   * ```
   * @since 0.0.0-alpha.23
   */
  export class Assert {
    /**
     * Create a configurable assertion object.
     *
     * @param options Mode options (`strict`, `skipPrototype`, `diff`).
     * @example
     * ```ts
     * import { Assert } from "node:assert";
     *
     * const loose = new Assert();
     * loose.deepEqual({ a: 1 }, { a: 1 });
     * ```
     * @since 0.0.0-alpha.23
     */
    constructor(options?: AssertOptions);
    /** `AssertionError` constructor. @since 0.0.0-alpha.23 */
    readonly AssertionError: typeof AssertionError;
    /** Mode-bound loose/strict equality. @since 0.0.0-alpha.23 */
    readonly equal: typeof equal;
    /** Mode-bound loose/strict deep equality. @since 0.0.0-alpha.23 */
    readonly deepEqual: typeof deepEqual;
    /** Mode-bound loose/strict inequality. @since 0.0.0-alpha.23 */
    readonly notEqual: typeof notEqual;
    /** Mode-bound loose/strict deep inequality. @since 0.0.0-alpha.23 */
    readonly notDeepEqual: typeof notDeepEqual;
    /** Truthiness assertion. @since 0.0.0-alpha.23 */
    readonly ok: typeof ok;
    /** Strict equality assertion. @since 0.0.0-alpha.23 */
    readonly strictEqual: typeof strictEqual;
    /** Strict inequality assertion. @since 0.0.0-alpha.23 */
    readonly notStrictEqual: typeof notStrictEqual;
    /** Strict deep equality assertion. @since 0.0.0-alpha.23 */
    readonly deepStrictEqual: typeof deepStrictEqual;
    /** Strict deep inequality assertion. @since 0.0.0-alpha.23 */
    readonly notDeepStrictEqual: typeof notDeepStrictEqual;
    /** Partial strict deep-equality assertion. @since 0.0.0-alpha.23 */
    readonly partialDeepStrictEqual: typeof partialDeepStrictEqual;
    /** Synchronous throw assertion. @since 0.0.0-alpha.23 */
    readonly throws: typeof throws;
    /** Synchronous non-throw assertion. @since 0.0.0-alpha.23 */
    readonly doesNotThrow: typeof doesNotThrow;
    /** Asynchronous rejection assertion. @since 0.0.0-alpha.23 */
    readonly rejects: typeof rejects;
    /** Asynchronous fulfillment assertion. @since 0.0.0-alpha.23 */
    readonly doesNotReject: typeof doesNotReject;
    /** Regular-expression match assertion. @since 0.0.0-alpha.23 */
    readonly match: typeof match;
    /** Regular-expression non-match assertion. @since 0.0.0-alpha.23 */
    readonly doesNotMatch: typeof doesNotMatch;
    /** Throw non-nullish values. @since 0.0.0-alpha.23 */
    readonly ifError: typeof ifError;
    /** Unconditional failure helper. @since 0.0.0-alpha.23 */
    readonly fail: typeof fail;
  }

  /**
   * Assert that `value` is truthy (`Boolean(value) === true`).
   *
   * @param value Value tested for truthiness.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when `value` is falsy.
   * @example
   * ```ts
   * import { ok } from "node:assert";
   *
   * ok(1 + 1 === 2, "Math must hold");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function ok(value: unknown, message?: string | Error): asserts value;

  /**
   * Assert shallow, coercive equality (`actual == expected`).
   *
   * @param actual Observed value.
   * @param expected Expected value.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when `actual != expected`.
   * @example
   * ```ts
   * import { equal } from "node:assert";
   *
   * equal(1, 1);
   * equal("42", 42);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function equal(actual: unknown, expected: unknown, message?: string | Error): void;

  /**
   * Assert shallow, coercive inequality (`actual != expected`).
   *
   * @param actual Observed value.
   * @param expected Value that `actual` must not coerce-equal.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when `actual == expected`.
   * @example
   * ```ts
   * import { notEqual } from "node:assert";
   *
   * notEqual(1, 2);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function notEqual(actual: unknown, expected: unknown, message?: string | Error): void;

  /**
   * Assert strict equality as determined by `Object.is(actual, expected)`.
   *
   * @param actual Observed value.
   * @param expected Expected value.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when `!Object.is(actual, expected)`.
   * @example
   * ```ts
   * import { strictEqual } from "node:assert";
   *
   * const value: unknown = "ok";
   * strictEqual(value, "ok");
   * console.log(value.length);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function strictEqual<T>(
    actual: unknown,
    expected: T,
    message?: string | Error,
  ): asserts actual is T;

  /**
   * Assert strict inequality (`!Object.is(actual, expected)`).
   *
   * @param actual Observed value.
   * @param expected Value that `actual` must not match under `Object.is`.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when `Object.is(actual, expected)`.
   * @example
   * ```ts
   * import { notStrictEqual } from "node:assert";
   *
   * notStrictEqual("1", 1);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function notStrictEqual(actual: unknown, expected: unknown, message?: string | Error): void;

  /**
   * Assert loose deep equality between `actual` and `expected`.
   *
   * @param actual Observed value.
   * @param expected Expected value.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when values are not deeply equal.
   * @example
   * ```ts
   * import { deepEqual } from "node:assert";
   *
   * deepEqual({ a: [1, 2] }, { a: [1, "2"] });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function deepEqual(actual: unknown, expected: unknown, message?: string | Error): void;

  /**
   * Assert that `actual` and `expected` are not loosely deeply equal.
   *
   * @param actual Observed value.
   * @param expected Value that `actual` must not deeply equal.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when values are deeply equal.
   * @example
   * ```ts
   * import { notDeepEqual } from "node:assert";
   *
   * notDeepEqual({ a: 1 }, { a: 2 });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function notDeepEqual(actual: unknown, expected: unknown, message?: string | Error): void;

  /**
   * Assert strict deep equality between `actual` and `expected`.
   *
   * @param actual Observed value.
   * @param expected Expected value.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when values are not deeply strictly equal.
   * @example
   * ```ts
   * import { deepStrictEqual } from "node:assert";
   *
   * deepStrictEqual({ a: 1, b: [2, 3] }, { a: 1, b: [2, 3] });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function deepStrictEqual<T>(
    actual: unknown,
    expected: T,
    message?: string | Error,
  ): asserts actual is T;

  /**
   * Assert that `actual` and `expected` are not deeply strictly equal.
   *
   * @param actual Observed value.
   * @param expected Value that `actual` must not deeply strictly equal.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when values are deeply strictly equal.
   * @example
   * ```ts
   * import { notDeepStrictEqual } from "node:assert";
   *
   * notDeepStrictEqual({ a: 1 }, { a: "1" });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function notDeepStrictEqual(
    actual: unknown,
    expected: unknown,
    message?: string | Error,
  ): void;

  /**
   * Assert that synchronous `fn` throws an error matching optional `error` predicate.
   *
   * @param fn Function expected to throw.
   * @param error Optional `RegExp`, constructor, predicate function, or property pattern.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when `fn` does not throw or the error does not match.
   * @example
   * ```ts
   * import { throws } from "node:assert";
   *
   * throws(() => {
   *   throw new TypeError("bad input");
   * }, TypeError);
   * ```
   * @example
   * ```ts
   * import { throws } from "node:assert";
   *
   * throws(() => {
   *   throw new Error("boom");
   * }, "Expected function to throw");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function throws(fn: () => unknown, error?: AssertPredicate, message?: string | Error): void;
  /**
   * Assert that synchronous `fn` throws an error, failing with `message`.
   *
   * @param fn Function expected to throw.
   * @param message Failure message when `fn` does not throw.
   * @throws {AssertionError} when `fn` does not throw.
   * @since 0.0.0-alpha.2
   */
  export function throws(fn: () => unknown, message: string | Error): void;

  /**
   * Assert that synchronous `fn` does not throw an error.
   *
   * @param fn Function expected to return without throwing.
   * @param error Optional error class or `RegExp` that must not be thrown.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when `fn` throws a matching error.
   * @example
   * ```ts
   * import { doesNotThrow } from "node:assert";
   *
   * doesNotThrow(() => JSON.parse('{"ok":true}'), SyntaxError);
   * ```
   * @example
   * ```ts
   * import { doesNotThrow } from "node:assert";
   *
   * doesNotThrow(() => 1 + 1, "Unexpected error");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function doesNotThrow(
    fn: () => unknown,
    error?: AssertPredicate,
    message?: string | Error,
  ): void;
  /**
   * Assert that synchronous `fn` does not throw an error, failing with `message`.
   *
   * @param fn Function expected to return without throwing.
   * @param message Failure message when `fn` throws.
   * @throws {AssertionError} when `fn` throws.
   * @since 0.0.0-alpha.2
   */
  export function doesNotThrow(fn: () => unknown, message: string | Error): void;

  /**
   * Assert that `fn` (or `Promise` `fn`) rejects with an error matching optional `error` predicate.
   *
   * @param fn Async function or `Promise` expected to reject.
   * @param error Optional `RegExp`, constructor, predicate function, or property pattern.
   * @param message Optional failure message or `Error` instance.
   * @returns Promise that resolves when rejection matches or rejects with `AssertionError`.
   * @example
   * ```ts
   * import { rejects } from "node:assert";
   *
   * await rejects(async () => {
   *   throw new RangeError("out of bounds");
   * }, RangeError);
   * ```
   * @example
   * ```ts
   * import { rejects } from "node:assert";
   *
   * await rejects(Promise.reject(new Error("fail")), "Expected rejection");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function rejects(
    fn: (() => Promise<unknown>) | Promise<unknown>,
    error?: AssertPredicate,
    message?: string | Error,
  ): Promise<void>;
  /**
   * Assert that `fn` rejects, failing with `message`.
   *
   * @param fn Async function or `Promise` expected to reject.
   * @param message Failure message when `fn` fulfills.
   * @returns Promise that resolves on rejection or rejects with `AssertionError`.
   * @since 0.0.0-alpha.2
   */
  export function rejects(
    fn: (() => Promise<unknown>) | Promise<unknown>,
    message: string | Error,
  ): Promise<void>;

  /**
   * Assert that `fn` (or `Promise` `fn`) does not reject.
   *
   * @param fn Async function or `Promise` expected to fulfill.
   * @param error Optional error class or `RegExp` that must not be rejected with.
   * @param message Optional failure message or `Error` instance.
   * @returns Promise that resolves when `fn` fulfills or rejects with `AssertionError`.
   * @example
   * ```ts
   * import { doesNotReject } from "node:assert";
   *
   * await doesNotReject(async () => "ok", TypeError);
   * ```
   * @example
   * ```ts
   * import { doesNotReject } from "node:assert";
   *
   * await doesNotReject(Promise.resolve(42), "Should not reject");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function doesNotReject(
    fn: (() => Promise<unknown>) | Promise<unknown>,
    error?: AssertPredicate,
    message?: string | Error,
  ): Promise<void>;
  /**
   * Assert that `fn` does not reject, failing with `message`.
   *
   * @param fn Async function or `Promise` expected to fulfill.
   * @param message Failure message when `fn` rejects.
   * @returns Promise that resolves when `fn` fulfills or rejects with `AssertionError`.
   * @since 0.0.0-alpha.2
   */
  export function doesNotReject(
    fn: (() => Promise<unknown>) | Promise<unknown>,
    message: string | Error,
  ): Promise<void>;

  /**
   * Assert that `string` matches the regular expression `regexp`.
   *
   * @param string String to test.
   * @param regexp Regular expression expected to match.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when `string` is not a string or does not match `regexp`.
   * @example
   * ```ts
   * import { match } from "node:assert";
   *
   * match("vaeljs-0.1", /^vaeljs-/);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function match(string: string, regexp: RegExp, message?: string | Error): void;

  /**
   * Assert that `string` does not match the regular expression `regexp`.
   *
   * @param string String to test.
   * @param regexp Regular expression expected not to match.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when `string` matches `regexp`.
   * @example
   * ```ts
   * import { doesNotMatch } from "node:assert";
   *
   * doesNotMatch("hello", /\d+/);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function doesNotMatch(string: string, regexp: RegExp, message?: string | Error): void;

  /**
   * Assert that `actual` partially deep-strict-equals `expected`.
   *
   * Every own enumerable property of `expected` must match the corresponding
   * property of `actual`; `actual` may carry additional properties. Arrays in
   * `expected` match a prefix of `actual`.
   *
   * @param actual Value under test.
   * @param expected Expected partial shape.
   * @param message Optional failure message or `Error` instance.
   * @throws {AssertionError} when the partial comparison fails.
   * @example
   * ```ts
   * import { partialDeepStrictEqual } from "node:assert";
   *
   * partialDeepStrictEqual({ a: 1, b: 2 }, { a: 1 });
   * ```
   * @since 0.0.0-alpha.23
   */
  export function partialDeepStrictEqual(
    actual: unknown,
    expected: unknown,
    message?: string | Error,
  ): void;

  /**
   * Throw `value` if `value` is not `undefined` and not `null`.
   *
   * @param value Error value to check (typically callback `err`).
   * @example
   * ```ts
   * import { ifError } from "node:assert";
   *
   * ifError(null);
   * ifError(undefined);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function ifError(value: unknown): asserts value is null | undefined;

  /**
   * Unconditionally throw an `AssertionError` (or `message` if it is an `Error`).
   *
   * @param message Optional error message or `Error` instance.
   * @returns Never returns normally.
   * @throws {AssertionError} always (or the passed `Error`).
   * @example
   * ```ts
   * import { fail } from "node:assert";
   *
   * try {
   *   fail("unreachable branch");
   * } catch (err) {
   *   console.log((err as Error).name);
   * }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function fail(message?: string | Error): never;

  /**
   * Strict assertion mode object (`node:assert/strict`).
   *
   * @since 0.0.0-alpha.2
   */
  export const strict: NodeAssert;

  /**
   * Default export: callable `assert` function with all assertion methods attached.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: NodeAssert;
  /**
   * Default export: callable `assert` function with all assertion methods attached.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
