/**
 * Structured concurrency, cancellation tokens, synchronization primitives,
 * bounded async queues, parallel combinators, and timer utilities.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * `Scope` and `scoped()` enforce structured task lifetimes: sibling tasks are
 * cancelled fail-fast on failure, unjoined task rejections never leak as
 * unhandled rejections, and registered `defer()` / `use()` cleanups always
 * await in LIFO order before `close()` settles.
 *
 * @example
 * ```ts
 * import { map, scoped, sleep } from "vael:concurrency";
 *
 * const results = await scoped(async (scope) => {
 *   const task = scope.spawn(async (signal) => {
 *     await sleep(10, { signal });
 *     return "warm";
 *   });
 *   const items = await map([1, 2, 3], async (n, _idx, signal) => {
 *     signal.throwIfAborted();
 *     return n * 2;
 *   }, { concurrency: 2, signal: scope.signal });
 *   return { status: await task.join(), items };
 * });
 * console.log(results);
 * ```
 *
 * @since 0.0.0-alpha.5
 */
declare module "vael:concurrency" {
  /**
   * Event object delivered to `"abort"` listeners.
   *
   * @since 0.0.0-alpha.5
   */
  export interface AbortEventLike {
    /** Event type (`"abort"`). @since 0.0.0-alpha.5 */
    readonly type: "abort";
    /** Signal that dispatched the event. @since 0.0.0-alpha.5 */
    readonly target: unknown;
    /** Current target while dispatching. @since 0.0.0-alpha.5 */
    readonly currentTarget: unknown;
  }

  /**
   * Minimal abort-signal contract interoperable with `CancellationSignal` and
   * standard abort controllers.
   *
   * @since 0.0.0-alpha.5
   */
  export interface AbortSignalLike {
    /** Whether the signal has already been aborted. @since 0.0.0-alpha.5 */
    readonly aborted: boolean;

    /** Optional abort reason value. @since 0.0.0-alpha.5 */
    readonly reason?: unknown;

    /**
     * Register an `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Callback invoked when the signal aborts.
     * @param options Optional listener flags (`{ once }`).
     * @example
     * ```ts
     * import { CancellationSource, type AbortSignalLike } from "vael:concurrency";
     *
     * const source = new CancellationSource();
     * const sig: AbortSignalLike = source.signal;
     * sig.addEventListener("abort", () => console.log("aborted"), { once: true });
     * source.cancel();
     * ```
     * @since 0.0.0-alpha.5
     */
    addEventListener(
      type: "abort",
      listener: ((event: AbortEventLike) => void) | { handleEvent(event: AbortEventLike): void },
      options?: { readonly once?: boolean },
    ): void;

    /**
     * Unregister a previously registered `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Listener callback to remove.
     * @example
     * ```ts
     * import { CancellationSource, type AbortSignalLike } from "vael:concurrency";
     *
     * const source = new CancellationSource();
     * const sig: AbortSignalLike = source.signal;
     * const onAbort = () => console.log("aborted");
     * sig.addEventListener("abort", onAbort);
     * sig.removeEventListener?.("abort", onAbort);
     * ```
     * @since 0.0.0-alpha.5
     */
    removeEventListener?(
      type: "abort",
      listener: ((event: AbortEventLike) => void) | { handleEvent(event: AbortEventLike): void },
    ): void;
  }

  /**
   * Synchronous resource contract compatible with `using` and `Scope.use()`,
   * independent of global `Disposable` lib settings.
   *
   * @since 0.0.0-alpha.5
   */
  export interface DisposableLike {
    /**
     * Synchronously release the resource.
     *
     * @example
     * ```ts
     * import { CancellationSource, type DisposableLike } from "vael:concurrency";
     *
     * const resource: DisposableLike = new CancellationSource();
     * resource[Symbol.dispose]();
     * ```
     * @since 0.0.0-alpha.5
     */
    [Symbol.dispose](): void;
  }

  /**
   * Asynchronous resource contract compatible with `await using` and
   * `Scope.use()`, independent of global `AsyncDisposable` lib settings.
   *
   * @since 0.0.0-alpha.5
   */
  export interface AsyncDisposableLike {
    /**
     * Asynchronously release the resource.
     *
     * @returns Promise resolving once cleanup finishes.
     * @example
     * ```ts
     * import { Scope, type AsyncDisposableLike } from "vael:concurrency";
     *
     * const scope: AsyncDisposableLike = new Scope();
     * await scope[Symbol.asyncDispose]();
     * ```
     * @since 0.0.0-alpha.5
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Machine-readable error codes raised on `ConcurrencyError.code`.
   *
   * @since 0.0.0-alpha.5
   */
  export type ConcurrencyErrorCode =
    | "VAEL_CONCURRENCY_INVALID_ARGUMENT"
    | "VAEL_CONCURRENCY_NO_TIMER"
    | "VAEL_CONCURRENCY_CLOSED"
    | "VAEL_CONCURRENCY_SCOPE_CLOSED"
    | "VAEL_CONCURRENCY_DEADLOCK"
    | "VAEL_CONCURRENCY_FULL"
    | "VAEL_CONCURRENCY_TOO_MANY_WAITERS";

  /**
   * Error raised by `vael:concurrency` primitives for invalid arguments,
   * closed queues/scopes, or unavailable host timers.
   *
   * @since 0.0.0-alpha.5
   */
  export class ConcurrencyError extends Error {
    /**
     * Construct a `ConcurrencyError` with `code`, optional `message`, and
     * optional `ErrorOptions`.
     *
     * @param code Non-empty machine-readable error code.
     * @param message Human-readable description (defaults to `code`).
     * @param options Optional `ErrorOptions` (for example `{ cause }`).
     * @throws {TypeError} when `code` is not a non-empty string or `options` is invalid.
     * @example
     * ```ts
     * import { ConcurrencyError } from "vael:concurrency";
     *
     * const err = new ConcurrencyError("VAEL_CONCURRENCY_CLOSED", "queue closed");
     * console.log(err.code, err.name); // "VAEL_CONCURRENCY_CLOSED" "ConcurrencyError"
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(
      code: ConcurrencyErrorCode,
      message?: string,
      options?: { readonly cause?: unknown },
    );

    /**
     * Error class name (`"ConcurrencyError"`).
     *
     * @since 0.0.0-alpha.5
     */
    override readonly name: "ConcurrencyError";

    /**
     * Machine-readable error code.
     *
     * @since 0.0.0-alpha.5
     */
    readonly code: ConcurrencyErrorCode;

    /**
     * Discriminant tag (`"ConcurrencyError"`), branded as a `TaggedError` so
     * `isTaggedError`, `matchError`, `findCause`, and `formatError` accept it.
     *
     * @since 0.0.0-alpha.5
     */
    readonly _tag: "ConcurrencyError";
  }

  /**
   * Whether host timer hooks (`createTimer` / `cancelTimer`) are available in
   * the current runtime for `sleep()`, `timeout()`, and
   * `CancellationSignal.timeout()`.
   *
   * @since 0.0.0-alpha.5
   */
  export const hasTimers: boolean;

