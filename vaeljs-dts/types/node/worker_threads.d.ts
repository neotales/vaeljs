/**
 * Node-compatible `node:worker_threads`, including a live OS-thread `Worker`.
 *
 * Available in both `vjs` and `vjs-lite` runtimes. `vjs` enables the worker host
 * by default; `vjs-lite` enables it when node compatibility is on, and embedders
 * can also set the runtime's worker-host option. Without the host,
 * `new Worker(...)` fails closed with `ERR_NOT_IMPLEMENTED` while the in-isolate
 * channel classes keep working.
 *
 * A live worker runs in a fresh runtime on its own OS thread with its own
 * `threadId`, `threadName`, `workerData`, and a host-backed `parentPort`. The
 * parent and worker exchange structured-cloned values, and `workerData` is
 * cloned when the worker is created. A worker tree is bounded to 16 active
 * workers and a nesting depth of 4; each message-port queue holds at most 1024
 * messages or 16 MiB (structured clone limits: 64 MiB, 65,536 nodes, 128 depth).
 *
 * `MessageChannel`, `MessagePort`, and `BroadcastChannel` also work inside one
 * isolate without a worker host. Call `close()` on both `MessageChannel`
 * endpoints (`port1` and `port2`) and on `BroadcastChannel` instances when
 * finished to release queue/channel slots. `BroadcastChannel` delivers across
 * worker threads within one tree when the worker host is enabled (as well as
 * isolate-locally otherwise; isolate-wide caps: 256 subscribers per name,
 * 1,024 distinct active names, 4,096 total open channels, 16 MiB aggregate
 * stored channel name bytes, 1,024 pending tasks, and 16 MiB pending delivery
 * bytes). Cross-thread `MessagePort` transfer works
 * on `vjs-lite` and is rejected on `vjs`, while in-isolate `MessagePort`
 * transfer works on both engines. `SharedArrayBuffer` cannot be sent or
 * transferred. Structured clone preserves class-instance and null-prototype
 * objects as plain property bags, and preserves typed-array/DataView
 * `byteOffset` plus shared backing-buffer identity. `env` is explicitly
 * isolated via cloned snapshots (including per-worker `vael:os/env` stores);
 * environment data is bounded to 1,024 entries and 1 MiB per isolate.
 * `options.argv` becomes the worker's `process.argv` tail and
 * `options.execArgv` its `process.execArgv` (introspection only; the flags
 * are never applied). Spawning from confined CommonJS or confined
 * ESM-import callers is denied with `ERR_ACCESS_DENIED`, but loading such a module
 * does not block later spawns from ordinary ESM code.
 * `SHARE_ENV`, `locks.request()`, `moveMessagePortToContext()`, and
 * `postMessageToThread()` fail closed with `ERR_NOT_IMPLEMENTED`; worker stdio
 * piping is not implemented (there are no `worker.stdout`/`stderr`/`stdin`
 * stream properties; worker console output follows the embedder's captured
 * stdout/stderr sinks, including the forced-TTY policy).
 *
 * `resourceLimits.maxOldGenerationSizeMb` enforces minimum heap floors (8 MiB
 * on `vjs`, 64 KiB on `vjs-lite`) and can never exceed an ancestor cap. Workers
 * are isolate-level execution threads, not an OS or filesystem sandbox: they
 * retain the host process's OS authority unless restricted by embedder policy.
 *
 * @example
 * ```ts
 * import { Worker } from "node:worker_threads";
 *
 * const worker = new Worker(
 *   'import { parentPort } from "node:worker_threads"; parentPort.postMessage(21 * 2);',
 *   { eval: true },
 * );
 * worker.on("message", (value) => console.log(value));
 * worker.on("exit", (code) => console.log(code));
 * ```
 *
 * @since 0.0.0-alpha.14
 */
declare module "node:worker_threads" {
  /**
   * Event delivered to `MessagePort#onmessage` and `addEventListener`.
   *
   * Only `data` is populated; the shared transport never exposes a `ports`
   * list.
   *
   * @since 0.0.0-alpha.14
   */
  export interface MessageEvent {
    /** Structured-cloned message payload. */
    readonly data: unknown;
  }

  /**
   * Result returned by `receiveMessageOnPort()`.
   *
   * @since 0.0.0-alpha.14
   */
  export interface ReceivedMessage {
    /** Structured-cloned message payload. */
    readonly message: unknown;
  }

