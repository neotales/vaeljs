/**
 * Node-compatible callback and promise timer utilities (`node:timers`).
 *
 * Available in `vjs` and native `vjs-lite` builds with `timers` (not
 * available on `wasm32`). Enabled by default unless `--no-node-compat` is
 * passed. The callback primitives are also installed on `globalThis`
 * (`setTimeout`/`clearTimeout`/`setInterval`/`clearInterval`, plus
 * `setImmediate`/`clearImmediate` with `--node-globals`); blocking
 * `"node:timers"` via embedder `blocked_builtins` removes those globals
 * as well. At most 4096 timers/immediates may be active at once; the
 * 4097th fails with `ERR_OUT_OF_RANGE`.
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
     * @example
     * ```ts
     * import type { AbortSignalLike } from "node:timers";
     *
     * const ac = new AbortController();
     * const signal: AbortSignalLike = ac.signal;
     * signal.addEventListener("abort", () => console.log("aborted"), { once: true });
     * ```
     * @since 0.0.0-alpha.2
     */
    addEventListener(type: string, listener: (...args: any[]) => void, options?: { once?: boolean }): void;
    /**
     * Unregister an `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Callback to remove.
     * @example
     * ```ts
     * import type { AbortSignalLike } from "node:timers";
     *
     * const ac = new AbortController();
     * const signal: AbortSignalLike = ac.signal;
     * const onAbort = () => console.log("aborted");
     * signal.addEventListener("abort", onAbort);
     * signal.removeEventListener?.("abort", onAbort);
     * ```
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
     * @example
     * ```ts
     * import { setTimeout } from "node:timers";
     *
     * const timer = setTimeout(() => {}, 100).unref();
     * timer.ref();
     * ```
     * @since 0.0.0-alpha.2
     */
    ref(): this;
    /**
     * Allow the event loop to exit if this timer is the only pending work.
     *
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { setInterval } from "node:timers";
     *
     * const timer = setInterval(() => {}, 1000);
     * timer.unref();
     * ```
     * @since 0.0.0-alpha.2
     */
    unref(): this;
    /**
     * Return `true` if this timer currently keeps the event loop alive.
     *
     * @returns `true` if ref'd, otherwise `false`.
     * @example
     * ```ts
     * import { setTimeout, clearTimeout } from "node:timers";
     *
     * const timer = setTimeout(() => {}, 100);
     * console.log(timer.hasRef()); // true
     * clearTimeout(timer);
     * ```
     * @since 0.0.0-alpha.2
     */
    hasRef(): boolean;
    /**
     * Reset the timer's start time to now and reschedule it with the original delay.
     *
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { setTimeout, clearTimeout } from "node:timers";
     *
     * const timer = setTimeout(() => console.log("done"), 50);
     * timer.refresh();
     * clearTimeout(timer);
     * ```
     * @since 0.0.0-alpha.2
     */
    refresh(): this;
    /**
     * Cancel the timer (equivalent to `clearTimeout(this)`).
     *
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { setTimeout } from "node:timers";
     *
     * const timer = setTimeout(() => console.log("never"), 50);
     * timer.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): this;
    /**
     * Coerce to the numeric timer id and register it for
     * `clearTimeout(Number(timer))` / `` clearTimeout(`${timer}`) ``.
     *
     * Only ids obtained this way (Node's known-timers table) cancel by
     * number/string; guessed sequential ids are ignored.
     *
     * @returns The numeric timer id.
     * @example
     * ```ts
     * import { setTimeout, clearTimeout } from "node:timers";
     *
     * const timer = setTimeout(() => console.log("never"), 50);
     * clearTimeout(Number(timer));
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.toPrimitive](hint?: string): number;
    /**
     * Cancel the timer when disposed via `using`.
     *
     * @example
     * ```ts
     * import { setTimeout } from "node:timers";
     *
     * {
     *   using _timer = setTimeout(() => console.log("never"), 5000);
     * }
     * ```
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
     * @example
     * ```ts
     * import { setImmediate } from "node:timers";
     *
     * const imm = setImmediate(() => {}).unref();
     * imm.ref();
     * ```
     * @since 0.0.0-alpha.2
     */
    ref(): this;
    /**
     * Allow the event loop to exit if this immediate is the only pending work.
     *
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { setImmediate } from "node:timers";
     *
     * const imm = setImmediate(() => {});
     * imm.unref();
     * ```
     * @since 0.0.0-alpha.2
     */
    unref(): this;
    /**
     * Return `true` if this immediate currently keeps the event loop alive.
     *
     * @returns `true` if ref'd, otherwise `false`.
     * @example
     * ```ts
     * import { setImmediate, clearImmediate } from "node:timers";
     *
     * const imm = setImmediate(() => {});
     * console.log(imm.hasRef()); // true
     * clearImmediate(imm);
     * ```
     * @since 0.0.0-alpha.2
     */
    hasRef(): boolean;
    /**
     * Cancel the immediate when disposed via `using`.
     *
     * @example
     * ```ts
     * import { setImmediate } from "node:timers";
     *
     * {
     *   using _imm = setImmediate(() => console.log("cancelled"));
     * }
     * ```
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
     * @example
     * ```ts
     * import { promises } from "node:timers";
     *
     * await promises.scheduler.wait(25);
     * ```
     * @since 0.0.0-alpha.2
     */
    wait(delay?: number, options?: { signal?: AbortSignalLike; ref?: boolean }): Promise<void>;
    /**
     * Yield control to the event loop and resolve on a subsequent turn.
     *
     * @returns Promise resolving after yielding.
     * @example
     * ```ts
     * import { promises } from "node:timers";
     *
     * await promises.scheduler.yield();
     * ```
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
     * @example
     * ```ts
     * import { promises } from "node:timers";
     *
     * const res = await promises.setTimeout(10, "ok");
     * console.log(res); // "ok"
     * ```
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
     * @example
     * ```ts
     * import { promises } from "node:timers";
     *
     * const ac = new AbortController();
     * for await (const tick of promises.setInterval(10, "tick", { signal: ac.signal })) {
     *   console.log(tick);
     *   ac.abort();
     * }
     * ```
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
     * @example
     * ```ts
     * import { promises } from "node:timers";
     *
     * const val = await promises.setImmediate("ready");
     * console.log(val); // "ready"
     * ```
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
   * @example
   * ```ts
   * import { setTimeout } from "node:timers";
   *
   * setTimeout(() => {
   *   console.log("timeout fired");
   * }, 20);
   * ```
   * @example
   * ```ts
   * import { setTimeout } from "node:timers";
   *
   * setTimeout((a: string, b: number) => {
   *   console.log(a, b);
   * }, 10, "count", 2);
   * ```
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
   * @example
   * ```ts
   * import { setTimeout, clearTimeout } from "node:timers";
   *
   * const id = setTimeout(() => console.log("never"), 1000);
   * clearTimeout(id);
   * ```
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
   * @example
   * ```ts
   * import { setInterval, clearInterval } from "node:timers";
   *
   * const id = setInterval(() => {
   *   clearInterval(id);
   * }, 10);
   * ```
   * @example
   * ```ts
   * import { setInterval, clearInterval } from "node:timers";
   *
   * const id = setInterval((msg: string) => {
   *   console.log(msg);
   *   clearInterval(id);
   * }, 10, "tick");
   * ```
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
   * @example
   * ```ts
   * import { setInterval, clearInterval } from "node:timers";
   *
   * const id = setInterval(() => {}, 50);
   * clearInterval(id);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function clearInterval(id: Timeout | string | number | undefined): void;

  /**
   * Schedule immediate execution of `callback` after the current I/O turn.
   *
   * @param callback Function invoked on the immediate turn.
   * @param args Additional arguments forwarded to `callback`.
   * @returns `Immediate` handle for cancellation or ref management.
   * @example
   * ```ts
   * import { setImmediate } from "node:timers";
   *
   * setImmediate((tag: string) => {
   *   console.log(tag);
   * }, "next-turn");
   * ```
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
   * @example
   * ```ts
   * import { setImmediate, clearImmediate } from "node:timers";
   *
   * const imm = setImmediate(() => console.log("never"));
   * clearImmediate(imm);
   * ```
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
