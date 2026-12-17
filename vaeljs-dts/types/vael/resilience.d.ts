/**
 * Composable fault-tolerance primitives (`Policy`, `Pipeline`), retry loops
 * (`retry`, `retrySync`, `Delay`), circuit breakers (`CircuitBreaker`),
 * bulkheads (`Bulkhead`), rate limiters (`RateLimiter`), and deterministic
 * clocks (`SystemClock`, `ManualClock`).
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Policy state is isolate-local (never shared across isolates). Operations in
 * `Pipeline.execute()` / `Pipeline.executeSync()` and `retry()` / `retrySync()`
 * return `Result` values rather than throwing expected failures.
 *
 * @example
 * ```ts
 * import { ok, fail } from "vael:results";
 * import {
 *   CircuitBreaker,
 *   Delay,
 *   Pipeline,
 *   Policy,
 *   outcomeToResult,
 * } from "vael:resilience";
 *
 * const breaker = new CircuitBreaker({ threshold: 3, breakForMs: 5000 });
 * const pipeline = new Pipeline([
 *   Policy.timeout(1000),
 *   Policy.retry({ maxAttempts: 3, delay: Delay.exponential({ baseMs: 25, maxMs: 250 }) }),
 *   Policy.breaker(breaker),
 * ]);
 *
 * const outcome = await pipeline.execute(async (signal) => {
 *   if (signal.aborted) return fail("aborted");
 *   return ok("ready");
 * }, { idempotent: true });
 *
 * const res = outcomeToResult(outcome);
 * console.log(res.valueOr("unavailable"));
 * ```
 *
 * @since 0.0.0-alpha.5
 */
declare module "vael:resilience" {
  /**
   * Machine-readable error codes raised on `ResilienceError.code`.
   *
   * @since 0.0.0-alpha.5
   */
  export type ResilienceErrorCode =
    | "VAEL_RESILIENCE_INVALID_POLICY"
    | "VAEL_RESILIENCE_REJECTED";

  /**
   * Lifecycle and rejection reason tags reported on `Outcome` (`kind: "rejected"`),
   * `ResilienceError.reason`, and `ResilienceEvent.reason`.
   *
   * @since 0.0.0-alpha.5
   */
  export type ResilienceReason =
    | "completed"
    | "handled_failure"
    | "unhandled_failure"
    | "caller_cancelled"
    | "deadline"
    | "breaker_open"
    | "breaker_closed"
    | "breaker_half_open"
    | "bulkhead_full"
    | "rate_limited"
    | "not_idempotent"
    | "async_only"
    | "retry"
    | "hedge"
    | "fallback";

  /**
   * Classification assigned to a failure, timeout, or rejection by `classify`.
   *
   * `"handled"` failures trigger retries, fallback, and circuit-breaker
   * failure counting; `"unhandled"` failures bypass those policies.
   *
   * @since 0.0.0-alpha.5
   */
  export type FailureClass = "handled" | "unhandled";

  /**
   * Current state of a `CircuitBreaker`.
   *
   * @since 0.0.0-alpha.5
   */
  export type BreakerState = "closed" | "open" | "half_open";

  /**
   * Options accepted by `new ResilienceError(code, message, options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface ResilienceErrorOptions {
    /**
     * Optional rejection reason associated with `VAEL_RESILIENCE_REJECTED`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly reason?: ResilienceReason;

    /**
     * Underlying error or thrown value stored on `error.cause`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly cause?: unknown;
  }

  /**
   * Error raised by `vael:resilience` for invalid policy configuration or
   * rejected execution outcomes (`breaker_open`, `bulkhead_full`, etc.).
   *
   * @since 0.0.0-alpha.5
   */
  export class ResilienceError extends Error {
    /**
     * Construct a `ResilienceError` with `code`, optional `message`, and
     * optional metadata.
     *
     * @param code Machine-readable error code.
     * @param message Human-readable error message (defaults to `code`).
     * @param options Optional `cause` and `reason`.
     * @throws {TypeError} when `code` is not a non-empty string or `options` is invalid.
     * @example
     * ```ts
     * import { ResilienceError } from "vael:resilience";
     *
     * const err = new ResilienceError("VAEL_RESILIENCE_REJECTED", "breaker open", {
     *   reason: "breaker_open",
     * });
     * console.log(err.code, err.reason); // "VAEL_RESILIENCE_REJECTED" "breaker_open"
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(
      code: ResilienceErrorCode,
      message?: string,
      options?: ResilienceErrorOptions,
    );

    /**
     * Error class name (`"ResilienceError"`).
     *
     * @since 0.0.0-alpha.5
     */
    override readonly name: "ResilienceError";

    /**
     * Machine-readable error code.
     *
     * @since 0.0.0-alpha.5
     */
    readonly code: ResilienceErrorCode;

    /**
     * Rejection reason attached when `code === "VAEL_RESILIENCE_REJECTED"`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly reason?: ResilienceReason;

    /**
     * Discriminant tag (`"ResilienceError"`), branded as a `TaggedError` so
     * `isTaggedError`, `matchError`, `findCause`, and `formatError` accept it.
     *
     * @since 0.0.0-alpha.5
     */
    readonly _tag: "ResilienceError";
  }

  /**
   * Injectable monotonic clock contract used by `CircuitBreaker`,
   * `RateLimiter`, `Pipeline`, and `retry`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface Clock {
    /**
     * Return the current clock timestamp in milliseconds.
     *
     * @returns Non-negative timestamp in milliseconds.
     * @example
     * ```ts
     * import { SystemClock } from "vael:resilience";
     *
     * const t0 = SystemClock.nowMs();
     * console.log(t0 >= 0); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    nowMs(): number;
  }

  /**
   * Monotonic-clamped system clock backed by the host monotonic timer (or
   * `Date.now()`).
   *
   * @since 0.0.0-alpha.5
   */
  export const SystemClock: Clock;

  /**
   * Deterministic injectable clock whose time advances only via `advance()` or
   * `set()`.
   *
   * @since 0.0.0-alpha.5
   */
  export class ManualClock implements Clock {
    /**
     * Construct a `ManualClock` starting at `initialMs` (defaults to `0`).
     *
     * @param initialMs Initial finite non-negative timestamp in milliseconds.
     * @throws {RangeError} when `initialMs` is negative or non-finite.
     * @example
     * ```ts
     * import { ManualClock } from "vael:resilience";
     *
     * const clock = new ManualClock(1000);
     * console.log(clock.nowMs()); // 1000
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(initialMs?: number);

    /**
     * Return the current manual clock timestamp in milliseconds.
     *
     * @returns Current timestamp in milliseconds.
     * @example
     * ```ts
     * import { ManualClock } from "vael:resilience";
     *
     * const clock = new ManualClock();
     * clock.advance(250);
     * console.log(clock.nowMs()); // 250
     * ```
     * @since 0.0.0-alpha.5
     */
    nowMs(): number;

    /**
     * Advance the clock forward by `ms` milliseconds.
     *
     * @param ms Non-negative finite duration to add.
     * @throws {RangeError} when `ms` is negative or non-finite.
     * @example
     * ```ts
     * import { ManualClock } from "vael:resilience";
     *
     * const clock = new ManualClock();
     * clock.advance(500);
     * console.log(clock.nowMs()); // 500
     * ```
     * @since 0.0.0-alpha.5
     */
    advance(ms: number): void;

    /**
     * Set the clock timestamp to an absolute value `ms` (monotonic: `ms >= nowMs()`).
     *
     * @param ms Non-negative finite timestamp in milliseconds (`>= nowMs()`).
     * @throws {RangeError} when `ms` is negative, non-finite, or `< nowMs()`.
     * @example
     * ```ts
     * import { ManualClock } from "vael:resilience";
     *
     * const clock = new ManualClock(100);
     * clock.set(500);
     * console.log(clock.nowMs()); // 500
     * ```
     * @since 0.0.0-alpha.5
     */
    set(ms: number): void;
  }