  /**
   * Read-only cancellation token implementing `AbortSignalLike` with
   * `onCancel` subscriptions and `throwIfAborted()`.
   *
   * Cannot be instantiated directly; create via `new CancellationSource()` or
   * static factories `aborted()`, `any()`, and `timeout()`.
   *
   * @since 0.0.0-alpha.5
   */
  export class CancellationSignal implements AbortSignalLike {
    /**
     * Private constructor; create instances via `new CancellationSource()`,
     * `CancellationSignal.aborted()`, `CancellationSignal.any()`, or
     * `CancellationSignal.timeout()`.
     *
     * @example
     * ```ts
     * import { CancellationSource } from "vael:concurrency";
     *
     * const source = new CancellationSource();
     * console.log(source.signal.aborted); // false
     * ```
     * @since 0.0.0-alpha.5
     */
    private constructor();

    /** Whether cancellation has been triggered. @since 0.0.0-alpha.5 */
    readonly aborted: boolean;

    /** Cancellation reason (`undefined` until cancelled). @since 0.0.0-alpha.5 */
    readonly reason: unknown;

    /**
     * Register an `"abort"` listener (ignored if already aborted or `type !== "abort"`).
     *
     * @param type Event type (`"abort"`).
     * @param listener Callback invoked on cancellation.
     * @param options Optional listener flags (`{ once }`).
     * @example
     * ```ts
     * import { CancellationSource } from "vael:concurrency";
     *
     * const source = new CancellationSource();
     * source.signal.addEventListener("abort", () => console.log("cancelled"), { once: true });
     * source.cancel("done");
     * ```
     * @since 0.0.0-alpha.5
     */
    addEventListener(
      type: "abort",
      listener: ((event: AbortEventLike) => void) | { handleEvent(event: AbortEventLike): void },
      options?: { readonly once?: boolean },
    ): void;

    /**
     * Unregister a previously registered `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Listener callback to remove.
     * @example
     * ```ts
     * import { CancellationSource } from "vael:concurrency";
     *
     * const source = new CancellationSource();
     * const onAbort = () => console.log("cancelled");
     * source.signal.addEventListener("abort", onAbort);
     * source.signal.removeEventListener("abort", onAbort);
     * ```
     * @since 0.0.0-alpha.5
     */
    removeEventListener(
      type: "abort",
      listener: ((event: AbortEventLike) => void) | { handleEvent(event: AbortEventLike): void },
    ): void;

    /**
     * Dispose helper attached to `CancellationSignal.any()` and
     * `CancellationSignal.timeout()` signals; cancels the source and cleans up
     * parent listeners / timers.
     *
     * @example
     * ```ts
     * import { CancellationSignal } from "vael:concurrency";
     *
     * const signal = CancellationSignal.timeout(60_000);
     * signal.dispose?.();
     * console.log(signal.aborted); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    dispose?(): void;

    /**
     * Subscribe to cancellation and receive the cancellation `reason`,
     * returning an idempotent unsubscribe callback.
     *
     * If the signal is already aborted, `listener(reason)` is invoked
     * synchronously before returning a no-op unsubscriber.
     *
     * @param listener Callback invoked with the cancellation reason.
     * @returns Unsubscribe function.
     * @throws {TypeError} when `listener` is not a function.
     * @example
     * ```ts
     * import { CancellationSource } from "vael:concurrency";
     *
     * const source = new CancellationSource();
     * const unsub = source.signal.onCancel((reason) => console.log("stopped:", reason));
     * source.cancel("timeout");
     * unsub();
     * ```
     * @since 0.0.0-alpha.5
     */
    onCancel(listener: (reason: unknown) => void): () => void;

    /**
     * Throw the cancellation `Error` reason (or `CancelledError` wrapping
     * non-`Error` reasons) if this signal is aborted.
     *
     * @throws {Error} when `aborted` is `true`.
     * @example
     * ```ts
     * import { CancellationSignal } from "vael:concurrency";
     *
     * const signal = CancellationSignal.aborted("stop");
     * // Throws CancelledError with reason "stop"
     * signal.throwIfAborted();
     * ```
     * @since 0.0.0-alpha.5
     */
    throwIfAborted(): void;

    /**
     * Create an already-aborted `CancellationSignal`.
     *
     * @param reason Optional abort reason (defaults to `new CancelledError()`).
     * @returns Aborted `CancellationSignal`.
     * @example
     * ```ts
     * import { CancellationSignal } from "vael:concurrency";
     *
     * const sig = CancellationSignal.aborted("shutdown");
     * console.log(sig.aborted, sig.reason); // true "shutdown"
     * ```
     * @since 0.0.0-alpha.5
     */
    static aborted(reason?: unknown): CancellationSignal;

    /**
     * Create a `CancellationSignal` that aborts when any signal in `signals`
     * aborts. The returned signal exposes `dispose()` (and `[Symbol.dispose]`)
     * to unlink all parent listeners when no longer needed.
     *
     * @param signals Iterable of parent `AbortSignalLike` instances.
     * @returns Composite `CancellationSignal`.
     * @throws {TypeError} when `signals` is not iterable or contains an invalid signal.
     * @example
     * ```ts
     * import { CancellationSignal, CancellationSource } from "vael:concurrency";
     *
     * const a = new CancellationSource();
     * const b = new CancellationSource();
     * const merged = CancellationSignal.any([a.signal, b.signal]);
     * b.cancel("b_stopped");
     * console.log(merged.aborted); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    static any(signals: Iterable<AbortSignalLike>): CancellationSignal;

    /**
     * Create a `CancellationSignal` that aborts with `TimeoutError` after
     * `ms` milliseconds.
     *
     * @param ms Delay in milliseconds (`0..=2_147_483_647`).
     * @returns Timer-backed `CancellationSignal` with `dispose()`/`[Symbol.dispose]`
     * to cancel the pending host timer early.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT` or `VAEL_CONCURRENCY_NO_TIMER`).
     * @example
     * ```ts
     * import { CancellationSignal, sleep } from "vael:concurrency";
     *
     * const signal = CancellationSignal.timeout(50);
     * await sleep(100, { signal }).catch((err) => console.log(err.name)); // "TimeoutError"
     * ```
     * @since 0.0.0-alpha.5
     */
    static timeout(ms: number): CancellationSignal;
  }

  /**
   * Options accepted by `new CancellationSource(options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface CancellationSourceOptions {
    /**
     * Optional parent signal whose abort propagates to this source and is
     * automatically unlinked on cancellation or disposal.
     *
     * @since 0.0.0-alpha.5
     */
    readonly signal?: AbortSignalLike;
  }

  /**
   * Disposable controller for a `CancellationSignal`, optionally linked to a
   * parent `AbortSignalLike` whose listener is automatically unlinked on
   * cancellation or `[Symbol.dispose]()`.
   *
   * @since 0.0.0-alpha.5
   */
  export class CancellationSource implements DisposableLike {
    /**
     * Construct a `CancellationSource`, optionally linked to `options.signal`.
     *
     * @param options Optional parent `signal`.
     * @throws {TypeError} when `options` or `options.signal` is invalid.
     * @example
     * ```ts
     * import { CancellationSource } from "vael:concurrency";
     *
     * const parent = new CancellationSource();
     * using child = new CancellationSource({ signal: parent.signal });
     * parent.cancel("parent_done");
     * console.log(child.signal.aborted); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(options?: CancellationSourceOptions);

    /**
     * Read-only `CancellationSignal` controlled by this source.
     *
     * @since 0.0.0-alpha.5
     */
    readonly signal: CancellationSignal;

