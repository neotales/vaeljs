/**
 * Node-compatible event emitter, async event helpers, and abort listener utilities.
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import EventEmitter, { once } from "node:events";
 *
 * const emitter = new EventEmitter();
 * emitter.on("data", (msg: string) => console.log(msg));
 * emitter.emit("data", "hello vaeljs");
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:events" {
  /**
   * Event name key accepted by `EventEmitter` methods.
   *
   * @since 0.0.0-alpha.2
   */
  export type EventName = string | symbol;

  /**
   * Listener callback registered on an `EventEmitter`.
   *
   * @since 0.0.0-alpha.2
   */
  export type EventListener = (...args: any[]) => void;

  /**
   * Options accepted by `new EventEmitter(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface EventEmitterOptions {
    /**
     * Automatically attach a rejection handler to async listeners and route
     * rejections to `captureRejectionSymbol` or `"error"` events.
     *
     * @since 0.0.0-alpha.2
     */
    captureRejections?: boolean;
  }

  /**
   * Minimal abort-signal contract accepted by `once`, `on`, and `addAbortListener`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AbortSignalLike {
    /**
     * Whether the signal has already been aborted.
     *
     * @since 0.0.0-alpha.2
     */
    readonly aborted: boolean;
    /**
     * Optional abort reason value.
     *
     * @since 0.0.0-alpha.2
     */
    readonly reason?: unknown;
    /**
     * Register an `"abort"` event listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Callback invoked when aborted.
     * @param options Optional listener options (`{ once }`).
     * @example
     * ```ts
     * import type { AbortSignalLike } from "node:events";
     *
     * const ac = new AbortController();
     * const signal: AbortSignalLike = ac.signal;
     * signal.addEventListener("abort", () => console.log("aborted"), { once: true });
     * ```
     * @since 0.0.0-alpha.2
     */
    addEventListener(type: string, listener: (...args: any[]) => void, options?: { once?: boolean }): void;
    /**
     * Unregister a previously registered `"abort"` listener.
     *
     * @param type Event type (`"abort"`).
     * @param listener Callback to remove.
     * @example
     * ```ts
     * import type { AbortSignalLike } from "node:events";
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
   * Minimal DOM-style `EventTarget` contract accepted by static `events` helpers.
   *
   * @since 0.0.0-alpha.2
   */
  export interface EventTargetLike {
    /**
     * Register an event listener on the target.
     *
     * @param type Event type name.
     * @param listener Callback invoked when the event fires.
     * @param options Optional listener options.
     * @example
     * ```ts
     * import type { EventTargetLike } from "node:events";
     *
     * const target: EventTargetLike = new EventTarget();
     * target.addEventListener("ping", () => console.log("pong"), { once: true });
     * ```
     * @since 0.0.0-alpha.2
     */
    addEventListener(type: string, listener: (...args: any[]) => void, options?: { once?: boolean }): void;
    /**
     * Remove a previously registered event listener from the target.
     *
     * @param type Event type name.
     * @param listener Callback to remove.
     * @example
     * ```ts
     * import type { EventTargetLike } from "node:events";
     *
     * const target: EventTargetLike = new EventTarget();
     * const onPing = () => console.log("pong");
     * target.addEventListener("ping", onPing);
     * target.removeEventListener("ping", onPing);
     * ```
     * @since 0.0.0-alpha.2
     */
    removeEventListener(type: string, listener: (...args: any[]) => void): void;
  }

  /**
   * Options accepted by `once()` and `on()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface StaticEventEmitterOptions {
    /**
     * Optional abort signal used to cancel waiting for events.
     *
     * @since 0.0.0-alpha.2
     */
    signal?: AbortSignalLike;
  }

  /**
   * Disposable handle returned by `addAbortListener()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface AbortListenerDisposable {
    /**
     * Remove the abort listener when disposed via `using`.
     *
     * @example
     * ```ts
     * import { addAbortListener } from "node:events";
     *
     * const ac = new AbortController();
     * {
     *   using _sub = addAbortListener(ac.signal, () => console.log("aborted"));
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.dispose](): void;
  }

  /**
   * Default maximum number of listeners per event before a warning is emitted.
   *
   * @since 0.0.0-alpha.2
   */
  export let defaultMaxListeners: number;

  /**
   * Symbol used to attach a non-consuming error monitor listener on an `EventEmitter`.
   *
   * @since 0.0.0-alpha.2
   */
  export const errorMonitor: unique symbol;

  /**
   * Symbol method key invoked when `captureRejections` catches a rejected listener promise.
   *
   * @since 0.0.0-alpha.2
   */
  export const captureRejectionSymbol: unique symbol;

  /**
   * Global default `captureRejections` setting for newly created `EventEmitter` instances.
   *
   * @since 0.0.0-alpha.2
   */
  export let captureRejections: boolean;

  /**
   * Node-compatible synchronous and async event emitter class.
   *
   * @example
   * ```ts
   * import { EventEmitter } from "node:events";
   *
   * const bus = new EventEmitter();
   * bus.once("ready", () => console.log("ready"));
   * bus.emit("ready");
   * ```
   *
   * @since 0.0.0-alpha.2
   */
  export class EventEmitter {
    /**
     * Self-referential `EventEmitter` constructor property.
     *
     * @since 0.0.0-alpha.2
     */
    static readonly EventEmitter: typeof EventEmitter;
    /**
     * Default maximum listeners per event.
     *
     * @since 0.0.0-alpha.2
     */
    static defaultMaxListeners: number;
    /**
     * Non-consuming error monitor symbol.
     *
     * @since 0.0.0-alpha.2
     */
    static readonly errorMonitor: typeof errorMonitor;
    /**
     * Symbol key for custom async rejection handlers.
     *
     * @since 0.0.0-alpha.2
     */
    static readonly captureRejectionSymbol: typeof captureRejectionSymbol;
    /**
     * Global default `captureRejections` flag.
     *
     * @since 0.0.0-alpha.2
     */
    static captureRejections: boolean;
    /**
     * Wait for the next `name` event emitted by `emitter`.
     *
     * @param emitter Emitter or event target to observe.
     * @param name Event name to wait for.
     * @param options Optional abort signal configuration.
     * @returns Promise resolving with the array of event arguments.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * queueMicrotask(() => ee.emit("ready", "ok"));
     * const [status] = await EventEmitter.once(ee, "ready");
     * console.log(status); // "ok"
     * ```
     * @since 0.0.0-alpha.2
     */
    static once(
      emitter: EventEmitter | EventTargetLike,
      name: EventName,
      options?: StaticEventEmitterOptions,
    ): Promise<any[]>;
    /**
     * Return an async iterator yielding argument arrays for each `name` event.
     *
     * @param emitter Emitter or event target to observe.
     * @param name Event name to iterate over.
     * @param options Optional abort signal configuration.
     * @returns Async iterator of emitted argument arrays.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * const ac = new AbortController();
     * queueMicrotask(() => {
     *   ee.emit("tick", 1);
     *   ac.abort();
     * });
     * for await (const [n] of EventEmitter.on(ee, "tick", { signal: ac.signal })) {
     *   console.log(n);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    static on(
      emitter: EventEmitter | EventTargetLike,
      name: EventName,
      options?: StaticEventEmitterOptions,
    ): AsyncIterableIterator<any[]>;
    /**
     * Return a shallow copy of listeners registered on `emitter` for `name`.
     *
     * @param emitter Emitter or event target to inspect.
     * @param name Event name to query.
     * @returns Array of registered listener functions.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.on("msg", () => {});
     * console.log(EventEmitter.getEventListeners(ee, "msg").length); // 1
     * ```
     * @since 0.0.0-alpha.2
     */
    static getEventListeners(
      emitter: EventEmitter | EventTargetLike,
      name: EventName,
    ): EventListener[];
    /**
     * Set the maximum listener threshold globally or on specific targets.
     *
     * @param n Maximum listener limit (default `defaultMaxListeners`).
     * @param eventTargets Optional emitter or event target instances to configure.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * EventEmitter.setMaxListeners(20, ee);
     * console.log(ee.getMaxListeners()); // 20
     * ```
     * @since 0.0.0-alpha.2
     */
    static setMaxListeners(
      n?: number,
      ...eventTargets: Array<EventEmitter | EventTargetLike>
    ): void;
    /**
     * Attach an abort listener to `signal` and return a disposable handle.
     *
     * @param signal Abort signal to observe.
     * @param resource Callback invoked when `signal` aborts.
     * @returns Disposable handle that removes the listener on disposal.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ac = new AbortController();
     * const handle = EventEmitter.addAbortListener(ac.signal, () => console.log("aborted"));
     * handle[Symbol.dispose]();
     * ```
     * @since 0.0.0-alpha.2
     */
    static addAbortListener(
      signal: AbortSignalLike,
      resource: (event: unknown) => void,
    ): AbortListenerDisposable;
    /**
     * Return the number of listeners registered on `emitter` for `eventName`.
     *
     * @param emitter Emitter instance to inspect.
     * @param eventName Event name to count.
     * @returns Number of registered listeners.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.on("ping", () => {});
     * console.log(EventEmitter.listenerCount(ee, "ping")); // 1
     * ```
     * @since 0.0.0-alpha.2
     */
    static listenerCount(emitter: EventEmitter, eventName: EventName): number;
    /**
     * Return the maximum listener limit for `emitterOrTarget`.
     *
     * @param emitterOrTarget Emitter or event target to inspect.
     * @returns Maximum listener count.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * console.log(EventEmitter.getMaxListeners(ee)); // 10
     * ```
     * @since 0.0.0-alpha.2
     */
    static getMaxListeners(emitterOrTarget: EventEmitter | EventTargetLike): number;
    /**
     * Initialize emitter state on `this` (legacy mixin support).
     *
     * @param options Optional emitter configuration.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * function Legacy() {
     *   EventEmitter.init.call(this);
     * }
     * console.log(typeof Legacy);
     * ```
     * @since 0.0.0-alpha.2
     */
    static init(options?: EventEmitterOptions): void;
    /**
     * Whether legacy `domain` support is active (`false` in this runtime).
     *
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * console.log(EventEmitter.usingDomains); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    static readonly usingDomains: boolean;
    /**
     * `EventEmitterAsyncResource` constructor reachable from the class.
     *
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ear = new EventEmitter.EventEmitterAsyncResource("test");
     * console.log(typeof ear.triggerAsyncId());
     * ```
     * @since 0.0.0-alpha.2
     */
    static readonly EventEmitterAsyncResource: typeof EventEmitterAsyncResource;

    /**
     * Construct a new `EventEmitter`.
     *
     * @param options Optional emitter configuration.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter({ captureRejections: true });
     * ee.on("error", (err: unknown) => console.error(err));
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: EventEmitterOptions);

    /**
     * Alias for `on(eventName, listener)`.
     *
     * @param eventName Event name to subscribe to.
     * @param listener Callback invoked when `eventName` is emitted.
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.addListener("open", () => console.log("opened"));
     * ee.emit("open");
     * ```
     * @since 0.0.0-alpha.2
     */
    addListener(eventName: EventName, listener: EventListener): this;
    /**
     * Append `listener` to the listener list for `eventName`.
     *
     * @param eventName Event name to subscribe to.
     * @param listener Callback invoked when `eventName` is emitted.
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.on("message", (text: string) => console.log(text));
     * ee.emit("message", "hello");
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: EventName, listener: EventListener): this;
    /**
     * Register a one-time `listener` removed automatically before its first invocation.
     *
     * @param eventName Event name to subscribe to.
     * @param listener Callback invoked at most once.
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.once("connect", () => console.log("connected"));
     * ee.emit("connect");
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: EventName, listener: EventListener): this;
    /**
     * Remove a single occurrence of `listener` for `eventName`.
     *
     * @param eventName Event name.
     * @param listener Listener function to remove.
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * const fn = () => {};
     * ee.on("data", fn);
     * ee.removeListener("data", fn);
     * ```
     * @since 0.0.0-alpha.2
     */
    removeListener(eventName: EventName, listener: EventListener): this;
    /**
     * Alias for `removeListener(eventName, listener)`.
     *
     * @param eventName Event name.
     * @param listener Listener function to remove.
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * const fn = () => {};
     * ee.on("data", fn).off("data", fn);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: EventName, listener: EventListener): this;
    /**
     * Remove all listeners, or those matching `eventName`.
     *
     * @param eventName Optional event name to clear.
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.on("close", () => {}).removeAllListeners("close");
     * ```
     * @since 0.0.0-alpha.2
     */
    removeAllListeners(eventName?: EventName): this;
    /**
     * Set the maximum listener count for this `EventEmitter` instance.
     *
     * @param n Maximum listener limit (`0` or `Infinity` for unlimited).
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter().setMaxListeners(50);
     * console.log(ee.getMaxListeners()); // 50
     * ```
     * @since 0.0.0-alpha.2
     */
    setMaxListeners(n: number): this;
    /**
     * Return the current maximum listener limit for this `EventEmitter` instance.
     *
     * @returns Maximum listener count.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * console.log(ee.getMaxListeners());
     * ```
     * @since 0.0.0-alpha.2
     */
    getMaxListeners(): number;
    /**
     * Return a copy of the array of listeners for `eventName` (unwrapping `once` wrappers).
     *
     * @param eventName Event name to query.
     * @returns Array of listener functions.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.once("init", () => {});
     * console.log(ee.listeners("init").length); // 1
     * ```
     * @since 0.0.0-alpha.2
     */
    listeners(eventName: EventName): EventListener[];
    /**
     * Return a copy of the raw listener wrappers for `eventName`.
     *
     * @param eventName Event name to query.
     * @returns Array of raw listener functions and wrappers.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.once("init", () => {});
     * console.log(ee.rawListeners("init").length); // 1
     * ```
     * @since 0.0.0-alpha.2
     */
    rawListeners(eventName: EventName): EventListener[];
    /**
     * Synchronously invoke each listener registered for `eventName` with `args`.
     *
     * @param eventName Event name to emit.
     * @param args Arguments forwarded to each listener.
     * @returns `true` if the event had listeners, otherwise `false`.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.on("sum", (a: number, b: number) => console.log(a + b));
     * console.log(ee.emit("sum", 2, 3)); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: EventName, ...args: any[]): boolean;
    /**
     * Return the number of listeners listening for `eventName` (optionally matching `listener`).
     *
     * @param eventName Event name to count.
     * @param listener Optional specific listener to count.
     * @returns Number of matching listeners.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.on("tick", () => {});
     * console.log(ee.listenerCount("tick")); // 1
     * ```
     * @since 0.0.0-alpha.2
     */
    listenerCount(eventName: EventName, listener?: EventListener): number;
    /**
     * Prepend `listener` to the beginning of the listener list for `eventName`.
     *
     * @param eventName Event name to subscribe to.
     * @param listener Callback invoked when `eventName` is emitted.
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.on("step", () => console.log("second"));
     * ee.prependListener("step", () => console.log("first"));
     * ee.emit("step");
     * ```
     * @since 0.0.0-alpha.2
     */
    prependListener(eventName: EventName, listener: EventListener): this;
    /**
     * Prepend a one-time `listener` to the beginning of the listener list for `eventName`.
     *
     * @param eventName Event name to subscribe to.
     * @param listener Callback invoked at most once.
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.prependOnceListener("boot", () => console.log("early init"));
     * ee.emit("boot");
     * ```
     * @since 0.0.0-alpha.2
     */
    prependOnceListener(eventName: EventName, listener: EventListener): this;
    /**
     * Return an array listing the events for which the emitter has registered listeners.
     *
     * @returns Array of event names and symbols.
     * @example
     * ```ts
     * import { EventEmitter } from "node:events";
     *
     * const ee = new EventEmitter();
     * ee.on("start", () => {}).on("stop", () => {});
     * console.log(ee.eventNames()); // ["start", "stop"]
     * ```
     * @since 0.0.0-alpha.2
     */
    eventNames(): EventName[];
  }

  /**
   * `EventEmitter` tied to an `AsyncResource` for async-context propagation.
   *
   * @example
   * ```ts
   * import { EventEmitterAsyncResource } from "node:events";
   *
   * const ear = new EventEmitterAsyncResource("my-resource");
   * ear.on("work", () => console.log("work"));
   * ear.runInAsyncScope(() => ear.emit("work"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export class EventEmitterAsyncResource extends EventEmitter {
    /**
     * Create an async-resource-backed emitter.
     *
     * @param type AsyncResource type name.
     * @param options Optional `AsyncResource` options.
     * @example
     * ```ts
     * import { EventEmitterAsyncResource } from "node:events";
     *
     * const ear = new EventEmitterAsyncResource("my-resource");
     * console.log(typeof ear.triggerAsyncId());
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(typeOrOptions?: string | { name?: string; captureRejections?: boolean; triggerAsyncId?: number; requireManualDestroy?: boolean }, options?: { captureRejections?: boolean; triggerAsyncId?: number; requireManualDestroy?: boolean });

    /**
     * Run `fn` inside this emitter's async context.
     *
     * @param fn Callback to run.
     * @param thisArg `this` value for `fn`.
     * @param args Arguments forwarded to `fn`.
     * @returns Callback result.
     * @example
     * ```ts
     * import { EventEmitterAsyncResource } from "node:events";
     *
     * const ear = new EventEmitterAsyncResource("my-resource");
     * const value = ear.runInAsyncScope(() => 42);
     * console.log(value); // 42
     * ```
     * @since 0.0.0-alpha.2
     */
    runInAsyncScope<R>(fn: (...args: any[]) => R, thisArg?: unknown, ...args: any[]): R;

    /**
     * Return the async id bound to this emitter's resource.
     *
     * @returns Async id (`0` when no native resource is bound).
     * @example
     * ```ts
     * import { EventEmitterAsyncResource } from "node:events";
     *
     * const ear = new EventEmitterAsyncResource("my-resource");
     * console.log(typeof ear.triggerAsyncId());
     * ```
     * @since 0.0.0-alpha.2
     */
    triggerAsyncId(): number;

    /**
     * Emit async-resource destruction for this emitter.
     *
     * @example
     * ```ts
     * import { EventEmitterAsyncResource } from "node:events";
     *
     * const ear = new EventEmitterAsyncResource("my-resource");
     * ear.emitDestroy();
     * console.log("destroyed");
     * ```
     * @since 0.0.0-alpha.2
     */
    emitDestroy(): void;
  }

  /**
   * Create a `Promise` that fulfills with event arguments when `emitter` emits `name`,
   * or rejects on `"error"` or `options.signal` abort.
   *
   * @param emitter Emitter or event target to observe.
   * @param name Event name to wait for.
   * @param options Optional abort signal configuration.
   * @returns Promise resolving with the emitted event arguments array.
   * @throws {TypeError} when `emitter` is invalid.
   * @example
   * ```ts
   * import { EventEmitter, once } from "node:events";
   *
   * const ee = new EventEmitter();
   * queueMicrotask(() => ee.emit("done", 42));
   * const [value] = await once(ee, "done");
   * console.log(value); // 42
   * ```
   * @since 0.0.0-alpha.2
   */
  export function once(
    emitter: EventEmitter | EventTargetLike,
    name: EventName,
    options?: StaticEventEmitterOptions,
  ): Promise<any[]>;

  /**
   * Return an `AsyncIterableIterator` that iterates over `name` events emitted by `emitter`.
   *
   * @param emitter Emitter or event target to observe.
   * @param name Event name to stream.
   * @param options Optional abort signal configuration.
   * @returns Async iterator yielding event argument arrays.
   * @throws {TypeError} when `emitter` is invalid.
   * @example
   * ```ts
   * import { EventEmitter, on } from "node:events";
   *
   * const ee = new EventEmitter();
   * const ac = new AbortController();
   * queueMicrotask(() => {
   *   ee.emit("item", "a");
   *   ac.abort();
   * });
   * for await (const [item] of on(ee, "item", { signal: ac.signal })) {
   *   console.log(item);
   * }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function on(
    emitter: EventEmitter | EventTargetLike,
    name: EventName,
    options?: StaticEventEmitterOptions,
  ): AsyncIterableIterator<any[]>;

  /**
   * Return a copy of the array of listeners for `name` on `emitter`.
   *
   * @param emitter Emitter or event target to inspect.
   * @param name Event name to query.
   * @returns Array of registered listener functions.
   * @example
   * ```ts
   * import { EventEmitter, getEventListeners } from "node:events";
   *
   * const ee = new EventEmitter();
   * ee.on("log", () => {});
   * console.log(getEventListeners(ee, "log").length); // 1
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getEventListeners(
    emitter: EventEmitter | EventTargetLike,
    name: EventName,
  ): EventListener[];

  /**
   * Set the maximum listener limit globally (`n` with no targets) or on `eventTargets`.
   *
   * @param n Maximum listener limit (default `defaultMaxListeners`).
   * @param eventTargets Optional `EventEmitter` or `EventTargetLike` instances.
   * @throws {TypeError} when `n` is not a number; {RangeError} when negative or `NaN`.
   * @example
   * ```ts
   * import { EventEmitter, setMaxListeners } from "node:events";
   *
   * const ee = new EventEmitter();
   * setMaxListeners(25, ee);
   * console.log(ee.getMaxListeners()); // 25
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setMaxListeners(
    n?: number,
    ...eventTargets: Array<EventEmitter | EventTargetLike>
  ): void;

  /**
   * Attach an abort listener to `signal` and return a disposable that removes it.
   *
   * @param signal Abort signal to observe.
   * @param resource Callback invoked when `signal` aborts.
   * @returns Disposable handle removing the listener on `[Symbol.dispose]()`.
   * @throws {TypeError} when `signal` or `resource` is invalid.
   * @example
   * ```ts
   * import { addAbortListener } from "node:events";
   *
   * const ac = new AbortController();
   * const d = addAbortListener(ac.signal, () => console.log("aborted"));
   * ac.abort();
   * d[Symbol.dispose]();
   * ```
   * @since 0.0.0-alpha.2
   */
  export function addAbortListener(
    signal: AbortSignalLike,
    resource: (event: unknown) => void,
  ): AbortListenerDisposable;

  /**
   * Return the number of listeners listening for `eventName` on `emitter`.
   *
   * @param emitter Emitter instance to inspect.
   * @param eventName Event name to count.
   * @returns Number of registered listeners.
   * @example
   * ```ts
   * import { EventEmitter, listenerCount } from "node:events";
   *
   * const ee = new EventEmitter();
   * ee.on("data", () => {});
   * console.log(listenerCount(ee, "data")); // 1
   * ```
   * @since 0.0.0-alpha.2
   */
  export function listenerCount(emitter: EventEmitter, eventName: EventName): number;

  /**
   * Return the maximum listener limit for `emitterOrTarget`.
   *
   * @param emitterOrTarget Emitter or event target to inspect.
   * @returns Maximum listener count.
   * @throws {TypeError} when the target is neither an emitter nor an event target.
   * @example
   * ```ts
   * import { EventEmitter, getMaxListeners } from "node:events";
   *
   * const ee = new EventEmitter().setMaxListeners(25);
   * console.log(getMaxListeners(ee)); // 25
   * ```
   * @since 0.0.0-alpha.2
   */
  export function getMaxListeners(emitterOrTarget: EventEmitter | EventTargetLike): number;

  /**
   * Default export: the `EventEmitter` class with all static `node:events` helpers attached.
   *
   * @since 0.0.0-alpha.2
   */
  export default EventEmitter;
}
