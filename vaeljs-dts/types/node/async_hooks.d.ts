/**
 * Node-compatible async context propagation (`AsyncLocalStorage`, `AsyncResource`,
 * `executionAsyncId`, `triggerAsyncId`) (`node:async_hooks`).
 *
 * Available in `vjs` and `vjs-lite` when Node compatibility is enabled.
 * On Lite (QuickJS), context propagation is supported through patched promise
 * `.then()`, `queueMicrotask`, timers, and explicit callback/resource wrappers;
 * QuickJS has no native async-context continuation hook (UP-QJS-09), so a store
 * read after a bare `await` inside `run()` may be lost on Lite. Prefer explicit
 * `.then()` chains, `AsyncResource`, or `AsyncLocalStorage.bind` there.
 * `createHook()` hooks are created disabled (call `.enable()`), matching Node,
 * and lifecycle events are emitted for `AsyncResource`s, wrapped callbacks,
 * and Node-API async contexts.
 *
 * @example
 * ```ts
 * import { AsyncLocalStorage } from "node:async_hooks";
 *
 * const storage = new AsyncLocalStorage<{ requestId: string }>();
 * storage.run({ requestId: "req-1" }, () => {
 *   // The store is restored for the continuation; this form works on both
 *   // V8 and Lite.
 *   Promise.resolve().then(() => {
 *     console.log(storage.getStore()?.requestId); // "req-1"
 *   });
 * });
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
    /**
     * When `true`, only `emitDestroy()` emits the `destroy` hook. When
     * omitted/false, a `FinalizationRegistry`-based best-effort `destroy`
     * emission also occurs once the resource is garbage-collected.
     * @since 0.0.0-alpha.2
     */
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
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<{ userId: string }>({ name: "auth" });
     * console.log(als.name);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: AsyncLocalStorageOptions<T>);

    /**
     * Disable this `AsyncLocalStorage` instance and clear its current store binding.
     *
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<string>();
     * als.enterWith("active");
     * als.disable();
     * console.log(als.getStore()); // undefined (the default value, if any)
     * ```
     * @since 0.0.0-alpha.2
     */
    disable(): void;

    /**
     * Return the current store value, or `undefined` (or `defaultValue`) outside `run()` / `enterWith()`.
     *
     * @returns Current bound store value, or `undefined`.
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<number>({ defaultValue: 0 });
     * console.log(als.getStore()); // 0
     * als.run(42, () => console.log(als.getStore())); // 42
     * ```
     * @since 0.0.0-alpha.2
     */
    getStore(): T | undefined;

    /**
     * Run `callback` with `store` bound. On Lite, native `async`/`await`
     * continuation propagation is not guaranteed; use explicit bound callbacks
     * or promise `.then()`/supported timers for context-sensitive work.
     *
     * @param store Context store value.
     * @param callback Function to invoke inside the store context.
     * @param args Additional arguments forwarded to `callback`.
     * @returns Return value of `callback`.
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<{ traceId: string }>();
     * als.run({ traceId: "t-100" }, () => {
     *   Promise.resolve().then(() => {
     *     console.log(als.getStore()?.traceId); // "t-100"
     *   });
     * });
     * ```
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<{ traceId: string }>();
     * als.run({ traceId: "t-100" }, () => {
     *   const read = AsyncLocalStorage.bind(() => als.getStore()?.traceId);
     *   read();
     * });
     * ```
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<string>();
     * const total = als.run("ctx", (a: number, b: number) => a + b, 2, 3);
     * console.log(total); // 5
     * ```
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
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<string>();
     * als.run("inside", () => {
     *   const outside = als.exit(() => als.getStore());
     *   console.log(outside); // undefined
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    exit<R, TArgs extends any[] = any[]>(callback: (...args: TArgs) => R, ...args: TArgs): R;

    /**
     * Bind `store` into the remainder of the current synchronous execution turn.
     *
     * @param store Context store value.
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<{ role: string }>();
     * als.enterWith({ role: "admin" });
     * console.log(als.getStore()?.role);
     * ```
     * @since 0.0.0-alpha.2
     */
    enterWith(store: T): void;

    /**
     * Enter `store` for the current async context and return a disposable
     * `RunScope`; call `dispose()` (or let a `using` block exit) to restore
     * the previous context.
     *
     * @param store Context store value.
     * @returns Scope whose `dispose()` restores the previous context.
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<string>();
     * const scope = als.withScope("scoped");
     * console.log(als.getStore()); // "scoped"
     * scope.dispose();
     * console.log(als.getStore()); // undefined
     * ```
     * @since 0.0.0-alpha.2
     */
    withScope(store: T): RunScope;

    /**
     * Bind `fn` to the currently active `AsyncLocalStorage` execution context.
     *
     * @param fn Function to wrap.
     * @returns Wrapped function preserving the captured context.
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<string>();
     * const bound = als.run("req-9", () => AsyncLocalStorage.bind(() => als.getStore()));
     * console.log(bound()); // "req-9"
     * ```
     * @since 0.0.0-alpha.2
     */
    static bind<Func extends (...args: any[]) => any>(fn: Func): Func;

    /**
     * Capture the current async context and return a runner that executes
     * callbacks inside that captured snapshot.
     *
     * @returns Snapshot runner `(fn, ...args) => result`.
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<number>();
     * const runInSnapshot = als.run(7, () => AsyncLocalStorage.snapshot());
     * console.log(runInSnapshot(() => als.getStore())); // 7
     * ```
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
     * @example
     * ```ts
     * import { AsyncResource } from "node:async_hooks";
     *
     * const res = new AsyncResource("JobQueue");
     * console.log(res.asyncId());
     * ```
     * @example
     * ```ts
     * import { AsyncResource, executionAsyncId } from "node:async_hooks";
     *
     * const res = new AsyncResource("DBQuery", {
     *   triggerAsyncId: executionAsyncId(),
     *   requireManualDestroy: true,
     * });
     * res.emitDestroy();
     * ```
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
     * @example
     * ```ts
     * import { AsyncLocalStorage, AsyncResource } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<string>();
     * const wrapped = als.run("job-1", () => AsyncResource.bind(() => als.getStore(), "Timer"));
     * console.log(wrapped()); // "job-1"
     * ```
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
     * @example
     * ```ts
     * import { AsyncLocalStorage, AsyncResource } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<string>();
     * const resource = als.run("req-42", () => new AsyncResource("CustomTask"));
     * const fn = resource.bind(() => als.getStore());
     * console.log(fn()); // "req-42"
     * ```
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
     * @example
     * ```ts
     * import { AsyncLocalStorage, AsyncResource } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<string>();
     * const resource = als.run("ctx-a", () => new AsyncResource("Worker"));
     * const val = resource.runInAsyncScope((x: number) => `${als.getStore()}:${x}`, undefined, 5);
     * console.log(val); // "ctx-a:5"
     * ```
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
     * @example
     * ```ts
     * import { AsyncResource } from "node:async_hooks";
     *
     * const resource = new AsyncResource("PoolItem", { requireManualDestroy: true });
     * resource.emitDestroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    emitDestroy(): this;

    /**
     * Return the unique async ID assigned to this `AsyncResource`.
     *
     * @returns Numeric async ID.
     * @example
     * ```ts
     * import { AsyncResource } from "node:async_hooks";
     *
     * const resource = new AsyncResource("Task");
     * console.log(resource.asyncId() > 0);
     * ```
     * @since 0.0.0-alpha.2
     */
    asyncId(): number;

    /**
     * Return the async ID of the context that triggered creation of this resource.
     *
     * @returns Triggering async ID.
     * @example
     * ```ts
     * import { AsyncResource } from "node:async_hooks";
     *
     * const resource = new AsyncResource("Task");
     * console.log(resource.triggerAsyncId());
     * ```
     * @since 0.0.0-alpha.2
     */
    triggerAsyncId(): number;
  }

  /**
   * Return the unique numeric ID of the current async execution context.
   *
   * @returns Current execution async ID (`1` at the top level).
   * @example
   * ```ts
   * import { executionAsyncId } from "node:async_hooks";
   *
   * console.log(executionAsyncId());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function executionAsyncId(): number;

  /**
   * Return the async ID of the context that scheduled the current execution.
   *
   * @returns Triggering async ID.
   * @example
   * ```ts
   * import { triggerAsyncId } from "node:async_hooks";
   *
   * Promise.resolve().then(() => {
   *   console.log("trigger:", triggerAsyncId());
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function triggerAsyncId(): number;

  /**
   * Disposable scope returned by `AsyncLocalStorage.withScope()`.
   * @since 0.0.0-alpha.2
   */
  export interface RunScope {
    /**
     * Restore the async context captured before `withScope()` entered.
     * Idempotent.
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     *
     * const als = new AsyncLocalStorage<string>();
     * const scope = als.withScope("scoped");
     * scope.dispose();
     * console.log(als.getStore()); // undefined
     * ```
     * @since 0.0.0-alpha.2
     */
    dispose(): void;
  }

  /**
   * Return the `AsyncResource` associated with the current execution, or an
   * empty object at the top level.
   *
   * @returns Current execution resource.
   * @example
   * ```ts
   * import { executionAsyncResource } from "node:async_hooks";
   *
   * console.log(executionAsyncResource());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function executionAsyncResource(): object;

  /**
   * Stable provider-id table (`asyncWrapProviders`), mirroring Node v26.
   * @since 0.0.0-alpha.2
   */
  export const asyncWrapProviders: Record<string, number>;

  /**
   * Callbacks accepted by `createHook`.
   *
   */
  export interface HookCallbacks {
    init?: (asyncId: number, type: string, triggerAsyncId: number, resource: object) => void;
    before?: (asyncId: number) => void;
    after?: (asyncId: number) => void;
    destroy?: (asyncId: number) => void;
    promiseResolve?: (asyncId: number) => void;
  }

  /**
   * Hook handle returned by `createHook`.
   *
   */
  export interface AsyncHook {
    /**
     * Enable the hook.
     *
     * @returns This hook, for chaining.
     * @example
     * ```ts
     * import { createHook } from "node:async_hooks";
     *
     * const hook = createHook({ init() {} }).enable();
     * hook.disable();
     * ```
     */
    enable(): this;
    /**
     * Disable the hook.
     *
     * @returns This hook, for chaining.
     * @example
     * ```ts
     * import { createHook } from "node:async_hooks";
     *
     * createHook({ destroy() {} }).enable().disable();
     * ```
     */
    disable(): this;
  }

  /**
   * Create an async hook. Hooks are created disabled; call `enable()` to
   * receive `init`/`before`/`after`/`destroy` events for `AsyncResource`s,
   * wrapped callbacks, and Node-API async contexts. `promiseResolve` is
   * validated but has no producer (no promise-settlement hook is exposed).
   *
   * @param callbacks Hook callbacks. Each present field must be a function.
   * @returns Hook with `enable()` and `disable()`.
   * @example
   * ```ts
   * import { createHook } from "node:async_hooks";
   *
   * const hook = createHook({ init() {}, destroy() {} });
   * hook.enable().disable();
   * ```
   */
  export function createHook(callbacks: HookCallbacks): AsyncHook;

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
    /** Create an async hook. */
    createHook: typeof createHook;
    /** Return the current execution resource. @since 0.0.0-alpha.2 */
    executionAsyncResource: typeof executionAsyncResource;
    /** Stable async provider-id table. @since 0.0.0-alpha.2 */
    asyncWrapProviders: typeof asyncWrapProviders;
  };
  /**
   * Default export object providing the `node:async_hooks` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