    /**
     * Cancel the associated `signal` idempotently, unlinking any parent
     * signal listeners and invoking subscribers.
     *
     * @param reason Optional cancellation reason (defaults to `new CancelledError()`).
     * @throws {AggregateError} when multiple cancellation listeners throw.
     * @example
     * ```ts
     * import { CancellationSource } from "vael:concurrency";
     *
     * const source = new CancellationSource();
     * source.cancel(new Error("user cancelled"));
     * console.log(source.signal.aborted); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    cancel(reason?: unknown): void;

    /**
     * Dispose this source by cancelling with `CancelledError("CancellationSource disposed")`
     * and detaching parent signal listeners.
     *
     * @example
     * ```ts
     * import { CancellationSource } from "vael:concurrency";
     *
     * {
     *   using source = new CancellationSource();
     *   console.log(source.signal.aborted); // false
     * }
     * ```
     * @since 0.0.0-alpha.5
     */
    [Symbol.dispose](): void;
  }

  /**
   * Create a composite `CancellationSource` that cancels on the first aborted
   * input signal and unlinks all parent listeners when cancelled or disposed.
   *
   * @param signals Iterable of parent `AbortSignalLike` instances.
   * @returns Linked `CancellationSource`.
   * @throws {TypeError} when `signals` is not iterable or contains an invalid signal.
   * @example
   * ```ts
   * import { CancellationSource, linkSignals } from "vael:concurrency";
   *
   * const s1 = new CancellationSource();
   * const s2 = new CancellationSource();
   * using linked = linkSignals([s1.signal, s2.signal]);
   * s1.cancel("first");
   * console.log(linked.signal.aborted); // true
   * ```
   * @since 0.0.0-alpha.5
   */
  export function linkSignals(signals: Iterable<AbortSignalLike>): CancellationSource;

  /**
   * Externally resolvable/rejectable `Promise` wrapper with idempotent
   * `resolve()` and `reject()` methods returning whether this call settled
   * the deferred.
   *
   * @since 0.0.0-alpha.5
   */
  export class Deferred<T = void> {
    /**
     * Construct an unsettled `Deferred`.
     *
     * @example
     * ```ts
     * import { Deferred } from "vael:concurrency";
     *
     * const d = new Deferred<string>();
     * d.resolve("ready");
     * console.log(await d.promise); // "ready"
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor();

    /** Underlying `Promise<T>`. @since 0.0.0-alpha.5 */
    readonly promise: Promise<T>;

    /** Whether `resolve` or `reject` has already been called. @since 0.0.0-alpha.5 */
    readonly settled: boolean;

    /**
     * Resolve `promise` if not already settled.
     *
     * @param value Fulfillment value or `PromiseLike<T>`.
     * @returns `true` if this call settled the deferred, `false` if already settled.
     * @example
     * ```ts
     * import { Deferred } from "vael:concurrency";
     *
     * const d = new Deferred<number>();
     * console.log(d.resolve(1), d.resolve(2)); // true false
     * ```
     * @since 0.0.0-alpha.5
     */
    resolve(value?: T | PromiseLike<T>): boolean;

    /**
     * Reject `promise` if not already settled.
     *
     * @param reason Rejection reason.
     * @returns `true` if this call settled the deferred, `false` if already settled.
     * @example
     * ```ts
     * import { Deferred } from "vael:concurrency";
     *
     * const d = new Deferred<number>();
     * d.reject(new Error("aborted"));
     * await d.promise.catch((err) => console.log(err.message));
     * ```
     * @since 0.0.0-alpha.5
     */
    reject(reason?: unknown): boolean;
  }

  /**
   * Disposable permit handle returned by `Semaphore.acquire` / `tryAcquire`
   * and `Mutex.acquire` / `tryAcquire`.
   *
   * Releasing is idempotent; both `release()` and `using` (`[Symbol.dispose]()`)
   * return the acquired permit(s).
   *
   * @since 0.0.0-alpha.5
   */
  export interface Permit extends DisposableLike {
    /** Whether this permit has already been released. @since 0.0.0-alpha.5 */
    readonly released: boolean;

    /**
     * Release the permit(s) back to the owning `Semaphore` or `Mutex`.
     *
     * @example
     * ```ts
     * import { Semaphore } from "vael:concurrency";
     *
     * const sem = new Semaphore(1);
     * const permit = await sem.acquire();
     * try {
     *   console.log(sem.available); // 0
     * } finally {
     *   permit.release();
     * }
     * ```
     * @since 0.0.0-alpha.5
     */
    release(): void;

    /**
     * Release the permit(s) when leaving a `using` block.
     *
     * @example
     * ```ts
     * import { Mutex } from "vael:concurrency";
     *
     * const mutex = new Mutex();
     * {
     *   using _lock = await mutex.acquire();
     *   console.log(mutex.locked); // true
     * }
     * console.log(mutex.locked); // false
     * ```
     * @since 0.0.0-alpha.5
     */
    [Symbol.dispose](): void;
  }

  /**
   * Options accepted by `Mutex.acquire`, `Mutex.withLock`, `Latch.wait`,
   * `Queue.push`, `Queue.take`, and `sleep`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface WaitOptions {
    /**
     * Optional cancellation signal to abort waiting.
     *
     * @since 0.0.0-alpha.5
     */
    readonly signal?: AbortSignalLike;

