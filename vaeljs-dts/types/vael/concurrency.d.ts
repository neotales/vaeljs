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
     * @since 0.0.0-alpha.5
     */
    addEventListener(type: "abort", listener: () => void, options?: { readonly once?: boolean }): void;

    /**
     * Unregister a previously registered `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Listener callback to remove.
     * @since 0.0.0-alpha.5
     */
    removeEventListener?(type: "abort", listener: () => void): void;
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
    | "VAEL_CONCURRENCY_SCOPE_CLOSED";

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
     * @since 0.0.0-alpha.5
     */
    addEventListener(type: "abort", listener: () => void, options?: { readonly once?: boolean }): void;

    /**
     * Unregister a previously registered `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Listener callback to remove.
     * @since 0.0.0-alpha.5
     */
    removeEventListener(type: "abort", listener: () => void): void;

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
     * @since 0.0.0-alpha.5
     */
    onCancel(listener: (reason: unknown) => void): () => void;

    /**
     * Throw the cancellation `Error` reason (or `CancelledError` wrapping
     * non-`Error` reasons) if this signal is aborted.
     *
     * @throws {Error} when `aborted` is `true`.
     * @since 0.0.0-alpha.5
     */
    throwIfAborted(): void;

    /**
     * Create an already-aborted `CancellationSignal`.
     *
     * @param reason Optional abort reason (defaults to `new CancelledError()`).
     * @returns Aborted `CancellationSignal`.
     * @since 0.0.0-alpha.5
     */
    static aborted(reason?: unknown): CancellationSignal;

    /**
     * Create a `CancellationSignal` that aborts when any signal in `signals`
     * aborts.
     *
     * @param signals Iterable of parent `AbortSignalLike` instances.
     * @returns Composite `CancellationSignal`.
     * @throws {TypeError} when `signals` is not iterable or contains an invalid signal.
     * @since 0.0.0-alpha.5
     */
    static any(signals: Iterable<AbortSignalLike>): CancellationSignal;

    /**
     * Create a `CancellationSignal` that aborts with `TimeoutError` after
     * `ms` milliseconds.
     *
     * @param ms Delay in milliseconds (`0..=2_147_483_647`).
     * @returns Timer-backed `CancellationSignal`.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT` or `VAEL_CONCURRENCY_NO_TIMER`).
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
     * @since 0.0.0-alpha.5
     */
    cancel(reason?: unknown): void;

    /**
     * Dispose this source by cancelling with `CancelledError("CancellationSource disposed")`
     * and detaching parent signal listeners.
     *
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
     * @since 0.0.0-alpha.5
     */
    resolve(value: T | PromiseLike<T>): boolean;

    /**
     * Reject `promise` if not already settled.
     *
     * @param reason Rejection reason.
     * @returns `true` if this call settled the deferred, `false` if already settled.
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
     * @since 0.0.0-alpha.5
     */
    release(): void;

    /**
     * Release the permit(s) when leaving a `using` block.
     *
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
     * @since 0.0.0-alpha.5
     */
    constructor(maxPermits: number);

    /** Configured maximum permit count. @since 0.0.0-alpha.5 */
    readonly maxPermits: number;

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
     * @since 0.0.0-alpha.5
     */
    constructor();

    /** Whether the mutex is currently held. @since 0.0.0-alpha.5 */
    readonly locked: boolean;

    /**
     * Attempt to acquire the lock immediately without queueing.
     *
     * @returns Disposable `Permit` on success, or `null` if locked.
     * @since 0.0.0-alpha.5
     */
    tryAcquire(): Permit | null;

    /**
     * Asynchronously acquire the mutex lock in FIFO order.
     *
     * @param options Optional `{ signal }`.
     * @returns Promise resolving to a disposable `Permit`.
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
     * @since 0.0.0-alpha.5
     */
    constructor(initialOpen?: boolean);

    /** Whether the latch is currently open (subsequent `wait()` resolves immediately). @since 0.0.0-alpha.5 */
    readonly isOpen: boolean;

    /**
     * Open the latch and wake all currently waiting callers.
     *
     * @since 0.0.0-alpha.5
     */
    open(): void;

    /**
     * Close the latch so future `wait()` calls suspend until `open()` or `release()`.
     *
     * @since 0.0.0-alpha.5
     */
    close(): void;

    /**
     * Wake all currently waiting callers without changing `isOpen`.
     *
     * @since 0.0.0-alpha.5
     */
    release(): void;

    /**
     * Wait until the latch opens or `release()` is called.
     *
     * @param options Optional `{ signal }` to cancel waiting.
     * @returns Promise resolving when released or immediately if `isOpen`.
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
     * Maximum buffered item count (positive integer or `Infinity`, defaults to `64`).
     *
     * @since 0.0.0-alpha.5
     */
    readonly capacity?: number;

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
     * @since 0.0.0-alpha.5
     */
    constructor(options?: QueueOptions);

    /** Maximum buffered item count. @since 0.0.0-alpha.5 */
    readonly capacity: number;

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
     * @since 0.0.0-alpha.5
     */
    tryPush(value: T): boolean;

    /**
     * Enqueue `value`, applying the configured `overflow` strategy when full.
     *
     * @param value Item to enqueue.
     * @param options Optional `{ signal }` to abort blocked waiting.
     * @returns Promise resolving to `true` if enqueued/delivered or `false` under `"drop-newest"`.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_CLOSED` or `VAEL_CONCURRENCY_INVALID_ARGUMENT` under `"reject"`).
     * @since 0.0.0-alpha.5
     */
    push(value: T, options?: WaitOptions): Promise<boolean>;

    /**
     * Attempt to dequeue an item synchronously without waiting.
     *
     * @returns `{ ok: true, value }` or `{ ok: false }` if empty.
     * @throws {unknown} the error passed to `fail(error)` when empty and failed.
     * @since 0.0.0-alpha.5
     */
    tryTake(): QueueTakeResult<T>;

    /**
     * Dequeue the next item, waiting until available or rejecting on close/fail/cancel.
     *
     * @param options Optional `{ signal }` to abort waiting.
     * @returns Promise resolving to the next dequeued item.
     * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_CLOSED`) when closed and empty.
     * @since 0.0.0-alpha.5
     */
    take(options?: WaitOptions): Promise<T>;

    /**
     * Close the queue gracefully: pending/future pushes reject with
     * `VAEL_CONCURRENCY_CLOSED`, while buffered items remain readable via
     * `take()` / `tryTake()` until drained.
     *
     * @since 0.0.0-alpha.5
     */
    close(): void;

    /**
     * Fail the queue with `error`: pending pushes reject with
     * `VAEL_CONCURRENCY_CLOSED` (`cause: error`), and empty reads reject/throw `error`.
     *
     * @param error Failure value propagated to consumers.
     * @since 0.0.0-alpha.5
     */
    fail(error: unknown): void;

    /**
     * Iterate queued items asynchronously until the queue is closed and drained.
     *
     * Terminates cleanly on `VAEL_CONCURRENCY_CLOSED` and rethrows `fail()` errors.
     *
     * @returns Async iterator yielding queued values.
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
     * @since 0.0.0-alpha.5
     */
    join(): Promise<T>;

    /**
     * Await task completion as a `Result<T, Error>`, suppressing sibling
     * cascade cancellation for failures handled via `result()`.
     *
     * @returns Promise resolving to `Ok<T>` or `Fail<Error>` (via `failFrom`).
     * @throws {TypeError} if `vael:results` is unavailable on the host.
     * @since 0.0.0-alpha.5
     */
    result(): Promise<import("vael:results").Result<T, Error>>;

    /**
     * Request cancellation of this individual task without cancelling sibling tasks.
     *
     * @param reason Optional cancellation reason.
     * @since 0.0.0-alpha.5
     */
    cancel(reason?: unknown): void;

    /**
     * Cancel this task and await its settlement when leaving an `await using` block.
     *
     * @returns Promise resolving once the task has settled.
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
     * @since 0.0.0-alpha.5
     */
    close(): Promise<void>;

    /**
     * Alias for `close()` supporting `await using scope = new Scope()`.
     *
     * @returns Promise resolving when the scope closes.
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
  }

  /**
   * Run a tuple of task functions in parallel with optional `concurrency` cap
   * and fail-fast sibling cancellation, preserving tuple output types.
   *
   * @param tasks Tuple of task functions receiving a `CancellationSignal`.
   * @param options Optional `{ concurrency, signal }`.
   * @returns Promise resolving to the mapped tuple of values.
   * @throws {ConcurrencyError} (`VAEL_CONCURRENCY_INVALID_ARGUMENT`) when `tasks` or `concurrency` is invalid.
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
   * @since 0.0.0-alpha.5
   */
  export function race<T>(
    tasks: Iterable<TaskFn<T>>,
    options?: WaitOptions,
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
   * @since 0.0.0-alpha.5
   */
  export function raceOk<T>(
    tasks: Iterable<TaskFn<T>>,
    options?: WaitOptions,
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