  /**
   * Exponential backoff options accepted by `Delay.exponential`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface ExponentialDelayOptions {
    /** Initial delay in milliseconds (finite `>= 0`). @since 0.0.0-alpha.5 */
    readonly baseMs: number;
    /** Maximum delay cap in milliseconds (finite `>= 0`). @since 0.0.0-alpha.5 */
    readonly maxMs: number;
  }

  /**
   * Jittered exponential backoff options accepted by `Delay.jitteredExponential`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface JitteredExponentialDelayOptions extends ExponentialDelayOptions {
    /**
     * Optional deterministic RNG returning values in `[0, 1]` (defaults to `Math.random`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly random?: () => number;
  }

  /**
   * Immutable retry backoff strategy descriptor produced by `Delay`.
   *
   * @since 0.0.0-alpha.5
   */
  export type DelayConfig =
    | { readonly kind: "fixed"; readonly ms: number }
    | { readonly kind: "exponential"; readonly baseMs: number; readonly maxMs: number }
    | {
        readonly kind: "jittered_exponential";
        readonly baseMs: number;
        readonly maxMs: number;
        readonly random?: () => number;
      };

  /**
   * Retry backoff delay builders.
   *
   * @since 0.0.0-alpha.5
   */
  export const Delay: {
    /**
     * Constant delay of `ms` milliseconds between retry attempts.
     *
     * @param ms Finite non-negative delay in milliseconds.
     * @returns Frozen `DelayConfig`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `ms` is invalid.
     * @example
     * ```ts
     * import { Delay } from "vael:resilience";
     *
     * const backoff = Delay.fixed(100);
     * console.log(backoff.kind); // "fixed"
     * ```
     * @since 0.0.0-alpha.5
     */
    fixed(ms: number): DelayConfig;

    /**
     * Deterministic doubling backoff starting at `baseMs` and capped at `maxMs`.
     *
     * @param options `{ baseMs, maxMs }` configuration.
     * @returns Frozen `DelayConfig`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when options are invalid.
     * @example
     * ```ts
     * import { Delay } from "vael:resilience";
     *
     * const backoff = Delay.exponential({ baseMs: 50, maxMs: 2000 });
     * console.log(backoff.kind); // "exponential"
     * ```
     * @since 0.0.0-alpha.5
     */
    exponential(options: ExponentialDelayOptions): DelayConfig;

    /**
     * Decorrelated jittered exponential backoff bounded by `[baseMs, maxMs]`.
     *
     * @param options `{ baseMs, maxMs, random? }` configuration.
     * @returns Frozen `DelayConfig`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when options are invalid.
     * @example
     * ```ts
     * import { Delay } from "vael:resilience";
     *
     * const backoff = Delay.jitteredExponential({ baseMs: 25, maxMs: 1000 });
     * console.log(backoff.kind); // "jittered_exponential"
     * ```
     * @since 0.0.0-alpha.5
     */
    jitteredExponential(options: JitteredExponentialDelayOptions): DelayConfig;
  };

  /**
   * Input passed to a custom `classify(item)` predicate.
   *
   * @since 0.0.0-alpha.5
   */
  export type ClassifiedItem<E> =
    | { readonly kind: "failure"; readonly error: E }
    | { readonly kind: "timeout"; readonly timeoutMs: number }
    | { readonly kind: "rejected"; readonly reason: ResilienceReason };

  /**
   * Execution context passed as the optional second `classify` argument.
   *
   * @since 0.0.0-alpha.5
   */
  export interface ClassifierContext {
    /** Whether the call is a `half_open` circuit-breaker probe. @since 0.0.0-alpha.5 */
    readonly probe: boolean;
  }

  /**
   * Predicate classifying a failure, timeout, or rejection as `"handled"` or
   * `"unhandled"`; receives `{ probe }` as an optional second argument.
   *
   * @since 0.0.0-alpha.5
   */
  export type Classifier<E> = (
    item: ClassifiedItem<E>,
    context?: ClassifierContext,
  ) => FailureClass;

  /**
   * Structured outcome returned by `Pipeline.execute` / `Pipeline.executeSync`,
   * `CircuitBreaker.execute` / `executeSync`, and `Bulkhead.execute` /
   * `executeSync`.
   *
   * @since 0.0.0-alpha.5
   */
  export type Outcome<T, E> =
    | { readonly kind: "success"; readonly value: T; readonly attempt: number }
    | {
        readonly kind: "failure";
        readonly error: E;
        readonly class: FailureClass;
        readonly attempt: number;
      }
    | { readonly kind: "cancelled"; readonly reason?: unknown; readonly attempt: number }
    | { readonly kind: "timed_out"; readonly timeoutMs: number; readonly attempt: number }
    | {
        readonly kind: "rejected";
        readonly reason: ResilienceReason;
        readonly attempt: number;
      };

  /**
   * Observability event emitted to `options.onEvent` during `Pipeline`,
   * `CircuitBreaker`, or `Bulkhead` execution.
   *
   * Note: breaker transitions emit `kind: "transition"` (matching
   * `neotales-resilience` 1:1): `breaker_half_open` on probe admission, and
   * `breaker_open` / `breaker_closed` when a settled call moves the breaker.
   * A `hedge` launch likewise emits `kind: "transition"` with
   * `reason: "hedge"`.
   *
   * Observer callbacks are wrapped in `try/catch`; observer throws never alter
   * resilience outcomes.
   *
   * @since 0.0.0-alpha.5
   */
  export interface ResilienceEvent {
    /** Outcome kind associated with the event, or `"transition"` for breaker/hedge transitions. @since 0.0.0-alpha.5 */
    readonly kind: Outcome<unknown, unknown>["kind"] | "transition";
    /** Present as `"half_open"` on probe-admission transition events. @since 0.0.0-alpha.5 */
    readonly phase?: "half_open";
    /** Attempt counter when the event occurred. @since 0.0.0-alpha.5 */
    readonly attempt: number;
    /** Specific lifecycle reason or transition tag. @since 0.0.0-alpha.5 */
    readonly reason: ResilienceReason;
  }

  /**
   * Convert an `Outcome<T, E>` into a `Result` (`Ok<T>` for `"success"`,
   * `Fail<never, E>` for `"failure"`, `Fail<never, TimeoutError>` for `"timed_out"`,
   * `Fail<never, CancelledError | Error>` for `"cancelled"`, or
   * `Fail<never, ResilienceError>` with `VAEL_RESILIENCE_REJECTED` for `"rejected"`).
   *
   * @param outcome Outcome returned by a `Pipeline`, `CircuitBreaker`, or `Bulkhead`.
   * @returns Corresponding `Result` value.
   * @throws {TypeError} when `outcome` is not a valid `Outcome` object.
   * @example
   * ```ts
   * import { ok } from "vael:results";
   * import { Pipeline, Policy, outcomeToResult } from "vael:resilience";
   *
   * const pipeline = new Pipeline([Policy.timeout(500)]);
   * const outcome = await pipeline.execute(async () => ok("pong"));
   * const res = outcomeToResult(outcome);
   * console.log(res.valueOr("timeout")); // "pong"
   * ```
   * @since 0.0.0-alpha.5
   */
  export function outcomeToResult<T, E>(
    outcome: Outcome<T, E>,
  ): import("vael:results").Result<
    T,
    E | import("vael:error").TimeoutError | import("vael:error").CancelledError | ResilienceError
  >;

  /**
   * Options accepted by `CircuitBreaker.execute` / `executeSync` and
   * `Bulkhead.execute` / `executeSync`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface GuardExecOptions<E> {
    /**
     * Caller cancellation signal propagated into the guarded operation.
     *
     * @since 0.0.0-alpha.5
     */
    readonly signal?: import("vael:concurrency").AbortSignalLike;

    /**
     * Optional classifier marking failures, timeouts, or rejections as
     * `"handled"` or `"unhandled"`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly classify?: Classifier<E>;

    /**
     * Optional event observer invoked on state transitions and final outcomes.
     *
     * @since 0.0.0-alpha.5
     */
    readonly onEvent?: (event: ResilienceEvent) => void;

    /** Optional idempotency flag forwarded to the underlying pipeline. @since 0.0.0-alpha.5 */
    readonly idempotent?: boolean;

    /** Optional clock forwarded to the underlying pipeline. @since 0.0.0-alpha.5 */
    readonly clock?: Clock;

    /** Optional async sleep hook forwarded to the underlying pipeline. @since 0.0.0-alpha.5 */
    readonly sleeper?: AsyncSleeper;
  }

  /**
   * Configuration for a consecutive-failure `CircuitBreaker`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface ConsecutiveCircuitBreakerOptions {
    /** Failure counting mode (`"consecutive"`, the default). @since 0.0.0-alpha.5 */
    readonly mode?: "consecutive";
    /** Consecutive handled failures required to open the circuit (`>= 1`). @since 0.0.0-alpha.5 */
    readonly threshold: number;
    /** Open duration in milliseconds or a `DelayConfig` backoff before admitting a `half_open` probe. @since 0.0.0-alpha.5 */
    readonly breakForMs: number | DelayConfig;
    /** Optional cap in milliseconds on computed open durations (`<= 2147483647`). @since 0.0.0-alpha.5 */
    readonly maxBreakForMs?: number;
    /** Optional clock (defaults to `SystemClock`). @since 0.0.0-alpha.5 */
    readonly clock?: Clock;
  }

  /**
   * Configuration for a sliding-count failure-rate `CircuitBreaker`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface RateCircuitBreakerOptions {
    /** Failure counting mode (`"rate"`). @since 0.0.0-alpha.5 */
    readonly mode: "rate";
    /** Failure ratio in `(0, 1]` required to trip the breaker once `minimumCalls` is reached. @since 0.0.0-alpha.5 */
    readonly failureRateThreshold: number;
    /** Minimum recorded calls before evaluating `failureRateThreshold` (`>= 1`). @since 0.0.0-alpha.5 */
    readonly minimumCalls: number;
    /** Ring-buffer sample count (`>= minimumCalls`). @since 0.0.0-alpha.5 */
    readonly windowSize: number;
    /** Open duration in milliseconds or a `DelayConfig` backoff before admitting a `half_open` probe. @since 0.0.0-alpha.5 */
    readonly breakForMs: number | DelayConfig;
    /** Optional cap in milliseconds on computed open durations (`<= 2147483647`). @since 0.0.0-alpha.5 */
    readonly maxBreakForMs?: number;
    /** Optional clock (defaults to `SystemClock`). @since 0.0.0-alpha.5 */
    readonly clock?: Clock;
  }

  /**
   * Options accepted by `new CircuitBreaker(options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export type CircuitBreakerOptions =
    | ConsecutiveCircuitBreakerOptions
    | RateCircuitBreakerOptions;

  /**
   * Isolate-local circuit breaker supporting `"consecutive"` (default) and
   * `"rate"` failure modes, single `half_open` probe admission, `isolate()`,
   * `reset()`, and direct `execute` / `executeSync`.
   *
   * @since 0.0.0-alpha.5
   */
  export class CircuitBreaker {
    /**
     * Construct a `CircuitBreaker` in `"closed"` state.
     *
     * @param options Consecutive or rate-based breaker configuration.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when options are invalid.
     * @example
     * ```ts
     * import { CircuitBreaker } from "vael:resilience";
     *
     * const breaker = new CircuitBreaker({ threshold: 3, breakForMs: 5000 });
     * console.log(breaker.state); // "closed"
     * ```
     * @example
     * ```ts
     * import { CircuitBreaker, ManualClock } from "vael:resilience";
     *
     * const clock = new ManualClock();
     * const breaker = new CircuitBreaker({
     *   mode: "rate",
     *   failureRateThreshold: 0.5,
     *   minimumCalls: 4,
     *   windowSize: 10,
     *   breakForMs: 1000,
     *   clock,
     * });
     * console.log(breaker.state); // "closed"
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(options: CircuitBreakerOptions);

    /** Current circuit state (`"closed"`, `"open"`, or `"half_open"`). @since 0.0.0-alpha.5 */
    readonly state: BreakerState;

    /**
     * Force the circuit breaker back to `"closed"`, clearing failure counters
     * and manual isolation.
     *
     * @example
     * ```ts
     * import { CircuitBreaker } from "vael:resilience";
     *
     * const breaker = new CircuitBreaker({ threshold: 1, breakForMs: 5000 });
     * breaker.isolate();
     * breaker.reset();
     * console.log(breaker.state); // "closed"
     * ```
     * @since 0.0.0-alpha.5
     */
    reset(): void;

    /**
     * Manually isolate the breaker in `"open"` state (rejecting all calls
     * until `reset()` is called).
     *
     * @example
     * ```ts
     * import { CircuitBreaker } from "vael:resilience";
     *
     * const breaker = new CircuitBreaker({ threshold: 3, breakForMs: 5000 });
     * breaker.isolate();
     * console.log(breaker.state); // "open"
     * ```
     * @since 0.0.0-alpha.5
     */
    isolate(): void;

    /**
     * Execute an async or sync `Result`-returning operation through this breaker.
     *
     * @param operation Function receiving the attempt `CancellationSignal` and returning a `Result`.
     * @param options Optional guard execution options (`signal`, `classify`, `onEvent`).
     * @returns Promise resolving to the execution `Outcome<T, E>`.
     * @throws {TypeError} when `operation` is not a function or does not return a `Result`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     * import { CircuitBreaker, outcomeToResult } from "vael:resilience";
     *
     * const breaker = new CircuitBreaker({ threshold: 2, breakForMs: 5000 });
     * const outcome = await breaker.execute(async () => ok("healthy"));
     * console.log(outcomeToResult(outcome).valueOr("down")); // "healthy"
     * ```
     * @example
     * ```ts
     * import { fail } from "vael:results";
     * import { CircuitBreaker } from "vael:resilience";
     *
     * const breaker = new CircuitBreaker({ threshold: 1, breakForMs: 1000 });
     * await breaker.execute(async () => fail("404"), {
     *   classify: (item) => (item.kind === "failure" && item.error === "404" ? "unhandled" : "handled"),
     * });
     * console.log(breaker.state); // "closed"
     * ```
     * @since 0.0.0-alpha.5
     */
    execute<T, E>(
      operation: (
        signal: import("vael:concurrency").CancellationSignal,
      ) => PromiseLike<import("vael:results").Result<T, E>> | import("vael:results").Result<T, E>,
      options?: GuardExecOptions<NoInfer<E>>,
    ): Promise<Outcome<T, E>>;

    /**
     * Synchronously execute a `Result`-returning operation through this breaker.
     *
     * @param operation Synchronous function returning a `Result`.
     * @param options Optional guard execution options (`signal`, `classify`, `onEvent`).
     * @returns Synchronous execution `Outcome<T, E>`.
     * @throws {TypeError} when `operation` is not a function or does not return a `Result`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     * import { CircuitBreaker } from "vael:resilience";
     *
     * const breaker = new CircuitBreaker({ threshold: 2, breakForMs: 5000 });
     * const outcome = breaker.executeSync(() => ok(42));
     * console.log(outcome.kind); // "success"
     * ```
     * @example
     * ```ts
     * import { fail } from "vael:results";
     * import { CircuitBreaker, outcomeToResult } from "vael:resilience";
     *
     * const breaker = new CircuitBreaker({ threshold: 1, breakForMs: 5000 });
     * breaker.executeSync(() => fail("E_DOWN"));
     * const rejected = breaker.executeSync(() => fail("E_DOWN"));
     * console.log(outcomeToResult(rejected).failed, breaker.state); // true "open"
     * ```
     * @since 0.0.0-alpha.5
     */
    executeSync<T, E>(
      operation: (
        signal: import("vael:concurrency").CancellationSignal,
      ) => import("vael:results").Result<T, E>,
      options?: GuardExecOptions<NoInfer<E>>,
    ): Outcome<T, E>;
  }

  /**
   * Options accepted by `new Bulkhead(options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface BulkheadOptions {
    /** Maximum concurrent executions admitted (`>= 1`). @since 0.0.0-alpha.5 */
    readonly maxInFlight: number;
    /** Maximum queued waiters when `maxInFlight` is saturated (`>= 0`, defaults to `0`). @since 0.0.0-alpha.5 */
    readonly maxQueue?: number;
  }

  /**
   * Concurrency bulkhead with `maxInFlight` slots, optional bounded FIFO
   * `maxQueue`, `tryAcquire()`, cancellable `acquire()`, and `execute`/`executeSync`.
   *
   * @since 0.0.0-alpha.5
   */
  export class Bulkhead {
    /**
     * Construct a `Bulkhead` with `maxInFlight` and optional `maxQueue`.
     *
     * @param options Bulkhead capacity configuration.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when options are invalid.
     * @example
     * ```ts
     * import { Bulkhead } from "vael:resilience";
     *
     * const bulkhead = new Bulkhead({ maxInFlight: 4, maxQueue: 8 });
     * console.log(bulkhead.maxInFlight, bulkhead.maxQueue); // 4 8
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(options: BulkheadOptions);

    /** Configured maximum concurrent slots. @since 0.0.0-alpha.5 */
    readonly maxInFlight: number;

    /** Configured maximum waiting queue length. @since 0.0.0-alpha.5 */
    readonly maxQueue: number;

    /** Current number of active in-flight slots. @since 0.0.0-alpha.5 */
    readonly inFlight: number;

    /** Current number of queued waiters. @since 0.0.0-alpha.5 */
    readonly queued: number;

    /** Current number of free in-flight slots. @since 0.0.0-alpha.5 */
    readonly available: number;

    /**
     * Attempt to acquire an execution slot immediately without queueing.
     *
     * @returns Disposable `Permit` on success, or `null` if `inFlight >= maxInFlight`.
     * @example
     * ```ts
     * import { Bulkhead } from "vael:resilience";
     *
     * const bulkhead = new Bulkhead({ maxInFlight: 1 });
     * using slot = bulkhead.tryAcquire();
     * console.log(slot !== null, bulkhead.tryAcquire()); // true null
     * ```
     * @since 0.0.0-alpha.5
     */
    tryAcquire(): import("vael:concurrency").Permit | null;

    /**
     * Asynchronously acquire an execution slot, queueing up to `maxQueue`
     * waiters in FIFO order.
     *
     * @param options Optional `{ signal }` to cancel waiting.
     * @returns Promise resolving to a disposable `Permit`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_REJECTED`, `reason: "bulkhead_full"`) when queue capacity is full.
     * @example
     * ```ts
     * import { Bulkhead } from "vael:resilience";
     *
     * const bulkhead = new Bulkhead({ maxInFlight: 2, maxQueue: 4 });
     * using slot = await bulkhead.acquire();
     * console.log(bulkhead.inFlight); // 1
     * ```
     * @since 0.0.0-alpha.5
     */
    acquire(options?: {
      readonly signal?: import("vael:concurrency").AbortSignalLike;
    }): Promise<import("vael:concurrency").Permit>;

    /**
     * Acquire an execution slot, run `fn()`, and release the slot in `finally`.
     *
     * @param fn Operation to execute while holding the slot.
     * @param options Optional `{ signal }` cancellation.
     * @returns Promise resolving to the operation result.
     * @example
     * ```ts
     * import { Bulkhead } from "vael:resilience";
     *
     * const bulkhead = new Bulkhead({ maxInFlight: 2, maxQueue: 1 });
     * const out = await bulkhead.withPermit(async () => "done");
     * console.log(out); // "done"
     * ```
     * @since 0.0.0-alpha.5
     */
    withPermit<T>(
      fn: () => PromiseLike<T> | T,
      options?: { readonly signal?: import("vael:concurrency").AbortSignalLike },
    ): Promise<T>;

    /**
     * Execute an async or sync `Result`-returning operation guarded by this bulkhead.
     *
     * @param operation Function receiving the attempt `CancellationSignal` and returning a `Result`.
     * @param options Optional guard execution options (`signal`, `classify`, `onEvent`).
     * @returns Promise resolving to the execution `Outcome<T, E>`.
     * @throws {TypeError} when `operation` is not a function or does not return a `Result`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     * import { Bulkhead } from "vael:resilience";
     *
     * const bulkhead = new Bulkhead({ maxInFlight: 2, maxQueue: 2 });
     * const outcome = await bulkhead.execute(async () => ok("processed"));
     * console.log(outcome.kind); // "success"
     * ```
     * @since 0.0.0-alpha.5
     */
    execute<T, E>(
      operation: (
        signal: import("vael:concurrency").CancellationSignal,
      ) => PromiseLike<import("vael:results").Result<T, E>> | import("vael:results").Result<T, E>,
      options?: GuardExecOptions<NoInfer<E>>,
    ): Promise<Outcome<T, E>>;

    /**
     * Synchronously execute a `Result`-returning operation guarded by this bulkhead
     * using non-blocking `tryAcquire()`.
     *
     * @param operation Synchronous function returning a `Result`.
     * @param options Optional guard execution options (`signal`, `classify`, `onEvent`).
     * @returns Execution `Outcome<T, E>` (`kind: "rejected", reason: "bulkhead_full"` if saturated).
     * @throws {TypeError} when `operation` is not a function or does not return a `Result`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     * import { Bulkhead } from "vael:resilience";
     *
     * const bulkhead = new Bulkhead({ maxInFlight: 1 });
     * const outcome = bulkhead.executeSync(() => ok("fast"));
     * console.log(outcome.kind); // "success"
     * ```
     * @since 0.0.0-alpha.5
     */
    executeSync<T, E>(
      operation: (
        signal: import("vael:concurrency").CancellationSignal,
      ) => import("vael:results").Result<T, E>,
      options?: GuardExecOptions<NoInfer<E>>,
    ): Outcome<T, E>;
  }

  /**
   * Token-bucket options for `RateLimiter.tokenBucket` (and `new RateLimiter`).
   *
   * @since 0.0.0-alpha.5
   */
  export interface TokenBucketRateLimiterOptions {
    /** Maximum token burst capacity (`>= 1`). @since 0.0.0-alpha.5 */
    readonly capacity: number;
    /** Tokens added per `intervalMs` (`>= 0`). @since 0.0.0-alpha.5 */
    readonly refill: number;
    /** Refill interval in milliseconds (`> 0`). @since 0.0.0-alpha.5 */
    readonly intervalMs: number;
    /** Optional clock (defaults to `SystemClock`). @since 0.0.0-alpha.5 */
    readonly clock?: Clock;
  }

  /**
   * Options for `RateLimiter.fixedWindow` (and `new RateLimiter`).
   *
   * @since 0.0.0-alpha.5
   */
  export interface FixedWindowRateLimiterOptions {
    /** Maximum admitted cost per interval (`>= 1`). @since 0.0.0-alpha.5 */
    readonly limit: number;
    /** Interval duration in milliseconds (`> 0`). @since 0.0.0-alpha.5 */
    readonly windowMs: number;
    /** Optional clock (defaults to `SystemClock`). @since 0.0.0-alpha.5 */
    readonly clock?: Clock;
  }

  /**
   * Discriminated options accepted by `new RateLimiter(options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export type RateLimiterOptions =
    | ({ readonly algorithm: "token_bucket" } & TokenBucketRateLimiterOptions)
    | ({ readonly algorithm: "fixed_window" } & FixedWindowRateLimiterOptions);

  /**
   * Asynchronous sleep hook signature accepted by `RateLimiter.acquire`,
   * `RetryConfig`, `retry`, and `Pipeline.execute`.
   *
   * @since 0.0.0-alpha.5
   */
  export type AsyncSleeper = (
    ms: number,
    signal: import("vael:concurrency").AbortSignalLike,
  ) => PromiseLike<void> | void;

  /**
   * Synchronous sleep hook signature accepted by `retrySync` and
   * `Pipeline.executeSync`.
   *
   * @since 0.0.0-alpha.5
   */
  export type SyncSleeper = (ms: number) => void;

  /**
   * Options accepted by `RateLimiter.acquire(options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface RateLimiterAcquireOptions {
    /** Token cost to consume (integer `1..=capacity|limit`, defaults to `1`). @since 0.0.0-alpha.5 */
    readonly cost?: number;
    /** Optional cancellation signal to abort waiting. @since 0.0.0-alpha.5 */
    readonly signal?: import("vael:concurrency").AbortSignalLike;
    /** Optional custom async sleep hook (useful with `ManualClock`). @since 0.0.0-alpha.5 */
    readonly sleeper?: AsyncSleeper;
  }

  /**
   * Token-bucket and `fixed_window` rate limiter with injectable `Clock`,
   * non-blocking `tryAcquire(cost?)`, and waiting `acquire(options?)`.
   *
   * @since 0.0.0-alpha.5
   */
  export class RateLimiter {
    /**
     * Construct a `RateLimiter` using `"token_bucket"` or `"fixed_window"`.
     *
     * @param options Discriminated rate-limiter configuration.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when options are invalid.
     * @example
     * ```ts
     * import { RateLimiter } from "vael:resilience";
     *
     * const limiter = new RateLimiter({
     *   algorithm: "token_bucket",
     *   capacity: 10,
     *   refill: 5,
     *   intervalMs: 1000,
     * });
     * console.log(limiter.tryAcquire()); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(options: RateLimiterOptions);

    /**
     * Construct a token-bucket `RateLimiter`.
     *
     * @param options `{ capacity, refill, intervalMs, clock? }`.
     * @returns Configured `RateLimiter`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when options are invalid.
     * @example
     * ```ts
     * import { RateLimiter } from "vael:resilience";
     *
     * const limiter = RateLimiter.tokenBucket({ capacity: 5, refill: 1, intervalMs: 200 });
     * console.log(limiter.tryAcquire(2)); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    static tokenBucket(options: TokenBucketRateLimiterOptions): RateLimiter;

    /**
     * Construct a `fixed_window` `RateLimiter`.
     *
     * @param options `{ limit, windowMs, clock? }`.
     * @returns Configured `RateLimiter`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when options are invalid.
     * @example
     * ```ts
     * import { RateLimiter } from "vael:resilience";
     *
     * const limiter = RateLimiter.fixedWindow({ limit: 3, windowMs: 1000 });
     * console.log(limiter.tryAcquire(3), limiter.tryAcquire(1)); // true false
     * ```
     * @since 0.0.0-alpha.5
     */
    static fixedWindow(options: FixedWindowRateLimiterOptions): RateLimiter;

    /**
     * Attempt to consume `cost` tokens immediately without waiting.
     *
     * @param cost Token cost to consume (defaults to `1`).
     * @returns `true` if admitted, `false` if rate limited.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `cost` is invalid.
     * @example
     * ```ts
     * import { RateLimiter } from "vael:resilience";
     *
     * const limiter = RateLimiter.fixedWindow({ limit: 2, windowMs: 1000 });
     * console.log(limiter.tryAcquire(), limiter.tryAcquire(), limiter.tryAcquire()); // true true false
     * ```
     * @since 0.0.0-alpha.5
     */
    tryAcquire(cost?: number): boolean;

    /**
     * Wait until `cost` tokens are available and consume them.
     *
     * @param options Optional `{ cost, signal, sleeper }`.
     * @returns Promise resolving once the cost is admitted.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `cost` is invalid or `refill === 0` with a deficit.
     * @throws {TypeError} when `sleeper` or `signal` is invalid.
     * @example
     * ```ts
     * import { ManualClock, RateLimiter } from "vael:resilience";
     *
     * const clock = new ManualClock();
     * const limiter = RateLimiter.tokenBucket({ capacity: 1, refill: 1, intervalMs: 100, clock });
     * await limiter.acquire({ sleeper: (ms) => clock.advance(ms) });
     * await limiter.acquire({ sleeper: (ms) => clock.advance(ms) });
     * console.log(clock.nowMs()); // 100
     * ```
     * @since 0.0.0-alpha.5
     */
    acquire(options?: RateLimiterAcquireOptions): Promise<void>;
  }

  /**
   * Configuration accepted by `Policy.retry(config)` and `retry(op, config)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface RetryConfig<E = unknown> {
    /** Total maximum attempts including the initial attempt (`>= 1`). @since 0.0.0-alpha.5 */
    readonly maxAttempts: number;
    /** Backoff delay strategy built via `Delay`. @since 0.0.0-alpha.5 */
    readonly delay: DelayConfig;
    /** Optional elapsed retry time budget in milliseconds (`0..2147483647`). @since 0.0.0-alpha.5 */
    readonly budgetMs?: number;
    /**
     * Optional server-hint hook returning a minimum delay in milliseconds for
     * the failed attempt, or `null`/`undefined` to ignore.
     *
     * @since 0.0.0-alpha.5
     */
    readonly retryAfterMs?: (error: E, attempt: number) => number | null | undefined;
    /** Optional cap in milliseconds applied to `retryAfterMs` hints. @since 0.0.0-alpha.5 */
    readonly maxRetryAfterMs?: number;
    /** Optional predicate deciding whether a failure should be retried. @since 0.0.0-alpha.5 */
    readonly shouldRetry?: (error: E, attempt: number) => boolean;
    /** Optional observer called before sleeping between retry attempts. @since 0.0.0-alpha.5 */
    readonly onRetry?: (attempt: number, delayMs: number) => void;
    /** Optional clock used for `budgetMs` accounting (defaults to `SystemClock`). @since 0.0.0-alpha.5 */
    readonly clock?: Clock;
    /** Optional async sleep hook (useful with `ManualClock`). @since 0.0.0-alpha.5 */
    readonly sleeper?: AsyncSleeper;
  }

  /**
   * Options accepted by `Policy.hedge(options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface HedgeOptions {
    /** Total hedged attempts to launch including the first (`1..=32`; alias `maxAttempts`). @since 0.0.0-alpha.5 */
    readonly maxHedges: number;
    /** Alias for `maxHedges`; total attempts including the first (`1..=32`). @since 0.0.0-alpha.5 */
    readonly maxAttempts?: number;
    /** Delay in milliseconds before launching each subsequent hedged attempt (`0..=2147483647`). @since 0.0.0-alpha.5 */
    readonly delayMs: number;
  }

  /**
   * Execution mode of a `PolicySpec` or `Pipeline` (`"sync"` or `"async"`).
   *
   * @since 0.0.0-alpha.5
   */
  export type PolicyMode = "sync" | "async";

  /**
   * Extract the success value type contributed by a `Policy.fallback` return
   * value `R` (`T` for `Ok<T, unknown>`, `never` for `Fail`, or `R` directly).
   *
   * @since 0.0.0-alpha.5
   */
  export type FallbackValue<R> =
    R extends import("vael:results").Ok<infer T, unknown> ? T :
    R extends import("vael:results").Fail<unknown, unknown> ? never :
    R;

  /**
   * Extract the error type contributed by a `Policy.fallback` return value `R`
   * (`E` for `Fail<unknown, E>` or `Ok<unknown, E>`, otherwise `never`).
   *
   * @since 0.0.0-alpha.5
   */
  export type FallbackError<R> =
    R extends import("vael:results").Fail<unknown, infer E> ? E :
    R extends import("vael:results").Ok<unknown, infer E> ? E :
    never;

  const POLICY_SPEC_BRAND: unique symbol;

  /**
   * Opaque variance-annotated frozen policy descriptor created by `Policy.*`
   * factories and passed to `new Pipeline(policies)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface PolicySpec<
    in InT = unknown,
    in InE = unknown,
    out OutT = never,
    out OutE = never,
    out Mode extends PolicyMode = "sync",
  > {
    /** Policy variant identifier. @since 0.0.0-alpha.5 */
    readonly kind: "retry" | "timeout" | "breaker" | "bulkhead" | "rate_limit" | "hedge" | "fallback";

    /**
     * Phantom brand carrying input/output type and mode variance for
     * `Pipeline` inference.
     *
     * @since 0.0.0-alpha.5
     */
    readonly [POLICY_SPEC_BRAND]: (t: InT, e: InE) => readonly [OutT, OutE, Mode];
  }

  /**
   * Policy factory constructors for `Pipeline`.
   *
   * @since 0.0.0-alpha.5
   */
  export const Policy: {
    /**
     * Create an async-mode retry policy with an explicit `AsyncSleeper`
     * (requires `{ idempotent: true }` on `Pipeline.execute`; disallowed in
     * `Pipeline.executeSync` at compile time).
     *
     * @param config Retry attempt limit, delay strategy, and `AsyncSleeper`.
     * @returns Frozen async-mode `PolicySpec`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `config` is invalid.
     * @example
     * ```ts
     * import { fail, ok } from "vael:results";
     * import { Delay, Pipeline, Policy } from "vael:resilience";
     *
     * let calls = 0;
     * const pipeline = new Pipeline([
     *   Policy.retry({
     *     maxAttempts: 3,
     *     delay: Delay.exponential({ baseMs: 10, maxMs: 100 }),
     *   }),
     * ]);
     * const out = await pipeline.execute(async () => (++calls < 2 ? fail("E_TMP") : ok("ok")), {
     *   idempotent: true,
     * });
     * console.log(out.kind); // "success"
     * ```
     * @example
     * ```ts
     * import { fail, ok } from "vael:results";
     * import { Delay, ManualClock, Pipeline, Policy } from "vael:resilience";
     *
     * const clock = new ManualClock();
     * const pipeline = new Pipeline([
     *   Policy.retry<string>({
     *     maxAttempts: 3,
     *     delay: Delay.fixed(50),
     *     shouldRetry: (err) => err === "RETRYABLE",
     *     clock,
     *     sleeper: (ms) => clock.advance(ms),
     *   }),
     * ]);
     * const out = await pipeline.execute(async () => ok("done"), { idempotent: true });
     * console.log(out.kind); // "success"
     * ```
     * @since 0.0.0-alpha.5
     */
    retry<InE = unknown>(
      config: RetryConfig<InE> & { readonly sleeper: AsyncSleeper },
    ): PolicySpec<unknown, InE, never, never, "async">;

    /**
     * Create a retry policy (requires `{ idempotent: true }` on `Pipeline.execute` / `executeSync`).
     *
     * @param config Retry attempt limit, delay strategy, and optional budget/hooks.
     * @returns Frozen sync-compatible `PolicySpec`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `config` is invalid.
     * @since 0.0.0-alpha.5
     */
    retry<InE = unknown>(
      config: Omit<RetryConfig<InE>, "sleeper"> & { readonly sleeper?: undefined },
    ): PolicySpec<unknown, InE, never, never, "sync">;

    /**
     * Create a retry policy from a generic `RetryConfig` (treated as async-mode
     * when `sleeper` may be present).
     *
     * @param config Retry configuration.
     * @returns Frozen async-mode `PolicySpec`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `config` is invalid.
     * @since 0.0.0-alpha.5
     */
    retry<InE = unknown>(config: RetryConfig<InE>): PolicySpec<unknown, InE, never, never, "async">;

    /**
     * Create a timeout policy bounding downstream execution to `timeoutMs` ms.
     *
     * @param timeoutMs Finite non-negative timeout duration in milliseconds.
     * @returns Frozen `PolicySpec`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `timeoutMs` is invalid.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     * import { Pipeline, Policy } from "vael:resilience";
     *
     * const pipeline = new Pipeline([Policy.timeout(250)]);
     * const outcome = await pipeline.execute(async () => ok("fast"));
     * console.log(outcome.kind); // "success"
     * ```
     * @since 0.0.0-alpha.5
     */
    timeout(timeoutMs: number): PolicySpec<unknown, unknown, never, never, "sync">;

    /**
     * Create a circuit-breaker policy wrapping an existing `CircuitBreaker` instance.
     *
     * @param breaker Shared isolate-local `CircuitBreaker`.
     * @returns Frozen `PolicySpec`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `breaker` is not a `CircuitBreaker`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     * import { CircuitBreaker, Pipeline, Policy } from "vael:resilience";
     *
     * const breaker = new CircuitBreaker({ threshold: 3, breakForMs: 5000 });
     * const pipeline = new Pipeline([Policy.breaker(breaker)]);
     * const outcome = await pipeline.execute(async () => ok("connected"));
     * console.log(outcome.kind); // "success"
     * ```
     * @example
     * ```ts
     * import { fail } from "vael:results";
     * import { CircuitBreaker, Pipeline, Policy, outcomeToResult } from "vael:resilience";
     *
     * const breaker = new CircuitBreaker({ threshold: 1, breakForMs: 5000 });
     * const pipeline = new Pipeline([Policy.breaker(breaker)]);
     * pipeline.executeSync(() => fail("E_DOWN"));
     * const second = pipeline.executeSync(() => fail("E_DOWN"));
     * console.log(outcomeToResult(second).error);
     * ```
     * @since 0.0.0-alpha.5
     */
    breaker(breaker: CircuitBreaker): PolicySpec<unknown, unknown, never, never, "sync">;

    /**
     * Create a concurrency-limiting bulkhead policy wrapping a `Bulkhead` instance.
     *
     * @param bulkhead Shared `Bulkhead` instance.
     * @returns Frozen `PolicySpec`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `bulkhead` is not a `Bulkhead`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     * import { Bulkhead, Pipeline, Policy } from "vael:resilience";
     *
     * const bulkhead = new Bulkhead({ maxInFlight: 4, maxQueue: 8 });
     * const pipeline = new Pipeline([Policy.bulkhead(bulkhead)]);
     * const outcome = await pipeline.execute(async () => ok("admitted"));
     * console.log(outcome.kind); // "success"
     * ```
     * @since 0.0.0-alpha.5
     */
    bulkhead(bulkhead: Bulkhead): PolicySpec<unknown, unknown, never, never, "sync">;

    /**
     * Create a rate-limit policy calling `limiter.tryAcquire(cost)` (mode
     * `"fail"`) or awaiting `limiter.acquire({ cost, signal })` (mode `"delay"`).
     *
     * @param limiter Shared `RateLimiter` instance.
     * @param options Optional `{ cost, mode }` (`cost` defaults to `1`, `mode` to `"fail"`).
     * @returns Frozen `PolicySpec`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `limiter` is not a `RateLimiter`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     * import { Pipeline, Policy, RateLimiter } from "vael:resilience";
     *
     * const limiter = RateLimiter.fixedWindow({ limit: 5, windowMs: 1000 });
     * const pipeline = new Pipeline([Policy.rateLimit(limiter)]);
     * const outcome = pipeline.executeSync(() => ok("ok"));
     * console.log(outcome.kind); // "success"
     * ```
     * @since 0.0.0-alpha.5
     */
    rateLimit(
      limiter: RateLimiter,
      options?: {
        readonly cost?: number;
        readonly mode?: "fail" | "delay";
      },
    ): PolicySpec<unknown, unknown, never, never, "sync">;

    /**
     * Create a hedging policy (async `Pipeline.execute` only; requires `{ idempotent: true }`).
     *
     * @param options `{ maxHedges, delayMs }` configuration.
     * @returns Frozen async-mode `PolicySpec`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when options are invalid.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     * import { Pipeline, Policy } from "vael:resilience";
     *
     * const pipeline = new Pipeline([Policy.hedge({ maxHedges: 2, delayMs: 25 })]);
     * const outcome = await pipeline.execute(async () => ok("fast-replica"), {
     *   idempotent: true,
     * });
     * console.log(outcome.kind); // "success"
     * ```
     * @example
     * ```ts
     * import { ok } from "vael:results";
     * import { sleep } from "vael:concurrency";
     * import { Pipeline, Policy } from "vael:resilience";
     *
     * let attempt = 0;
     * const pipeline = new Pipeline([
     *   Policy.timeout(500),
     *   Policy.hedge({ maxHedges: 2, delayMs: 10 }),
     * ]);
     * const out = await pipeline.execute(async (signal) => {
     *   if (++attempt === 1) await sleep(200, { signal });
     *   return ok(`attempt-${attempt}`);
     * }, { idempotent: true });
     * console.log(out.kind); // "success"
     * ```
     * @since 0.0.0-alpha.5
     */
    hedge(options: {
      readonly maxHedges?: number;
      readonly maxAttempts?: number;
      readonly delayMs: number;
    }): PolicySpec<unknown, unknown, never, never, "async">;

    /**
     * Create an async fallback policy invoked when a downstream outcome is a
     * handled failure, handled timeout, or handled rejection.
     *
     * Returning a `Result` preserves `Ok`/`Fail` semantics; returning any other
     * value produces a `"success"` outcome.
     *
     * @param create Async fallback producer receiving the handled `Outcome`.
     * @returns Frozen async-mode `PolicySpec`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `create` is not a function.
     * @example
     * ```ts
     * import { fail, ok } from "vael:results";
     * import { Pipeline, Policy, outcomeToResult } from "vael:resilience";
     *
     * const pipeline = new Pipeline([
     *   Policy.fallback(async () => ok("cached-value")),
     * ]);
     * const outcome = await pipeline.execute(async () => fail("E_DOWN"));
     * console.log(outcomeToResult(outcome).valueOr("")); // "cached-value"
     * ```
     * @example
     * ```ts
     * import { fail } from "vael:results";
     * import { Pipeline, Policy, outcomeToResult } from "vael:resilience";
     *
     * const pipeline = new Pipeline([
     *   Policy.fallback(() => "degraded-default"),
     * ]);
     * const outcome = pipeline.executeSync(() => fail("E_CACHE"));
     * console.log(outcomeToResult(outcome).valueOr("")); // "degraded-default"
     * ```
     * @since 0.0.0-alpha.5
     */
    fallback<InT = unknown, InE = unknown, R = never>(
      create: (outcome: Outcome<InT, InE>) => PromiseLike<R>,
    ): PolicySpec<InT, InE, FallbackValue<R>, FallbackError<R>, "async">;

    /**
     * Create a synchronous fallback policy invoked when a downstream outcome is
     * a handled failure, handled timeout, or handled rejection.
     *
     * Returning a `Result` preserves `Ok`/`Fail` semantics; returning any other
     * value produces a `"success"` outcome.
     *
     * @param create Synchronous fallback producer receiving the handled `Outcome`.
     * @returns Frozen sync-mode `PolicySpec`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `create` is not a function.
     * @since 0.0.0-alpha.5
     */
    fallback<InT = unknown, InE = unknown, R = never>(
      create: (outcome: Outcome<InT, InE>) => R extends PromiseLike<unknown> ? never : R,
    ): PolicySpec<InT, InE, FallbackValue<R>, FallbackError<R>, "sync">;
  };

  /**
   * Options accepted by `Pipeline.execute`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface ExecOptions<E> {
    /**
     * Explicitly declare that the operation is safe for `retry` and `hedge`
     * policies (defaults to `false`; omitting yields `rejected: "not_idempotent"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly idempotent?: boolean;

    /**
     * Caller cancellation signal propagated into the pipeline.
     *
     * @since 0.0.0-alpha.5
     */
    readonly signal?: import("vael:concurrency").AbortSignalLike;

    /**
     * Optional clock overriding policy clocks and `SystemClock`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly clock?: Clock;

    /**
     * Optional classifier marking failures, timeouts, or rejections as
     * `"handled"` or `"unhandled"`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly classify?: Classifier<E>;

    /**
     * Optional event observer invoked on retries, hedges, fallbacks, breaker
     * transitions, and final outcomes.
     *
     * @since 0.0.0-alpha.5
     */
    readonly onEvent?: (event: ResilienceEvent) => void;

    /**
     * Optional async sleep hook overriding host timers for retry, timeout, and
     * hedge delays.
     *
     * @since 0.0.0-alpha.5
     */
    readonly sleeper?: AsyncSleeper;
  }

  /**
   * Options accepted by `Pipeline.executeSync`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface SyncExecOptions<E> {
    /**
     * Explicitly declare that the operation is safe for `retry` policies
     * (defaults to `false`; omitting yields `rejected: "not_idempotent"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly idempotent?: boolean;

    /**
     * Caller cancellation signal propagated into the pipeline.
     *
     * @since 0.0.0-alpha.5
     */
    readonly signal?: import("vael:concurrency").AbortSignalLike;

    /**
     * Optional clock overriding policy clocks and `SystemClock`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly clock?: Clock;

    /**
     * Optional classifier marking failures, timeouts, or rejections as
     * `"handled"` or `"unhandled"`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly classify?: Classifier<E>;

    /**
     * Optional event observer invoked on retries, fallbacks, breaker
     * transitions, and final outcomes.
     *
     * @since 0.0.0-alpha.5
     */
    readonly onEvent?: (event: ResilienceEvent) => void;

    /**
     * Optional synchronous sleep hook (required if `executeSync` retries with
     * `delayMs > 0`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly sleeper?: (ms: number) => void;
  }

  type PolicyOutT<P> = P extends PolicySpec<any, any, infer OutT, any, any> ? OutT : never;
  type PolicyOutE<P> = P extends PolicySpec<any, any, any, infer OutE, any> ? OutE : never;
  type PolicyModeOf<P> = P extends PolicySpec<any, any, any, any, infer Mode> ? Mode : "sync";

  /**
   * Intersection of input value constraints required across all `Policies` in
   * a `Pipeline`.
   *
   * @since 0.0.0-alpha.5
   */
  export type PipelineInT<Policies extends readonly PolicySpec<any, any, any, any, any>[]> =
    [Policies[number]] extends [never]
      ? unknown
      : {
          [K in keyof Policies]: (
            t: Policies[K] extends PolicySpec<infer InT, any, any, any, any> ? InT : unknown,
          ) => void;
        }[number] extends (t: infer AllInT) => void
          ? AllInT
          : unknown;

  /**
   * Intersection of input error constraints required across all `Policies` in
   * a `Pipeline`.
   *
   * @since 0.0.0-alpha.5
   */
  export type PipelineInE<Policies extends readonly PolicySpec<any, any, any, any, any>[]> =
    [Policies[number]] extends [never]
      ? unknown
      : {
          [K in keyof Policies]: (
            e: Policies[K] extends PolicySpec<any, infer InE, any, any, any> ? InE : unknown,
          ) => void;
        }[number] extends (e: infer AllInE) => void
          ? AllInE
          : unknown;

  /**
   * Union of additional success value types contributed by policies (such as
   * `Policy.fallback`) in a `Pipeline`.
   *
   * @since 0.0.0-alpha.5
   */
  export type PipelineOutT<Policies extends readonly PolicySpec<any, any, any, any, any>[]> =
    PolicyOutT<Policies[number]>;

  /**
   * Union of additional error types contributed by policies (such as
   * `Policy.fallback`) in a `Pipeline`.
   *
   * @since 0.0.0-alpha.5
   */
  export type PipelineOutE<Policies extends readonly PolicySpec<any, any, any, any, any>[]> =
    PolicyOutE<Policies[number]>;

  /**
   * Effective execution mode (`"sync"` or `"async"`) derived from `Policies`.
   *
   * @since 0.0.0-alpha.5
   */
  export type PipelineMode<Policies extends readonly PolicySpec<any, any, any, any, any>[]> =
    [Policies[number]] extends [never] ? "sync" : PolicyModeOf<Policies[number]>;

  /**
   * Ordered policy composition pipeline (outermost policy at index `0`),
   * supporting both async `execute()` and synchronous `executeSync()`.
   *
   * @since 0.0.0-alpha.5
   */
  export class Pipeline<
    const Policies extends readonly PolicySpec<any, any, any, any, any>[] = readonly [],
  > {
    /**
     * Construct a `Pipeline` from an ordered tuple/array of `Policy.*` specs.
     *
     * @param policies Ordered `PolicySpec` list (outermost first).
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `policies` is invalid or contains non-`PolicySpec` items.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     * import { Delay, Pipeline, Policy } from "vael:resilience";
     *
     * const pipeline = new Pipeline([
     *   Policy.timeout(1000),
     *   Policy.retry({ maxAttempts: 2, delay: Delay.fixed(20) }),
     * ]);
     * const outcome = await pipeline.execute(async () => ok("ready"), { idempotent: true });
     * console.log(outcome.kind); // "success"
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(policies: Policies);

    /**
     * Execute an async or sync `Result`-returning `operation` through the
     * policy pipeline.
     *
     * @param operation Function receiving the attempt `CancellationSignal` and returning a `Result`.
     * @param options Optional execution configuration.
     * @returns Promise resolving to the final `Outcome`.
     * @throws {TypeError} when `operation` is not a function or does not return a `Result`.
     * @example
     * ```ts
     * import { ok } from "vael:results";
     * import { Pipeline, Policy, outcomeToResult } from "vael:resilience";
     *
     * const pipeline = new Pipeline([Policy.timeout(500)]);
     * const outcome = await pipeline.execute(async (signal) => {
     *   signal.throwIfAborted();
     *   return ok(200);
     * });
     * console.log(outcomeToResult(outcome).valueOr(500)); // 200
     * ```
     * @since 0.0.0-alpha.5
     */
    execute<OpT extends PipelineInT<Policies>, OpE extends PipelineInE<Policies>>(
      operation: (
        signal: import("vael:concurrency").CancellationSignal,
      ) =>
        | PromiseLike<import("vael:results").Result<OpT, OpE>>
        | import("vael:results").Result<OpT, OpE>,
      options?: ExecOptions<NoInfer<OpE>>,
    ): Promise<Outcome<OpT | PipelineOutT<Policies>, OpE | PipelineOutE<Policies>>>;

    /**
     * Synchronously execute a `Result`-returning `operation` through the policy
     * pipeline.
     *
     * Compile-time constrained to synchronous pipelines (`PipelineMode<Policies> extends "sync"`).
     * Async-only policies (`hedge`, async fallback, or `PromiseLike`-returning
     * operations) settle as `{ kind: "rejected", reason: "async_only" }`.
     *
     * @param operation Synchronous function receiving `CancellationSignal` and returning a `Result`.
     * @param options Optional synchronous execution configuration.
     * @returns Final `Outcome`.
     * @throws {TypeError} when `operation` is not a function or does not return a `Result`.
     * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when retrying with `delayMs > 0` without a sync `sleeper`.
     * @example
     * ```ts
     * import { fail, ok } from "vael:results";
     * import { Delay, Pipeline, Policy } from "vael:resilience";
     *
     * let tries = 0;
     * const pipeline = new Pipeline([
     *   Policy.retry({ maxAttempts: 2, delay: Delay.fixed(0) }),
     * ]);
     * const outcome = pipeline.executeSync(() => (++tries < 2 ? fail("E_AGAIN") : ok("ok")), {
     *   idempotent: true,
     * });
     * console.log(outcome.kind); // "success"
     * ```
     * @since 0.0.0-alpha.5
     */
    executeSync<OpT extends PipelineInT<Policies>, OpE extends PipelineInE<Policies>>(
      this: PipelineMode<Policies> extends "sync" ? this : never,
      operation: (
        signal: import("vael:concurrency").CancellationSignal,
      ) => import("vael:results").Result<OpT, OpE>,
      options?: SyncExecOptions<NoInfer<OpE>>,
    ): Outcome<OpT | PipelineOutT<Policies>, OpE | PipelineOutE<Policies>>;
  }

  /**
   * Standalone async-first retry runner for `Result`-returning operations.
   *
   * Unlike `Pipeline` + `Policy.retry`, does not need an `idempotent` flag.
   *
   * @param operation Async or sync function receiving `{ attempt, signal }` and returning a `Result`.
   * @param options Retry configuration including `maxAttempts` and `delay`.
   * @returns Promise resolving to the winning `Ok<T>` or final `Fail<never, E>`.
   * @throws {TypeError} when `operation` is not a function or returns a non-`Result`.
   * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when `options` are invalid.
   * @example
   * ```ts
   * import { fail, ok } from "vael:results";
   * import { Delay, retry } from "vael:resilience";
   *
   * let calls = 0;
   * const res = await retry(
   *   async () => (++calls < 2 ? fail("E_TRANSIENT") : ok("connected")),
   *   { maxAttempts: 3, delay: Delay.exponential({ baseMs: 10, maxMs: 100 }) },
   * );
   * console.log(res.valueOr("failed")); // "connected"
   * ```
   * @since 0.0.0-alpha.5
   */
  export function retry<T, E>(
    operation: (context: {
      readonly attempt: number;
      readonly signal: import("vael:concurrency").CancellationSignal;
    }) => PromiseLike<import("vael:results").Result<T, E>> | import("vael:results").Result<T, E>,
    options: RetryConfig<E> & {
      readonly signal?: import("vael:concurrency").AbortSignalLike;
    },
  ): Promise<import("vael:results").Result<T, E>>;

  /**
   * Synchronous counterpart to `retry()` for synchronous `Result`-returning
   * operations.
   *
   * Non-zero retry delays must supply a synchronous `sleeper`.
   *
   * @param operation Synchronous function receiving `{ attempt, signal }` and returning a `Result`.
   * @param options Synchronous retry configuration.
   * @returns Winning `Ok<T>` or final `Fail<never, E>`.
   * @throws {TypeError} when `operation` is not a function or returns a non-`Result`.
   * @throws {ResilienceError} (`VAEL_RESILIENCE_INVALID_POLICY`) when returning a `PromiseLike` or retrying `delayMs > 0` without a sync `sleeper`.
   * @example
   * ```ts
   * import { fail, ok } from "vael:results";
   * import { Delay, retrySync } from "vael:resilience";
   *
   * let attempts = 0;
   * const res = retrySync(
   *   () => (++attempts < 2 ? fail("E_BUSY") : ok("ready")),
   *   { maxAttempts: 3, delay: Delay.fixed(0) },
   * );
   * console.log(res.valueOr("unavailable")); // "ready"
   * ```
   * @since 0.0.0-alpha.5
   */
  export function retrySync<T, E>(
    operation: (context: {
      readonly attempt: number;
      readonly signal: import("vael:concurrency").CancellationSignal;
    }) => import("vael:results").Result<T, E>,
    options: Omit<RetryConfig<E>, "sleeper"> & {
      readonly signal?: import("vael:concurrency").AbortSignalLike;
      readonly sleeper?: (ms: number) => void;
    },
  ): import("vael:results").Result<T, E>;
}
