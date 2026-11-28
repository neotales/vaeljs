/**
 * Node-compatible async context propagation (`AsyncLocalStorage`, `AsyncResource`,
 * `executionAsyncId`, `triggerAsyncId`) (`node:async_hooks`).
 *
 * Available in `vjs` only (not available in `vjs-lite`). Enabled by default
 * unless `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { AsyncLocalStorage } from "node:async_hooks";
 *
 * const storage = new AsyncLocalStorage<{ requestId: string }>();
 * const result = await storage.run({ requestId: "req-1" }, async () => {
 *   return storage.getStore()?.requestId;
 * });
 * console.log(result);
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:async_hooks" {
  /**
   * Options accepted by `new AsyncLocalStorage(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AsyncLocalStorageOptions<T = unknown> {
    /** Default value returned by `getStore()` when no store is active. @since 0.0.0-alpha.2 */
    defaultValue?: T;
    /** Optional diagnostic name for this `AsyncLocalStorage` instance. @since 0.0.0-alpha.2 */
    name?: string;
  }

  /**
   * Options accepted by `new AsyncResource(type, options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AsyncResourceOptions {
    /** Async execution ID of the triggering resource (default `executionAsyncId()`). @since 0.0.0-alpha.2 */
    triggerAsyncId?: number;
    /** Disable automatic destroy hook emission on GC when `true`. @since 0.0.0-alpha.2 */
    requireManualDestroy?: boolean;
  }

  /**
   * Asynchronous context store preserving values across promises, timers, and
   * async callbacks.
   *
   * @since 0.0.0-alpha.2
   */
  export class AsyncLocalStorage<T = unknown> {
    /** Optional diagnostic name configured for this instance. @since 0.0.0-alpha.2 */
    readonly name: string;

    /**
     * Construct a new `AsyncLocalStorage` instance.
     *
     * @param options Optional `defaultValue` and `name`.
     * @since 0.0.0-alpha.2
     */
    constructor(options?: AsyncLocalStorageOptions<T>);

    /**
     * Disable this `AsyncLocalStorage` instance and clear its current store binding.
     *
     * @since 0.0.0-alpha.2
     */
    disable(): void;

    /**
     * Return the current store value, or `undefined` (or `defaultValue`) outside `run()` / `enterWith()`.
     *
     * @returns Current bound store value, or `undefined`.
     * @since 0.0.0-alpha.2
     */
    getStore(): T | undefined;

    /**
     * Run `callback` synchronously with `store` bound for all async operations
     * initiated within its dynamic extent.
     *
     * @param store Context store value.
     * @param callback Function to invoke inside the store context.
     * @param args Additional arguments forwarded to `callback`.
     * @returns Return value of `callback`.
     * @since 0.0.0-alpha.2
     */
    run<R, TArgs extends any[] = any[]>(
      store: T,
      callback: (...args: TArgs) => R,
      ...args: TArgs
    ): R;

    /**
     * Run `callback` synchronously outside the store context established by `run()` / `enterWith()`.
     *
     * @param callback Function to invoke without this store bound.
     * @param args Additional arguments forwarded to `callback`.
     * @returns Return value of `callback`.
     * @since 0.0.0-alpha.2
     */
    exit<R, TArgs extends any[] = any[]>(callback: (...args: TArgs) => R, ...args: TArgs): R;

    /**
     * Bind `store` into the remainder of the current synchronous execution turn.
     *
     * @param store Context store value.
     * @since 0.0.0-alpha.2
     */
    enterWith(store: T): void;

    /**
     * Bind `fn` to the currently active `AsyncLocalStorage` execution context.
     *
     * @param fn Function to wrap.
     * @returns Wrapped function preserving the captured context.
     * @since 0.0.0-alpha.2
     */
    static bind<Func extends (...args: any[]) => any>(fn: Func): Func;

    /**
     * Capture the current async context and return a runner that executes
     * callbacks inside that captured snapshot.
     *
     * @returns Snapshot runner `(fn, ...args) => result`.
     * @since 0.0.0-alpha.2
     */
    static snapshot(): <R, TArgs extends any[]>(
      fn: (...args: TArgs) => R,
      ...args: TArgs
    ) => R;
  }

  /**
   * Explicit async resource wrapper used to preserve async context across
   * custom queueing or callback boundaries.
   *
   * @since 0.0.0-alpha.2
   */
  export class AsyncResource {
    /**
     * Construct an `AsyncResource`.
     *
     * @param type Resource category label (for example `"HTTPRequest"`).
     * @param triggerAsyncId Optional triggering async ID or `AsyncResourceOptions`.
     * @since 0.0.0-alpha.2
     */
    constructor(type: string, triggerAsyncId?: number | AsyncResourceOptions);

    /**
     * Bind `fn` to an anonymous or named `AsyncResource` captured at bind time.
     *
     * @param fn Function to bind.
     * @param type Optional resource type name.
     * @param thisArg Optional `this` binding for `fn`.
     * @returns Context-bound function wrapper.
     * @since 0.0.0-alpha.2
     */
    static bind<Func extends (...args: any[]) => any, ThisArg = unknown>(
      fn: Func,
      type?: string,
      thisArg?: ThisArg,
    ): Func;

    /**
     * Bind `fn` to this `AsyncResource`'s captured async execution context.
     *
     * @param fn Function to bind.
     * @returns Context-bound function wrapper.
     * @since 0.0.0-alpha.2
     */
    bind<Func extends (...args: any[]) => any>(fn: Func): Func;

    /**
     * Execute `fn` within the async context of this `AsyncResource`.
     *
     * @param fn Function to execute.
     * @param thisArg Optional `this` binding for `fn`.
     * @param args Positional arguments forwarded to `fn`.
     * @returns Return value of `fn`.
     * @since 0.0.0-alpha.2
     */
    runInAsyncScope<This, Result, TArgs extends any[] = any[]>(
      fn: (this: This, ...args: TArgs) => Result,
      thisArg?: This,
      ...args: TArgs
    ): Result;

    /**
     * Explicitly signal that this async resource has been destroyed.
     *
     * @returns `this` for chaining.
     * @since 0.0.0-alpha.2
     */
    emitDestroy(): this;

    /**
     * Return the unique async ID assigned to this `AsyncResource`.
     *
     * @returns Numeric async ID.
     * @since 0.0.0-alpha.2
     */
    asyncId(): number;

    /**
     * Return the async ID of the context that triggered creation of this resource.
     *
     * @returns Triggering async ID.
     * @since 0.0.0-alpha.2
     */
    triggerAsyncId(): number;
  }

  /**
   * Return the unique numeric ID of the current async execution context.
   *
   * @returns Current execution async ID (`0` when outside an async scope).
   * @since 0.0.0-alpha.2
   */
  export function executionAsyncId(): number;

  /**
   * Return the async ID of the context that scheduled the current execution.
   *
   * @returns Triggering async ID.
   * @since 0.0.0-alpha.2
   */
  export function triggerAsyncId(): number;

  /**
   * Default export mirroring `node:async_hooks` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** `AsyncLocalStorage` constructor. @since 0.0.0-alpha.2 */
    AsyncLocalStorage: typeof AsyncLocalStorage;
    /** `AsyncResource` constructor. @since 0.0.0-alpha.2 */
    AsyncResource: typeof AsyncResource;
    /** Return current execution async ID. @since 0.0.0-alpha.2 */
    executionAsyncId: typeof executionAsyncId;
    /** Return triggering async ID. @since 0.0.0-alpha.2 */
    triggerAsyncId: typeof triggerAsyncId;
  };
  /**
   * Default export object providing the `node:async_hooks` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
