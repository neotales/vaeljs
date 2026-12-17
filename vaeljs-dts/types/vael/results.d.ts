/**
 * Typed `Result` (`Ok | Fail`) values, error boundaries (`tryCatch`,
 * `tryCatchSync`), deterministic generator short-circuiting (`gen`, `step`),
 * and sync/async combinators (`all`, `allSettled`, `partition`).
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * `Result` deliberately defines no `.then` property (`typeof result.then === "undefined"`
 * and `"then" in result === false` because its prototypes are null-prototype)
 * so `async`/`await` never unwraps or conflates a `Result` with a `Promise`,
 * even if `Object.prototype.then` is poisoned. Prefer `isOk`/`isFail` (or
 * `.ok`/`.failed`) for branching; `instanceof Ok`/`Fail` are also unforgeable.
 * Programmer defects (`Panic`) and unexpected throws inside mapping/generator
 * callbacks propagate rather than being captured as `Fail`.
 *
 * @example
 * ```ts
 * import { fail, gen, ok, tryCatchSync } from "vael:results";
 * import { TaggedError } from "vael:error";
 *
 * class ParseError extends TaggedError("ParseError") {}
 *
 * function parsePort(raw: string) {
 *   return tryCatchSync(() => {
 *     const n = Number(raw);
 *     if (!Number.isInteger(n) || n < 1 || n > 65535) {
 *       throw new ParseError({ message: `Invalid port: ${raw}` });
 *     }
 *     return n;
 *   });
 * }
 *
 * const res = gen(function* ($) {
 *   const port = yield* $(parsePort("8080"));
 *   return port === 0 ? fail(new ParseError()) : ok(port);
 * });
 * console.log(res.valueOr(3000));
 * ```
 *
 * @since 0.0.0-alpha.5
 */
declare module "vael:results" {
  /**
   * Go-style tuple representation of a `Result<T, E>`: `[null, T]` on `Ok` or
   * `[E, undefined]` on `Fail`.
   *
   * @since 0.0.0-alpha.5
   */
  export type ResultTuple<T, E> = readonly [null, T] | readonly [E, undefined];

  /**
   * Error thrown when unwrapping a failed `Result` carrying a non-`Error`
   * payload (`.value` or `.valueOrThrow()`) or when `.valueOrThrow(message)`
   * fails.
   *
   * Carries `name = "ResultError"` and `code = "VAEL_RESULTS_FAILED"`.
   *
   * @since 0.0.0-alpha.5
   */
  export class ResultError extends Error {
    /**
     * Construct a `ResultError` with optional message and `cause`.
     *
     * @param message Error message (defaults to `"Result failed"`).
     * @param options Standard `ErrorOptions` (for example `{ cause }`).
     * @throws {TypeError} when `options` is provided and not an object.
     * @example
     * ```ts
     * import { ResultError } from "vael:results";
     *
     * const err = new ResultError("missing config", { cause: "ENOENT" });
     * console.log(err.code, err.cause); // "VAEL_RESULTS_FAILED" "ENOENT"
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(message?: string, options?: ErrorOptions);

    /**
     * Error class name (`"ResultError"`).
     *
     * @since 0.0.0-alpha.5
     */
    override readonly name: "ResultError";

    /**
     * Machine-readable error code (`"VAEL_RESULTS_FAILED"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly code: "VAEL_RESULTS_FAILED";

    /**
     * Discriminant tag (`"ResultError"`), branded as a `TaggedError` so
     * `isTaggedError`, `matchError`, `findCause`, and `formatError` accept it.
     *
     * @since 0.0.0-alpha.5
     */
    readonly _tag: "ResultError";
  }

  /**
   * Exhaustive `{ ok, fail }` handler pair accepted by `Result.match` and
   * `match()`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface MatchHandlers<T, E, R1, R2 = R1> {
    /**
     * Handler invoked when the `Result` is `Ok`.
     *
     * @param value Contained success value.
     * @returns Mapped output value.
     * @since 0.0.0-alpha.5
     */
    readonly ok: (value: T) => R1;