  /**
   * Options accepted by `new Worker()`.
   *
   * `workerData`, `eval`, `transferList`, `name`, `env`, and a numeric
   * `resourceLimits.maxOldGenerationSizeMb` affect the spawned worker. The
   * remaining fields are accepted for Node compatibility but currently have no
   * effect.
   *
   * @since 0.0.0-alpha.14
   */
  export interface WorkerOptions {
    /** Structured-cloned value exposed as `workerData` inside the worker. */
    workerData?: unknown;
    /**
     * Environment selection. Passing `SHARE_ENV` throws `ERR_NOT_IMPLEMENTED`
     * because workers always receive an isolated snapshot.
     *
     * When a plain record is supplied, the worker's `process.env` is exactly that
     * record plus any later worker-local writes — it never falls back to the
     * parent OS environment. When omitted, the worker receives a snapshot of the
     * parent's effective `process.env`, so a key the parent deleted is not
     * resurrected from the OS. Writes and deletions in either isolate do not
     * cross.
     */
    env?: symbol | Record<string, string | undefined>;
    /** Evaluate `filename` as module source instead of loading it as a path. */
    eval?: boolean;
    /**
     * Ports and buffers moved into `workerData` instead of copied. A value the
     * runtime cannot transfer raises `DataCloneError`. Cross-thread
     * `MessagePort` transfer is available on the Lite (QuickJS) engine; the V8
     * worker transport rejects a cross-thread port.
     */
    transferList?: unknown[];
    /**
     * Memory limit requested for the worker.
     *
     * `maxOldGenerationSizeMb` is converted to bytes, clamped to the parent's
     * effective cap, and applied. Passing a non-object throws
     * `ERR_INVALID_ARG_TYPE`; unknown keys or non-positive, non-finite, or
     * unrepresentable numeric values throw `ERR_INVALID_ARG_VALUE`; known
     * unsupported fields (`maxYoungGenerationSizeMb`, `codeRangeSizeMb`,
     * `stackSizeMb`) with valid numeric values throw `ERR_NOT_IMPLEMENTED`.
     */
    resourceLimits?: Record<string, number>;
    /** Worker name reported as `threadName` inside the worker (max 4 KiB). */
    name?: string;
    /**
     * Extra `process.argv` entries inside the worker, after
     * `[execPath, entry]`. Bounded with `execArgv` to 1,024 entries and
     * 1 MiB of text in total (`ERR_OUT_OF_RANGE` beyond that).
     */
    argv?: string[];
    /**
     * Extra `process.execArgv` entries inside the worker, after the parent
     * runtime's exec argv. Recorded for introspection only; the flags are
     * never applied to the worker runtime.
     */
    execArgv?: string[];
    /** Accepted for compatibility; worker stdio is not piped. */
    stdin?: boolean;
    /** Accepted for compatibility; worker stdio is not piped. */
    stdout?: boolean;
    /** Accepted for compatibility; worker stdio is not piped. */
    stderr?: boolean;
  }