    /**
     * Optional short-hand deadline in milliseconds; rejects with `TimeoutError`
     * when the wait is not satisfied in time.
     *
     * @since 0.0.0-alpha.5
     */
    readonly timeoutMs?: number;
  }

  /**
   * Options accepted by `new Semaphore(...)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface SemaphoreOptions {
    /** Positive integer capacity (`>= 1`). @since 0.0.0-alpha.5 */
    readonly maxPermits: number;
    /** Maximum concurrent waiters (positive integer, defaults to 65536). @since 0.0.0-alpha.5 */
    readonly maxWaiters?: number;
  }

  /**
   * Options accepted by `new Latch(...)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface LatchOptions {
    /** Initial open state (defaults to `false`). @since 0.0.0-alpha.5 */
    readonly initialOpen?: boolean;
    /** Maximum concurrent waiters (positive integer, defaults to 65536). @since 0.0.0-alpha.5 */
    readonly maxWaiters?: number;
  }

  /**
   * Options accepted by `Semaphore.acquire` and `Semaphore.withPermit`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface SemaphoreAcquireOptions extends WaitOptions {
    /**
     * Number of permits to acquire (integer `1..=maxPermits`, defaults to `1`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly permits?: number;
  }

  /**
   * Counting semaphore with strict head-of-line FIFO waiter scheduling and
   * cancellable `acquire()`.
   *
   * @since 0.0.0-alpha.5
   */
  export class Semaphore {
    /**
     * Construct a `Semaphore` with `maxPermits` capacity.
     *
     * @param maxPermits Positive integer capacity (`>= 1`).
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `maxPermits` is not a positive integer.
     * @example
     * ```ts
     * import { Semaphore } from "vael:concurrency";
     *
     * const sem = new Semaphore(4);
     * const res = await sem.withPermit(async () => "work");
     * console.log(res, sem.available); // "work" 4
     * ```
     * @example
     * ```ts
     * import { Semaphore } from "vael:concurrency";
     *
     * const sem = new Semaphore(3);
     * {
     *   using _permit = await sem.acquire({ permits: 2 });
     *   console.log(sem.available); // 1
     * }
     * console.log(sem.available); // 3
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(maxPermits: number, options?: { readonly maxWaiters?: number });
    constructor(options: SemaphoreOptions);

    /** Configured maximum permit count. @since 0.0.0-alpha.5 */
    readonly maxPermits: number;

    /** Maximum concurrent waiters (defaults to 65536). @since 0.0.0-alpha.5 */
    readonly maxWaiters: number;

    /** Number of currently available permits. @since 0.0.0-alpha.5 */
    readonly available: number;

    /** Number of queued waiters awaiting permits. @since 0.0.0-alpha.5 */
    readonly waiting: number;

    /**
     * Attempt to acquire `permits` immediately without queueing.
     *
     * @param permits Number of permits to acquire (defaults to `1`).
     * @returns Disposable `Permit` on success, or `null` if insufficient permits or waiters are queued.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `permits` is invalid.
     * @example
     * ```ts
     * import { Semaphore } from "vael:concurrency";
     *
     * const sem = new Semaphore(1);
     * using permit = sem.tryAcquire();
     * console.log(permit !== null, sem.tryAcquire()); // true null
     * ```
     * @since 0.0.0-alpha.5
     */
    tryAcquire(permits?: number): Permit | null;

    /**
     * Asynchronously acquire `options.permits` (default `1`) in strict FIFO order.
     *
     * @param options Optional `{ permits, signal }`.
     * @returns Promise resolving to a disposable `Permit`.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `permits` is invalid.
     * @throws {Error} when `options.signal` aborts while waiting.
     * @example
     * ```ts
     * import { Semaphore } from "vael:concurrency";
     *
     * const sem = new Semaphore(2);
     * using permit = await sem.acquire();
     * console.log(sem.available); // 1
     * ```
     * @example
     * ```ts
     * import { CancellationSignal, Semaphore } from "vael:concurrency";
     *
     * const sem = new Semaphore(2);
     * using batch = await sem.acquire({ permits: 2, signal: CancellationSignal.timeout(100) });
     * console.log(sem.available); // 0
     * ```
     * @since 0.0.0-alpha.5
     */
    acquire(options?: SemaphoreAcquireOptions): Promise<Permit>;

    /**
     * Acquire permit(s), execute `fn()`, and guarantee `permit.release()` in
     * `finally`.
     *
     * @param fn Async or sync callback executed while holding the permit.
     * @param options Optional `{ permits, signal }`.
     * @returns Promise resolving to `Awaited<T>`.
     * @throws {TypeError} when `fn` is not a function.
     * @example
     * ```ts
     * import { Semaphore } from "vael:concurrency";
     *
     * const sem = new Semaphore(2);
     * const out = await sem.withPermit(async () => "fetched");
     * console.log(out); // "fetched"
     * ```
     * @example
     * ```ts
     * import { Semaphore } from "vael:concurrency";
     *
     * const sem = new Semaphore(4);
     * const result = await sem.withPermit(async () => "heavy-job", { permits: 2 });
     * console.log(result);
     * ```
     * @since 0.0.0-alpha.5
     */
    withPermit<T>(
      fn: () => PromiseLike<T> | T,
      options?: SemaphoreAcquireOptions,
    ): Promise<T>;
  }

  /**
   * Mutual-exclusion lock backed by a 1-permit FIFO `Semaphore`.
   *
   * @since 0.0.0-alpha.5
   */
  export class Mutex {
    /**
     * Construct an unlocked `Mutex`.
     *
     * @example
     * ```ts
     * import { Mutex } from "vael:concurrency";
     *
     * const mutex = new Mutex();
     * console.log(mutex.locked); // false
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor();

    /** Whether the mutex is currently held. @since 0.0.0-alpha.5 */
    readonly locked: boolean;

    /**
     * Attempt to acquire the lock immediately without queueing.
     *
     * @returns Disposable `Permit` on success, or `null` if locked.
     * @example
     * ```ts
     * import { Mutex } from "vael:concurrency";
     *
     * const mutex = new Mutex();
     * using lock = mutex.tryAcquire();
     * console.log(lock !== null, mutex.locked); // true true
     * ```
     * @since 0.0.0-alpha.5
     */
    tryAcquire(): Permit | null;

    /**
     * Asynchronously acquire the mutex lock in FIFO order.
     *
     * @param options Optional `{ signal }`.
     * @returns Promise resolving to a disposable `Permit`.
     * @throws {TypeError} when `options` is provided and not an object.
     * @throws {Error} (`CancelledError` / `TimeoutError` / signal reason) when `options.signal` aborts while waiting.
     * @example
     * ```ts
     * import { Mutex } from "vael:concurrency";
     *
     * const mutex = new Mutex();
     * using _guard = await mutex.acquire();
     * console.log(mutex.locked); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    acquire(options?: WaitOptions): Promise<Permit>;

    /**
     * Acquire the lock, execute `fn()`, and release in `finally`.
     *
     * @param fn Async or sync callback executed while holding the lock.
     * @param options Optional `{ signal }`.
     * @returns Promise resolving to `Awaited<T>`.
     * @throws {TypeError} when `fn` is not a function.
     * @example
     * ```ts
     * import { Mutex } from "vael:concurrency";
     *
     * const mutex = new Mutex();
     * let count = 0;
     * await mutex.withLock(async () => {
     *   count += 1;
     * });
     * console.log(count); // 1
     * ```
     * @since 0.0.0-alpha.5
     */
    withLock<T>(fn: () => PromiseLike<T> | T, options?: WaitOptions): Promise<T>;
  }

  /**
   * Reusable async gate supporting `open()`, `close()`, `release()`, and `wait()`.
   *
   * @since 0.0.0-alpha.5
   */
  export class Latch {
    /**
     * Construct a `Latch` initially closed (or open if `initialOpen` is `true`).
     *
     * @param initialOpen Initial open state (defaults to `false`).
     * @throws {TypeError} when `initialOpen` is provided and not a boolean.
     * @example
     * ```ts
     * import { Latch } from "vael:concurrency";
     *
     * const ready = new Latch();
     * console.log(ready.isOpen); // false
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(initialOpen?: boolean, options?: { readonly maxWaiters?: number });
    constructor(options: LatchOptions);

    /** Whether the latch is currently open (subsequent `wait()` resolves immediately). @since 0.0.0-alpha.5 */
    readonly isOpen: boolean;

    /**
     * Open the latch and wake all currently waiting callers.
     *
     * @example
     * ```ts
     * import { Latch } from "vael:concurrency";
     *
     * const ready = new Latch();
     * ready.open();
     * await ready.wait();
     * ```
     * @since 0.0.0-alpha.5
     */
    open(): void;

    /**
     * Close the latch so future `wait()` calls suspend until `open()` or `release()`.
     *
     * @example
     * ```ts
     * import { Latch } from "vael:concurrency";
     *
     * const gate = new Latch(true);
     * gate.close();
     * console.log(gate.isOpen); // false
     * ```
     * @since 0.0.0-alpha.5
     */
    close(): void;

    /**
     * Wake all currently waiting callers without changing `isOpen`.
     *
     * @example
     * ```ts
     * import { Latch } from "vael:concurrency";
     *
     * const pulse = new Latch();
     * const waiter = pulse.wait();
     * pulse.release();
     * await waiter;
     * ```
     * @since 0.0.0-alpha.5
     */
    release(): void;

    /**
     * Wait until the latch opens or `release()` is called.
     *
     * @param options Optional `{ signal }` to cancel waiting.
     * @returns Promise resolving when released or immediately if `isOpen`.
     * @throws {TypeError} when `options` is provided and not an object.
     * @throws {Error} (`CancelledError` / `TimeoutError` / signal reason) when `options.signal` aborts while waiting.
     * @example
     * ```ts
     * import { Latch } from "vael:concurrency";
     *
     * const ready = new Latch();
     * queueMicrotask(() => ready.open());
     * await ready.wait();
     * ```
     * @since 0.0.0-alpha.5
     */
    wait(options?: WaitOptions): Promise<void>;
  }

  /**
   * Overflow policy when pushing to a full `Queue`.
   *
   * @since 0.0.0-alpha.5
   */
  export type QueueOverflow = "block" | "drop-newest" | "drop-oldest" | "reject";

  /**
   * Options accepted by `new Queue(options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface QueueOptions {
    /**
     * Maximum buffered item count (positive integer or `Infinity`, defaults to
     * `64`). This bounds buffered items only, not blocked waiters.
     *
     * @since 0.0.0-alpha.5
     */
    readonly capacity?: number;

    /**
     * Maximum concurrent blocked push+take waiters (positive integer, defaults
     * to `65536`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly maxWaiters?: number;

    /**
     * Strategy when the buffer is full (defaults to `"block"`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly overflow?: QueueOverflow;
  }

  /**
   * Non-blocking result returned by `Queue.tryTake()`.
   *
   * @since 0.0.0-alpha.5
   */
  export type QueueTakeResult<T> =
    | { readonly ok: true; readonly value: T }
    | { readonly ok: false };

  /**
   * Bounded async FIFO queue supporting backpressure, overflow strategies,
   * graceful `close()`, error propagation via `fail()`, and `for await ... of`.
   *
   * @since 0.0.0-alpha.5
   */
  export class Queue<T> implements AsyncIterable<T> {
    /**
     * Construct a `Queue` with optional `capacity` and `overflow` policy.
     *
     * @param options Optional queue configuration.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `capacity` or `overflow` is invalid.
     * @example
     * ```ts
     * import { Queue } from "vael:concurrency";
     *
     * const queue = new Queue<number>({ capacity: 8 });
     * await queue.push(1);
     * queue.close();
     * for await (const item of queue) {
     *   console.log(item);
     * }
     * ```
     * @example
     * ```ts
     * import { Queue } from "vael:concurrency";
     *
     * const ring = new Queue<string>({ capacity: 2, overflow: "drop-oldest" });
     * await ring.push("a");
     * await ring.push("b");
     * await ring.push("c");
     * console.log(await ring.take()); // "b"
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(options?: QueueOptions);

    /** Maximum buffered item count. @since 0.0.0-alpha.5 */
    readonly capacity: number;

    /** Maximum concurrent blocked waiters (defaults to 65536). @since 0.0.0-alpha.5 */
    readonly maxWaiters: number;

    /** Current number of buffered items. @since 0.0.0-alpha.5 */
    readonly size: number;

    /** Whether `close()` or `fail()` has been called. @since 0.0.0-alpha.5 */
    readonly closed: boolean;

    /**
     * Attempt to enqueue `value` synchronously without blocking.
     *
     * @param value Item to enqueue.
     * @returns `true` if delivered/enqueued (or evicted oldest under `"drop-oldest"`), `false` if full.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_CLOSED`) when the queue is closed or failed.
     * @example
     * ```ts
     * import { Queue } from "vael:concurrency";
     *
     * const q = new Queue<number>({ capacity: 1 });
     * console.log(q.tryPush(1), q.tryPush(2)); // true false
     * ```
     * @since 0.0.0-alpha.5
     */
    tryPush(value: T): boolean;

    /**
     * Enqueue `value`, applying the configured `overflow` strategy when full.
     *
     * @param value Item to enqueue.
     * @param options Optional `{ signal }` to abort blocked waiting.
     * @returns Promise resolving to `true` if enqueued/delivered or `false` under `"drop-newest"`.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_CLOSED` or `VAEL_CONCURRENCY_FULL` under `"reject"`).
     * @example
     * ```ts
     * import { Queue } from "vael:concurrency";
     *
     * const q = new Queue<string>({ capacity: 4 });
     * await q.push("job-1");
     * console.log(await q.take()); // "job-1"
     * ```
     * @example
     * ```ts
     * import { Queue } from "vael:concurrency";
     *
     * const q = new Queue<string>({ capacity: 1, overflow: "drop-newest" });
     * console.log(await q.push("a"), await q.push("b")); // true false
     * ```
     * @since 0.0.0-alpha.5
     */
    push(value: T, options?: WaitOptions): Promise<boolean>;

    /**
     * Attempt to dequeue an item synchronously without waiting.
     *
     * @returns `{ ok: true, value }` or `{ ok: false }` if empty.
     * @throws {unknown} the error passed to `fail(error)` when empty and failed.
     * @example
     * ```ts
     * import { Queue } from "vael:concurrency";
     *
     * const q = new Queue<number>();
     * q.tryPush(7);
     * console.log(q.tryTake()); // { ok: true, value: 7 }
     * ```
     * @since 0.0.0-alpha.5
     */
    tryTake(): QueueTakeResult<T>;

    /**
     * Dequeue the next item, waiting until available or rejecting on close/fail/cancel.
     *
     * Native Promise resolution is used, so a thenable payload is assimilated by
     * the returned Promise. Use {@link Queue.takeEnvelope} to retrieve the raw
     * payload without Promise assimilation.
     *
     * @param options Optional `{ signal }` to abort waiting.
     * @returns Promise resolving to the next dequeued item.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_CLOSED`) when closed and empty.
     * @example
     * ```ts
     * import { Queue } from "vael:concurrency";
     *
     * const q = new Queue<number>();
     * await q.push(42);
     * console.log(await q.take()); // 42
     * ```
     * @since 0.0.0-alpha.5
     */
    take(options?: WaitOptions): Promise<T>;

    /**
     * Dequeue the next item as a raw `{ value }` envelope, waiting until
     * available or rejecting on close/fail/cancel.
     *
     * The returned Promise always resolves with a null-prototype envelope
     * object, so arbitrary payloads remain retrievable without native Promise
     * assimilation even when `Object.prototype.then` is poisoned.
     *
     * @param options Optional `{ signal }` to abort waiting.
     * @returns Promise resolving to `{ value }` with the raw payload.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_CLOSED`) when closed and empty.
     * @example
     * ```ts
     * import { Queue } from "vael:concurrency";
     *
     * const q = new Queue<Promise<number> | { id: string }>();
     * await q.push(payload);
     * const { value } = await q.takeEnvelope();
     * ```
     * @since 0.0.0-alpha.5
     */
    takeEnvelope(options?: WaitOptions): Promise<{ readonly value: T }>;

    /**
     * Close the queue gracefully: pending/future pushes reject with
     * `VAEL_CONCURRENCY_CLOSED`, while buffered items remain readable via
     * `take()` / `tryTake()` until drained.
     *
     * @example
     * ```ts
     * import { Queue } from "vael:concurrency";
     *
     * const q = new Queue<string>();
     * await q.push("last");
     * q.close();
     * console.log(q.closed, await q.take()); // true "last"
     * ```
     * @since 0.0.0-alpha.5
     */
    close(): void;

    /**
     * Fail the queue with `error`: pending pushes reject with
     * `VAEL_CONCURRENCY_CLOSED` (`cause: error`), empty reads reject/throw
     * `error`, and buffered items remain readable until drained (a later
     * `fail()` overrides `close()` so late failures are never discarded).
     *
     * @param error Failure value propagated to consumers.
     * @example
     * ```ts
     * import { Queue } from "vael:concurrency";
     *
     * const q = new Queue<number>();
     * q.fail(new Error("upstream disconnected"));
     * await q.take().catch((err) => console.log(err.message));
     * ```
     * @since 0.0.0-alpha.5
     */
    fail(error: unknown): void;

    /**
     * Iterate queued items asynchronously until the queue is closed and drained.
     *
     * Terminates cleanly on `VAEL_CONCURRENCY_CLOSED` and rethrows `fail()` errors.
     *
     * @returns Async iterator yielding queued values.
     * @example
     * ```ts
     * import { Queue } from "vael:concurrency";
     *
     * const q = new Queue<number>();
     * await q.push(1);
     * await q.push(2);
     * q.close();
     * for await (const item of q) {
     *   console.log(item);
     * }
     * ```
     * @since 0.0.0-alpha.5
     */
    [Symbol.asyncIterator](): AsyncIterableIterator<T>;
  }

  /**
   * Lifecycle state of a task spawned inside a `Scope`.
   *
   * @since 0.0.0-alpha.5
   */
  export type TaskStatus = "running" | "succeeded" | "failed" | "cancelled";

  /**
   * Anti-Thenable task handle returned by `Scope.spawn()`.
   *
   * Never implements `.then`; inspect outcomes explicitly via `join()` or
   * `result()`, or dispose via `await using` (`[Symbol.asyncDispose]()`).
   *
   * @since 0.0.0-alpha.5
   */
  export interface Task<T> extends AsyncDisposableLike {
    /** Current task lifecycle status. @since 0.0.0-alpha.5 */
    readonly status: TaskStatus;

    /**
     * Await task completion, returning `T` or rejecting with the task's error.
     *
     * @returns Promise resolving to the task return value.
     * @throws {unknown} rejecting with the task's thrown/rejected error (or `CancelledError` / `TimeoutError` if cancelled).
     * @example
     * ```ts
     * import { scoped } from "vael:concurrency";
     *
     * const value = await scoped(async (scope) => {
     *   const task = scope.spawn(async () => 42);
     *   return await task.join();
     * });
     * console.log(value); // 42
     * ```
     * @since 0.0.0-alpha.5
     */
    join(): Promise<T>;

    /**
     * Await task completion as a `Result<T, Error>`, suppressing sibling
     * cascade cancellation for failures handled via `result()`.
     *
     * @returns Promise resolving to `Ok<T>` or `Fail<Error>` (via `failFrom`).
     * @throws {TypeError} if `vael:results` is unavailable on the host.
     * @example
     * ```ts
     * import { scoped } from "vael:concurrency";
     *
     * await scoped(async (scope) => {
     *   const risky = scope.spawn(async () => {
     *     throw new Error("optional step failed");
     *   });
     *   const res = await risky.result();
     *   console.log(res.valueOr("fallback")); // "fallback"
     * });
     * ```
     * @since 0.0.0-alpha.5
     */
    result(): Promise<import("vael:results").Result<T, Error>>;

    /**
     * Request cancellation of this individual task without cancelling sibling tasks.
     *
     * @param reason Optional cancellation reason.
     * @example
     * ```ts
     * import { scoped, sleep } from "vael:concurrency";
     *
     * await scoped(async (scope) => {
     *   const worker = scope.spawn(async (signal) => sleep(5000, { signal }));
     *   worker.cancel("no longer needed");
     * });
     * ```
     * @since 0.0.0-alpha.5
     */
    cancel(reason?: unknown): void;

    /**
     * Cancel this task and await its settlement when leaving an `await using` block.
     *
     * @returns Promise resolving once the task has settled.
     * @example
     * ```ts
     * import { scoped, sleep } from "vael:concurrency";
     *
     * await scoped(async (scope) => {
     *   await using bg = scope.spawn(async (signal) => sleep(1000, { signal }));
     *   console.log(bg.status); // "running"
     * });
     * ```
     * @since 0.0.0-alpha.5
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Options accepted by `new Scope(options)` and `scoped(fn, options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface ScopeOptions {
    /**
     * Optional parent abort signal linked to the scope's cancellation source.
     *
     * @since 0.0.0-alpha.5
     */
    readonly signal?: AbortSignalLike;

    /**
     * Optional maximum number of concurrently executing tasks within the scope
     * (positive integer or `Infinity`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly concurrency?: number;
  }

  /**
   * Structured concurrency scope tracking spawned `Task` handles and LIFO
   * `defer()` / `use()` cleanups with fail-fast sibling cancellation and
   * deterministic `close()`.
   *
   * @since 0.0.0-alpha.5
   */
  export class Scope implements AsyncDisposableLike {
    /**
     * Construct a structured concurrency `Scope`.
     *
     * @param options Optional `{ signal, concurrency }`.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `concurrency` is invalid.
     * @example
     * ```ts
     * import { Scope } from "vael:concurrency";
     *
     * await using scope = new Scope({ concurrency: 4 });
     * const task = scope.spawn(async () => "done");
     * console.log(await task.join()); // "done"
     * ```
     * @since 0.0.0-alpha.5
     */
    constructor(options?: ScopeOptions);

    /** Scope cancellation signal propagated to all spawned tasks. @since 0.0.0-alpha.5 */
    readonly signal: CancellationSignal;

    /** Whether `close()` has been initiated on this scope. @since 0.0.0-alpha.5 */
    readonly closed: boolean;

    /**
     * Spawn a supervised task bound to this scope's `CancellationSignal` and
     * optional `concurrency` semaphore.
     *
     * Unobserved task failures cancel sibling tasks and are surfaced by `close()`.
     *
     * @param fn Task body receiving the task's `CancellationSignal`.
     * @returns Frozen anti-Thenable `Task<T>` handle.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_SCOPE_CLOSED`) when the scope is already closed.
     * @throws {TypeError} when `fn` is not a function.
     * @example
     * ```ts
     * import { scoped } from "vael:concurrency";
     *
     * const pair = await scoped(async (scope) => {
     *   const left = scope.spawn(async () => "a");
     *   const right = scope.spawn(async () => "b");
     *   return [await left.join(), await right.join()];
     * });
     * console.log(pair); // ["a", "b"]
     * ```
     * @example
     * ```ts
     * import { scoped } from "vael:concurrency";
     *
     * const out = await scoped(async (scope) => {
     *   const task = scope.spawn(async () => {
     *     throw new Error("soft failure");
     *   });
     *   const res = await task.result();
     *   return res.valueOr("recovered");
     * });
     * console.log(out); // "recovered"
     * ```
     * @since 0.0.0-alpha.5
     */
    spawn<T>(fn: (signal: CancellationSignal) => PromiseLike<T> | T): Task<T>;

    /**
     * Register a cleanup callback to be awaited in LIFO order during `close()`,
     * after all spawned tasks settle.
     *
     * @param cleanup Sync or async cleanup callback.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_SCOPE_CLOSED`) when the scope is already closed.
     * @throws {TypeError} when `cleanup` is not a function.
     * @example
     * ```ts
     * import { scoped } from "vael:concurrency";
     *
     * await scoped(async (scope) => {
     *   scope.defer(async () => console.log("cleanup runs last"));
     * });
     * ```
     * @since 0.0.0-alpha.5
     */
    defer(cleanup: () => PromiseLike<void> | void): void;

    /**
     * Register a `DisposableLike` or `AsyncDisposableLike` resource with the
     * scope so it is disposed in LIFO order during `close()`, returning
     * `resource`.
     *
     * @param resource Resource implementing `[Symbol.dispose]` or `[Symbol.asyncDispose]`.
     * @returns The same `resource` instance.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_SCOPE_CLOSED`) when the scope is already closed.
     * @throws {TypeError} when `resource` has neither dispose symbol method.
     * @example
     * ```ts
     * import { CancellationSource, scoped } from "vael:concurrency";
     *
     * await scoped(async (scope) => {
     *   const owned = scope.use(new CancellationSource());
     *   console.log(owned.signal.aborted); // false
     * });
     * ```
     * @since 0.0.0-alpha.5
     */
    use<R extends DisposableLike | AsyncDisposableLike>(resource: R): R;

    /**
     * Idempotently close the scope: cancel any still-running tasks, await all
     * spawned tasks to settle, execute `defer`/`use` cleanups in LIFO order,
     * and rethrow any unobserved task failure or cleanup error (combining both
     * via `SuppressedError` when both occur).
     *
     * @returns Promise resolving when all tasks and cleanups have completed.
     * @throws {unknown} rethrowing any unobserved task failure or cleanup error (or `SuppressedError` when both fail).
     * @example
     * ```ts
     * import { Scope } from "vael:concurrency";
     *
     * const scope = new Scope();
     * scope.spawn(async () => "ok");
     * await scope.close();
     * console.log(scope.closed); // true
     * ```
     * @since 0.0.0-alpha.5
     */
    close(): Promise<void>;

    /**
     * Alias for `close()` supporting `await using scope = new Scope()`.
     *
     * @returns Promise resolving when the scope closes.
     * @throws {unknown} rethrowing any unobserved task failure or cleanup error (or `SuppressedError` when both fail).
     * @example
     * ```ts
     * import { Scope } from "vael:concurrency";
     *
     * {
     *   await using scope = new Scope();
     *   await scope.spawn(async () => 1).join();
     * }
     * ```
     * @since 0.0.0-alpha.5
     */
    [Symbol.asyncDispose](): Promise<void>;
  }

  /**
   * Create a `Scope`, run `fn(scope)`, cancel siblings if `fn` throws, and
   * deterministically await `scope.close()` in `finally` without masking the
   * primary body error.
   *
   * @param fn Async or sync scope body receiving `scope`.
   * @param options Optional `{ signal, concurrency }`.
   * @returns Promise resolving to `Awaited<T>`.
   * @throws {TypeError} when `fn` is not a function.
   * @example
   * ```ts
   * import { scoped } from "vael:concurrency";
   *
   * const sum = await scoped(async (scope) => {
   *   const a = scope.spawn(async () => 10);
   *   const b = scope.spawn(async () => 32);
   *   return (await a.join()) + (await b.join());
   * });
   * console.log(sum); // 42
   * ```
   * @since 0.0.0-alpha.5
   */
  export function scoped<T>(
    fn: (scope: Scope) => PromiseLike<T> | T,
    options?: ScopeOptions,
  ): Promise<T>;

  /**
   * Cancellable task function accepted by `all`, `allSettled`, `race`,
   * `raceOk`, and `timeout`.
   *
   * @since 0.0.0-alpha.5
   */
  export type TaskFn<T> = (signal: CancellationSignal) => PromiseLike<T> | T;

  /**
   * Options accepted by bounded parallel combinators (`all`, `map`, `allSettled`).
   *
   * @since 0.0.0-alpha.5
   */
  export interface ConcurrencyOptions {
    /**
     * Maximum number of concurrent tasks (positive integer or `Infinity`).
     * Defaults to `Infinity` for `all`/`allSettled`, and `16` for `map`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly concurrency?: number;

    /**
     * Optional parent cancellation signal.
     *
     * @since 0.0.0-alpha.5
     */
    readonly signal?: AbortSignalLike;

    /**
     * Whether combinators wait for cancelled/failed siblings to settle before
     * returning (`true` for `all`/`map`/`allSettled`, `false` for
     * `race`/`raceOk`). Ignored tasks still have rejection handlers.
     *
     * @since 0.0.0-alpha.5
     */
    readonly awaitLosers?: boolean;
  }

  /**
   * Run a tuple of task functions in parallel with optional `concurrency` cap
   * and fail-fast sibling cancellation, preserving tuple output types.
   *
   * @param tasks Tuple of task functions receiving a `CancellationSignal`.
   * @param options Optional `{ concurrency, signal }`.
   * @returns Promise resolving to the mapped tuple of values.
   * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `tasks` or `concurrency` is invalid.
   * @example
   * ```ts
   * import { all } from "vael:concurrency";
   *
   * const [num, str] = await all([
   *   async () => 1,
   *   async () => "two",
   * ]);
   * console.log(num, str); // 1 "two"
   * ```
   * @example
   * ```ts
   * import { all } from "vael:concurrency";
   *
   * const items = [10, 20, 30];
   * const doubled = await all(
   *   items.map((n) => async () => n * 2),
   *   { concurrency: 2 },
   * );
   * console.log(doubled); // [20, 40, 60]
   * ```
   * @since 0.0.0-alpha.5
   */
  export function all<const T extends readonly TaskFn<unknown>[]>(
    tasks: T,
    options?: ConcurrencyOptions,
  ): Promise<{ -readonly [K in keyof T]: Awaited<ReturnType<T[K]>> }>;

  /**
   * Run an iterable of task functions in parallel with optional `concurrency`
   * cap and fail-fast sibling cancellation, returning results in input order.
   *
   * @param tasks Iterable of task functions receiving a `CancellationSignal`.
   * @param options Optional `{ concurrency, signal }`.
   * @returns Promise resolving to an array of task results in input order.
   * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `tasks` or `concurrency` is invalid.
   * @since 0.0.0-alpha.5
   */
  export function all<T>(
    tasks: Iterable<TaskFn<T>>,
    options?: ConcurrencyOptions,
  ): Promise<T[]>;

  /**
   * Map `items` through `fn(item, index, signal)` with bounded concurrency
   * (default `16`) and fail-fast sibling cancellation, preserving input order.
   *
   * @param items Iterable of input items.
   * @param fn Async or sync mapper receiving `(item, index, signal)`.
   * @param options Optional `{ concurrency, signal }`.
   * @returns Promise resolving to an array of mapped outputs in input order.
   * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `items` or `concurrency` is invalid.
   * @throws {TypeError} when `fn` is not a function.
   * @example
   * ```ts
   * import { map } from "vael:concurrency";
   *
   * const squares = await map([1, 2, 3], async (n) => n * n, { concurrency: 2 });
   * console.log(squares); // [1, 4, 9]
   * ```
   * @since 0.0.0-alpha.5
   */
  export function map<T, U>(
    items: Iterable<T>,
    fn: (item: T, index: number, signal: CancellationSignal) => PromiseLike<U> | U,
    options?: ConcurrencyOptions,
  ): Promise<U[]>;

  /**
   * Run a tuple of task functions with optional `concurrency` cap without
   * short-circuiting on failures, returning `Result` values in input order.
   *
   * @param tasks Tuple of task functions receiving a `CancellationSignal`.
   * @param options Optional `{ concurrency, signal }`.
   * @returns Promise resolving to a tuple of `Result<Awaited<ReturnType<T[K]>>, Error>`.
   * @throws {TypeError} if `vael:results` is unavailable on the host.
   * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `tasks` or `concurrency` is invalid.
   * @example
   * ```ts
   * import { allSettled } from "vael:concurrency";
   *
   * const settled = await allSettled([
   *   async () => 42,
   *   async () => {
   *     throw new Error("boom");
   *   },
   * ]);
   * console.log(settled[0].valueOr(0), settled[1].failed); // 42 true
   * ```
   * @example
   * ```ts
   * import { allSettled } from "vael:concurrency";
   *
   * const tasks = [1, 2].map((n) => async () => n * 10);
   * const outcomes = await allSettled(tasks, { concurrency: 1 });
   * console.log(outcomes.map((r) => r.valueOr(0))); // [10, 20]
   * ```
   * @since 0.0.0-alpha.5
   */
  export function allSettled<const T extends readonly TaskFn<unknown>[]>(
    tasks: T,
    options?: ConcurrencyOptions,
  ): Promise<{
    -readonly [K in keyof T]: import("vael:results").Result<Awaited<ReturnType<T[K]>>, Error>;
  }>;

  /**
   * Run an iterable of task functions with optional `concurrency` cap without
   * short-circuiting on failures, returning `Result<T, Error>[]`.
   *
   * @param tasks Iterable of task functions receiving a `CancellationSignal`.
   * @param options Optional `{ concurrency, signal }`.
   * @returns Promise resolving to an array of `Result<T, Error>` in input order.
   * @throws {TypeError} if `vael:results` is unavailable on the host.
   * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `tasks` or `concurrency` is invalid.
   * @since 0.0.0-alpha.5
   */
  export function allSettled<T>(
    tasks: Iterable<TaskFn<T>>,
    options?: ConcurrencyOptions,
  ): Promise<import("vael:results").Result<T, Error>[]>;

  /**
   * Race `tasks`, cancelling all remaining tasks when the first task settles
   * (fulfills or rejects) and awaiting in-flight settlement before returning.
   *
   * @param tasks Non-empty iterable of task functions receiving a `CancellationSignal`.
   * @param options Optional `{ signal }`.
   * @returns Promise resolving or rejecting with the first settled task's outcome.
   * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `tasks` is empty or invalid.
   * @example
   * ```ts
   * import { race, sleep } from "vael:concurrency";
   *
   * const winner = await race([
   *   async (signal) => {
   *     await sleep(50, { signal });
   *     return "slow";
   *   },
   *   async () => "fast",
   * ]);
   * console.log(winner); // "fast"
   * ```
   * @since 0.0.0-alpha.5
   */
  export function race<T>(
    tasks: Iterable<TaskFn<T>>,
    options?: ConcurrencyOptions,
  ): Promise<T>;

  /**
   * Race `tasks` for the first fulfillment, cancelling remaining tasks once a
   * winner fulfills and rejecting with `AggregateError` if every task fails.
   *
   * @param tasks Non-empty iterable of task functions receiving a `CancellationSignal`.
   * @param options Optional `{ signal }`.
   * @returns Promise resolving to the first fulfilled task value.
   * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `tasks` is empty or invalid.
   * @throws {AggregateError} when every task rejects.
   * @example
   * ```ts
   * import { raceOk } from "vael:concurrency";
   *
   * const value = await raceOk([
   *   async () => {
   *     throw new Error("primary down");
   *   },
   *   async () => "replica",
   * ]);
   * console.log(value); // "replica"
   * ```
   * @since 0.0.0-alpha.5
   */
  export function raceOk<T>(
    tasks: Iterable<TaskFn<T>>,
    options?: ConcurrencyOptions,
  ): Promise<T>;

  /**
   * Asynchronously sleep for `ms` milliseconds using the host timer hook,
   * cancelling the timer immediately if `options.signal` aborts.
   *
   * @param ms Non-negative finite duration in milliseconds (`0..=2_147_483_647`).
   * @param options Optional `{ signal }`.
   * @returns Promise resolving after `ms` milliseconds.
   * @throws {RangeError} when `ms` is outside `0..=2_147_483_647` or non-finite.
   * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_NO_TIMER`) when host timers are unavailable.
   * @example
   * ```ts
   * import { sleep } from "vael:concurrency";
   *
   * await sleep(10);
   * console.log("woke up");
   * ```
   * @since 0.0.0-alpha.5
   */
  export function sleep(ms: number, options?: WaitOptions): Promise<void>;

  /**
   * Options accepted by `timeout(taskOrPromise, ms, options)`.
   *
   * @since 0.0.0-alpha.5
   */
  export interface TimeoutOptions extends WaitOptions {
    /**
     * Optional custom error message on the thrown `TimeoutError`.
     *
     * @since 0.0.0-alpha.5
     */
    readonly message?: string;
  }

  /**
   * Execute `task(signal)` with a `ms` deadline, cancelling `signal` and
   * rejecting with `TimeoutError` if the deadline expires first.
   *
   * @param task Task function receiving a child `CancellationSignal`.
   * @param ms Deadline in milliseconds (`0..=2_147_483_647`).
   * @param options Optional `{ signal, message }`.
   * @returns Promise resolving to `Awaited<T>` or rejecting with `TimeoutError`.
   * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT` or `VAEL_CONCURRENCY_NO_TIMER`).
   * @throws {TimeoutError} when `ms` elapses before `task` settles.
   * @example
   * ```ts
   * import { sleep, timeout } from "vael:concurrency";
   *
   * const val = await timeout(async (signal) => {
   *   await sleep(5, { signal });
   *   return "done";
   * }, 100);
   * console.log(val); // "done"
   * ```
   * @example
   * ```ts
   * import { timeout } from "vael:concurrency";
   *
   * const val = await timeout(Promise.resolve(123), 50, { message: "request timed out" });
   * console.log(val); // 123
   * ```
   * @since 0.0.0-alpha.5
   */
  export function timeout<T>(
    task: TaskFn<T>,
    ms: number,
    options?: TimeoutOptions,
  ): Promise<T>;

  /**
   * Race a `PromiseLike<T>` against a `ms` deadline, rejecting with
   * `TimeoutError` if `ms` elapses first.
   *
   * @param promise Promise or thenable to race against the deadline.
   * @param ms Deadline in milliseconds (`0..=2_147_483_647`).
   * @param options Optional `{ signal, message }`.
   * @returns Promise resolving to `T` or rejecting with `TimeoutError`.
   * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT` or `VAEL_CONCURRENCY_NO_TIMER`).
   * @throws {TimeoutError} when `ms` elapses before `promise` settles.
   * @since 0.0.0-alpha.5
   */
  export function timeout<T>(
    promise: PromiseLike<T>,
    ms: number,
    options?: TimeoutOptions,
  ): Promise<T>;
}
