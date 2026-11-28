/**
 * Node-compatible callback and promise timer utilities (`node:timers`).
 *
 * Available in `vjs` only (not available in `vjs-lite`). Enabled by default
 * unless `--no-node-compat` is passed. Never installed on `globalThis` — import
 * explicitly from `"node:timers"`.
 *
 * @example
 * ```ts
 * import { setTimeout, clearTimeout } from "node:timers";
 *
 * const handle = setTimeout(() => {
 *   console.log("fired");
 * }, 10);
 * clearTimeout(handle);
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:timers" {
  /**
   * Minimal abort-signal contract accepted by `timers.promises` helpers.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AbortSignalLike {
    /** Whether the signal has already been aborted. @since 0.0.0-alpha.2 */
    readonly aborted: boolean;
    /** Optional abort reason value. @since 0.0.0-alpha.2 */
    readonly reason?: unknown;
    /**
     * Register an `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Callback invoked on abort.
     * @param options Optional listener options.
     * @since 0.0.0-alpha.2
     */
    addEventListener(type: string, listener: (...args: any[]) => void, options?: { once?: boolean }): void;
    /**
     * Unregister an `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Callback to remove.
     * @since 0.0.0-alpha.2
     */
    removeEventListener?(type: string, listener: (...args: any[]) => void): void;
  }

  /**
   * Options accepted by promise-based timer functions.
   *
   * @since 0.0.0-alpha.2
   */
  export interface TimerOptions {
    /** Abort signal used to cancel the pending timer. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
    /** Keep the event loop active while the timer is pending (default `true`). @since 0.0.0-alpha.2 */
    ref?: boolean;
  }

  /**
   * Timer handle returned by `setTimeout` and `setInterval`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface Timeout {
    /**
     * Keep the event loop active while this timer remains scheduled.
     *
     * @returns `this` for chaining.
     * @since 0.0.0-alpha.2
     */
    ref(): this;
    /**
     * Allow the event loop to exit if this timer is the only pending work.
     *
     * @returns `this` for chaining.
     * @since 0.0.0-alpha.2
     */
    unref(): this;
    /**
     * Return `true` if this timer currently keeps the event loop alive.
     *
     * @returns `true` if ref'd, otherwise `false`.
     * @since 0.0.0-alpha.2
     */
    hasRef(): boolean;
    /**
     * Reset the timer's start time to now and reschedule it with the original delay.
     *
     * @returns `this` for chaining.
     * @since 0.0.0-alpha.2
     */
    refresh(): this;
    /**
     * Cancel the timer when disposed via `using`.
     *
     * @since 0.0.0-alpha.2
     */
    [Symbol.dispose](): void;
  }

  /**
   * Handle returned by `setImmediate`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface Immediate {
    /**
     * Keep the event loop active while this immediate remains scheduled.
     *
     * @returns `this` for chaining.
     * @since 0.0.0-alpha.2
     */
    ref(): this;
    /**
     * Allow the event loop to exit if this immediate is the only pending work.
     *
     * @returns `this` for chaining.
     * @since 0.0.0-alpha.2
     */
    unref(): this;
    /**
     * Return `true` if this immediate currently keeps the event loop alive.
     *
     * @returns `true` if ref'd, otherwise `false`.
     * @since 0.0.0-alpha.2
     */
    hasRef(): boolean;
    /**
     * Cancel the immediate when disposed via `using`.
     *
     * @since 0.0.0-alpha.2
     */
    [Symbol.dispose](): void;
  }

  /**
   * Scheduler utilities exposed on `timers.promises.scheduler`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface TimersScheduler {
    /**
     * Resolve after `delay` milliseconds.
     *
     * @param delay Wait duration in milliseconds (default `0`).
     * @param options Optional abort signal configuration.
     * @returns Promise resolving after `delay` ms.
     * @since 0.0.0-alpha.2
     */
    wait(delay?: number, options?: { signal?: AbortSignalLike }): Promise<void>;
    /**
     * Yield control to the event loop and resolve on a subsequent turn.
     *
     * @returns Promise resolving after yielding.
     * @since 0.0.0-alpha.2
     */
    yield(): Promise<void>;
  }

  /**
   * Promise-based timer API exposed as `timers.promises` (`node:timers/promises`).
   *
   * @since 0.0.0-alpha.2
   */
  export interface TimersPromises {
    /**
     * Return a `Promise` that fulfills with `value` after `delay` milliseconds.
     *
     * @param delay Delay in milliseconds (default `1`).
     * @param value Optional fulfillment value.
     * @param options Optional abort signal and ref settings.
     * @returns Promise resolving to `value`.
     * @since 0.0.0-alpha.2
     */
    setTimeout<T = void>(delay?: number, value?: T, options?: TimerOptions): Promise<T>;
    /**
     * Return an async iterator yielding `value` every `delay` milliseconds.
     *
     * @param delay Interval duration in milliseconds (default `1`).
     * @param value Optional yielded value.
     * @param options Optional abort signal and ref settings.
     * @returns Async iterator yielding `value` on each tick.
     * @since 0.0.0-alpha.2
     */
    setInterval<T = void>(
      delay?: number,
      value?: T,
      options?: TimerOptions,
    ): AsyncIterableIterator<T>;
    /**
     * Return a `Promise` that fulfills with `value` after the current I/O turn.
     *
     * @param value Optional fulfillment value.
     * @param options Optional abort signal and ref settings.
     * @returns Promise resolving to `value`.
     * @since 0.0.0-alpha.2
     */
    setImmediate<T = void>(value?: T, options?: TimerOptions): Promise<T>;
    /**
     * Event-loop scheduling helpers (`wait`, `yield`).
     *
     * @since 0.0.0-alpha.2
     */
    readonly scheduler: TimersScheduler;
  }

  /**
   * Schedule one-time execution of `callback` after `delay` milliseconds.
   *
   * @param callback Function invoked when the timer expires.
   * @param delay Delay in milliseconds (default `1`).
   * @param args Additional arguments forwarded to `callback`.
   * @returns `Timeout` handle for cancellation or ref management.
   * @since 0.0.0-alpha.2
   */
  export function setTimeout<TArgs extends any[]>(
    callback: (...args: TArgs) => void,
    delay?: number,
    ...args: TArgs
  ): Timeout;

  /**
   * Cancel a `Timeout` scheduled by `setTimeout`.
   *
   * @param id `Timeout` handle or numeric timer ID to cancel.
   * @since 0.0.0-alpha.2
   */
  export function clearTimeout(id: Timeout | string | number | undefined): void;

  /**
   * Schedule repeated execution of `callback` every `delay` milliseconds.
   *
   * @param callback Function invoked on each interval tick.
   * @param delay Interval duration in milliseconds (default `1`).
   * @param args Additional arguments forwarded to `callback`.
   * @returns `Timeout` handle for cancellation or ref management.
   * @since 0.0.0-alpha.2
   */
  export function setInterval<TArgs extends any[]>(
    callback: (...args: TArgs) => void,
    delay?: number,
    ...args: TArgs
  ): Timeout;

  /**
   * Cancel a repeating `Timeout` scheduled by `setInterval`.
   *
   * @param id `Timeout` handle or numeric timer ID to cancel.
   * @since 0.0.0-alpha.2
   */
  export function clearInterval(id: Timeout | string | number | undefined): void;

  /**
   * Schedule immediate execution of `callback` after the current I/O turn.
   *
   * @param callback Function invoked on the immediate turn.
   * @param args Additional arguments forwarded to `callback`.
   * @returns `Immediate` handle for cancellation or ref management.
   * @since 0.0.0-alpha.2
   */
  export function setImmediate<TArgs extends any[]>(
    callback: (...args: TArgs) => void,
    ...args: TArgs
  ): Immediate;

  /**
   * Cancel an `Immediate` scheduled by `setImmediate`.
   *
   * @param id `Immediate` handle to cancel.
   * @since 0.0.0-alpha.2
   */
  export function clearImmediate(id: Immediate | undefined): void;

  /**
   * Promise-based timer API (`node:timers/promises`).
   *
   * @since 0.0.0-alpha.2
   */
  export const promises: TimersPromises;

  /**
   * Default export mirroring `node:timers` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Schedule a one-time timer. @since 0.0.0-alpha.2 */
    setTimeout: typeof setTimeout;
    /** Cancel a one-time timer. @since 0.0.0-alpha.2 */
    clearTimeout: typeof clearTimeout;
    /** Schedule a repeating interval timer. @since 0.0.0-alpha.2 */
    setInterval: typeof setInterval;
    /** Cancel a repeating interval timer. @since 0.0.0-alpha.2 */
    clearInterval: typeof clearInterval;
    /** Schedule an immediate callback. @since 0.0.0-alpha.2 */
    setImmediate: typeof setImmediate;
    /** Cancel an immediate callback. @since 0.0.0-alpha.2 */
    clearImmediate: typeof clearImmediate;
    /** Promise-based timer API (`node:timers/promises`). @since 0.0.0-alpha.2 */
    readonly promises: TimersPromises;
  };
  /**
   * Default export object providing all `node:timers` helpers and `promises`.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
