/**
 * Structured error modeling, unforgeable `TaggedError` and `Panic` branding,
 * exhaustive `_tag` matching, and bounded cycle-safe cause chain inspection.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Distinguishes typed recoverable domain failures (`TaggedError`, `VaelError`)
 * from unrecoverable defects (`Panic` / `panic()`), so `vael:results`
 * boundaries catch expected failures without swallowing programmer bugs.
 *
 * @example
 * ```ts
 * import {
 *   TaggedError,
 *   findCause,
 *   formatError,
 *   matchError,
 * } from "vael:error";
 *
 * class NotFoundError extends TaggedError("NotFound", { code: "NOT_FOUND" }) {}
 * class PermissionError extends TaggedError("Permission", { code: "EACCES" }) {}
 *
 * type AppError = NotFoundError | PermissionError;
 *
 * function handle(err: AppError): string {
 *   return matchError(err, {
 *     NotFound: (e) => `Missing resource (${e.code}): ${e.message}`,
 *     Permission: (e) => `Access denied: ${e.message}`,
 *   });
 * }
 *
 * const err = new NotFoundError({ message: "Record missing" });
 * console.log(handle(err));
 * console.log(findCause(err, NotFoundError)?.code);
 * console.log(formatError(err));
 * ```
 *
 * @since 0.0.0-alpha.5
 */
declare module "vael:error" {
  /**
   * Built-in error codes raised by `vael:error` and `vael:concurrency`
   * core error classes.
   *
   * @since 0.0.0-alpha.5
   */
  export type CoreErrorCode =
    | "VAEL_ERROR_PANIC"
    | "VAEL_ERROR_UNHANDLED"
    | "VAEL_TIMEOUT"
    | "VAEL_CANCELLED";

