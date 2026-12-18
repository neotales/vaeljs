/**
 * Node-compatible diagnostics channels for publishing and subscribing to named
 * diagnostic message streams (`node:diagnostics_channel`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { channel, subscribe } from "node:diagnostics_channel";
 *
 * subscribe("app:events", (message, name) => {
 *   console.log(name, message);
 * });
 * channel("app:events").publish({ ok: true });
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:diagnostics_channel" {
  /**
   * Callback invoked whenever a message is published to a `Channel`.
   *
   * @since 0.0.0-alpha.2
   */
  export type ChannelListener = (message: unknown, name: string | symbol) => void;

  /**
   * Store-binding interface compatible with `AsyncLocalStorage`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ChannelStore<T = unknown> {
    /**
     * Run `fn` synchronously within the given store `context`.
     *
     * @param context Context value to bind.
     * @param fn Callback to invoke.
     * @param args Arguments forwarded to `fn`.
     * @returns Return value of `fn`.
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     * import type { ChannelStore } from "node:diagnostics_channel";
     *
     * const store: ChannelStore<string> = new AsyncLocalStorage<string>();
     * const result = store.run("req-1", (prefix: string) => `${prefix}:ok`, "id");
     * console.log(result);
     * ```
     * @since 0.0.0-alpha.2
     */
    run<R, TArgs extends any[] = any[]>(context: T, fn: (...args: TArgs) => R, ...args: TArgs): R;
  }

  /**
   * Collection of five lifecycle channels backing a `TracingChannel`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface TracingChannelCollection {
    /** Channel published when a traced operation begins. @since 0.0.0-alpha.2 */
    start: Channel;
    /** Channel published when the synchronous part of a traced operation ends. @since 0.0.0-alpha.2 */
    end: Channel;
    /** Channel published when the async continuation of a traced operation starts. @since 0.0.0-alpha.2 */
    asyncStart: Channel;
    /** Channel published when the async continuation of a traced operation finishes. @since 0.0.0-alpha.2 */
    asyncEnd: Channel;
    /** Channel published when a traced operation throws or rejects. @since 0.0.0-alpha.2 */
    error: Channel;
  }

  /**
   * Subscriber callbacks accepted by `TracingChannel.subscribe()` and
   * `TracingChannel.unsubscribe()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface TracingChannelSubscribers<ContextType = unknown> {
    /** Invoked on the `start` channel. @since 0.0.0-alpha.2 */
    start?: (message: ContextType) => void;
    /** Invoked on the `end` channel. @since 0.0.0-alpha.2 */
    end?: (message: ContextType) => void;
    /** Invoked on the `asyncStart` channel. @since 0.0.0-alpha.2 */
    asyncStart?: (message: ContextType) => void;
    /** Invoked on the `asyncEnd` channel. @since 0.0.0-alpha.2 */
    asyncEnd?: (message: ContextType) => void;
    /** Invoked on the `error` channel. @since 0.0.0-alpha.2 */
    error?: (message: ContextType) => void;
  }

  /**
   * Named diagnostic channel supporting zero-overhead subscriber checks and
   * synchronous message publishing.
   *
   * @since 0.0.0-alpha.2
   */
  export class Channel {
    /** Canonical name or symbol identifying this channel. @since 0.0.0-alpha.2 */
    name: string | symbol;
    /** `true` when the channel is active: it has at least one subscriber or at least one bound store. @since 0.0.0-alpha.2 */
    readonly hasSubscribers: boolean;

    /**
     * Construct a standalone `Channel` instance.
     *
     * @param name Channel name or symbol.
     * @example
     * ```ts
     * import { Channel } from "node:diagnostics_channel";
     *
     * const ch = new Channel("custom:metrics");
     * console.log(ch.name, ch.hasSubscribers);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(name: string | symbol);

    /**
     * Publish `message` synchronously to every current subscriber.
     *
     * @param message Payload delivered to subscribers.
     * @example
     * ```ts
     * import { channel } from "node:diagnostics_channel";
     *
     * const ch = channel("http:request");
     * if (ch.hasSubscribers) {
     *   ch.publish({ method: "GET", url: "/health" });
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    publish(message: unknown): void;

    /**
     * Attach a listener function to this channel.
     *
     * @param onMessage Subscriber callback.
     * @example
     * ```ts
     * import { channel } from "node:diagnostics_channel";
     *
     * const ch = channel("db:query");
     * ch.subscribe((message, name) => {
     *   console.log(name, message);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    subscribe(onMessage: ChannelListener): void;

    /**
     * Detach a previously subscribed listener function.
     *
     * @param onMessage Subscriber callback to remove.
     * @returns `true` if `onMessage` was registered and removed, otherwise `false`.
     * @example
     * ```ts
     * import { channel } from "node:diagnostics_channel";
     *
     * const ch = channel("db:query");
     * const listener = (msg: unknown) => console.log(msg);
     * ch.subscribe(listener);
     * console.log(ch.unsubscribe(listener)); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    unsubscribe(onMessage: ChannelListener): boolean;

    /**
     * Bind an `AsyncLocalStorage`-compatible store to run during `runStores()`.
     *
     * @param store Store instance to bind.
     * @param transform Optional context mapper `(context) => storeValue`.
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     * import { channel } from "node:diagnostics_channel";
     *
     * const als = new AsyncLocalStorage<string>();
     * const ch = channel("jobs:run");
     * ch.bindStore(als, (ctx) => (ctx as { jobId: string }).jobId);
     * ```
     * @since 0.0.0-alpha.2
     */
    bindStore<T = unknown>(store: ChannelStore<T>, transform?: (context: unknown) => T): void;

    /**
     * Unbind a previously bound store from this channel.
     *
     * @param store Store instance to remove.
     * @returns `true` if `store` was bound and removed, otherwise `false`.
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     * import { channel } from "node:diagnostics_channel";
     *
     * const als = new AsyncLocalStorage<string>();
     * const ch = channel("jobs:run");
     * ch.bindStore(als);
     * console.log(ch.unbindStore(als)); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    unbindStore(store: ChannelStore<any>): boolean;

    /**
     * Publish `context` and invoke `fn` inside all bound stores.
     *
     * @param context Context payload published to subscribers and passed to bound stores.
     * @param fn Function executed within bound stores.
     * @param thisArg Optional `this` binding for `fn`.
     * @param args Positional arguments forwarded to `fn`.
     * @returns Return value of `fn`.
     * @example
     * ```ts
     * import { AsyncLocalStorage } from "node:async_hooks";
     * import { channel } from "node:diagnostics_channel";
     *
     * const als = new AsyncLocalStorage<{ id: number }>();
     * const ch = channel("jobs:run");
     * ch.bindStore(als);
     * const id = ch.runStores({ id: 7 }, () => als.getStore()?.id);
     * console.log(id); // 7
     * ```
     * @since 0.0.0-alpha.2
     */
    runStores<R, TArgs extends any[] = any[]>(
      context: unknown,
      fn: (...args: TArgs) => R,
      thisArg?: unknown,
      ...args: TArgs
    ): R;
  }

  /**
   * Coordinated set of five diagnostic channels (`start`, `end`, `asyncStart`,
   * `asyncEnd`, `error`) for tracing synchronous, promise, and callback calls.
   *
   * Note: VaelJS also exports this class as a named export (a documented
   * extension); Node v26 does not, so portable code should prefer the
   * `tracingChannel()` factory, which returns instances of this class.
   *
   * @since 0.0.0-alpha.2
   */
  export class TracingChannel<ContextType = unknown> {
    /** Channel published when a traced call starts. @since 0.0.0-alpha.2 */
    readonly start: Channel;
    /** Channel published when a traced call's synchronous frame ends. @since 0.0.0-alpha.2 */
    readonly end: Channel;
    /** Channel published when a traced async continuation begins. @since 0.0.0-alpha.2 */
    readonly asyncStart: Channel;
    /** Channel published when a traced async continuation ends. @since 0.0.0-alpha.2 */
    readonly asyncEnd: Channel;
    /** Channel published when a traced call throws or rejects. @since 0.0.0-alpha.2 */
    readonly error: Channel;
    /** `true` if any constituent channel is active (has subscribers or bound stores). @since 0.0.0-alpha.2 */
    readonly hasSubscribers: boolean;

    /**
     * Construct a `TracingChannel` from a base channel name or channel map.
     *
     * @param nameOrChannels Base channel name or existing `TracingChannelCollection`.
     * @example
     * ```ts
     * import { TracingChannel } from "node:diagnostics_channel";
     *
     * const tc = new TracingChannel<{ op: string }>("app:db");
     * console.log(tc.start.name);
     * ```
     * @example
     * ```ts
     * import { channel, TracingChannel } from "node:diagnostics_channel";
     *
     * const tc = new TracingChannel({
     *   start: channel("app:start"),
     *   end: channel("app:end"),
     *   asyncStart: channel("app:asyncStart"),
     *   asyncEnd: channel("app:asyncEnd"),
     *   error: channel("app:error"),
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(nameOrChannels: string | TracingChannelCollection);

    /**
     * Subscribe handlers to the matching channels of this `TracingChannel`.
     *
     * @param subscribers Map of channel callbacks to register.
     * @example
     * ```ts
     * import { tracingChannel } from "node:diagnostics_channel";
     *
     * const tc = tracingChannel<{ route: string }>("http:handler");
     * tc.subscribe({
     *   start(ctx) {
     *     console.log("starting:", ctx.route);
     *   },
     *   error(ctx) {
     *     console.error("failed:", ctx.route);
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    subscribe(subscribers: TracingChannelSubscribers<ContextType>): void;

    /**
     * Unsubscribe previously registered handlers from this `TracingChannel`.
     *
     * @param subscribers Map of channel callbacks to remove.
     * @returns `true` if all specified handlers were removed, otherwise `false`.
     * @example
     * ```ts
     * import { tracingChannel } from "node:diagnostics_channel";
     *
     * const tc = tracingChannel<{ route: string }>("http:handler");
     * const handlers = { start: (ctx: { route: string }) => console.log(ctx.route) };
     * tc.subscribe(handlers);
     * console.log(tc.unsubscribe(handlers)); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    unsubscribe(subscribers: TracingChannelSubscribers<ContextType>): boolean;

    /**
     * Trace a synchronous function invocation across `start`, `end`, and `error`.
     *
     * @param fn Synchronous function to execute.
     * @param context Context object passed to channel subscribers.
     * @param thisArg Optional `this` binding for `fn`.
     * @param args Positional arguments forwarded to `fn`.
     * @returns Return value of `fn`.
     * @example
     * ```ts
     * import { tracingChannel } from "node:diagnostics_channel";
     *
     * const tc = tracingChannel<{ name: string }>("math:add");
     * const sum = tc.traceSync((a: number, b: number) => a + b, { name: "add" }, undefined, 2, 3);
     * console.log(sum); // 5
     * ```
     * @since 0.0.0-alpha.2
     */
    traceSync<T, TArgs extends any[] = any[], TThis = unknown>(
      fn: (this: TThis, ...args: TArgs) => T,
      context?: ContextType,
      thisArg?: TThis,
      ...args: TArgs
    ): T;

    /**
     * Trace a promise-returning function across `start`, `end`, `asyncStart`,
     * `asyncEnd`, and `error`.
     *
     * @param fn Async or promise-returning function to execute.
     * @param context Context object passed to channel subscribers.
     * @param thisArg Optional `this` binding for `fn`.
     * @param args Positional arguments forwarded to `fn`.
     * @returns Promise returned by `fn`.
     * @example
     * ```ts
     * import { tracingChannel } from "node:diagnostics_channel";
     *
     * const tc = tracingChannel<{ url: string }>("http:json");
     * const data = await tc.tracePromise(async (u: string) => ({ ok: true, u }), { url: "/api" }, undefined, "/api");
     * console.log(data.ok);
     * ```
     * @since 0.0.0-alpha.2
     */
    tracePromise<T, TArgs extends any[] = any[], TThis = unknown>(
      fn: (this: TThis, ...args: TArgs) => Promise<T>,
      context?: ContextType,
      thisArg?: TThis,
      ...args: TArgs
    ): Promise<T>;

    /**
     * Trace a callback-style function across `start`, `end`, `asyncStart`,
     * `asyncEnd`, and `error`.
     *
     * @param fn Callback-accepting function to execute.
     * @param position Zero-based or negative index of the callback parameter (default `-1`).
     * @param context Context object passed to channel subscribers.
     * @param thisArg Optional `this` binding for `fn`.
     * @param args Positional arguments forwarded to `fn`.
     * @returns Return value of `fn`.
     * @example
     * ```ts
     * import { tracingChannel } from "node:diagnostics_channel";
     *
     * const tc = tracingChannel<{ task: string }>("io:read");
     * tc.traceCallback(
     *   (cb: (err: Error | null, val: string) => void) => cb(null, "done"),
     *   -1,
     *   { task: "read" },
     *   undefined,
     *   (_err: Error | null, val: string) => console.log(val),
     * );
     * ```
     * @since 0.0.0-alpha.2
     */
    traceCallback<TArgs extends any[] = any[], TThis = unknown>(
      fn: (this: TThis, ...args: TArgs) => unknown,
      position?: number,
      context?: ContextType,
      thisArg?: TThis,
      ...args: TArgs
    ): unknown;
  }

  /**
   * Look up or create the shared `Channel` registered under `name`.
   *
   * @param name Channel name or symbol.
   * @returns The shared `Channel` instance for `name`.
   * @example
   * ```ts
   * import { channel } from "node:diagnostics_channel";
   *
   * const ch = channel("cache:hit");
   * ch.publish({ key: "user:1" });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function channel(name: string | symbol): Channel;

  /**
   * Return `true` if the named channel is active (has at least one subscriber or bound store).
   *
   * @param name Channel name or symbol.
   * @returns `true` if the channel is active, otherwise `false`.
   * @example
   * ```ts
   * import { channel, hasSubscribers } from "node:diagnostics_channel";
   *
   * if (hasSubscribers("cache:hit")) {
   *   channel("cache:hit").publish({ key: "user:1" });
   * }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function hasSubscribers(name: string | symbol): boolean;

  /**
   * Subscribe `onMessage` to the channel named `name`.
   *
   * @param name Channel name or symbol.
   * @param onMessage Subscriber callback.
   * @example
   * ```ts
   * import { subscribe } from "node:diagnostics_channel";
   *
   * subscribe("cache:hit", (message) => {
   *   console.log("cache hit:", message);
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function subscribe(name: string | symbol, onMessage: ChannelListener): void;

  /**
   * Unsubscribe `onMessage` from the channel named `name`.
   *
   * @param name Channel name or symbol.
   * @param onMessage Subscriber callback to remove.
   * @returns `true` if the listener was registered and removed, otherwise `false`.
   * @example
   * ```ts
   * import { subscribe, unsubscribe } from "node:diagnostics_channel";
   *
   * const onHit = (msg: unknown) => console.log(msg);
   * subscribe("cache:hit", onHit);
   * unsubscribe("cache:hit", onHit);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function unsubscribe(name: string | symbol, onMessage: ChannelListener): boolean;

  /**
   * Disposable scope returned by `BoundedChannel.withScope()`.
   *
   * @since 0.0.0-alpha.23
   */
  export interface BoundedChannelScope {
    /**
     * Publish the bounded channel's `end` event exactly once.
     *
     * @example
     * ```ts
     * import { boundedChannel } from "node:diagnostics_channel";
     *
     * const scope = boundedChannel("app:work").withScope();
     * scope[Symbol.dispose]();
     * ```
     * @since 0.0.0-alpha.23
     */
    [Symbol.dispose](): void;
  }

  /**
   * Start/end pair channel with a disposable scope (`boundedChannel()`).
   *
   * @example
   * ```ts
   * import { boundedChannel } from "node:diagnostics_channel";
   *
   * const bc = boundedChannel("http:request");
   * const scope = bc.withScope();
   * scope[Symbol.dispose]();
   * ```
   * @since 0.0.0-alpha.23
   */
  export class BoundedChannel<ContextType = unknown> {
    /** Channel published when a bounded scope starts. @since 0.0.0-alpha.23 */
    readonly start: Channel;
    /** Channel published when a bounded scope ends. @since 0.0.0-alpha.23 */
    readonly end: Channel;
    /** `true` when either constituent channel is active. @since 0.0.0-alpha.23 */
    readonly hasSubscribers: boolean;

    /**
     * Construct a `BoundedChannel` from a name or `{ start, end }` channels.
     *
     * @param nameOrChannels Base name or existing start/end channels.
     * @example
     * ```ts
     * import { BoundedChannel } from "node:diagnostics_channel";
     *
     * const bc = new BoundedChannel("app:work");
     * console.log(bc.start.name);
     * ```
     * @since 0.0.0-alpha.23
     */
    constructor(nameOrChannels: string | { start: Channel; end: Channel });

    /**
     * Subscribe `start`/`end` handlers to this bounded channel.
     *
     * @param subscription Handlers to attach.
     * @example
     * ```ts
     * import { boundedChannel } from "node:diagnostics_channel";
     *
     * const bc = boundedChannel("app:work");
     * bc.subscribe({
     *   start: () => console.log("start"),
     *   end: () => console.log("end"),
     * });
     * ```
     * @since 0.0.0-alpha.23
     */
    subscribe(subscription: {
      start?: (context: ContextType) => void;
      end?: (context: ContextType) => void;
    }): void;

    /**
     * Remove `start`/`end` handlers from this bounded channel.
     *
     * @param subscription Handlers to remove.
     * @returns `true` when every present handler was removed.
     * @example
     * ```ts
     * import { boundedChannel } from "node:diagnostics_channel";
     *
     * const bc = boundedChannel("app:work");
     * const handlers = { start: () => {} };
     * bc.subscribe(handlers);
     * console.log(bc.unsubscribe(handlers));
     * ```
     * @since 0.0.0-alpha.23
     */
    unsubscribe(subscription: {
      start?: (context: ContextType) => void;
      end?: (context: ContextType) => void;
    }): boolean;

    /**
     * Publish `start` and return a scope whose disposal publishes `end`.
     *
     * @param context Optional context object shared with subscribers.
     * @returns Disposable scope.
     * @example
     * ```ts
     * import { boundedChannel } from "node:diagnostics_channel";
     *
     * const bc = boundedChannel("app:work");
     * using scope = bc.withScope();
     * console.log(typeof scope[Symbol.dispose]);
     * ```
     * @since 0.0.0-alpha.23
     */
    withScope(context?: ContextType): BoundedChannelScope;

    /**
     * Run `fn` between `start` and `end` publications.
     *
     * @param context Context object shared with subscribers.
     * @param fn Function to run.
     * @param thisArg `this` value for `fn`.
     * @param args Arguments forwarded to `fn`.
     * @returns `fn` result.
     * @example
     * ```ts
     * import { boundedChannel } from "node:diagnostics_channel";
     *
     * const bc = boundedChannel("app:work");
     * const value = bc.run({}, (x: number) => x + 1, null, 41);
     * console.log(value); // 42
     * ```
     * @since 0.0.0-alpha.23
     */
    run<R>(context: ContextType, fn: (...args: any[]) => R, thisArg?: unknown, ...args: any[]): R;
  }

  /**
   * Create a `BoundedChannel` from a name or `{ start, end }` channels.
   *
   * @param nameOrChannels Base name or existing start/end channels.
   * @returns New bounded channel.
   * @example
   * ```ts
   * import { boundedChannel } from "node:diagnostics_channel";
   *
   * const bc = boundedChannel("app:work");
   * console.log(bc.hasSubscribers);
   * ```
   * @since 0.0.0-alpha.23
   */
  export function boundedChannel<ContextType = unknown>(
    nameOrChannels: string | { start: Channel; end: Channel },
  ): BoundedChannel<ContextType>;

  /**
   * Create or retrieve a `TracingChannel` for `nameOrChannels`.
   *
   * @param nameOrChannels Base channel name or existing `TracingChannelCollection`.
   * @returns A `TracingChannel` instance.
   * @example
   * ```ts
   * import { tracingChannel } from "node:diagnostics_channel";
   *
   * const tc = tracingChannel<{ op: string }>("sql:query");
   * tc.subscribe({
   *   start(ctx) {
   *     console.log("start", ctx.op);
   *   },
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function tracingChannel<ContextType = unknown>(
    nameOrChannels: string | TracingChannelCollection,
  ): TracingChannel<ContextType>;

  /**
   * Default export mirroring `node:diagnostics_channel` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** `Channel` constructor. @since 0.0.0-alpha.2 */
    Channel: typeof Channel;
    /** `TracingChannel` constructor. @since 0.0.0-alpha.2 */
    TracingChannel: typeof TracingChannel;
    /** Look up or create a shared channel. @since 0.0.0-alpha.2 */
    channel: typeof channel;
    /** Check whether a channel has subscribers. @since 0.0.0-alpha.2 */
    hasSubscribers: typeof hasSubscribers;
    /** Subscribe a listener to a named channel. @since 0.0.0-alpha.2 */
    subscribe: typeof subscribe;
    /** Unsubscribe a listener from a named channel. @since 0.0.0-alpha.2 */
    unsubscribe: typeof unsubscribe;
    /** Create a `TracingChannel`. @since 0.0.0-alpha.2 */
    tracingChannel: typeof tracingChannel;
    /** `BoundedChannel` constructor. @since 0.0.0-alpha.23 */
    BoundedChannel: typeof BoundedChannel;
    /** Create a `BoundedChannel`. @since 0.0.0-alpha.23 */
    boundedChannel: typeof boundedChannel;
  };
  /**
   * Default export object providing the `node:diagnostics_channel` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