  /**
   * One endpoint of a message channel.
   *
   * Direct construction via `new MessagePort()` throws `TypeError: Illegal constructor`;
   * obtain connected endpoints from `new MessageChannel()` or worker transport
   * (`parentPort`), and close both endpoints (`port1.close()` and `port2.close()`)
   * when done.
   *
   * `onmessage` and `addEventListener` receive a `MessageEvent`, while `on`,
   * `once`, `addListener`, and the other event-emitter methods receive the
   * decoded value directly (Node `EventEmitter` semantics). Ports obtained from
   * `MessageChannel` are in-isolate unless the runtime supplies a host-backed
   * port bridge; `parentPort` is host-backed inside a worker.
   *
   * @example
   * ```ts
   * import { MessageChannel } from "node:worker_threads";
   *
   * const { port1, port2 } = new MessageChannel();
   * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
   * port1.postMessage("hello");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export class MessagePort {
    /**
     * Non-constructible directly (`new MessagePort()` throws `TypeError: Illegal constructor`).
     * Obtain connected ports from `new MessageChannel()` or `parentPort` and close both endpoints.
     *
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
     * port1.postMessage("hello");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    private constructor();
    /** Handles an incoming `"message"` event when assigned. */
    onmessage: ((event: MessageEvent) => void) | null;
    /** Handles a `"messageerror"` event when assigned. */
    onmessageerror: ((event: unknown) => void) | null;
    /** Handles a `"close"` event when assigned. */
    onclose: ((event: unknown) => void) | null;
    /**
     * Post a structured-cloned value to the paired endpoint.
     *
     * Each outbound port queue holds at most 1,024 messages or 16 MiB. On the
     * Lite (QuickJS) host bridge, queued payloads across the worker tree also
     * share a 64 MiB tree-wide queued-byte pool. Capacity recovers as messages
     * are dequeued or received, when a port is closed, or when a worker isolate
     * tears down.
     *
     * @param value Value to clone and deliver.
     * @param transferList Buffers moved instead of copied. A value the runtime
     *   cannot transfer, including a port on the wrong bridge, is rejected.
     * @throws {DataCloneError} When the value or transfer list cannot be cloned
     *   or transferred, or when this endpoint is detached.
     * @throws {Error} `ERR_CLOSED_MESSAGE_PORT` when either endpoint is closed.
     * @throws {Error} `ERR_WORKER_MESSAGE_QUEUE_FULL` when the outbound queue
     *   exceeds its 1,024-message or 16 MiB per-port bound, or (on Lite) the
     *   64 MiB shared tree-wide queued-byte pool.
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * const received = new Promise<void>((resolve) => {
     *   port2.onmessage = (event) => { console.log(event.data); resolve(); };
     * });
     * port1.postMessage({ n: 1 });
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    postMessage(value: unknown, transferList?: unknown[]): void;
    /**
     * Begin dispatching queued messages asynchronously.
     *
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * const received = new Promise<void>((resolve) => {
     *   port2.addEventListener("message", (event) => { console.log(event.data); resolve(); });
     * });
     * port2.start();
     * port1.postMessage("ready");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    start(): void;
    /**
     * Close this endpoint. Closing an already closed port is a no-op.
     *
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
     * port1.postMessage("hello");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    close(): void;
    /**
     * Mark this endpoint as keeping the event loop alive.
     *
     * On V8, `parentPort.ref()` and `parentPort.unref()` are no-ops and
     * `parentPort.hasRef()` always returns `true`. On Lite, `parentPort` and
     * other host-backed ports update their ref flag, and host-port liveness
     * keeps the reactor alive only while both ref'd and holding at least one
     * `"message"` listener. In-isolate `MessageChannel` endpoints track the
     * flag without keeping the event loop alive independently.
     *
     * @returns This port.
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * port1.ref();
     * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
     * port1.postMessage("hello");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    ref(): this;
    /**
     * Mark this endpoint as not keeping the event loop alive.
     *
     * On V8, `parentPort.ref()` and `parentPort.unref()` are no-ops and
     * `parentPort.hasRef()` always returns `true`. On Lite, `parentPort` and
     * other host-backed ports update their ref flag, and host-port liveness
     * keeps the reactor alive only while both ref'd and holding at least one
     * `"message"` listener. In-isolate `MessageChannel` endpoints track the
     * flag without keeping the event loop alive independently.
     *
     * @returns This port.
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * port1.unref();
     * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
     * port1.postMessage("hello");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    unref(): this;
    /**
     * Report whether this endpoint currently keeps the event loop alive.
     *
     * On V8, `parentPort.ref()` and `parentPort.unref()` are no-ops and
     * `parentPort.hasRef()` always returns `true`. On Lite, `parentPort`
     * defaults to `true` and updates its ref flag via `ref()`/`unref()`, while
     * host-port liveness depends on keeping the ref flag set and holding at
     * least one `"message"` listener. In-isolate `MessageChannel` endpoints do
     * not keep the event loop alive independently.
     *
     * @returns Whether the endpoint is ref'd.
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * console.log(port1.hasRef());
     * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
     * port1.postMessage("hello");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    hasRef(): boolean;
    /**
     * Register a listener for `"message"`, `"messageerror"`, or `"close"`.
     *
     * @param type Event name.
     * @param listener Callback invoked with a `MessageEvent`.
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * const received = new Promise<void>((resolve) => {
     *   port2.addEventListener("message", (event) => { console.log(event.data); resolve(); });
     * });
     * port2.start();
     * port1.postMessage("hello");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    addEventListener(type: string, listener: (event: any) => void): void;
    /**
     * Remove a previously registered listener.
     *
     * @param type Event name.
     * @param listener Callback to remove.
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * const onMessage = (event: any) => console.log(event.data);
     * port2.addEventListener("message", onMessage);
     * port2.start();
     * port2.removeEventListener("message", onMessage);
     * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
     * port1.postMessage("hello");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    removeEventListener(type: string, listener: (event: any) => void): void;
    /**
     * Register an `EventEmitter` listener. `"message"` listeners receive the
     * decoded value, not a `MessageEvent`.
     *
     * @param type Event name: `"message"`, `"messageerror"`, or `"close"`.
     * @param listener Callback invoked for the event.
     * @returns This port.
     * @throws {TypeError} `ERR_INVALID_ARG_TYPE` when `listener` is not a function.
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * const received = new Promise<void>((resolve) => {
     *   port2.on("message", (value) => { console.log(value); resolve(); });
     * });
     * port1.postMessage("hello");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    on(type: string, listener: (...args: any[]) => void): this;
    /**
     * Alias for `on()`.
     *
     * @param type Event name.
     * @param listener Callback invoked for the event.
     * @returns This port.
     * @throws {TypeError} `ERR_INVALID_ARG_TYPE` when `listener` is not a function.
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * port2.addListener("close", () => console.log("closed"));
     * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
     * port1.postMessage("hello");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    addListener(type: string, listener: (...args: any[]) => void): this;
    /**
     * Register a listener removed after its first invocation.
     *
     * @param type Event name.
     * @param listener Callback invoked once.
     * @returns This port.
     * @throws {TypeError} `ERR_INVALID_ARG_TYPE` when `listener` is not a function.
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * const received = new Promise<void>((resolve) => {
     *   port2.once("message", (value) => { console.log(value); resolve(); });
     * });
     * port1.postMessage("first");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    once(type: string, listener: (...args: any[]) => void): this;
    /**
     * Remove one `EventEmitter` listener.
     *
     * @param type Event name.
     * @param listener Callback to remove.
     * @returns This port.
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * const onMessage = (value: unknown) => console.log(value);
     * port2.on("message", onMessage);
     * port2.removeListener("message", onMessage);
     * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
     * port1.postMessage("hello");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    removeListener(type: string, listener: (...args: any[]) => void): this;
    /**
     * Alias for `removeListener()`.
     *
     * @param type Event name.
     * @param listener Callback to remove.
     * @returns This port.
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * const onMessage = (value: unknown) => console.log(value);
     * port2.on("message", onMessage);
     * port2.off("message", onMessage);
     * const received = new Promise<void>((resolve) => { port2.onmessage = () => resolve(); });
     * port1.postMessage("hello");
     * await received;
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    off(type: string, listener: (...args: any[]) => void): this;
    /**
     * Synchronously invoke the registered `EventEmitter` listeners.
     *
     * @param type Event name.
     * @param args Arguments passed to each listener.
     * @returns `true` when at least one listener ran, otherwise `false`.
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const { port1, port2 } = new MessageChannel();
     * port2.on("message", (value) => console.log(value));
     * console.log(port2.emit("message", "local"));
     * port1.close();
     * port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    emit(type: string, ...args: any[]): boolean;
  }

  /**
   * A connected pair of message ports.
   *
   * Both endpoints live in the current isolate unless the runtime supplies a
   * host-backed port bridge.
   *
   * @example
   * ```ts
   * import { MessageChannel } from "node:worker_threads";
   *
   * const { port1, port2 } = new MessageChannel();
   * const received = new Promise<void>((resolve) => {
   *   port2.onmessage = (event) => { console.log(event.data); resolve(); };
   * });
   * port1.postMessage("hi");
   * await received;
   * port1.close();
   * port2.close();
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export class MessageChannel {
    /**
     * Create a connected port pair.
     *
     * @example
     * ```ts
     * import { MessageChannel } from "node:worker_threads";
     *
     * const channel = new MessageChannel();
     * console.log(channel.port1.hasRef());
     * const received = new Promise<void>((resolve) => { channel.port2.onmessage = () => resolve(); });
     * channel.port1.postMessage("hello");
     * await received;
     * channel.port1.close();
     * channel.port2.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    constructor();
    /** First endpoint. */
    readonly port1: MessagePort;
    /** Second endpoint. */
    readonly port2: MessagePort;
  }

  /**
   * Named broadcast channel scoped to one worker tree.
   *
   * Subscribers in the same isolate — and, when the worker host is enabled,
   * subscribers in other isolates of the same tree — receive each broadcast
   * value.
   *
   * @example
   * ```ts
   * import { BroadcastChannel } from "node:worker_threads";
   *
   * const channel = new BroadcastChannel("room");
   * const peer = new BroadcastChannel("room");
   * const received = new Promise<void>((resolve) => { channel.onmessage = () => resolve(); });
   * peer.postMessage("hello");
   * await received;
   * peer.close();
   * channel.close();
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export class BroadcastChannel {
    /**
     * Create or join the named channel in the current isolate.
     *
     * Enforces isolate-wide capacity bounds: at most 256 active subscribers per
     * channel `name`, 1,024 distinct active channel names, 4,096 total open
     * `BroadcastChannel` instances, and 16 MiB aggregate stored channel name
     * bytes across active names. Calling `close()` leaves the channel and frees
     * its registration and name capacity once the name has no remaining open
     * subscribers.
     *
     * @param name Channel name.
     * @throws {TypeError} When `name` is not a string.
     * @throws {Error} `ERR_WORKER_MESSAGE_QUEUE_FULL` when any subscriber,
     *   open-channel, distinct-name, or name-byte bound is exceeded.
     * @example
     * ```ts
     * import { BroadcastChannel } from "node:worker_threads";
     *
     * const channel = new BroadcastChannel("updates");
     * console.log(channel.name);
     * const peer = new BroadcastChannel("updates");
     * const received = new Promise<void>((resolve) => { channel.onmessage = () => resolve(); });
     * peer.postMessage("hello");
     * await received;
     * peer.close();
     * channel.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    constructor(name: string);
    /** Channel name. */
    readonly name: string;
    /** Handles `"message"` events when assigned. */
    onmessage: ((event: MessageEvent) => void) | null;
    /** Handles `"messageerror"` events when assigned. */
    onmessageerror: ((event: unknown) => void) | null;
    /**
     * Broadcast a structured-cloned value to every other subscriber.
     *
     * Queued deliveries across all `BroadcastChannel` instances in the current
     * isolate share a 16 MiB pending byte budget (charging at least 16 bytes
     * per queued delivery) and a 1,024 pending delivery task cap; `close()`
     * releases queued payload bytes immediately while pending delivery task
     * slots recover as scheduled callbacks retire.
     *
     * @param value Value to clone and deliver.
     * @throws {DataCloneError} When the value cannot be cloned.
     * @throws {Error} `ERR_CLOSED_MESSAGE_PORT` when the channel is closed.
     * @throws {Error} `ERR_WORKER_MESSAGE_QUEUE_FULL` when queuing the batch
     *   would exceed the 16 MiB isolate-wide pending byte budget or the 1,024
     *   pending delivery task cap.
     * @example
     * ```ts
     * import { BroadcastChannel } from "node:worker_threads";
     *
     * const a = new BroadcastChannel("room");
     * const b = new BroadcastChannel("room");
     * const received = new Promise<void>((resolve) => {
     *   b.onmessage = (event) => { console.log(event.data); resolve(); };
     * });
     * a.postMessage({ hello: "room" });
     * await received;
     * a.close();
     * b.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    postMessage(value: unknown): void;
    /**
     * Register a listener for `"message"` events.
     *
     * @param type Event name.
     * @param listener Callback invoked for each message.
     * @example
     * ```ts
     * import { BroadcastChannel } from "node:worker_threads";
     *
     * const channel = new BroadcastChannel("room");
     * const peer = new BroadcastChannel("room");
     * const received = new Promise<void>((resolve) => {
     *   channel.addEventListener("message", (event) => { console.log(event.data); resolve(); });
     * });
     * peer.postMessage("hello");
     * await received;
     * peer.close();
     * channel.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    addEventListener(type: string, listener: (event: MessageEvent) => void): void;
    /**
     * Remove a previously registered listener.
     *
     * @param type Event name.
     * @param listener Callback to remove.
     * @example
     * ```ts
     * import { BroadcastChannel } from "node:worker_threads";
     *
     * const channel = new BroadcastChannel("room");
     * const onMessage = (event: MessageEvent) => console.log(event.data);
     * channel.addEventListener("message", onMessage);
     * channel.removeEventListener("message", onMessage);
     * const peer = new BroadcastChannel("room");
     * const received = new Promise<void>((resolve) => { channel.onmessage = () => resolve(); });
     * peer.postMessage("hello");
     * await received;
     * peer.close();
     * channel.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    removeEventListener(type: string, listener: (event: MessageEvent) => void): void;
    /**
     * Leave the channel.
     *
     * @example
     * ```ts
     * import { BroadcastChannel } from "node:worker_threads";
     *
     * const channel = new BroadcastChannel("room");
     * const peer = new BroadcastChannel("room");
     * const received = new Promise<void>((resolve) => { channel.onmessage = () => resolve(); });
     * peer.postMessage("hello");
     * await received;
     * peer.close();
     * channel.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    close(): void;
    /**
     * No-op in Phase 1; does not change event-loop liveness. Always returns
     * `this`.
     *
     * @returns This channel.
     * @example
     * ```ts
     * import { BroadcastChannel } from "node:worker_threads";
     *
     * const channel = new BroadcastChannel("room");
     * channel.ref();
     * const peer = new BroadcastChannel("room");
     * const received = new Promise<void>((resolve) => { channel.onmessage = () => resolve(); });
     * peer.postMessage("hello");
     * await received;
     * peer.close();
     * channel.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    ref(): this;
    /**
     * No-op in Phase 1; does not change event-loop liveness. Always returns
     * `this`.
     *
     * @returns This channel.
     * @example
     * ```ts
     * import { BroadcastChannel } from "node:worker_threads";
     *
     * const channel = new BroadcastChannel("room");
     * channel.unref();
     * const peer = new BroadcastChannel("room");
     * const received = new Promise<void>((resolve) => { channel.onmessage = () => resolve(); });
     * peer.postMessage("hello");
     * await received;
     * peer.close();
     * channel.close();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    unref(): this;
  }

  /**
   * Live worker thread handle, backed by an OS thread when the runtime's worker
   * host is enabled.
   *
   * A `Worker` is an `EventEmitter` and emits:
   * - `"online"` once the worker runtime has started.
   * - `"message"` for each structured-cloned value posted by the worker.
   * - `"messageerror"` when a message cannot be deserialized.
   * - `"error"` for an uncaught exception in the worker.
   * - `"exit"` with the numeric exit code when the worker stops.
   *
   * The worker is ref'd by default and keeps the parent alive until it exits;
   * call `unref()` to let the parent finish first.
   *
   * ## Entry transports
   *
   * The same matrix applies to inline `eval: true`, a local file path, a
   * `file://` URL, and a bounded `data:` URL on both engines. A `data:` URL is
   * decoded as UTF-8 JavaScript and capped at 16 MiB.
   *
   * Remote `https:`/`http:` entries and `npm:` specifiers are denied
   * fail-closed (`ERR_ACCESS_DENIED`); enabling a parent entry policy does not
   * add their execution support inside a worker. A worker's own imports do not
   * inherit the parent's remote client, npm registry/cache policy, import map,
   * or CommonJS root: every child disables npm and starts without those
   * transports.
   *
   * `process.chdir()` throws `ERR_WORKER_UNSUPPORTED_OPERATION` inside a
   * worker, matching Node, because the working directory is process-wide.
   *
   * Cross-thread `MessagePort` transfer works on the Lite engine and is
   * rejected by the V8 worker transport.
   *
   * @example
   * ```ts
   * import { Worker } from "node:worker_threads";
   *
   * const worker = new Worker("void 0;", { eval: true });
   * worker.on("exit", (code) => console.log(code));
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export class Worker {
    /**
     * Create and start a worker.
     *
     * @param filename Entrypoint. With `options.eval` set, this is module
     *   source evaluated in the worker. Otherwise it must be a local path, a
     *   `file://` URL, or a bounded `data:` URL; remote and `npm:` entries are
     *   denied fail-closed.
     * @param options Worker options.
     * @throws {TypeError} `ERR_INVALID_ARG_TYPE` for a non-string/non-URL
     *   `filename`, a non-object `options`, or a non-object
     *   `options.resourceLimits`.
     * @throws {TypeError} When `transferList` is not an array; the `vjs` host
     *   reports `ERR_INVALID_ARG_TYPE`.
     * @throws {Error} `ERR_NOT_IMPLEMENTED` when `options.env` is `SHARE_ENV`,
     *   when a known unsupported `resourceLimits` field
     *   (`maxYoungGenerationSizeMb`, `codeRangeSizeMb`, `stackSizeMb`) is
     *   supplied, or when the runtime has no worker host.
     * @throws {Error} `ERR_INVALID_ARG_VALUE` when `options.resourceLimits`
     *   contains an unknown key or an invalid numeric value.
     * @throws {Error} `ERR_ACCESS_DENIED`, `ERR_INVALID_ARG_VALUE`,
     *   `ERR_INVALID_URL`, or `ERR_UNSUPPORTED_ESM_URL_SCHEME` when the
     *   entrypoint is rejected.
     * @throws {Error} `ERR_WORKER_INIT_FAILED` or `ERR_WORKER_SPAWN` when the
     *   worker tree budget or the OS thread cannot start the worker.
     * @throws {DataCloneError} When `workerData` or `transferList` cannot be
     *   cloned or transferred.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     *
     * const worker = new Worker("void 0;", { eval: true });
     * worker.on("online", () => console.log("online"));
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    constructor(filename: string | URL, options?: WorkerOptions);
    /** Worker thread identifier; non-zero for a spawned worker. */
    readonly threadId: number;
    /** Worker name from `options.name`, or an empty string. */
    readonly threadName: string;
    /**
     * Effective resource limits actually applied to the worker.
     *
     * Only limits the runtime enforced are reported; an inherited or clamped
     * parent memory cap appears as the resulting `maxOldGenerationSizeMb`
     * (enforcing a minimum heap floor of 8 MiB on `vjs` and 64 KiB on
     * `vjs-lite`). Unsupported fields are rejected at construction rather than
     * reported as applied.
     *
     * @since 0.0.0-alpha.14
     */
    readonly resourceLimits: Record<string, number>;
    /**
     * Heap snapshots are not implemented: always rejects with
     * `ERR_NOT_IMPLEMENTED`. The `worker.stdout` / `worker.stderr` /
     * `worker.stdin` stream properties are likewise absent (worker stdio
     * piping is not implemented; output follows the embedder's sinks).
     *
     * @rejects {Error} Always `ERR_NOT_IMPLEMENTED` in this runtime.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     * const worker = new Worker("void 0;", { eval: true });
     * try { await worker.getHeapSnapshot(); } catch (error) { console.log(String(error)); }
     * ```
     */
    getHeapSnapshot(): Promise<never>;
    /**
     * Post a structured-cloned value to the worker.
     *
     * Each outbound worker port queue holds at most 1,024 messages or 16 MiB.
     * On the Lite (QuickJS) engine, host-backed ports across the worker tree
     * also share a 64 MiB tree-wide queued-byte pool. Capacity recovers as
     * messages are dequeued, when the port closes, or when the worker exits
     * and tears down.
     *
     * @param value Message payload.
     * @param transferList Buffers moved instead of copied. Cross-thread
     *   `MessagePort` transfer is available on the Lite engine and rejected by
     *   the V8 worker transport.
     * @throws {Error} `ERR_WORKER_NOT_RUNNING` after the worker has exited.
     * @throws {Error} `ERR_CLOSED_MESSAGE_PORT` when the worker transport is
     *   already closed.
     * @throws {Error} `ERR_WORKER_MESSAGE_QUEUE_FULL` when the outbound queue
     *   exceeds its 1,024-message or 16 MiB per-port bound, or (on Lite) the
     *   64 MiB shared tree-wide queued-byte pool.
     * @throws {DataCloneError} When the value or transfer list cannot be cloned
     *   or transferred.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     *
     * const worker = new Worker(
     *   'import { parentPort } from "node:worker_threads"; parentPort.onmessage = (event) => { parentPort.postMessage(event.data); parentPort.close(); };',
     *   { eval: true },
     * );
     * worker.postMessage({ hello: "worker" });
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    postMessage(value: unknown, transferList?: unknown[]): void;
    /**
     * Stop the worker and resolve with its exit code.
     *
     * Calling `terminate()` after the worker exited resolves with the recorded
     * exit code and emits no second `"exit"` event.
     *
     * @returns The worker's exit code.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     *
     * const worker = new Worker("void 0;", { eval: true });
     * const code = await worker.terminate();
     * console.log(code);
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    terminate(): Promise<number>;
    /**
     * Mark the worker as keeping the parent event loop alive.
     *
     * @returns This worker.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     *
     * const worker = new Worker("void 0;", { eval: true });
     * worker.ref();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    ref(): this;
    /**
     * Mark the worker as not keeping the parent event loop alive.
     *
     * @returns This worker.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     *
     * const worker = new Worker("void 0;", { eval: true });
     * worker.unref();
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    unref(): this;
    /**
     * Report whether the worker keeps the parent event loop alive.
     *
     * @returns Whether the worker is ref'd.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     *
     * const worker = new Worker("void 0;", { eval: true });
     * worker.unref();
     * console.log(worker.hasRef());
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    hasRef(): boolean;
    /**
     * Register an event listener. See the class documentation for event names.
     *
     * @param type Event name.
     * @param listener Callback invoked for the event.
     * @returns This worker.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     *
     * const worker = new Worker("void 0;", { eval: true });
     * worker.on("message", (value) => console.log(value));
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    on(type: string, listener: (...args: any[]) => void): this;
    /**
     * Alias for `on()`.
     *
     * @param type Event name.
     * @param listener Callback invoked for the event.
     * @returns This worker.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     *
     * const worker = new Worker("void 0;", { eval: true });
     * worker.addListener("online", () => console.log("online"));
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    addListener(type: string, listener: (...args: any[]) => void): this;
    /**
     * Register a listener removed after its first invocation.
     *
     * @param type Event name.
     * @param listener Callback invoked once.
     * @returns This worker.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     *
     * const worker = new Worker("void 0;", { eval: true });
     * worker.once("exit", (code) => console.log(code));
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    once(type: string, listener: (...args: any[]) => void): this;
    /**
     * Remove one event listener.
     *
     * @param type Event name.
     * @param listener Callback to remove.
     * @returns This worker.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     *
     * const worker = new Worker("void 0;", { eval: true });
     * const onMessage = (value: unknown) => console.log(value);
     * worker.on("message", onMessage);
     * worker.removeListener("message", onMessage);
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    removeListener(type: string, listener: (...args: any[]) => void): this;
    /**
     * Alias for `removeListener()`.
     *
     * @param type Event name.
     * @param listener Callback to remove.
     * @returns This worker.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     *
     * const worker = new Worker("void 0;", { eval: true });
     * const onMessage = (value: unknown) => console.log(value);
     * worker.on("message", onMessage);
     * worker.off("message", onMessage);
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    off(type: string, listener: (...args: any[]) => void): this;
    /**
     * Synchronously invoke the registered event listeners.
     *
     * @param type Event name.
     * @param args Arguments passed to each listener.
     * @returns `true` when at least one listener ran, otherwise `false`.
     * @example
     * ```ts
     * import { Worker } from "node:worker_threads";
     *
     * const worker = new Worker("void 0;", { eval: true });
     * worker.on("online", () => console.log("online"));
     * worker.emit("online");
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    emit(type: string, ...args: any[]): boolean;
  }

  /**
   * Sentinel for `WorkerOptions.env` that requests a shared environment.
   *
   * This runtime rejects `SHARE_ENV` with `ERR_NOT_IMPLEMENTED`; a worker
   * always receives a cloned environment snapshot.
   *
   * @example
   * ```ts
   * import { SHARE_ENV } from "node:worker_threads";
   *
   * console.log(SHARE_ENV === Symbol.for("nodejs.worker_threads.SHARE_ENV"));
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export const SHARE_ENV: symbol;

  /**
   * Parent `MessagePort` for worker entrypoints. Always `null` on the main
   * thread.
   *
   * @example
   * ```ts
   * import { parentPort } from "node:worker_threads";
   *
   * console.log(parentPort);
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export const parentPort: MessagePort | null;

  /**
   * Whether the current execution context is the main thread.
   *
   * @example
   * ```ts
   * import { isMainThread } from "node:worker_threads";
   *
   * console.log(isMainThread);
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export const isMainThread: boolean;

  /**
   * Whether the current execution context is an internal thread. Always
   * `false`; this runtime does not create internal threads.
   *
   * @example
   * ```ts
   * import { isInternalThread } from "node:worker_threads";
   *
   * console.log(isInternalThread);
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export const isInternalThread: boolean;

  /**
   * Current thread identifier. `0` on the main thread; a spawned worker gets a
   * non-zero identifier.
   *
   * @example
   * ```ts
   * import { threadId } from "node:worker_threads";
   *
   * console.log(threadId);
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export const threadId: number;

  /**
   * Current thread name. Empty on the main thread unless a name was supplied
   * when the worker was created.
   *
   * @example
   * ```ts
   * import { threadName } from "node:worker_threads";
   *
   * console.log(threadName);
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export const threadName: string;

  /**
   * Data passed to a worker entrypoint. Always `null` on the main thread.
   *
   * @example
   * ```ts
   * import { workerData } from "node:worker_threads";
   *
   * console.log(workerData);
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export const workerData: unknown;

  /**
   * Resource limits surfaced to the current thread. Empty on the main thread;
   * a worker sees the limits supplied by the runtime's worker host.
   *
   * @example
   * ```ts
   * import { resourceLimits } from "node:worker_threads";
   *
   * console.log(resourceLimits);
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export const resourceLimits: Readonly<Record<string, number>>;

  /**
   * Process-wide lock registry. `request()` is not implemented.
   *
   * @example
   * ```ts
   * import { locks } from "node:worker_threads";
   *
   * try {
   *   await locks.request("resource");
   * } catch (error) {
   *   console.log((error as { code?: string }).code);
   * }
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export const locks: {
    /**
     * Acquire a named lock. Always throws.
     *
     * @param name Lock name.
     * @param options Lock options.
     * @param callback Optional callback form.
     * @throws {Error} Always `ERR_NOT_IMPLEMENTED` in this runtime.
     * @example
     * ```ts
     * import { locks } from "node:worker_threads";
     *
     * try {
     *   await locks.request("resource");
     * } catch (error) {
     *   console.log((error as { code?: string }).code);
     * }
     * ```
     *
     * @since 0.0.0-alpha.14
     */
    request(name: string, options?: unknown, callback?: (...args: any[]) => void): Promise<unknown>;
  };

  /**
   * Synchronously read one queued message from a port.
   *
   * @param port Port to drain.
   * @returns The queued message, or `undefined` when empty.
   * @throws {TypeError} When `port` is not a `MessagePort`.
   * @example
   * ```ts
   * import { MessageChannel, receiveMessageOnPort } from "node:worker_threads";
   *
   * const { port1, port2 } = new MessageChannel();
   * port1.postMessage({ n: 1 });
   * console.log(receiveMessageOnPort(port2));
   * port1.close();
   * port2.close();
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export function receiveMessageOnPort(port: MessagePort): ReceivedMessage | undefined;

  /**
   * Mark an object so structured clone rejects it with `DataCloneError`.
   *
   * @param value Object to mark.
   * @throws {TypeError} When `value` is not an object.
   * @example
   * ```ts
   * import { markAsUncloneable } from "node:worker_threads";
   *
   * markAsUncloneable({ secret: true });
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export function markAsUncloneable(value: object): void;

  /**
   * Mark an object so a transfer list rejects it with `DataCloneError`.
   *
   * @param value Object to mark.
   * @throws {TypeError} When `value` is not an object.
   * @example
   * ```ts
   * import { markAsUntransferable } from "node:worker_threads";
   *
   * markAsUntransferable(new ArrayBuffer(8));
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export function markAsUntransferable(value: object): void;

  /**
   * Report whether an object was marked with `markAsUntransferable()`.
   *
   * @param value Value to inspect.
   * @returns `true` when marked untransferable.
   * @example
   * ```ts
   * import { isMarkedAsUntransferable, markAsUntransferable } from "node:worker_threads";
   *
   * const buffer = new ArrayBuffer(8);
   * markAsUntransferable(buffer);
   * console.log(isMarkedAsUntransferable(buffer));
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export function isMarkedAsUntransferable(value: unknown): boolean;

  /**
   * Store a structured-cloned environment value shared with the worker tree.
   *
   * Environment data written before a worker is created is visible inside that
   * worker.
   *
   * @param key Environment key.
   * @param value Value to store, or `undefined` to delete the key.
   * @throws {DataCloneError} When the value cannot be cloned.
   * @throws {RangeError} `ERR_OUT_OF_RANGE` when the store would exceed
   *   1,024 entries or 1 MiB of accounted bytes for this isolate.
   * @example
   * ```ts
   * import { setEnvironmentData } from "node:worker_threads";
   *
   * setEnvironmentData("mode", "test");
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export function setEnvironmentData(key: string, value: unknown): void;

  /**
   * Read a structured clone of an environment value.
   *
   * @param key Environment key.
   * @returns The cloned value, or `undefined` when absent.
   * @example
   * ```ts
   * import { getEnvironmentData } from "node:worker_threads";
   *
   * console.log(getEnvironmentData("mode"));
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export function getEnvironmentData(key: string): unknown;

  /**
   * Move a port into a V8 context. Not implemented.
   *
   * @param port Port to move.
   * @param contextifiedSandbox Target context.
   * @throws {Error} Always `ERR_NOT_IMPLEMENTED` in this runtime.
   * @example
   * ```ts
   * import { MessageChannel, moveMessagePortToContext } from "node:worker_threads";
   *
   * const { port1 } = new MessageChannel();
   * try {
   *   moveMessagePortToContext(port1, {});
   * } catch (error) {
   *   console.log((error as { code?: string }).code);
   * }
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export function moveMessagePortToContext(
    port: MessagePort,
    contextifiedSandbox: object,
  ): MessagePort;

  /**
   * Post a message to another thread. Not implemented.
   *
   * @param threadId Target thread identifier.
   * @param value Message payload.
   * @param transferList Buffers or ports to transfer.
   * @param timeout Optional timeout in milliseconds.
   * @throws {Error} Always `ERR_NOT_IMPLEMENTED` in this runtime.
   * @example
   * ```ts
   * import { postMessageToThread } from "node:worker_threads";
   *
   * try {
   *   await postMessageToThread(1, { hello: "thread" });
   * } catch (error) {
   *   console.log((error as { code?: string }).code);
   * }
   * ```
   *
   * @since 0.0.0-alpha.14
   */
  export function postMessageToThread(
    threadId: number,
    value: unknown,
    transferList?: unknown[],
    timeout?: number,
  ): Promise<void>;

  /**
   * Default export of the `node:worker_threads` module.
   *
   * @since 0.0.0-alpha.14
   */
  const _default: {
    BroadcastChannel: typeof BroadcastChannel;
    MessageChannel: typeof MessageChannel;
    MessagePort: typeof MessagePort;
    SHARE_ENV: typeof SHARE_ENV;
    Worker: typeof Worker;
    getEnvironmentData: typeof getEnvironmentData;
    isInternalThread: typeof isInternalThread;
    isMainThread: typeof isMainThread;
    isMarkedAsUntransferable: typeof isMarkedAsUntransferable;
    locks: typeof locks;
    markAsUncloneable: typeof markAsUncloneable;
    markAsUntransferable: typeof markAsUntransferable;
    moveMessagePortToContext: typeof moveMessagePortToContext;
    parentPort: typeof parentPort;
    postMessageToThread: typeof postMessageToThread;
    receiveMessageOnPort: typeof receiveMessageOnPort;
    resourceLimits: typeof resourceLimits;
    setEnvironmentData: typeof setEnvironmentData;
    threadId: typeof threadId;
    threadName: typeof threadName;
    workerData: typeof workerData;
  };
  export default _default;
}
