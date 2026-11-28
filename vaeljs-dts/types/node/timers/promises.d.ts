/**
 * Node-compatible promise-based timer utilities (`node:timers/promises`).
 *
 * Available in `vjs` only (not available in `vjs-lite`). Enabled by default
 * unless `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { setTimeout } from "node:timers/promises";
 *
 * const value = await setTimeout(10, "done");
 * console.log(value); // "done"
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:timers/promises" {
  /**
   * Minimal abort-signal contract accepted by `node:timers/promises`.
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
   * Scheduler utilities exposed as `scheduler`.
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
   * Return a `Promise` that fulfills with `value` after `delay` milliseconds.
   *
   * @param delay Delay in milliseconds (default `1`).
   * @param value Optional value resolved by the returned promise.
   * @param options Optional abort signal and ref settings.
   * @returns Promise resolving to `value`.
   * @since 0.0.0-alpha.2
   */
  export function setTimeout<T = void>(delay?: number, value?: T, options?: TimerOptions): Promise<T>;

  /**
   * Return an async iterator yielding `value` every `delay` milliseconds.
   *
   * @param delay Interval duration in milliseconds (default `1`).
   * @param value Optional value yielded on each interval tick.
   * @param options Optional abort signal and ref settings.
   * @returns Async iterator yielding `value` on each tick.
   * @since 0.0.0-alpha.2
   */
  export function setInterval<T = void>(
    delay?: number,
    value?: T,
    options?: TimerOptions,
  ): AsyncIterableIterator<T>;

  /**
   * Return a `Promise` that fulfills with `value` after the current I/O turn.
   *
   * @param value Optional value resolved by the returned promise.
   * @param options Optional abort signal and ref settings.
   * @returns Promise resolving to `value`.
   * @since 0.0.0-alpha.2
   */
  export function setImmediate<T = void>(value?: T, options?: TimerOptions): Promise<T>;

  /**
   * Event-loop scheduling helpers (`wait`, `yield`).
   *
   * @since 0.0.0-alpha.2
   */
  export const scheduler: TimersScheduler;

  /**
   * Default export mirroring `node:timers/promises` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Promise-based delay timer. @since 0.0.0-alpha.2 */
    setTimeout: typeof setTimeout;
    /** Async-iterable interval timer. @since 0.0.0-alpha.2 */
    setInterval: typeof setInterval;
    /** Promise-based immediate turn timer. @since 0.0.0-alpha.2 */
    setImmediate: typeof setImmediate;
    /** Event-loop scheduler helpers. @since 0.0.0-alpha.2 */
    readonly scheduler: TimersScheduler;
  };
  /**
   * Default export object providing `{ setTimeout, setInterval, setImmediate, scheduler }`.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