  /**
   * Options accepted by `new VaelError(message, options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface VaelErrorOptions {
    /**
     * Machine-readable error code (defaults to `"VAEL_ERROR"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly code?: string;

    /**
     * Underlying error or thrown value stored on `error.cause` and appended
     * to `error.stack`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly cause?: unknown;

    /**
     * Optional documentation or troubleshooting URL attached to the error.
     *
     * @since 0.0.0-alpha.5
     */
    readonly helpUrl?: string;
  }

  /**
   * Options accepted by `VaelError.toJSON()` and `Panic.toJSON()`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface ErrorSerializeOptions {
    /**
     * Redact common credential keys by default, opt out with `false`, or add
     * extra key names with an array (defaults to `true`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly redact?: boolean | readonly string[];

    /**
     * Maximum serialized string length before truncation (defaults to 4096).
     *
     * @since 0.0.0-alpha.5
     */
    readonly maxStringLength?: number;

    /**
     * Include serialized `cause`/`suppressed` payloads (defaults to `true`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly includeCauseData?: boolean;
  }

  /**
   * Base error class for Vael error types with non-enumerable `name`,
   * enumerable `code`, optional `helpUrl`, cause chaining, and cycle-safe
   * `toJSON()`.
   *
   * @since 0.0.0-alpha.5
   */
  export class VaelError extends Error {
    /**
     * Construct a `VaelError` with optional message and metadata.
     *
     * @param message Human-readable error description (defaults to `""`).
     * @param options Optional `code`, `cause`, and `helpUrl` metadata.
     * @throws {TypeError} when `options` is provided and not an object.
     * @example
     * ```ts
     * import { VaelError } from "vael:error";
     *
     * const err = new VaelError("failed to load config", {
     *   code: "VAEL_CONFIG",
     *   helpUrl: "https://vaeljs.com/docs/config",
     * });
     * console.log(err.code, err.helpUrl);
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(message?: string, options?: VaelErrorOptions);

    /**
     * Non-enumerable error class name (`"VaelError"` or subclass tag).
     *
     * @since 0.0.0-alpha.5
     */
    override readonly name: string;

    /**
     * Enumerable machine-readable error code (defaults to `"VAEL_ERROR"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly code: string;

    /**
     * Optional documentation URL associated with this error.
     *
     * @since 0.0.0-alpha.5
     */
    readonly helpUrl?: string;

    /**
     * Serialize the error into a plain cycle-safe JSON-compatible object
     * bounded to depth 8.
     *
     * @returns Plain object containing `name`, `code`, `message`, optional `_tag`, `helpUrl`, extra own fields, and serialized `cause`.
     * @example
     * ```ts
     * import { VaelError } from "vael:error";
     *
     * const err = new VaelError("boom", { code: "E_BOOM" });
     * console.log(JSON.stringify(err));
     * ```
     * @since 0.0.0-alpha.5
     */
    toJSON(options?: ErrorSerializeOptions): Record<string, unknown>;

    /**
     * Format the error as `"Name [CODE]: message"` (omitting `[CODE]` when
     * `code === name`).
     *
     * @returns Formatted single-line error summary.
     * @example
     * ```ts
     * import { VaelError } from "vael:error";
     *
     * const err = new VaelError("connection lost", { code: "E_CONN" });
     * console.log(err.toString()); // "VaelError [E_CONN]: connection lost"
     * ```
     * @since 0.0.0-alpha.5
     */
    toString(): string;
  }

  /**
   * Phantom type-level brand for branded `TaggedError` instances. The runtime
   * brand is a private `WeakSet`, not an exported symbol property.
   *
   * @since 0.0.0-alpha.5
   */
  export interface TaggedErrorBrand<Tag extends string> {
    readonly __taggedErrorBrand: Tag;
  }

  /**
   * Unforgeable metadata shape carried by every branded `TaggedError`
   * instance (`TaggedError(...)`, `UnhandledError`, `TimeoutError`, and
   * `CancelledError`).
   *
   * @since 0.0.0-alpha.5
   */
  export interface TaggedErrorMeta<Tag extends string> {
    /**
     * Phantom type-level brand distinguishing genuine `TaggedError` instances
     * from plain objects spoofing `_tag` (runtime brand is a private `WeakSet`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly __brand: TaggedErrorBrand<Tag>;

    /**
     * Non-writable, non-configurable discriminant tag identifying the error variant.
     *
     * @since 0.0.0-alpha.5
     */
    readonly _tag: Tag;

    /**
     * Machine-readable error code assigned by `defaults.code` or per-instance `props.code`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly code: string;

    /**
     * Optional documentation or troubleshooting URL attached to the error.
     *
     * @since 0.0.0-alpha.5
     */
    readonly helpUrl?: string;
  }

  /**
   * Common instance type satisfied by all branded `TaggedError` instances
   * with discriminant tag `Tag`.
   *
   * @since 0.0.0-alpha.5
   */
  export type TaggedErrorInstance<Tag extends string = string> = VaelError & TaggedErrorMeta<Tag>;

  /**
   * Constructor property payload accepted by a `TaggedError` subclass
   * (`Props` merged with optional `message`, `code`, `cause`, and `helpUrl`).
   *
   * @since 0.0.0-alpha.5
   */
  export type TaggedErrorProps<Props extends object> = Props & {
    /**
     * Human-readable error message (defaults to `tag`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly message?: string;

    /**
     * Per-instance machine-readable error code override.
     *
     * @since 0.0.0-alpha.5
     */
    readonly code?: string;

    /**
     * Underlying error or thrown value stored on `error.cause`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly cause?: unknown;

    /**
     * Per-instance documentation URL override.
     *
     * @since 0.0.0-alpha.5
     */
    readonly helpUrl?: string;
  };

  /**
   * Constructor returned by `TaggedError(tag, defaults)`.
   *
   * Supports subclassing with typed extra fields via
   * `class MyError extends TaggedError("MyError")<{ readonly field: string }> {}`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface TaggedErrorConstructor<Tag extends string> {
    /**
     * Instantiate the tagged error with optional custom fields and metadata.
     *
     * Reserved keys (`_tag`, `name`, `code`, `message`, `cause`, `helpUrl`,
     * `stack`, `__proto__`) are handled or ignored so internal invariants
     * cannot be overwritten.
     *
     * @throws {TypeError} when `props` is provided and not an object.
     * @example
     * ```ts
     * import { TaggedError } from "vael:error";
     *
     * class NotFoundError extends TaggedError("NotFoundError")<{
     *   readonly id: string;
     * }> {}
     *
     * const err = new NotFoundError({ id: "user_1", message: "User not found" });
     * console.log(err._tag, err.id);
     * ```
     * @since 0.0.0-alpha.5
     */
    new <Props extends object = object>(
      ...args: {} extends TaggedErrorProps<Props>
        ? [props?: TaggedErrorProps<Props>]
        : [props: TaggedErrorProps<Props>]
    ): VaelError & TaggedErrorMeta<Tag> & Readonly<Props>;

    /**
     * Discriminant tag string bound to this constructor.
     *
     * @since 0.0.0-alpha.5
     */
    readonly tag: Tag;

    /**
     * Unforgeable runtime brand and `instanceof` guard for this error class.
     *
     * @param value Candidate value to test.
     * @returns `true` if `value` was constructed by this class (or subclass) and branded.
     * @example
     * ```ts
     * import { TaggedError } from "vael:error";
     *
     * class AuthError extends TaggedError("AuthError") {}
     * const err = new AuthError({ message: "Unauthorized" });
     * console.log(AuthError.is(err)); // true
     * console.log(AuthError.is({ _tag: "AuthError" })); // false
     * ```
     * @since 0.0.0-alpha.5
     */
    is<T extends TaggedErrorInstance<Tag>>(
      this: abstract new (...args: any[]) => T,
      value: unknown,
    ): value is T;
  }

  /**
   * Create a base class for discriminated tagged errors with an unforgeable
   * runtime brand, readonly `_tag`, stable `code`, and cause propagation.
   *
   * @param tag Non-empty discriminant `_tag` and default class `name`.
   * @param defaults Optional default `code` and `helpUrl`.
   * @returns Base constructor class with static `tag` and `is(value)`.
   * @throws {TypeError} when `tag` is not a non-empty string or `defaults` is invalid.
   * @example
   * ```ts
   * import { TaggedError } from "vael:error";
   *
   * class ConfigError extends TaggedError("ConfigError", { code: "VAEL_CONFIG_INVALID" })<{
   *   readonly path: string;
   * }> {}
   *
   * const err = new ConfigError({ path: "/etc/app.toml", message: "Bad TOML" });
   * console.log(ConfigError.is(err), err._tag, err.path);
   * ```
   * @example
   * ```ts
   * import { TaggedError } from "vael:error";
   *
   * class DbError extends TaggedError("DbError", {
   *   code: "E_DB",
   *   helpUrl: "https://vaeljs.com/docs/db",
   * }) {}
   *
   * const wrapped = new DbError({ message: "Query failed", cause: new Error("ECONNREFUSED") });
   * console.log(wrapped.code, wrapped.cause);
   * ```
   * @since 0.0.0-alpha.5
   */
  export function TaggedError<Tag extends string>(
    tag: Tag,
    defaults?: { readonly code?: string; readonly helpUrl?: string },
  ): TaggedErrorConstructor<Tag>;

  /**
   * Options accepted by `new Panic(message, options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface PanicOptions {
    /**
     * Underlying error or thrown value that caused the defect.
     *
     * @since 0.0.0-alpha.5
     */
    readonly cause?: unknown;

    /**
     * Secondary value or cleanup error suppressed during unwinding.
     *
     * @since 0.0.0-alpha.5
     */
    readonly suppressed?: unknown;
  }

  /**
   * Unrecoverable defect class representing programming bugs and invariant
   * violations.
   *
   * Deliberately not branded as a `TaggedError`, so typed `Result` error
   * boundaries (`gen`, `step`, `tryCatch`, `tryCatchSync`) propagate `Panic`
   * rather than converting it into `Fail`.
   *
   * @since 0.0.0-alpha.5
   */
  export class Panic extends VaelError {
    /**
     * Construct a `Panic` defect with optional message and cause metadata.
     *
     * @param message Human-readable defect description (defaults to `"Panic"`).
     * @param options Optional `cause` and `suppressed` fields.
     * @throws {TypeError} when `options` is provided and not an object.
     * @example
     * ```ts
     * import { Panic } from "vael:error";
     *
     * const defect = new Panic("unreachable state", { cause: new Error("invariant") });
     * console.log(defect.code, defect._tag); // "VAEL_ERROR_PANIC" "Panic"
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(message?: string, options?: PanicOptions);

    /**
     * Unforgeable runtime brand check for `Panic` instances.
     *
     * @param value Candidate value to test.
     * @returns `true` if `value` is a genuine `Panic` instance.
     * @example
     * ```ts
     * import { Panic } from "vael:error";
     *
     * console.log(Panic.is(new Panic("bug"))); // true
     * console.log(Panic.is({ _tag: "Panic" })); // false
     * ```
     * @since 0.0.0-alpha.5
     */
    static is(value: unknown): value is Panic;

    /**
     * Error class name (`"Panic"`).
     *
     * @since 0.0.0-alpha.5
     */
    override readonly name: "Panic";

    /**
     * Discriminant tag (`"Panic"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly _tag: "Panic";

    /**
     * Machine-readable error code (`"VAEL_ERROR_PANIC"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly code: "VAEL_ERROR_PANIC";

    /**
     * Secondary value or cleanup error suppressed during unwinding, if any.
     *
     * @since 0.0.0-alpha.5
     */
    readonly suppressed?: unknown;

    /**
     * Serialize the panic into a plain cycle-safe JSON-compatible object.
     *
     * @returns Plain object containing `name`, `_tag`, `code`, `message`, and optional `suppressed`/`cause`.
     * @example
     * ```ts
     * import { Panic } from "vael:error";
     *
     * const defect = new Panic("bad invariant");
     * console.log(defect.toJSON().code); // "VAEL_ERROR_PANIC"
     * ```
     * @since 0.0.0-alpha.5
     */
    toJSON(options?: ErrorSerializeOptions): Record<string, unknown>;

    /**
     * Format the panic as `"Panic [VAEL_ERROR_PANIC]: message"`.
     *
     * @returns Formatted panic summary.
     * @example
     * ```ts
     * import { Panic } from "vael:error";
     *
     * console.log(new Panic("corrupt state").toString());
     * ```
     * @since 0.0.0-alpha.5
     */
    toString(): string;
  }

  /**
   * Throw an unrecoverable `Panic` defect with `message` and optional `cause`.
   *
   * @param message Defect description (defaults to `"Panic"`).
   * @param cause Optional underlying cause stored on `panic.cause`.
   * @throws {Panic} unconditionally.
   * @example
   * ```ts
   * import { panic } from "vael:error";
   *
   * function assertPositive(n: number): number {
   *   if (n <= 0) panic("expected positive integer");
   *   return n;
   * }
   * ```
   * @since 0.0.0-alpha.5
   */
  export function panic(message?: string, cause?: unknown): never;

  /**
   * Check whether `value` is an unforgeable `Panic` instance.
   *
   * Plain objects spoofing `{ _tag: "Panic" }` return `false`.
   *
   * @param value Candidate value to test.
   * @returns `true` if `value` is a genuine `Panic` instance.
   * @example
   * ```ts
   * import { Panic, isPanic } from "vael:error";
   *
   * console.log(isPanic(new Panic("bug"))); // true
   * console.log(isPanic(new Error("normal"))); // false
   * ```
   * @since 0.0.0-alpha.5
   */
  export function isPanic(value: unknown): value is Panic;

  /**
   * Branded `TaggedError` wrapping an unknown thrown value captured by
   * `tryCatch`, `tryCatchSync`, or `failFrom`.
   *
   * Carries `_tag = "UnhandledError"`, `name = "UnhandledError"`, and
   * `code = "VAEL_ERROR_UNHANDLED"`.
   *
   * @since 0.0.0-alpha.5
   */
  export class UnhandledError extends VaelError {
    /**
     * Phantom type-level brand marking `UnhandledError` as a `TaggedError`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly __brand: TaggedErrorBrand<"UnhandledError">;

    /**
     * Discriminant tag string (`"UnhandledError"`).
     *
     * @since 0.0.0-alpha.5
     */
    static readonly tag: "UnhandledError";

    /**
     * Unforgeable runtime brand guard for `UnhandledError`.
     *
     * @param value Candidate value to test.
     * @returns `true` if `value` is a genuine `UnhandledError` instance.
     * @example
     * ```ts
     * import { UnhandledError } from "vael:error";
     *
     * const err = new UnhandledError("unexpected string throw");
     * console.log(UnhandledError.is(err)); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    static is(value: unknown): value is UnhandledError;

    /**
     * Wrap an unknown thrown `cause` with an optional message override.
     *
     * @param cause Unknown thrown value stored on `error.cause`.
     * @param message Optional custom message (defaults to `cause.message` or summary).
     * @example
     * ```ts
     * import { UnhandledError } from "vael:error";
     *
     * const err = new UnhandledError({ reason: "boom" }, "Task crashed");
     * console.log(err.code, err.cause); // "VAEL_ERROR_UNHANDLED" { reason: "boom" }
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(cause: unknown, message?: string);

    /**
     * Error class name (`"UnhandledError"`).
     *
     * @since 0.0.0-alpha.5
     */
    override readonly name: "UnhandledError";

    /**
     * Discriminant tag (`"UnhandledError"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly _tag: "UnhandledError";

    /**
     * Machine-readable error code (`"VAEL_ERROR_UNHANDLED"`).
     *
     * @since 0.0.0-alpha.5
     */
    override readonly code: "VAEL_ERROR_UNHANDLED";

    /**
     * Underlying thrown value captured by this `UnhandledError`.
     *
     * @since 0.0.0-alpha.5
     */
    override readonly cause: unknown;
  }

  /**
   * Options accepted by `new TimeoutError(options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface TimeoutErrorOptions {
    /**
     * Elapsed timeout duration in milliseconds (must be finite and `>= 0`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly timeoutMs: number;

    /**
     * Optional custom error message (defaults to `"Operation timed out after <timeoutMs>ms"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly message?: string;

    /**
     * Optional underlying cause stored on `error.cause`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly cause?: unknown;
  }

  /**
   * Branded `TaggedError` raised when an operation exceeds its timeout.
   *
   * Carries `_tag = "TimeoutError"`, `name = "TimeoutError"`, and
   * `code = "VAEL_TIMEOUT"`.
   *
   * @since 0.0.0-alpha.5
   */
  export class TimeoutError extends VaelError {
    /**
     * Phantom type-level brand marking `TimeoutError` as a `TaggedError`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly __brand: TaggedErrorBrand<"TimeoutError">;

    /**
     * Discriminant tag string (`"TimeoutError"`).
     *
     * @since 0.0.0-alpha.5
     */
    static readonly tag: "TimeoutError";

    /**
     * Unforgeable runtime brand guard for `TimeoutError`.
     *
     * @param value Candidate value to test.
     * @returns `true` if `value` is a genuine `TimeoutError` instance.
     * @example
     * ```ts
     * import { TimeoutError } from "vael:error";
     *
     * const err = new TimeoutError({ timeoutMs: 500 });
     * console.log(TimeoutError.is(err)); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    static is(value: unknown): value is TimeoutError;

    /**
     * Construct a `TimeoutError` with `timeoutMs` and optional message/cause.
     *
     * @param options Required timeout configuration containing `timeoutMs`.
     * @throws {TypeError} when `options` is not an object or `timeoutMs` is not a number.
     * @throws {RangeError} when `timeoutMs` is negative or non-finite.
     * @example
     * ```ts
     * import { TimeoutError } from "vael:error";
     *
     * const err = new TimeoutError({ timeoutMs: 250, message: "RPC timed out" });
     * console.log(err.code, err.timeoutMs); // "VAEL_TIMEOUT" 250
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(options: TimeoutErrorOptions);

    /**
     * Error class name (`"TimeoutError"`).
     *
     * @since 0.0.0-alpha.5
     */
    override readonly name: "TimeoutError";

    /**
     * Discriminant tag (`"TimeoutError"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly _tag: "TimeoutError";

    /**
     * Machine-readable error code (`"VAEL_TIMEOUT"`).
     *
     * @since 0.0.0-alpha.5
     */
    override readonly code: "VAEL_TIMEOUT";

    /**
     * Timeout duration in milliseconds.
     *
     * @since 0.0.0-alpha.5
     */
    readonly timeoutMs: number;
  }

  /**
   * Options accepted by `new CancelledError(options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface CancelledErrorOptions {
    /**
     * Cancellation reason propagated from a signal or caller.
     *
     * @since 0.0.0-alpha.5
     */
    readonly reason?: unknown;

    /**
     * Optional custom error message (defaults to `reason.message`, string `reason`, or `"Operation cancelled"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly message?: string;

    /**
     * Optional underlying cause stored on `error.cause`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly cause?: unknown;
  }

  /**
   * Branded `TaggedError` raised when a cancellable operation is aborted.
   *
   * Carries `_tag = "CancelledError"`, `name = "CancelledError"`, and
   * `code = "VAEL_CANCELLED"`.
   *
   * @since 0.0.0-alpha.5
   */
  export class CancelledError extends VaelError {
    /**
     * Phantom type-level brand marking `CancelledError` as a `TaggedError`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly __brand: TaggedErrorBrand<"CancelledError">;

    /**
     * Discriminant tag string (`"CancelledError"`).
     *
     * @since 0.0.0-alpha.5
     */
    static readonly tag: "CancelledError";

    /**
     * Unforgeable runtime brand guard for `CancelledError`.
     *
     * @param value Candidate value to test.
     * @returns `true` if `value` is a genuine `CancelledError` instance.
     * @example
     * ```ts
     * import { CancelledError } from "vael:error";
     *
     * const err = new CancelledError({ reason: "shutdown" });
     * console.log(CancelledError.is(err)); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    static is(value: unknown): value is CancelledError;

    /**
     * Construct a `CancelledError` with optional `reason`, `message`, and `cause`.
     *
     * @param options Optional cancellation metadata.
     * @throws {TypeError} when `options` is provided and not an object.
     * @example
     * ```ts
     * import { CancelledError } from "vael:error";
     *
     * const err = new CancelledError({ reason: "user_aborted" });
     * console.log(err.code, err.reason); // "VAEL_CANCELLED" "user_aborted"
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(options?: CancelledErrorOptions);

    /**
     * Error class name (`"CancelledError"`).
     *
     * @since 0.0.0-alpha.5
     */
    override readonly name: "CancelledError";

    /**
     * Discriminant tag (`"CancelledError"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly _tag: "CancelledError";

    /**
     * Machine-readable error code (`"VAEL_CANCELLED"`).
     *
     * @since 0.0.0-alpha.5
     */
    override readonly code: "VAEL_CANCELLED";

    /**
     * Cancellation reason attached at construction, if provided.
     *
     * @since 0.0.0-alpha.5
     */
    readonly reason?: unknown;
  }

  /**
   * Check whether `value` is an unforgeable branded `TaggedError` instance.
   *
   * @param value Candidate value to test.
   * @returns `true` if `value` is a branded `TaggedError`.
   * @example
   * ```ts
   * import { TimeoutError, isTaggedError } from "vael:error";
   *
   * const err: unknown = new TimeoutError({ timeoutMs: 100 });
   * if (isTaggedError(err)) {
   *   console.log(err._tag, err.code);
   * }
   * ```
   * @example
   * ```ts
   * import { TimeoutError, isTaggedError } from "vael:error";
   *
   * const err: unknown = new TimeoutError({ timeoutMs: 100 });
   * console.log(isTaggedError(err, "TimeoutError")); // true
   * console.log(isTaggedError({ _tag: "TimeoutError" })); // false
   * ```
   * @since 0.0.0-alpha.5
   */
  export function isTaggedError(value: unknown): value is TaggedErrorInstance<string>;

  /**
   * Check whether `value` is an unforgeable branded `TaggedError` instance
   * matching `tag`.
   *
   * @param value Candidate value to test.
   * @param tag Expected `_tag` discriminant string.
   * @returns `true` if `value` is a branded `TaggedError` with `_tag === tag`.
   * @throws {TypeError} when `tag` is provided and not a string.
   * @since 0.0.0-alpha.5
   */
  export function isTaggedError<Tag extends string>(
    value: unknown,
    tag: Tag,
  ): value is TaggedErrorInstance<Tag>;

  /**
   * Check whether `value` is a non-null object carrying a string `code` property.
   *
   * @param value Candidate error or object to test.
   * @returns `true` if `value` is an object with `typeof value.code === "string"`.
   * @example
   * ```ts
   * import { VaelError, hasCode } from "vael:error";
   *
   * const err: unknown = new VaelError("denied", { code: "EACCES" });
   * if (hasCode(err)) {
   *   console.log(err.code); // "EACCES"
   * }
   * ```
   * @example
   * ```ts
   * import { VaelError, hasCode } from "vael:error";
   *
   * const err: unknown = new VaelError("denied", { code: "EACCES" });
   * console.log(hasCode(err, "EACCES")); // true
   * ```
   * @since 0.0.0-alpha.5
   */
  export function hasCode(value: unknown): value is { readonly code: string };

  /**
   * Check whether `value` is a non-null object whose `code` equals `code`.
   *
   * @param value Candidate error or object to test.
   * @param code Exact string `code` to match.
   * @returns `true` if `value.code === code`.
   * @throws {TypeError} when `code` is provided and not a string.
   * @since 0.0.0-alpha.5
   */
  export function hasCode<Code extends string>(
    value: unknown,
    code: Code,
  ): value is { readonly code: Code };

  /**
   * Exhaustively match a branded `TaggedError` union by `_tag`.
   *
   * @param error Branded `TaggedError` instance to dispatch on.
   * @param handlers Exhaustive map from each `_tag` variant to its handler.
   * @returns Value returned by the matching handler.
   * @throws {TypeError} when `handlers` is not an object.
   * @throws {Panic} when `error` is unbranded or `handlers[error._tag]` is missing.
   * @example
   * ```ts
   * import { TaggedError, matchError } from "vael:error";
   *
   * class NotFound extends TaggedError("NotFound") {}
   * class Forbidden extends TaggedError("Forbidden") {}
   * type ApiError = NotFound | Forbidden;
   *
   * function toHttpStatus(err: ApiError): number {
   *   return matchError(err, {
   *     NotFound: () => 404,
   *     Forbidden: () => 403,
   *   });
   * }
   * ```
   * @example
   * ```ts
   * import { CancelledError, TimeoutError, matchError } from "vael:error";
   *
   * const err = new TimeoutError({ timeoutMs: 200 }) as TimeoutError | CancelledError;
   * const summary = matchError(err, {
   *   TimeoutError: (e) => `timed out at ${e.timeoutMs}ms`,
   *   CancelledError: (e) => `cancelled: ${String(e.reason ?? "none")}`,
   * });
   * console.log(summary);
   * ```
   * @since 0.0.0-alpha.5
   */
  export function matchError<E extends { readonly _tag: string }, R>(
    error: E,
    handlers: { readonly [K in E["_tag"]]: (err: Extract<E, { readonly _tag: K }>) => R },
  ): R;

  /**
   * Extract keys of a partial handler map `H` whose value type does not include
   * `undefined`, so `matchErrorPartial` excludes only genuinely handled tags
   * from its fallback parameter.
   *
   * @since 0.0.0-alpha.5
   */
  export type DefinedHandlerKeys<H> = {
    [K in keyof H]-?: undefined extends H[K] ? never : K;
  }[keyof H];

  /**
   * Extract the return type of a handler function `F` (or `never` when `F` is
   * `undefined`).
   *
   * @since 0.0.0-alpha.5
   */
  export type HandlerReturn<F> = F extends (...args: any[]) => infer R ? R : never;

  /**
   * Partially match a branded `TaggedError` union by `_tag`, invoking
   * `onFallback` when no handler is provided for `error._tag`.
   *
   * @param error Branded `TaggedError` instance to dispatch on.
   * @param handlers Partial map from `_tag` variants to handlers.
   * @param onFallback Fallback handler invoked for unhandled variants.
   * @returns Value returned by the matching handler or `onFallback`.
   * @throws {TypeError} when `handlers` is not an object, `onFallback` is not a function, or a defined handler is not a function.
   * @throws {Panic} when `error` is not a branded `TaggedError` instance.
   * @example
   * ```ts
   * import { CancelledError, TimeoutError, UnhandledError, matchErrorPartial } from "vael:error";
   *
   * type OpError = TimeoutError | CancelledError | UnhandledError;
   * const err = new CancelledError({ reason: "abort" }) as OpError;
   * const msg = matchErrorPartial(
   *   err,
   *   { TimeoutError: (e) => `timeout ${e.timeoutMs}ms` },
   *   (other) => `other: ${other._tag}`,
   * );
   * console.log(msg);
   * ```
   * @since 0.0.0-alpha.5
   */
  export function matchErrorPartial<
    E extends { readonly _tag: string },
    const H extends {
      readonly [K in E["_tag"]]?: (err: Extract<E, { readonly _tag: K }>) => unknown;
    },
    FallbackResult,
  >(
    error: E,
    handlers: H,
    onFallback: (err: Exclude<E, { readonly _tag: DefinedHandlerKeys<H> }>) => FallbackResult,
  ): { [K in keyof H]-?: HandlerReturn<H[K]> }[keyof H] | FallbackResult;

  /**
   * Collect the breadth-first, depth-bounded, cycle-safe cause chain starting
   * at `error`.
   *
   * Traverses `.cause`, `CancelledError.reason`, `SuppressedError` (`.error`
   * and `.suppressed`), `Panic.suppressed`, and `AggregateError.errors`, capped
   * at 256 nodes. `null`/`undefined` return `[]` before validating `maxDepth`.
   *
   * @param error Root error or value (returns `[]` for `null` or `undefined`).
   * @param maxDepth Maximum traversal depth (non-negative integer, defaults to `32`).
   * @returns Readonly array of unique reachable error/cause nodes in breadth-first order.
   * @throws {TypeError} when `maxDepth` is not a number (or is `NaN`).
   * @throws {RangeError} when `maxDepth` is negative or not an integer.
   * @example
   * ```ts
   * import { causeChain } from "vael:error";
   *
   * const root = new Error("disk full");
   * const top = new Error("write failed", { cause: root });
   * console.log(causeChain(top).length); // 2
   * ```
   * @since 0.0.0-alpha.5
   */
  export function causeChain(error: unknown, maxDepth?: number): readonly unknown[];

  /**
   * Walk `causeChain(error)` and return the first entry matching an `Error` or
   * `TaggedError` constructor.
   *
   * Uses unforgeable `.is()` matching for `Panic` and `VaelError`/`TaggedError`
   * constructors, and `instanceof` for other `Error` constructors.
   *
   * @param error Root error or value to inspect.
   * @param matcher Error or `TaggedError` constructor to match.
   * @returns First matching cause node, or `undefined` if none match.
   * @throws {TypeError} when `matcher` is not a function.
   * @example
   * ```ts
   * import { TimeoutError, VaelError, findCause } from "vael:error";
   *
   * const inner = new TimeoutError({ timeoutMs: 500 });
   * const outer = new VaelError("request failed", { cause: inner });
   * console.log(findCause(outer, TimeoutError)?.timeoutMs); // 500
   * ```
   * @example
   * ```ts
   * import { findCause, hasCode } from "vael:error";
   *
   * const err = new Error("wrapper", { cause: Object.assign(new Error("io"), { code: "EIO" }) });
   * const found = findCause(err, (node) => hasCode(node, "EIO"));
   * console.log(found?.code); // "EIO"
   * ```
   * @since 0.0.0-alpha.5
   */
  export function findCause<T>(
    error: unknown,
    matcher: abstract new (...args: any[]) => T,
  ): T | undefined;

  /**
   * Walk `causeChain(error)` and return the first entry satisfying a type-guard
   * predicate.
   *
   * @param error Root error or value to inspect.
   * @param matcher Type-guard predicate tested against each cause node.
   * @returns First matching cause node narrowed to `T`, or `undefined`.
   * @throws {TypeError} when `matcher` is not a function.
   * @since 0.0.0-alpha.5
   */
  export function findCause<T>(
    error: unknown,
    matcher: (err: unknown) => err is T,
  ): T | undefined;

  /**
   * Walk `causeChain(error)` and return the first entry matching a boolean
   * predicate.
   *
   * @param error Root error or value to inspect.
   * @param matcher Predicate function tested against each cause node.
   * @returns First matching cause node, or `undefined` if none match.
   * @throws {TypeError} when `matcher` is not a function.
   * @since 0.0.0-alpha.5
   */
  export function findCause(
    error: unknown,
    matcher: (err: unknown) => boolean,
  ): unknown;

  /**
   * Options accepted by `formatError(error, options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface FormatErrorOptions {
    /**
     * Include `.stack` traces for each node in the cause chain (defaults to `false`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly includeStack?: boolean;

    /**
     * Strip internal runtime frames from included stacks (defaults to `false`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly cleanStack?: boolean;

    /**
     * Maximum cause-chain depth to format (defaults to `32`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly maxDepth?: number;

    /**
     * Redact common credential keys by default, opt out with `false`, or add
     * extra key names with an array (defaults to `true`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly redact?: boolean | readonly string[];

    /**
     * Maximum string length to render before truncation (defaults to 4096).
     *
     * @since 0.0.0-alpha.5
     */
    readonly maxStringLength?: number;

    /**
     * Include serialized `cause` payload summaries (defaults to `true`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly includeCauseData?: boolean;
  }

  /**
   * Format an error and its bounded cause chain into human-readable multi-line
   * text with `Caused by`/`Suppressed`/`Parallel`/`Reason` edge labels and any
   * `helpUrl` line.
   *
   * @param error Error or arbitrary value to format.
   * @param options Optional formatting configuration (`includeStack`, `maxDepth`).
   * @returns Formatted diagnostic string.
   * @throws {TypeError} when `options` is invalid or `maxDepth` is not a number.
   * @throws {RangeError} when `maxDepth` is negative or not an integer.
   * @example
   * ```ts
   * import { VaelError, formatError } from "vael:error";
   *
   * const root = new VaelError("ECONNRESET", { code: "E_NET" });
   * const outer = new VaelError("request failed", { cause: root });
   * console.log(formatError(outer, { includeStack: false }));
   * ```
   * @since 0.0.0-alpha.5
   */
  export function formatError(error: unknown, options?: FormatErrorOptions): string;
}