    /**
     * Handler invoked when the `Result` is `Fail`.
     *
     * @param error Contained failure value.
     * @returns Mapped fallback output value.
     * @since 0.0.0-alpha.5
     */
    readonly fail: (error: E) => R2;
  }

  /**
   * Successful `Result` variant wrapping a value of type `T`.
   *
   * Frozen on construction and unforgeable via internal `WeakSet` branding.
   *
   * @since 0.0.0-alpha.5
   */
  export class Ok<T, E = never> {
    /**
     * Construct a frozen `Ok` wrapping `value`.
     *
     * @param value Success payload.
     * @example
     * ```ts
     * import { Ok } from "vael:results";
     *
     * const res = new Ok(42);
     * console.log(res.ok, res.value); // true 42
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(value: T);

    /** Discriminant boolean (`true`). @since 0.0.0-alpha.5 */
    readonly ok: true;

    /** Negated discriminant boolean (`false`). @since 0.0.0-alpha.5 */
    readonly failed: false;

    /** String status discriminant (`"ok"`). @since 0.0.0-alpha.5 */
    readonly status: "ok";

    /** Contained success value. @since 0.0.0-alpha.5 */
    readonly value: T;

    /** Always `undefined` on `Ok`. @since 0.0.0-alpha.5 */
    readonly error: undefined;

    /** Go-style `[null, value]` tuple. @since 0.0.0-alpha.5 */
    readonly tuple: readonly [null, T];

    /**
     * Iterate `[null, value]` for array destructuring (`const [err, val] = res`).
     *
     * @returns Two-element iterator yielding `null` then `value`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * const [err, value] = ok("ready");
     * console.log(err, value); // null "ready"
     * ```
     * @since 0.0.0-alpha.5
     */
    [Symbol.iterator](): IterableIterator<null | T>;

    /**
     * Return the contained `value` (`fallback` is ignored on `Ok`).
     *
     * Functions passed to `valueOr` are invoked as `(error) => fallback` on
     * `Fail`; when `T` itself is a function, wrap it in a thunk
     * `res.valueOr(() => defaultFn)`.
     *
     * @param fallback Fallback value or lazy `(error) => U` factory.
     * @returns The contained `value`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * const port = ok(8080).valueOr(3000);
     * console.log(port); // 8080
     * ```
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * const fn = ok(() => "live").valueOr(() => () => "default");
     * console.log(fn()); // "live"
     * ```
     * @since 0.0.0-alpha.5
     */
    valueOr<U>(
      fallback: ((error: E) => U) | (U extends (...args: any[]) => unknown ? never : U),
    ): T;

    /**
     * Return the contained `value` without throwing.
     *
     * @param messageOrMapError Optional custom `ResultError` message or error mapper invoked if `Fail`.
     * @returns The contained `value`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * console.log(ok("ok").valueOrThrow()); // "ok"
     * ```
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * console.log(ok(42).valueOrThrow("missing number")); // 42
     * ```
     * @since 0.0.0-alpha.5
     */
    valueOrThrow(messageOrMapError?: string | ((error: E) => unknown)): T;

    /**
     * Transform the contained `value` with `fn` and wrap the result in `Ok`.
     *
     * @param fn Mapping function invoked with `value`.
     * @returns New `Result` carrying `fn(value)`.
     * @throws {TypeError} when `fn` is not a function.
     * @throws {Panic} when `fn` throws.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * console.log(ok(21).map((n) => n * 2).valueOr(0)); // 42
     * ```
     * @since 0.0.0-alpha.5
     */
    map<U>(fn: (value: T) => U): Result<U, E>;

    /**
     * Chain a `Result`-returning transformation `fn(value)`.
     *
     * @param fn Mapping function returning a `Result`.
     * @returns The `Result` returned by `fn`.
     * @throws {TypeError} when `fn` is not a function.
     * @throws {Panic} when `fn` throws or returns a non-`Result`.
     * @example
     * ```ts
     * import { fail, ok } from "vael:results";
     *
     * const res = ok(10).flatMap((n) => (n > 0 ? ok(100 / n) : fail(new Error("zero"))));
     * console.log(res.valueOr(0)); // 10
     * ```
     * @since 0.0.0-alpha.5
     */
    flatMap<U, F>(fn: (value: T) => Result<U, F>): Result<U, E | F>;

    /**
     * Chain an async `Result`-returning transformation `fn(value)`.
     *
     * @param fn Async or sync mapping function returning a `Result`.
     * @returns Promise resolving to the `Result` returned by `fn`.
     * @throws {TypeError} when `fn` is not a function.
     * @throws {Panic} when `fn` throws/rejects or resolves to a non-`Result`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * const res = await ok("cfg").flatMapAsync(async (name) => ok(`${name}.toml`));
     * console.log(res.valueOr("")); // "cfg.toml"
     * ```
     * @since 0.0.0-alpha.5
     */
    flatMapAsync<U, F>(
      fn: (value: T) => PromiseLike<Result<U, F>> | Result<U, F>,
    ): Promise<Result<U, E | F>>;

    /**
     * No-op on `Ok`; validates that `fn` is a function and returns `this`.
     *
     * @param fn Error mapping function (invoked only on `Fail`).
     * @returns This `Ok` instance.
     * @throws {TypeError} when `fn` is not a function.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * const res = ok(1).mapError((e) => new Error(String(e)));
     * console.log(res.ok); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    mapError<F>(fn: (error: E) => NonNullable<F>): Result<T, NonNullable<F>>;

    /**
     * No-op on `Ok`; validates that `fn` is a function and returns `this`.
     *
     * @param fn Recovery function (invoked only on `Fail`).
     * @returns This `Ok` instance.
     * @throws {TypeError} when `fn` is not a function.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * const res = ok("cached").recover(() => ok("fallback"));
     * console.log(res.valueOr("")); // "cached"
     * ```
     * @since 0.0.0-alpha.5
     */
    recover<U, F = never>(fn: (error: E) => Result<U, F>): Result<T | U, F>;

    /**
     * Async no-op on `Ok`; validates that `fn` is a function and resolves to `this`.
     *
     * @param fn Async recovery function (invoked only on `Fail`).
     * @returns Promise resolving to this `Ok` instance.
     * @throws {TypeError} when `fn` is not a function.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * const res = await ok("cached").recoverAsync(async () => ok("fallback"));
     * console.log(res.valueOr("")); // "cached"
     * ```
     * @since 0.0.0-alpha.5
     */
    recoverAsync<U, F = never>(
      fn: (error: E) => PromiseLike<Result<U, F>> | Result<U, F>,
    ): Promise<Result<T | U, F>>;

    /**
     * Invoke `handlers.ok(value)` and return its result.
     *
     * @param handlers Exhaustive `{ ok, fail }` handler functions.
     * @returns Return value of `handlers.ok`.
     * @throws {TypeError} when `handlers` is missing `ok` or `fail` functions.
     * @throws {Panic} when `handlers.ok` throws.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * const msg = ok(200).match({
     *   ok: (code) => `status ${code}`,
     *   fail: () => "error",
     * });
     * console.log(msg); // "status 200"
     * ```
     * @since 0.0.0-alpha.5
     */
    match<R1, R2 = R1>(handlers: MatchHandlers<T, E, R1, R2>): R1;

    /**
     * Invoke side-effect `fn(value)` and return `this`.
     *
     * @param fn Side-effect callback invoked with `value`.
     * @returns This `Ok` instance.
     * @throws {TypeError} when `fn` is not a function.
     * @throws {Panic} when `fn` throws.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * const res = ok(7).onOk((v) => console.log("got:", v));
     * console.log(res.ok); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    onOk(fn: (value: T) => void): this;

    /**
     * No-op on `Ok`; validates that `fn` is a function and returns `this`.
     *
     * @param fn Side-effect callback (invoked only on `Fail`).
     * @returns This `Ok` instance.
     * @throws {TypeError} when `fn` is not a function.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * const res = ok(7).onError((e) => console.error(e));
     * console.log(res.ok); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    onError(fn: (error: E) => void): this;

    /**
     * Convert this `Ok` into a fulfilled `Promise` resolving to `value`.
     *
     * @returns Fulfilled `Promise<T>`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * const val = await ok("done").toPromise();
     * console.log(val); // "done"
     * ```
     * @since 0.0.0-alpha.5
     */
    toPromise(): Promise<T>;

    /**
     * Serialize this `Ok` as `{ ok: true, value }`.
     *
     * @returns Plain JSON representation.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     *
     * console.log(JSON.stringify(ok({ id: 1 }))); // '{"ok":true,"value":{"id":1}}'
     * ```
     * @since 0.0.0-alpha.5
     */
    toJSON(): { readonly ok: true; readonly value: T };
  }

  /**
   * Failed `Result` variant wrapping a non-nullish error of type `E`.
   *
   * Frozen on construction and unforgeable via internal `WeakSet` branding.
   *
   * @since 0.0.0-alpha.5
   */
  export class Fail<T = never, E = Error> {
    /**
     * Construct a frozen `Fail` wrapping a non-nullish `error`.
     *
     * @param error Non-nullish error payload.
     * @throws {TypeError} when `error` is `null` or `undefined`.
     * @example
     * ```ts
     * import { Fail } from "vael:results";
     *
     * const res = new Fail(new Error("boom"));
     * console.log(res.failed, res.error.message); // true "boom"
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(error: NonNullable<E>);

    /** Discriminant boolean (`false`). @since 0.0.0-alpha.5 */
    readonly ok: false;

    /** Negated discriminant boolean (`true`). @since 0.0.0-alpha.5 */
    readonly failed: true;

    /** String status discriminant (`"error"`). @since 0.0.0-alpha.5 */
    readonly status: "error";

    /**
     * Accessing `.value` on `Fail` throws the contained `Error` (or wraps
     * non-`Error` payloads in `ResultError`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly value: never;

    /** Contained non-nullish error value. @since 0.0.0-alpha.5 */
    readonly error: E;

    /** Go-style `[error, undefined]` tuple. @since 0.0.0-alpha.5 */
    readonly tuple: readonly [E, undefined];

    /**
     * Iterate `[error, undefined]` for array destructuring (`const [err, val] = res`).
     *
     * @returns Two-element iterator yielding `error` then `undefined`.
     * @example
     * ```ts
     * import { fail } from "vael:results";
     *
     * const [err, value] = fail("ENOENT");
     * console.log(err, value); // "ENOENT" undefined
     * ```
     * @since 0.0.0-alpha.5
     */
    [Symbol.iterator](): IterableIterator<E | undefined>;

    /**
     * Return `fallback` (invoking `fallback(error)` lazily if it is a function).
     *
     * Functions passed to `valueOr` are always invoked as `(error) => fallback`.
     * When `T` itself is a function value, wrap it in a thunk:
     * `res.valueOr(() => defaultFn)`.
     *
     * @param fallback Fallback value or lazy `(error) => U` factory.
     * @returns Fallback value.
     * @throws {Panic} when `fallback` is a function and throws.
     * @example
     * ```ts
     * import { fail } from "vael:results";
     *
     * console.log(fail("not_found").valueOr("default")); // "default"
     * ```
     * @example
     * ```ts
     * import { fail } from "vael:results";
     *
     * const msg = fail(404).valueOr((code) => `fallback(${code})`);
     * console.log(msg); // "fallback(404)"
     * ```
     * @since 0.0.0-alpha.5
     */
    valueOr<U>(
      fallback: ((error: E) => U) | (U extends (...args: any[]) => unknown ? never : U),
    ): U;

    /**
     * Throw the contained error (wrapped in `ResultError` if not an `Error`),
     * a new `ResultError(message, { cause: error })` when a string `message`
     * is provided, or the mapped error returned by `mapError(error)`.
     *
     * @param messageOrMapError Optional custom `ResultError` message or error transformation callback.
     * @throws {Error} unconditionally.
     * @throws {Panic} when `mapError` throws.
     * @example
     * ```ts
     * import { fail } from "vael:results";
     *
     * // Throws ResultError("invalid config", { cause: "BAD_TOML" })
     * fail("BAD_TOML").valueOrThrow("invalid config");
     * ```
     * @example
     * ```ts
     * import { fail } from "vael:results";
     *
     * fail("E_TIMEOUT").valueOrThrow((code) => new RangeError(`Failed: ${code}`));
     * ```
     * @since 0.0.0-alpha.5
     */
    valueOrThrow(messageOrMapError?: string | ((error: E) => unknown)): never;

    /**
     * No-op on `Fail`; validates that `fn` is a function and returns `this`.
     *
     * @param fn Value mapping function (invoked only on `Ok`).
     * @returns This `Fail` instance.
     * @throws {TypeError} when `fn` is not a function.
     * @example
     * ```ts
     * import { fail } from "vael:results";
     *
     * const res = fail("bad").map((n: number) => n + 1);
     * console.log(res.failed); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    map<U>(fn: (value: T) => U): Result<U, E>;

    /**
     * No-op on `Fail`; validates that `fn` is a function and returns `this`.
     *
     * @param fn Chained mapping function (invoked only on `Ok`).
     * @returns This `Fail` instance.
     * @throws {TypeError} when `fn` is not a function.
     * @example
     * ```ts
     * import { fail, ok } from "vael:results";
     *
     * const res = fail("bad").flatMap((n: number) => ok(n + 1));
     * console.log(res.failed); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    flatMap<U, F>(fn: (value: T) => Result<U, F>): Result<U, E | F>;

    /**
     * Async no-op on `Fail`; validates that `fn` is a function and resolves to `this`.
     *
     * @param fn Async chained mapping function (invoked only on `Ok`).
     * @returns Promise resolving to this `Fail` instance.
     * @throws {TypeError} when `fn` is not a function.
     * @example
     * ```ts
     * import { fail, ok } from "vael:results";
     *
     * const res = await fail("bad").flatMapAsync(async () => ok(1));
     * console.log(res.failed); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    flatMapAsync<U, F>(
      fn: (value: T) => PromiseLike<Result<U, F>> | Result<U, F>,
    ): Promise<Result<U, E | F>>;

    /**
     * Transform the contained `error` with `fn` and wrap it in a new `Fail`.
     *
     * @param fn Error mapping function invoked with `error`.
     * @returns New `Result` carrying `fn(error)`.
     * @throws {TypeError} when `fn` is not a function or `fn(error)` is nullish.
     * @throws {Panic} when `fn` throws.
     * @example
     * ```ts
     * import { fail } from "vael:results";
     *
     * const res = fail("ENOENT").mapError((code) => new Error(`File missing: ${code}`));
     * console.log(res.error?.message);
     * ```
     * @since 0.0.0-alpha.5
     */
    mapError<F>(fn: (error: E) => NonNullable<F>): Result<T, NonNullable<F>>;

    /**
     * Recover from this failure by calling `fn(error)` to produce a new `Result`.
     *
     * @param fn Recovery callback returning a `Result`.
     * @returns The `Result` returned by `fn`.
     * @throws {TypeError} when `fn` is not a function.
     * @throws {Panic} when `fn` throws or returns a non-`Result`.
     * @example
     * ```ts
     * import { fail, ok } from "vael:results";
     *
     * const res = fail("not_found").recover(() => ok("default-profile"));
     * console.log(res.valueOr("")); // "default-profile"
     * ```
     * @since 0.0.0-alpha.5
     */
    recover<U, F = never>(fn: (error: E) => Result<U, F>): Result<T | U, F>;

    /**
     * Asynchronously recover from this failure by calling `fn(error)`.
     *
     * @param fn Async or sync recovery callback returning a `Result`.
     * @returns Promise resolving to the `Result` returned by `fn`.
     * @throws {TypeError} when `fn` is not a function.
     * @throws {Panic} when `fn` throws/rejects or resolves to a non-`Result`.
     * @example
     * ```ts
     * import { fail, ok } from "vael:results";
     *
     * const res = await fail("cache_miss").recoverAsync(async () => ok("from-db"));
     * console.log(res.valueOr("")); // "from-db"
     * ```
     * @since 0.0.0-alpha.5
     */
    recoverAsync<U, F = never>(
      fn: (error: E) => PromiseLike<Result<U, F>> | Result<U, F>,
    ): Promise<Result<T | U, F>>;

    /**
     * Invoke `handlers.fail(error)` and return its result.
     *
     * @param handlers Exhaustive `{ ok, fail }` handler functions.
     * @returns Return value of `handlers.fail`.
     * @throws {TypeError} when `handlers` is missing `ok` or `fail` functions.
     * @throws {Panic} when `handlers.fail` throws.
     * @example
     * ```ts
     * import { fail } from "vael:results";
     *
     * const msg = fail("denied").match({
     *   ok: () => "allowed",
     *   fail: (err) => `error: ${err}`,
     * });
     * console.log(msg); // "error: denied"
     * ```
     * @since 0.0.0-alpha.5
     */
    match<R1, R2 = R1>(handlers: MatchHandlers<T, E, R1, R2>): R2;

    /**
     * No-op on `Fail`; validates that `fn` is a function and returns `this`.
     *
     * @param fn Side-effect callback (invoked only on `Ok`).
     * @returns This `Fail` instance.
     * @throws {TypeError} when `fn` is not a function.
     * @example
     * ```ts
     * import { fail } from "vael:results";
     *
     * const res = fail("err").onOk(() => console.log("skipped"));
     * console.log(res.failed); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    onOk(fn: (value: T) => void): this;

    /**
     * Invoke side-effect `fn(error)` and return `this`.
     *
     * @param fn Side-effect callback invoked with `error`.
     * @returns This `Fail` instance.
     * @throws {TypeError} when `fn` is not a function.
     * @throws {Panic} when `fn` throws.
     * @example
     * ```ts
     * import { fail } from "vael:results";
     *
     * const res = fail("EIO").onError((e) => console.error("failed:", e));
     * console.log(res.failed); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    onError(fn: (error: E) => void): this;

    /**
     * Convert this `Fail` into a rejected `Promise` carrying the `Error`
     * (or `ResultError` wrapping non-`Error` payloads).
     *
     * @returns Rejected `Promise<never>`.
     * @throws {Error} rejecting with the contained `Error` (or `ResultError` wrapping non-`Error` payloads).
     * @example
     * ```ts
     * import { fail } from "vael:results";
     *
     * await fail(new Error("bad request")).toPromise().catch((err) => {
     *   console.log(err.message); // "bad request"
     * });
     * ```
     * @since 0.0.0-alpha.5
     */
    toPromise(): Promise<never>;

    /**
     * Serialize this `Fail` as `{ ok: false, error }`. `Error` payloads are
     * serialized through their `toJSON()` or `formatError()` so the message is
     * preserved in structured logs.
     *
     * @returns Plain JSON representation.
     * @example
     * ```ts
     * import { fail } from "vael:results";
     *
     * console.log(JSON.stringify(fail("E_BAD"))); // '{"ok":false,"error":"E_BAD"}'
     * ```
     * @since 0.0.0-alpha.5
     */
    toJSON(): { readonly ok: false; readonly error: E | string | Record<string, unknown> };
  }

  /**
   * Discriminated union representing either success (`Ok<T, E>`) or failure
   * (`Fail<T, E>`).
   *
   * Never implements `.then`, so `await` leaves `Result` values intact.
   *
   * @since 0.0.0-alpha.5
   */
  export type Result<T, E = Error> = Ok<T, E> | Fail<T, E>;

  /**
   * Runtime `Result` base identity supporting `x instanceof Result` via
   * `[Symbol.hasInstance]` and `Result.isResult(x)`.
   *
   * Cannot be instantiated directly; construct variants with `ok()` or `fail()`.
   *
   * @since 0.0.0-alpha.5
   */
  export const Result: {
    readonly prototype: object;

    /**
     * Check whether `value` is an unforgeable `Ok` or `Fail` instance.
     *
     * @param value Candidate value to test.
     * @returns `true` if `value` is a genuine `Result`.
     * @example
     * ```ts
     * import { Result, ok } from "vael:results";
     *
     * console.log(Result.isResult(ok(1))); // true
     * console.log(Result.isResult({ ok: true, value: 1 })); // false
     * ```
     * @since 0.0.0-alpha.5
     */
    isResult(value: unknown): value is Result<unknown, unknown>;

    /**
     * Runtime `instanceof Result` brand check.
     *
     * @param value Candidate value to test.
     * @returns `true` if `value` is a genuine `Result`.
     * @example
     * ```ts
     * import { Result, fail } from "vael:results";
     *
     * console.log(fail("oops") instanceof Result); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    [Symbol.hasInstance](value: unknown): value is Result<unknown, unknown>;
  };

  /**
   * Construct a successful `Ok<void, never>` wrapping `undefined`.
   *
   * @returns Frozen `Ok<void, never>` instance.
   * @example
   * ```ts
   * import { ok } from "vael:results";
   *
   * const done = ok();
   * console.log(done.ok, done.value); // true undefined
   * ```
   * @example
   * ```ts
   * import { ok } from "vael:results";
   *
   * const res = ok({ port: 8080 });
   * console.log(res.value.port); // 8080
   * ```
   * @since 0.0.0-alpha.5
   */
  export function ok(): Ok<void, never>;

  /**
   * Construct a successful `Ok<T, never>` wrapping `value`.
   *
   * @param value Success value to wrap.
   * @returns Frozen `Ok<T, never>` instance.
   * @since 0.0.0-alpha.5
   */
  export function ok<T>(value: T): Ok<T, never>;

  /**
   * Construct a failed `Fail<never, NonNullable<E>>` carrying a non-nullish `error`.
   *
   * @param error Non-nullish error payload.
   * @returns Frozen `Fail<never, NonNullable<E>>` instance.
   * @throws {TypeError} when `error` is `null` or `undefined`.
   * @example
   * ```ts
   * import { fail } from "vael:results";
   *
   * const res = fail(new Error("invalid token"));
   * console.log(res.failed, res.error.message); // true "invalid token"
   * ```
   * @since 0.0.0-alpha.5
   */
  export function fail<E>(error: NonNullable<E>): Fail<never, NonNullable<E>>;

  /**
   * Normalize an unknown thrown value into `Fail<never, Error>`, keeping
   * `Error` instances intact and wrapping non-`Error` values (including
   * `null`/`undefined`) in `UnhandledError`.
   *
   * @param thrown Arbitrary thrown or rejected value.
   * @returns Frozen `Fail` carrying an `Error` instance.
   * @example
   * ```ts
   * import { failFrom } from "vael:results";
   *
   * const res = failFrom("raw string error");
   * console.log(res.error.name, res.error.cause); // "UnhandledError" "raw string error"
   * ```
   * @since 0.0.0-alpha.5
   */
  export function failFrom(thrown: unknown): Fail<never, Error>;

  /**
   * Convert a nullable value into `Ok<T, never>` if non-nullish, or
   * `Fail<never, NonNullable<E>>` by calling `onNull()`.
   *
   * @param value Value that may be `null` or `undefined`.
   * @param onNull Factory producing the non-nullish error when `value == null`.
   * @returns `Ok<T, never>` or `Fail<never, NonNullable<E>>`.
   * @throws {TypeError} when `onNull` is not a function or returns `null`/`undefined`.
   * @example
   * ```ts
   * import { fromNullable } from "vael:results";
   *
   * const rawPort: string | undefined = undefined;
   * const found = fromNullable(rawPort, () => new Error("PORT missing"));
   * console.log(found.valueOr("3000"));
   * ```
   * @since 0.0.0-alpha.5
   */
  export function fromNullable<T, E>(
    value: T | null | undefined,
    onNull: () => NonNullable<E>,
  ): Result<T, NonNullable<E>>;

  /**
   * Convert `value` into `Ok<S, never>` if type-guard `predicate(value)` holds,
   * otherwise `Fail<never, NonNullable<E>>` via `onFalse(value)`.
   *
   * @param value Candidate value to validate.
   * @param predicate Type-guard predicate function.
   * @param onFalse Factory producing the error when `predicate` returns `false`.
   * @returns Narrowed `Result<S, NonNullable<E>>`.
   * @throws {TypeError} when `predicate` or `onFalse` is not a function or `onFalse` returns nullish.
   * @example
   * ```ts
   * import { fromPredicate } from "vael:results";
   *
   * const raw: unknown = "hello";
   * const res = fromPredicate(
   *   raw,
   *   (v): v is string => typeof v === "string",
   *   () => new TypeError("expected string"),
   * );
   * console.log(res.valueOr("")); // "hello"
   * ```
   * @example
   * ```ts
   * import { fromPredicate } from "vael:results";
   *
   * const port = fromPredicate(8080, (n) => n >= 1 && n <= 65535, (n) => `Bad port: ${n}`);
   * console.log(port.ok); // true
   * ```
   * @since 0.0.0-alpha.5
   */
  export function fromPredicate<T, S extends T, E>(
    value: T,
    predicate: (value: T) => value is S,
    onFalse: (value: T) => NonNullable<E>,
  ): Result<S, NonNullable<E>>;

  /**
   * Convert `value` into `Ok<T, never>` if `predicate(value)` holds, otherwise
   * `Fail<never, NonNullable<E>>` via `onFalse(value)`.
   *
   * @param value Candidate value to validate.
   * @param predicate Boolean predicate function.
   * @param onFalse Factory producing the error when `predicate` returns falsy.
   * @returns `Result<T, NonNullable<E>>`.
   * @throws {TypeError} when `predicate` or `onFalse` is not a function or `onFalse` returns nullish.
   * @since 0.0.0-alpha.5
   */
  export function fromPredicate<T, E>(
    value: T,
    predicate: (value: T) => boolean,
    onFalse: (value: T) => NonNullable<E>,
  ): Result<T, NonNullable<E>>;

  /**
   * Check whether `value` is an unforgeable `Ok` or `Fail` `Result` instance.
   *
   * @param value Candidate value to test.
   * @returns `true` if `value` is a genuine `Result`.
   * @example
   * ```ts
   * import { isResult, ok } from "vael:results";
   *
   * console.log(isResult(ok(123))); // true
   * console.log(isResult(null)); // false
   * ```
   * @since 0.0.0-alpha.5
   */
  export function isResult(value: unknown): value is Result<unknown, unknown>;

  /**
   * Narrow a `Result<T, E>` to `Ok<T, E>`.
   *
   * @param result Result to test.
   * @returns `true` if `result` is `Ok`.
   * @example
   * ```ts
   * import { isOk, ok, fail } from "vael:results";
   *
   * const res = Math.random() > 0.5 ? ok(1) : fail("err");
   * if (isOk(res)) {
   *   console.log(res.value);
   * }
   * ```
   * @example
   * ```ts
   * import { isOk, ok } from "vael:results";
   *
   * const maybe: unknown = ok("hi");
   * console.log(isOk(maybe)); // true
   * ```
   * @since 0.0.0-alpha.5
   */
  export function isOk<T, E>(result: Result<T, E>): result is Ok<T, E>;

  /**
   * Check whether an unknown value is an unforgeable `Ok` instance.
   *
   * @param value Candidate value to test.
   * @returns `true` if `value` is `Ok`.
   * @since 0.0.0-alpha.5
   */
  export function isOk(value: unknown): value is Ok<unknown, unknown>;

  /**
   * Narrow a `Result<T, E>` to `Fail<T, E>`.
   *
   * @param result Result to test.
   * @returns `true` if `result` is `Fail`.
   * @example
   * ```ts
   * import { fail, isFail, ok } from "vael:results";
   *
   * const res = Math.random() > 0.5 ? ok(1) : fail("err");
   * if (isFail(res)) {
   *   console.error(res.error);
   * }
   * ```
   * @example
   * ```ts
   * import { fail, isFail } from "vael:results";
   *
   * const maybe: unknown = fail("boom");
   * console.log(isFail(maybe)); // true
   * ```
   * @since 0.0.0-alpha.5
   */
  export function isFail<T, E>(result: Result<T, E>): result is Fail<T, E>;

  /**
   * Check whether an unknown value is an unforgeable `Fail` instance.
   *
   * @param value Candidate value to test.
   * @returns `true` if `value` is `Fail`.
   * @since 0.0.0-alpha.5
   */
  export function isFail(value: unknown): value is Fail<unknown, unknown>;

  /**
   * Exhaustively pattern-match a `Result` with `{ ok, fail }` handlers.
   *
   * @param result Branded `Result` instance to match.
   * @param handlers Exhaustive `{ ok, fail }` callbacks.
   * @returns Value returned by the matching handler.
   * @throws {TypeError} when `result` is not a `Result` or `handlers` is invalid.
   * @throws {Panic} when the invoked handler throws.
   * @example
   * ```ts
   * import { match, ok } from "vael:results";
   *
   * const text = match(ok(42), {
   *   ok: (n) => `value=${n}`,
   *   fail: (e) => `error=${String(e)}`,
   * });
   * console.log(text); // "value=42"
   * ```
   * @since 0.0.0-alpha.5
   */
  export function match<T, E, R1, R2 = R1>(
    result: Result<T, E>,
    handlers: MatchHandlers<T, E, R1, R2>,
  ): R1 | R2;

  /**
   * Async-first error boundary: execute `fn()`, await any returned `PromiseLike`,
   * and convert thrown/rejected values into `Fail<never, UnhandledError>`.
   *
   * `Panic` defects are never caught and always reject through unchanged.
   *
   * The returned `Promise` rejects for invalid arguments (`TypeError`) rather
   * than throwing synchronously. A `Result` returned by `fn` is wrapped as a
   * value (`Ok<Result<...>>`), not flattened; use `flatMap`/`flatMapAsync` to
   * chain `Result`-returning operations.
   *
   * @param fn Sync or async operation to execute. Receives the optional signal
   * from `options.signal` when the options overload is used.
   * @returns Promise resolving to `Ok<Awaited<R>>` or `Fail<never, UnhandledError>`.
   * @throws {Panic} when `fn` throws or rejects with a `Panic`.
   * @example
   * ```ts
   * import { tryCatch } from "vael:results";
   *
   * const res = await tryCatch(async () => JSON.parse('{"ok":true}'));
   * const [err, data] = res.tuple;
   * if (!err) console.log(data.ok);
   * ```
   * @example
   * ```ts
   * import { TaggedError } from "vael:error";
   * import { tryCatch } from "vael:results";
   *
   * class ParseError extends TaggedError("ParseError") {}
   *
   * const res = await tryCatch(
   *   async () => JSON.parse("{"),
   *   (cause) => new ParseError({ message: "Invalid JSON", cause }),
   * );
   * console.log(res.failed); // true
   * ```
   * @since 0.0.0-alpha.5
   */
  export function tryCatch<R>(
    fn: () => R,
  ): Promise<Result<Awaited<R>, import("vael:error").UnhandledError>>;

  /**
   * Async-first error boundary that passes `options.signal` to `fn`.
   *
   * @param fn Operation receiving the supplied `AbortSignalLike` (or `undefined`).
   * @param options Optional cancellation signal forwarded to `fn`.
   * @returns Promise resolving to `Ok<Awaited<R>>` or `Fail<never, UnhandledError>`.
   * @throws {Panic} when `fn` throws or rejects with a `Panic`.
   * @since 0.0.0-alpha.5
   */
  export function tryCatch<R>(
    fn: (signal: import("vael:concurrency").AbortSignalLike | undefined) => R,
    options?: { readonly signal?: import("vael:concurrency").AbortSignalLike },
  ): Promise<Result<Awaited<R>, import("vael:error").UnhandledError>>;

  /**
   * Async-first error boundary with custom `mapError` error mapping.
   *
   * `Panic` defects and throws inside `mapError` propagate as rejected `Panic`.
   *
   * @param fn Sync or async operation to execute.
   * @param mapError Mapper converting thrown/rejected values to non-nullish typed error `NonNullable<E>`.
   * @returns Promise resolving to `Ok<Awaited<R>>` or `Fail<never, NonNullable<E>>`; rejects with `TypeError` for invalid arguments.
   * @throws {Panic} when `fn` throws a `Panic` or `mapError` throws.
   * @since 0.0.0-alpha.5
   */
  export function tryCatch<R, E>(
    fn: () => R,
    mapError: (thrown: unknown) => NonNullable<E>,
  ): Promise<Result<Awaited<R>, NonNullable<E>>>;

  /**
   * Async-first error boundary with custom `mapError` and optional signal.
   *
   * @param fn Operation receiving the supplied `AbortSignalLike` (or `undefined`).
   * @param mapError Mapper converting thrown/rejected values to `NonNullable<E>`.
   * @param options Optional cancellation signal forwarded to `fn`.
   * @returns Promise resolving to `Ok<Awaited<R>>` or `Fail<never, NonNullable<E>>`.
   * @throws {Panic} when `fn` throws a `Panic`, `mapError` throws, or `mapError` returns nullish.
   * @since 0.0.0-alpha.5
   */
  export function tryCatch<R, E>(
    fn: (signal: import("vael:concurrency").AbortSignalLike | undefined) => R,
    mapError: (thrown: unknown) => NonNullable<E>,
    options?: { readonly signal?: import("vael:concurrency").AbortSignalLike },
  ): Promise<Result<Awaited<R>, NonNullable<E>>>;

  /**
   * Synchronous error boundary: execute `fn()` synchronously and convert thrown
   * values into `Fail<never, UnhandledError>`.
   *
   * Rejects `Promise`/`PromiseLike` return values at both compile time and
   * runtime, and propagates `Panic` defects by throwing `Panic`. Invalid
   * arguments throw `TypeError` synchronously. A `Result` returned by `fn` is
   * wrapped as a value (`Ok<Result<...>>`), not flattened.
   *
   * @param fn Synchronous operation to execute (must not return a `PromiseLike`).
   * @returns `Ok<T>` or `Fail<never, UnhandledError>`.
   * @throws {TypeError} when `fn` is not a function.
   * @throws {Panic} when `fn` returns a `PromiseLike` or throws a `Panic`.
   * @example
   * ```ts
   * import { tryCatchSync } from "vael:results";
   *
   * const res = tryCatchSync(() => JSON.parse('{"port":8080}'));
   * console.log(res.valueOr({ port: 3000 }));
   * ```
   * @example
   * ```ts
   * import { TaggedError } from "vael:error";
   * import { tryCatchSync } from "vael:results";
   *
   * class ConfigParseError extends TaggedError("ConfigParseError") {}
   *
   * const res = tryCatchSync(
   *   () => JSON.parse("invalid"),
   *   (cause) => new ConfigParseError({ message: "Bad config", cause }),
   * );
   * console.log(res.error?._tag); // "ConfigParseError"
   * ```
   * @since 0.0.0-alpha.5
   */
  export function tryCatchSync<T>(
    fn: () => T extends PromiseLike<unknown> ? never : T,
  ): Result<T, import("vael:error").UnhandledError>;

  /**
   * Synchronous error boundary with custom `mapError` error mapping.
   *
   * Rejects `Promise`/`PromiseLike` return values at both compile time and
   * runtime, and propagates `Panic` defects and `mapError` throws as `Panic`.
   *
   * @param fn Synchronous operation to execute (must not return a `PromiseLike`).
   * @param mapError Mapper converting thrown values to non-nullish typed error `NonNullable<E>`.
   * @returns `Ok<T>` or `Fail<never, NonNullable<E>>`.
   * @throws {TypeError} when `fn` or `mapError` is not a function, or `mapError` returns nullish.
   * @throws {Panic} when `fn` returns a `PromiseLike`, throws `Panic`, or `mapError` throws.
   * @since 0.0.0-alpha.5
   */
  export function tryCatchSync<T, E>(
    fn: () => T extends PromiseLike<unknown> ? never : T,
    mapError: (thrown: unknown) => NonNullable<E>,
  ): Result<T, NonNullable<E>>;

  const GEN_YIELD_BRAND: unique symbol;

  /**
   * Structural cancellation signal handed to lazy tasks in `all`,
   * `allSettled`, and `partition`. It is not an `instanceof CancellationSignal`;
   * use its `AbortSignalLike`, `onCancel`, and `throwIfAborted` members.
   *
   * @since 0.0.0-alpha.5
   */
  export type ResultTaskSignal = import("vael:concurrency").AbortSignalLike & {
    readonly reason: unknown;
    onCancel(listener: (reason: unknown) => void): () => void;
    throwIfAborted(): void;
  };

  /**
   * Unforgeable short-circuit token yielded internally by `yield* $(result)`
   * inside `gen()`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface GenYield<out E> {
    /**
     * Unforgeable internal brand symbol carrying the yielded error type `E`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly [GEN_YIELD_BRAND]: E;
  }

  /**
   * Callable `$` adapter passed to `gen()` bodies (and exported as `step`).
   *
   * Supports `Result`, branded `TaggedErrorInstance`, and `PromiseLike<Result>`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface StepHelper {
    /**
     * Unwrap a synchronous `Result` or short-circuit directly with a branded
     * `TaggedErrorInstance` inside a `gen` generator.
     *
     * @param input `Result` value to unwrap or `TaggedErrorInstance` to fail with.
     * @returns Generator yielding `GenYield` on failure or returning `T`.
     * @throws {Panic} when `input` is not a `Result`, `TaggedErrorInstance`, or `PromiseLike`.
     * @example
     * ```ts
     * import { TaggedError } from "vael:error";
     * import { gen, ok, step } from "vael:results";
     *
     * class EmptyError extends TaggedError("EmptyError") {}
     *
     * function* requireNonEmpty(s: string) {
     *   if (!s) return yield* step(new EmptyError({ message: "blank" }));
     *   return s;
     * }
     *
     * const res = gen(function* ($) {
     *   const text = yield* requireNonEmpty("vael");
     *   return ok(text.toUpperCase());
     * });
     * console.log(res.valueOr("")); // "VAEL"
     * ```
     * @example
     * ```ts
     * import { gen, ok } from "vael:results";
     *
     * const res = await gen(async function* ($) {
     *   const n = yield* $(Promise.resolve(ok(21)));
     *   return ok(n * 2);
     * });
     * console.log(res.valueOr(0)); // 42
     * ```
     * @since 0.0.0-alpha.5
     */
    <Input extends Result<any, any> | import("vael:error").TaggedErrorInstance>(
      input: Input,
    ): Iterable<
      GenYield<
        | (Input extends Result<unknown, infer E> ? E : never)
        | (Input extends import("vael:error").TaggedErrorInstance ? Input : never)
      >,
      Input extends Result<infer T, unknown> ? T : never,
      unknown
    >;

    /**
     * Await and unwrap a `PromiseLike<Result>`, short-circuiting on `Fail`.
     *
     * @param promise Promise resolving to a `Result`.
     * @returns Async iterable yielding `GenYield<E>` on failure or returning `T`.
     * Single-use and forward-only; not a full `AsyncGenerator` with `return()`/`throw()`.
     * @throws {Panic} when the promise rejects or resolves to a non-`Result`, or when
     * stepped from a synchronous `gen(function* ...)` body.
     * @since 0.0.0-alpha.5
     */
    <T, E>(promise: PromiseLike<Result<T, E>>): AsyncIterable<GenYield<E>, T, unknown>;
  }

  /**
   * Standalone `StepHelper` adapter for helper generators delegated with
   * `yield*` inside `gen()`.
   *
   * @since 0.0.0-alpha.5
   */
  export const step: StepHelper;

  /**
   * Run a synchronous generator (`function* ($)`) with deterministic
   * short-circuiting and resource cleanup (`finally`, `using`).
   *
   * Unhandled throws and non-`step($)` yields trigger `iter.return()` cleanup
   * and throw `Panic`.
   *
   * @param body Generator function receiving the `step` (`$`) adapter and returning a `Result`.
   * @returns Final `Result` combining yielded and returned error types.
   * @throws {TypeError} when `body` is not a function.
   * @throws {Panic} when `body` does not return a generator, yields outside `$`, throws, or returns a non-`Result`.
   * @example
   * ```ts
   * import { fail, gen, ok } from "vael:results";
   *
   * const parse = (s: string) => {
   *   const n = Number(s);
   *   return Number.isFinite(n) ? ok(n) : fail("NAN" as const);
   * };
   *
   * const total = gen(function* ($) {
   *   const a = yield* $(parse("10"));
   *   const b = yield* $(parse("32"));
   *   return ok(a + b);
   * });
   * console.log(total.valueOr(0)); // 42
   * ```
   * @example
   * ```ts
   * import { gen, ok, tryCatch } from "vael:results";
   *
   * const out = await gen(async function* ($) {
   *   const a = yield* $(tryCatch(async () => 20));
   *   const b = yield* $(Promise.resolve(ok(22)));
   *   return ok(a + b);
   * });
   * console.log(out.valueOrThrow()); // 42
   * ```
   * @since 0.0.0-alpha.5
   */
  export function gen<Yield extends GenYield<unknown>, Return extends Result<unknown, unknown>>(
    body: ($: StepHelper) => Generator<Yield, Return, unknown>,
  ): Result<
    Return extends Result<infer T, unknown> ? T : never,
    (Yield extends GenYield<infer YE> ? YE : never) | (Return extends Result<unknown, infer RE> ? RE : never)
  >;

  /**
   * Run an async generator (`async function* ($)`) with deterministic
   * short-circuiting and resource cleanup (`finally`, `using`, `await using`).
   *
   * Unhandled throws/rejections and non-`step($)` yields trigger
   * `await iter.return()` cleanup and reject with `Panic`.
   *
   * @param body Async generator function receiving the `step` (`$`) adapter and returning a `Result`.
   * @returns Promise resolving to the final `Result` combining yielded and returned error types.
   * @throws {TypeError} when `body` is not a function.
   * @throws {Panic} when `body` fails to return an async generator or violates generator invariants.
   * @since 0.0.0-alpha.5
   */
  export function gen<Yield extends GenYield<unknown>, Return extends Result<unknown, unknown>>(
    body: ($: StepHelper) => AsyncGenerator<Yield, Return, unknown>,
  ): Promise<
    Result<
      Return extends Result<infer T, unknown> ? T : never,
      (Yield extends GenYield<infer YE> ? YE : never) | (Return extends Result<unknown, infer RE> ? RE : never)
    >
  >;

  /**
   * Mapped tuple of success values extracted from a tuple of `Result` values.
   *
   * @since 0.0.0-alpha.5
   */
  export type AllOkTuple<T extends readonly Result<unknown, unknown>[]> = {
    -readonly [K in keyof T]: T[K] extends Result<infer V, unknown> ? V : never;
  };

  /**
   * Union of error types extracted from a tuple of `Result` values.
   *
   * @since 0.0.0-alpha.5
   */
  export type AllErrUnion<T extends readonly Result<unknown, unknown>[]> = {
    [K in keyof T]: T[K] extends Result<unknown, infer E> ? E : never;
  }[number];

  /**
   * Lazy async task function accepted by `all`, `allSettled`, and `partition`.
   *
   * @since 0.0.0-alpha.5
   */
  export type AsyncResultTaskFn<T, E> = (
    signal: ResultTaskSignal,
  ) => PromiseLike<Result<T, E>> | Result<T, E>;

  /**
   * Mapped tuple of success values extracted from a tuple of `AsyncResultTaskFn`s.
   *
   * @since 0.0.0-alpha.5
   */
  export type AllFnOkTuple<T extends readonly AsyncResultTaskFn<unknown, unknown>[]> = {
    -readonly [K in keyof T]: T[K] extends AsyncResultTaskFn<infer V, unknown> ? V : never;
  };

  /**
   * Union of error types extracted from a tuple of `AsyncResultTaskFn`s.
   *
   * @since 0.0.0-alpha.5
   */
  export type AllFnErrUnion<T extends readonly AsyncResultTaskFn<unknown, unknown>[]> = {
    [K in keyof T]: T[K] extends AsyncResultTaskFn<unknown, infer E> ? E : never;
  }[number];

  /**
   * Mapped tuple of success values extracted from a tuple of `PromiseLike<Result>`s.
   *
   * @since 0.0.0-alpha.5
   */
  export type AllPromiseOkTuple<T extends readonly PromiseLike<Result<unknown, unknown>>[]> = {
    -readonly [K in keyof T]: T[K] extends PromiseLike<Result<infer V, unknown>> ? V : never;
  };

  /**
   * Union of error types extracted from a tuple of `PromiseLike<Result>`s.
   *
   * @since 0.0.0-alpha.5
   */
  export type AllPromiseErrUnion<T extends readonly PromiseLike<Result<unknown, unknown>>[]> = {
    [K in keyof T]: T[K] extends PromiseLike<Result<unknown, infer E>> ? E : never;
  }[number];

  /**
   * Run a tuple of lazy `Result` task functions concurrently and combine results,
   * short-circuiting and cancelling siblings on the first `Fail`.
   *
   * @param tasks Tuple of lazy task functions returning `Result` or `PromiseLike<Result>`.
   * @param options Optional `concurrency` cap and `signal`. The default
   * `concurrency` is `Infinity` (every lazy task starts immediately); pass a
   * positive integer to bound in-flight work.
   * @returns Promise resolving to `Ok` of tuple values or the first `Fail`.
   * @returns Rejects with `TypeError` when inputs mix tasks and promises or options are invalid.
   * @returns Rejects with `RangeError` when `concurrency` is not a positive integer or `Infinity`.
   * @throws {Panic} rejecting when a task throws/rejects or resolves to a non-`Result`.
   * @example
   * ```ts
   * import { all, ok } from "vael:results";
   *
   * const res = await all([
   *   async () => ok(1),
   *   async () => ok("two"),
   * ], { concurrency: 2 });
   * console.log(res.valueOr([0, ""])); // [1, "two"]
   * ```
   * @example
   * ```ts
   * import { all, ok } from "vael:results";
   *
   * const res = await all({
   *   user: async () => ok({ name: "Ada" }),
   *   roles: async () => ok(["admin"]),
   * });
   * const [err, data] = res.tuple;
   * if (!err) console.log(data.user.name, data.roles);
   * ```
   * @since 0.0.0-alpha.5
   */
  export function all<const T extends readonly AsyncResultTaskFn<unknown, unknown>[]>(
    tasks: T,
    options?: {
      readonly concurrency?: number;
      readonly signal?: import("vael:concurrency").AbortSignalLike;
    },
  ): Promise<Result<AllFnOkTuple<T>, AllFnErrUnion<T>>>;

  /**
   * Run a plain record of lazy `Result` task functions concurrently and combine
   * results, short-circuiting and cancelling siblings on the first `Fail`.
   *
   * @param tasks Plain object mapping keys to lazy task functions.
   * @param options Optional `concurrency` cap and `signal`. Default
   * `concurrency` is `Infinity` (all tasks start immediately).
   * @returns Promise resolving to `Ok` of mapped record values or the first `Fail`.
   * @since 0.0.0-alpha.5
   */
  export function all<const T extends Record<string, AsyncResultTaskFn<unknown, unknown>>>(
    tasks: T,
    options?: {
      readonly concurrency?: number;
      readonly signal?: import("vael:concurrency").AbortSignalLike;
    },
  ): Promise<
    Result<
      { -readonly [K in keyof T]: T[K] extends AsyncResultTaskFn<infer V, unknown> ? V : never },
      { [K in keyof T]: T[K] extends AsyncResultTaskFn<unknown, infer E> ? E : never }[keyof T]
    >
  >;

  /**
   * Run an iterable of lazy `Result` task functions concurrently and combine
   * results, short-circuiting and cancelling siblings on the first `Fail`.
   *
   * @param tasks Iterable of lazy task functions.
   * @param options Optional `concurrency` cap and `signal`. Default
   * `concurrency` is `Infinity` (all tasks start immediately).
   * @returns Promise resolving to `Ok<T[]>` or the first `Fail<never, E>`.
   * @since 0.0.0-alpha.5
   */
  export function all<T, E>(
    tasks: Iterable<AsyncResultTaskFn<T, E>>,
    options?: {
      readonly concurrency?: number;
      readonly signal?: import("vael:concurrency").AbortSignalLike;
    },
  ): Promise<Result<T[], E>>;

  /**
   * Await a tuple of pre-started `PromiseLike<Result>` values, short-circuiting
   * on the first `Fail`.
   *
   * @param promises Tuple of `PromiseLike<Result>` values.
   * @param options Optional cancellation `signal` (`concurrency` is disallowed).
   * @returns Promise resolving to `Ok` of tuple values or the first `Fail`.
   * @since 0.0.0-alpha.5
   */
  export function all<const T extends readonly PromiseLike<Result<unknown, unknown>>[]>(
    promises: T,
    options?: {
      readonly signal?: import("vael:concurrency").AbortSignalLike;
      readonly concurrency?: never;
    },
  ): Promise<Result<AllPromiseOkTuple<T>, AllPromiseErrUnion<T>>>;

  /**
   * Await a plain record of pre-started `PromiseLike<Result>` values,
   * short-circuiting on the first `Fail`.
   *
   * @param promises Plain object mapping keys to `PromiseLike<Result>` values.
   * @param options Optional cancellation `signal` (`concurrency` is disallowed).
   * @returns Promise resolving to `Ok` of mapped record values or the first `Fail`.
   * @since 0.0.0-alpha.5
   */
  export function all<const T extends Record<string, PromiseLike<Result<unknown, unknown>>>>(
    promises: T,
    options?: {
      readonly signal?: import("vael:concurrency").AbortSignalLike;
      readonly concurrency?: never;
    },
  ): Promise<
    Result<
      { -readonly [K in keyof T]: T[K] extends PromiseLike<Result<infer V, unknown>> ? V : never },
      { [K in keyof T]: T[K] extends PromiseLike<Result<unknown, infer E>> ? E : never }[keyof T]
    >
  >;

  /**
   * Await an iterable of pre-started `PromiseLike<Result>` values,
   * short-circuiting on the first `Fail`.
   *
   * @param promises Iterable of `PromiseLike<Result>` values.
   * @param options Optional cancellation `signal` (`concurrency` is disallowed).
   * @returns Promise resolving to `Ok<T[]>` or the first `Fail<never, E>`.
   * @since 0.0.0-alpha.5
   */
  export function all<T, E>(
    promises: Iterable<PromiseLike<Result<T, E>>>,
    options?: {
      readonly signal?: import("vael:concurrency").AbortSignalLike;
      readonly concurrency?: never;
    },
  ): Promise<Result<T[], E>>;

  /**
   * Synchronously combine a tuple or array of `Result` values, short-circuiting
   * on the first `Fail`.
   *
   * @param results Tuple or array of `Result` instances.
   * @returns `Ok` containing the mapped tuple/array of values, or the first `Fail`.
   * @throws {TypeError} when `results` is invalid or contains a non-`Result`.
   * @example
   * ```ts
   * import { allSync, ok } from "vael:results";
   *
   * const res = allSync([ok(1), ok("two")]);
   * console.log(res.valueOr([0, ""])); // [1, "two"]
   * ```
   * @example
   * ```ts
   * import { allSync, fail, ok } from "vael:results";
   *
   * const res = allSync({ host: ok("localhost"), port: fail("MISSING_PORT") });
   * console.log(res.error); // "MISSING_PORT"
   * ```
   * @since 0.0.0-alpha.5
   */
  export function allSync<const T extends readonly Result<unknown, unknown>[]>(
    results: T,
  ): Result<AllOkTuple<T>, AllErrUnion<T>>;

  /**
   * Synchronously combine a plain record of `Result` values, short-circuiting
   * on the first `Fail`.
   *
   * @param results Plain object mapping keys to `Result` instances.
   * @returns `Ok` containing the mapped record of values, or the first `Fail`.
   * @throws {TypeError} when `results` is not a plain record or a property is not a `Result`.
   * @since 0.0.0-alpha.5
   */
  export function allSync<const T extends Record<string, Result<unknown, unknown>>>(
    results: T,
  ): Result<
    { -readonly [K in keyof T]: T[K] extends Result<infer V, unknown> ? V : never },
    { [K in keyof T]: T[K] extends Result<unknown, infer E> ? E : never }[keyof T]
  >;

  /**
   * Synchronously combine an iterable of `Result` values, short-circuiting on
   * the first `Fail`.
   *
   * @param results Iterable of `Result` instances.
   * @returns `Ok<T[]>` or the first `Fail<never, E>`.
   * @throws {TypeError} when `results` is not iterable or contains a non-`Result`.
   * @since 0.0.0-alpha.5
   */
  export function allSync<T, E>(results: Iterable<Result<T, E>>): Result<T[], E>;

  /**
   * Run an iterable of lazy `Result` task functions concurrently without
   * short-circuiting on `Fail`.
   *
   * @param tasks Iterable of lazy task functions.
   * @param options Optional `concurrency` cap and `signal`. Default
   * `concurrency` is `Infinity` (all tasks start immediately).
   * @returns Promise resolving to an array of `Result<T, E>` in input order.
   * @returns Validation failures reject the returned Promise with `TypeError`/`RangeError`.
   * @throws {Panic} rejecting when a task throws or returns a non-`Result`.
   * @example
   * ```ts
   * import { allSettled, fail, ok } from "vael:results";
   *
   * const settled = await allSettled([
   *   async () => ok(1),
   *   async () => fail("E_ITEM"),
   * ], { concurrency: 2 });
   * console.log(settled.map((r) => r.status)); // ["ok", "error"]
   * ```
   * @example
   * ```ts
   * import { allSettled, ok } from "vael:results";
   *
   * const settled = await allSettled([Promise.resolve(ok("a")), Promise.resolve(ok("b"))]);
   * console.log(settled.length); // 2
   * ```
   * @since 0.0.0-alpha.5
   */
  export function allSettled<T, E>(
    tasks: Iterable<AsyncResultTaskFn<T, E>>,
    options?: {
      readonly concurrency?: number;
      readonly signal?: import("vael:concurrency").AbortSignalLike;
    },
  ): Promise<Result<T, E>[]>;

  /**
   * Await an iterable of pre-started `PromiseLike<Result>` values without
   * short-circuiting on `Fail`.
   *
   * @param promises Iterable of `PromiseLike<Result>` values.
   * @param options Optional cancellation `signal` (`concurrency` is disallowed).
   * @returns Promise resolving to an array of `Result<T, E>` in input order.
   * @since 0.0.0-alpha.5
   */
  export function allSettled<T, E>(
    promises: Iterable<PromiseLike<Result<T, E>>>,
    options?: {
      readonly signal?: import("vael:concurrency").AbortSignalLike;
      readonly concurrency?: never;
    },
  ): Promise<Result<T, E>[]>;

  /**
   * Synchronously collect all `Result` entries from an iterable without
   * short-circuiting.
   *
   * @param results Iterable of `Result` instances.
   * @returns Array of `Result<T, E>` entries in input order.
   * @throws {TypeError} when `results` is not iterable or contains a non-`Result`.
   * @example
   * ```ts
   * import { allSettledSync, fail, ok } from "vael:results";
   *
   * const settled = allSettledSync([ok(1), fail("bad")]);
   * console.log(settled.map((r) => r.ok)); // [true, false]
   * ```
   * @since 0.0.0-alpha.5
   */
  export function allSettledSync<T, E>(results: Iterable<Result<T, E>>): Result<T, E>[];

  /**
   * Run an iterable of lazy `Result` task functions concurrently and partition
   * their settled outcomes into `{ ok, errors }`.
   *
   * @param tasks Iterable of lazy task functions.
   * @param options Optional `concurrency` cap and `signal`. Default
   * `concurrency` is `Infinity` (all tasks start immediately).
   * @returns Promise resolving to `{ readonly ok: T[]; readonly errors: E[] }`.
   * @returns Validation failures reject the returned Promise with `TypeError`/`RangeError`.
   * @throws {Panic} rejecting when a task throws or returns a non-`Result`.
   * @example
   * ```ts
   * import { fail, ok, partition } from "vael:results";
   *
   * const { ok: values, errors } = await partition([
   *   async () => ok(1),
   *   async () => fail("bad"),
   * ]);
   * console.log(values, errors); // [1] ["bad"]
   * ```
   * @example
   * ```ts
   * import { ok, partition } from "vael:results";
   *
   * const { ok: values } = await partition([Promise.resolve(ok("x"))]);
   * console.log(values); // ["x"]
   * ```
   * @since 0.0.0-alpha.5
   */
  export function partition<T, E>(
    tasks: Iterable<AsyncResultTaskFn<T, E>>,
    options?: {
      readonly concurrency?: number;
      readonly signal?: import("vael:concurrency").AbortSignalLike;
    },
  ): Promise<{ readonly ok: T[]; readonly errors: E[] }>;

  /**
   * Await an iterable of pre-started `PromiseLike<Result>` values and
   * partition their settled outcomes into `{ ok, errors }`.
   *
   * @param promises Iterable of `PromiseLike<Result>` values.
   * @param options Optional cancellation `signal` (`concurrency` is disallowed).
   * @returns Promise resolving to `{ readonly ok: T[]; readonly errors: E[] }`.
   * @since 0.0.0-alpha.5
   */
  export function partition<T, E>(
    promises: Iterable<PromiseLike<Result<T, E>>>,
    options?: {
      readonly signal?: import("vael:concurrency").AbortSignalLike;
      readonly concurrency?: never;
    },
  ): Promise<{ readonly ok: T[]; readonly errors: E[] }>;

  /**
   * Synchronously partition an iterable of `Result` values into `{ ok, errors }`.
   *
   * @param results Iterable of `Result` instances.
   * @returns Object containing `ok` values and `errors` in input order.
   * @throws {TypeError} when `results` is not iterable or contains a non-`Result`.
   * @example
   * ```ts
   * import { fail, ok, partitionSync } from "vael:results";
   *
   * const { ok: values, errors } = partitionSync([ok(10), fail("E1"), ok(20)]);
   * console.log(values, errors); // [10, 20] ["E1"]
   * ```
   * @since 0.0.0-alpha.5
   */
  export function partitionSync<T, E>(
    results: Iterable<Result<T, E>>,
  ): { readonly ok: T[]; readonly errors: E[] };
}
