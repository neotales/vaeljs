/**
 * Node-compatible streaming abstractions (`Stream`, `Readable`, `Writable`,
 * `Duplex`, `Transform`, `PassThrough`, `pipeline`, `finished`, `compose`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { PassThrough, pipeline } from "node:stream";
 *
 * const pass = new PassThrough();
 * pass.on("data", (chunk) => console.log(String(chunk)));
 * pass.end("hello stream");
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:stream" {
  /**
   * Minimal abort-signal contract accepted by stream options and `addAbortSignal`.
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
     * import type { AbortSignalLike } from "node:stream";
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
     * import type { AbortSignalLike } from "node:stream";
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
   * Common stream options shared by `Readable`, `Writable`, `Duplex`, and `Transform`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface StreamOptions<T = any> {
    /** Emit `close` automatically when destroyed (default `true`). @since 0.0.0-alpha.2 */
    emitClose?: boolean;
    /** Buffer threshold before backpressure is signaled. @since 0.0.0-alpha.2 */
    highWaterMark?: number;
    /** Enable object mode instead of byte/string mode. @since 0.0.0-alpha.2 */
    objectMode?: boolean;
    /** Automatically destroy the stream after ending/finishing. @since 0.0.0-alpha.2 */
    autoDestroy?: boolean;
    /** Optional abort signal destroying the stream on abort. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
    /** Custom `destroy()` implementation. @since 0.0.0-alpha.2 */
    destroy?: (
      this: T,
      error: Error | null,
      callback: (error?: Error | null) => void,
    ) => void;
    /** Custom `construct()` implementation. @since 0.0.0-alpha.2 */
    construct?: (this: T, callback: (error?: Error | null) => void) => void;
  }

  /**
   * Options accepted by `new Readable(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ReadableOptions extends StreamOptions<Readable> {
    /** Default string encoding for decoded chunks. @since 0.0.0-alpha.2 */
    encoding?: string;
    /** Custom `_read(size)` implementation. @since 0.0.0-alpha.2 */
    read?: (this: Readable, size: number) => void;
  }

  /**
   * Options accepted by `new Writable(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface WritableOptions extends StreamOptions<Writable> {
    /** Decode string arguments to `Buffer` before `_write` (default `true`). @since 0.0.0-alpha.2 */
    decodeStrings?: boolean;
    /** Default encoding for string chunks. @since 0.0.0-alpha.2 */
    defaultEncoding?: string;
    /** Custom `_write(chunk, encoding, callback)` implementation. @since 0.0.0-alpha.2 */
    write?: (
      this: Writable,
      chunk: any,
      encoding: string,
      callback: (error?: Error | null) => void,
    ) => void;
    /** Custom `_writev(chunks, callback)` batch write implementation. @since 0.0.0-alpha.2 */
    writev?: (
      this: Writable,
      chunks: Array<{ chunk: any; encoding: string }>,
      callback: (error?: Error | null) => void,
    ) => void;
    /** Custom `_final(callback)` implementation invoked before `finish`. @since 0.0.0-alpha.2 */
    final?: (this: Writable, callback: (error?: Error | null) => void) => void;
  }

  /**
   * Options accepted by `new Duplex(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface DuplexOptions
    extends Omit<ReadableOptions, "construct" | "destroy">,
      Omit<WritableOptions, "construct" | "destroy">
  {
    /**
     * Custom `_construct(callback)` hook invoked before I/O.
     *
     * @example
     * ```ts
     * import { Duplex, type DuplexOptions } from "node:stream";
     *
     * const opts: DuplexOptions = {
     *   construct(callback) {
     *     callback(null);
     *   },
     * };
     * const d = new Duplex(opts);
     * d.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    construct?(this: Duplex, callback: (error?: Error | null) => void): void;
    /**
     * Custom `_destroy(err, callback)` implementation.
     *
     * @example
     * ```ts
     * import { Duplex, type DuplexOptions } from "node:stream";
     *
     * const opts: DuplexOptions = {
     *   destroy(err, callback) {
     *     callback(err);
     *   },
     * };
     * const d = new Duplex(opts);
     * d.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy?(this: Duplex, error: Error | null, callback: (error?: Error | null) => void): void;
    /** Allow the readable side to stay open after the writable side ends (default `true`). @since 0.0.0-alpha.2 */
    allowHalfOpen?: boolean;
    /** High-water mark for the readable side. @since 0.0.0-alpha.2 */
    readableHighWaterMark?: number;
    /** High-water mark for the writable side. @since 0.0.0-alpha.2 */
    writableHighWaterMark?: number;
    /** Object mode for the readable side. @since 0.0.0-alpha.2 */
    readableObjectMode?: boolean;
    /** Object mode for the writable side. @since 0.0.0-alpha.2 */
    writableObjectMode?: boolean;
  }

  /**
   * Options accepted by `new Transform(options)` and `new PassThrough(options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface TransformOptions extends DuplexOptions {
    /** Custom `_transform(chunk, encoding, callback)` implementation. @since 0.0.0-alpha.2 */
    transform?: (
      this: Transform,
      chunk: any,
      encoding: string,
      callback: (error?: Error | null, data?: any) => void,
    ) => void;
    /** Custom `_flush(callback)` implementation. @since 0.0.0-alpha.2 */
    flush?: (
      this: Transform,
      callback: (error?: Error | null, data?: any) => void,
    ) => void;
  }

  /**
   * Options accepted by `finished()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface FinishedOptions {
    /** Report stream errors (default `true`). @since 0.0.0-alpha.2 */
    error?: boolean;
    /** Observe readable completion on duplex streams. @since 0.0.0-alpha.2 */
    readable?: boolean;
    /** Observe writable completion on duplex streams. @since 0.0.0-alpha.2 */
    writable?: boolean;
    /** Optional abort signal cancelling the listener. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
    /** Remove registered listeners on completion. @since 0.0.0-alpha.2 */
    cleanup?: boolean;
  }

  /**
   * Options accepted by `promises.pipeline()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface PipelineOptions {
    /** Optional abort signal cancelling the pipeline. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
    /** End the destination stream when the source finishes (default `true`). @since 0.0.0-alpha.2 */
    end?: boolean;
  }

  /**
   * Minimal `Blob` structural interface returned by `stream.consumers.blob()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface BlobLike {
    /** Total size in bytes. @since 0.0.0-alpha.2 */
    readonly size: number;
    /** MIME media type string. @since 0.0.0-alpha.2 */
    readonly type: string;
    /**
     * Read contents into an `ArrayBuffer`.
     *
     * @example
     * ```ts
     * import { Readable, consumers } from "node:stream";
     *
     * const b = await consumers.blob(Readable.from(["abc"]));
     * console.log((await b.arrayBuffer()).byteLength);
     * ```
     * @since 0.0.0-alpha.2
     */
    arrayBuffer(): Promise<ArrayBuffer>;
    /**
     * Read contents into a `Uint8Array`.
     *
     * @example
     * ```ts
     * import { Readable, consumers } from "node:stream";
     *
     * const b = await consumers.blob(Readable.from(["abc"]));
     * console.log(await b.bytes());
     * ```
     * @since 0.0.0-alpha.2
     */
    bytes(): Promise<Uint8Array>;
    /**
     * Decode contents as UTF-8 text.
     *
     * @example
     * ```ts
     * import { Readable, consumers } from "node:stream";
     *
     * const b = await consumers.blob(Readable.from(["hello"]));
     * console.log(await b.text());
     * ```
     * @since 0.0.0-alpha.2
     */
    text(): Promise<string>;
    /**
     * Return a sliced `BlobLike`.
     *
     * @example
     * ```ts
     * import { Readable, consumers } from "node:stream";
     *
     * const b = await consumers.blob(Readable.from(["abcdef"]));
     * console.log(await b.slice(0, 3).text());
     * ```
     * @since 0.0.0-alpha.2
     */
    slice(start?: number, end?: number, contentType?: string): BlobLike;
    /**
     * Stream blob contents as byte chunks.
     *
     * @example
     * ```ts
     * import { Readable, consumers } from "node:stream";
     *
     * const b = await consumers.blob(Readable.from(["hello"]));
     * const body = await consumers.text(Readable.fromWeb(b.stream()));
     * console.log(body);
     * ```
     * @since 0.0.0-alpha.23
     */
    stream(): unknown;
    /** Brand string for `Object.prototype.toString.call(blob)`. @since 0.0.0-alpha.23 */
    readonly [Symbol.toStringTag]: string;
  }

  /**
   * Promise-based stream helpers exposed as `stream.promises` (`node:stream/promises`).
   *
   * @since 0.0.0-alpha.2
   */
  export interface StreamPromises {
    /**
     * Pipe an array of streams and await completion.
     *
     * @example
     * ```ts
     * import { PassThrough, Readable, promises } from "node:stream";
     *
     * const src = Readable.from(["hello"]);
     * const dst = new PassThrough();
     * await promises.pipeline([src, dst]);
     * ```
     * @example
     * ```ts
     * import { PassThrough, Readable, promises } from "node:stream";
     *
     * const ac = new AbortController();
     * await promises.pipeline(Readable.from(["hi"]), new PassThrough(), { signal: ac.signal });
     * ```
     * @since 0.0.0-alpha.2
     */
    pipeline(streams: readonly unknown[], options?: PipelineOptions): Promise<unknown>;
    /** Pipe variadic stream stages and await completion. @since 0.0.0-alpha.2 */
    pipeline(...streams: unknown[]): Promise<unknown>;
    /**
     * Wait for a stream to finish, close, or error.
     *
     * @example
     * ```ts
     * import { PassThrough, promises } from "node:stream";
     *
     * const pass = new PassThrough();
     * pass.end("done");
     * await promises.finished(pass);
     * ```
     * @since 0.0.0-alpha.2
     */
    finished(stream: unknown, options?: FinishedOptions): Promise<void>;
  }

  /**
   * Stream consumption helpers exposed as `stream.consumers` (`node:stream/consumers`).
   *
   * @since 0.0.0-alpha.2
   */
  export interface StreamConsumers {
    /**
     * Consume stream into an `ArrayBuffer`.
     *
     * @example
     * ```ts
     * import { Readable, consumers } from "node:stream";
     *
     * const ab = await consumers.arrayBuffer(Readable.from(["abc"]));
     * console.log(ab.byteLength);
     * ```
     * @since 0.0.0-alpha.2
     */
    arrayBuffer(stream: AsyncIterable<unknown> | { getReader(): unknown }): Promise<ArrayBuffer>;
    /**
     * Consume stream into a `Blob`.
     *
     * @example
     * ```ts
     * import { Readable, consumers } from "node:stream";
     *
     * const b = await consumers.blob(Readable.from(["abc"]));
     * console.log(b.size);
     * ```
     * @since 0.0.0-alpha.2
     */
    blob(stream: AsyncIterable<unknown> | { getReader(): unknown }): Promise<BlobLike>;
    /**
     * Consume stream into a `Buffer` (`Uint8Array`).
     *
     * @example
     * ```ts
     * import { Readable, consumers } from "node:stream";
     *
     * const buf = await consumers.buffer(Readable.from(["abc"]));
     * console.log(buf.byteLength);
     * ```
     * @since 0.0.0-alpha.2
     */
    buffer(stream: AsyncIterable<unknown> | { getReader(): unknown }): Promise<Uint8Array>;
    /**
     * Consume stream into a `Uint8Array`.
     *
     * @example
     * ```ts
     * import { Readable, consumers } from "node:stream";
     *
     * const raw = await consumers.bytes(Readable.from(["abc"]));
     * console.log(raw.byteLength);
     * ```
     * @since 0.0.0-alpha.2
     */
    bytes(stream: AsyncIterable<unknown> | { getReader(): unknown }): Promise<Uint8Array>;
    /**
     * Consume stream and parse JSON.
     *
     * @example
     * ```ts
     * import { Readable, consumers } from "node:stream";
     *
     * const obj = await consumers.json(Readable.from(['{"ok":true}']));
     * console.log(obj);
     * ```
     * @since 0.0.0-alpha.2
     */
    json(stream: AsyncIterable<unknown> | { getReader(): unknown }): Promise<unknown>;
    /**
     * Consume stream and decode UTF-8 text.
     *
     * @example
     * ```ts
     * import { Readable, consumers } from "node:stream";
     *
     * const s = await consumers.text(Readable.from(["hello"]));
     * console.log(s);
     * ```
     * @since 0.0.0-alpha.2
     */
    text(stream: AsyncIterable<unknown> | { getReader(): unknown }): Promise<string>;
  }

  /**
   * Base class for Node-compatible streams with event-emitter capabilities.
   *
   * @since 0.0.0-alpha.2
   */
  export class Stream {
    /** Self-reference to `Stream`. @since 0.0.0-alpha.2 */
    static readonly Stream: typeof Stream;
    /** `Readable` stream class. @since 0.0.0-alpha.2 */
    static readonly Readable: typeof Readable;
    /** `Writable` stream class. @since 0.0.0-alpha.2 */
    static readonly Writable: typeof Writable;
    /** `Duplex` stream class. @since 0.0.0-alpha.2 */
    static readonly Duplex: typeof Duplex;
    /** `Transform` stream class. @since 0.0.0-alpha.2 */
    static readonly Transform: typeof Transform;
    /** `PassThrough` stream class. @since 0.0.0-alpha.2 */
    static readonly PassThrough: typeof PassThrough;
    /** Callback-based `pipeline` helper. @since 0.0.0-alpha.2 */
    static readonly pipeline: typeof pipeline;
    /** Callback-based `finished` helper. @since 0.0.0-alpha.2 */
    static readonly finished: typeof finished;
    /** Stream composition helper. @since 0.0.0-alpha.2 */
    static readonly compose: typeof compose;
    /** AbortSignal attachment helper. @since 0.0.0-alpha.2 */
    static readonly addAbortSignal: typeof addAbortSignal;
    /** Check whether a stream has errored. @since 0.0.0-alpha.2 */
    static readonly isErrored: typeof isErrored;
    /** Check whether a stream is readable. @since 0.0.0-alpha.2 */
    static readonly isReadable: typeof isReadable;
    /** Check whether a stream is writable. @since 0.0.0-alpha.2 */
    static readonly isWritable: typeof isWritable;
    /** Get the default high-water mark for byte or object mode. @since 0.0.0-alpha.14 */
    static readonly getDefaultHighWaterMark: typeof getDefaultHighWaterMark;
    /** Set the default high-water mark for byte or object mode. @since 0.0.0-alpha.14 */
    static readonly setDefaultHighWaterMark: typeof setDefaultHighWaterMark;
    /** Promise-based stream helpers. @since 0.0.0-alpha.2 */
    static readonly promises: StreamPromises;
    /** Stream consumer helpers. @since 0.0.0-alpha.2 */
    static readonly consumers: StreamConsumers;

    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * s.addListener("close", () => console.log("closed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    addListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * s.on("data", (chunk) => console.log(chunk));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * s.once("end", () => console.log("ended"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * const fn = () => {};
     * s.on("data", fn);
     * s.removeListener("data", fn);
     * ```
     * @since 0.0.0-alpha.2
     */
    removeListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Alias for `removeListener`.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * const fn = () => {};
     * s.on("data", fn);
     * s.off("data", fn);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove all listeners or listeners for `eventName`.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * s.on("data", () => {});
     * s.removeAllListeners("data");
     * ```
     * @since 0.0.0-alpha.2
     */
    removeAllListeners(eventName?: string | symbol): this;
    /**
     * Set maximum listener count.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * s.setMaxListeners(20);
     * ```
     * @since 0.0.0-alpha.2
     */
    setMaxListeners(n: number): this;
    /**
     * Get maximum listener count.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * console.log(s.getMaxListeners());
     * ```
     * @since 0.0.0-alpha.2
     */
    getMaxListeners(): number;
    /**
     * Return registered listeners for `eventName`.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * s.on("data", () => {});
     * console.log(s.listeners("data").length);
     * ```
     * @since 0.0.0-alpha.2
     */
    listeners(eventName: string | symbol): Array<(...args: any[]) => void>;
    /**
     * Return raw listener wrappers for `eventName`.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * s.once("end", () => {});
     * console.log(s.rawListeners("end").length);
     * ```
     * @since 0.0.0-alpha.2
     */
    rawListeners(eventName: string | symbol): Array<(...args: any[]) => void>;
    /**
     * Emit an event synchronously.
     *
     * @example
     * ```ts
     * import { Stream } from "node:stream";
     *
     * const s = new Stream();
     * s.on("ping", (v) => console.log(v));
     * s.emit("ping", "ok");
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
    /**
     * Return listener count for `eventName`.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * s.on("data", () => {});
     * console.log(s.listenerCount("data")); // 1
     * ```
     * @since 0.0.0-alpha.2
     */
    listenerCount(eventName: string | symbol, listener?: (...args: any[]) => void): number;
    /**
     * Prepend an event listener.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * s.prependListener("data", (chunk) => console.log("first", chunk));
     * ```
     * @since 0.0.0-alpha.2
     */
    prependListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Prepend a one-time event listener.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * s.prependOnceListener("end", () => console.log("first end"));
     * ```
     * @since 0.0.0-alpha.2
     */
    prependOnceListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Return all registered event names.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const s = new PassThrough();
     * s.on("data", () => {});
     * console.log(s.eventNames());
     * ```
     * @since 0.0.0-alpha.2
     */
    eventNames(): Array<string | symbol>;
    /**
     * Pipe output from this stream into `destination`.
     *
     * @param destination Target writable stream.
     * @param options Optional `{ end }` piping flag.
     * @returns `destination` for chaining.
     * @example
     * ```ts
     * import { PassThrough, Readable } from "node:stream";
     *
     * const src = Readable.from(["hello"]);
     * const dst = new PassThrough();
     * src.pipe(dst);
     * ```
     * @since 0.0.0-alpha.2
     */
    pipe<T extends { write(chunk: any, ...args: any[]): any; end(...args: any[]): any }>(
      destination: T,
      options?: { end?: boolean },
    ): T;
  }

  /**
   * Node-compatible readable stream.
   *
   * @since 0.0.0-alpha.2
   */
  export class Readable extends Stream {
    /** Whether the stream is currently readable. @since 0.0.0-alpha.2 */
    readonly readable: boolean;
    /** Whether `"end"` has been emitted. @since 0.0.0-alpha.2 */
    readonly readableEnded: boolean;
    /** Current flowing mode state (`null`, `true`, or `false`). @since 0.0.0-alpha.2 */
    readonly readableFlowing: boolean | null;
    /** Configured buffer high-water mark. @since 0.0.0-alpha.2 */
    readonly readableHighWaterMark: number;
    /** Number of bytes or objects currently buffered. @since 0.0.0-alpha.2 */
    readonly readableLength: number;
    /** Whether the stream operates in object mode. @since 0.0.0-alpha.2 */
    readonly readableObjectMode: boolean;
    /** Whether the stream was destroyed with an error (including abort). @since 0.0.0-alpha.23 */
    readonly readableAborted: boolean;
    /** Whether any chunk has been read or delivered by this stream. @since 0.0.0-alpha.23 */
    readonly readableDidRead: boolean;
    /** Encoding set through `setEncoding()`, or `null`. @since 0.0.0-alpha.23 */
    readonly readableEncoding: string | null;
    /** Whether `destroy()` has been called. @since 0.0.0-alpha.2 */
    readonly destroyed: boolean;
    /** Error passed to `destroy(err)`, or `null`. @since 0.0.0-alpha.2 */
    readonly errored: Error | null;
    /** Whether `"close"` has been emitted. @since 0.0.0-alpha.2 */
    readonly closed: boolean;
    /**
     * Construct a `Readable` stream.
     *
     * @param options Optional stream configuration.
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const r = new Readable({
     *   read() {
     *     this.push("chunk");
     *     this.push(null);
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: ReadableOptions);
    /**
     * Internal read hook overridden by subclasses.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * class MyReadable extends Readable {
     *   override _read(_size: number): void {
     *     this.push("data");
     *     this.push(null);
     *   }
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    _read(size: number): void;
    /**
     * Pull up to `size` bytes/objects from the internal buffer.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const r = Readable.from(["abcdef"]);
     * console.log(r.read());
     * ```
     * @since 0.0.0-alpha.2
     */
    read(size?: number): any;
    /**
     * Set character encoding used to decode emitted chunks.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const r = Readable.from([new Uint8Array([104, 105])]);
     * r.setEncoding("utf8");
     * ```
     * @since 0.0.0-alpha.2
     */
    setEncoding(encoding: string): this;
    /**
     * Switch out of flowing mode and pause `"data"` events.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const r = Readable.from(["a", "b"]);
     * r.pause();
     * console.log(r.isPaused()); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    pause(): this;
    /**
     * Switch into flowing mode and resume `"data"` events.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const r = Readable.from(["a", "b"]);
     * r.pause();
     * r.resume();
     * ```
     * @since 0.0.0-alpha.2
     */
    resume(): this;
    /**
     * Return `true` if the stream is currently paused.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const r = Readable.from(["a"]);
     * console.log(r.isPaused());
     * ```
     * @since 0.0.0-alpha.2
     */
    isPaused(): boolean;
    /**
     * Detach one or all piped destinations.
     *
     * @example
     * ```ts
     * import { PassThrough, Readable } from "node:stream";
     *
     * const src = Readable.from(["hello"]);
     * const dst = new PassThrough();
     * src.pipe(dst);
     * src.unpipe(dst);
     * ```
     * @since 0.0.0-alpha.2
     */
    unpipe(destination?: Writable): this;
    /**
     * Push `chunk` back to the front of the read queue.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const r = new Readable({ read() {} });
     * r.push("world");
     * r.unshift("hello ");
     * ```
     * @since 0.0.0-alpha.2
     */
    unshift(chunk: any, encoding?: string): void;
    /**
     * Push `chunk` into the read queue (`null` signals EOF).
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const r = new Readable({ read() {} });
     * r.push("hello");
     * r.push(null);
     * ```
     * @since 0.0.0-alpha.2
     */
    push(chunk: any, encoding?: string): boolean;
    /**
     * Destroy the stream and optionally emit `"error"`.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const r = Readable.from(["data"]);
     * r.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(error?: Error): this;
    /**
     * Iterate asynchronously over emitted chunks.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * for await (const chunk of Readable.from(["a", "b"])) {
     *   console.log(chunk);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncIterator](): AsyncIterableIterator<any>;
    /**
     * Destroy this stream when the surrounding `using` block exits.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const r = Readable.from(["x"]);
     * await r[Symbol.asyncDispose]();
     * console.log(r.destroyed);
     * ```
     * @since 0.0.0-alpha.23
     */
    [Symbol.asyncDispose](): Promise<void>;
    /**
     * Map each chunk through `mapper` into a new `Readable`.
     *
     * @param mapper Chunk mapper (may be async).
     * @returns New readable stream of mapped chunks.
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const doubled = Readable.from([1, 2]).map((n) => n * 2);
     * console.log(await doubled.toArray());
     * ```
     * @since 0.0.0-alpha.23
     */
    map<R>(mapper: (chunk: any) => R | Promise<R>): Readable;
    /**
     * Keep only chunks accepted by `predicate`.
     *
     * @param predicate Chunk predicate (may be async).
     * @returns New readable stream of kept chunks.
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const evens = Readable.from([1, 2, 3]).filter((n) => n % 2 === 0);
     * console.log(await evens.toArray());
     * ```
     * @since 0.0.0-alpha.23
     */
    filter(predicate: (chunk: any) => boolean | Promise<boolean>): Readable;
    /**
     * Map each chunk to zero or more chunks flattened into a new `Readable`.
     *
     * @param mapper Chunk mapper returning values or iterables.
     * @returns New readable stream of flattened chunks.
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const flat = Readable.from([[1, 2], [3]]).flatMap((xs) => xs);
     * console.log(await flat.toArray());
     * ```
     * @since 0.0.0-alpha.23
     */
    flatMap<R>(mapper: (chunk: any) => R | Promise<R>): Readable;
    /**
     * Emit at most `limit` chunks, then finish.
     *
     * @param limit Maximum number of chunks.
     * @returns New readable stream limited to `limit` chunks.
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const first = Readable.from([1, 2, 3]).take(2);
     * console.log(await first.toArray());
     * ```
     * @since 0.0.0-alpha.23
     */
    take(limit: number): Readable;
    /**
     * Skip the first `n` chunks.
     *
     * @param n Number of chunks to skip.
     * @returns New readable stream without the first `n` chunks.
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const rest = Readable.from([1, 2, 3]).drop(1);
     * console.log(await rest.toArray());
     * ```
     * @since 0.0.0-alpha.23
     */
    drop(n: number): Readable;
    /**
     * Invoke `fn` for every chunk.
     *
     * @param fn Chunk consumer (may be async).
     * @returns Promise resolving when the stream ends.
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * await Readable.from(["a", "b"]).forEach((c) => console.log(c));
     * ```
     * @since 0.0.0-alpha.23
     */
    forEach(fn: (chunk: any) => void | Promise<void>): Promise<void>;
    /**
     * Collect every chunk into an array.
     *
     * @returns Promise resolving with all chunks.
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * console.log(await Readable.from([1, 2]).toArray());
     * ```
     * @since 0.0.0-alpha.23
     */
    toArray(): Promise<any[]>;
    /**
     * Resolve `true` when any chunk satisfies `predicate`.
     *
     * @param predicate Chunk predicate (may be async).
     * @returns Promise resolving with the match result.
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * console.log(await Readable.from([1, 2]).some((n) => n === 2));
     * ```
     * @since 0.0.0-alpha.23
     */
    some(predicate: (chunk: any) => boolean | Promise<boolean>): Promise<boolean>;
    /**
     * Resolve with the first chunk satisfying `predicate`.
     *
     * @param predicate Chunk predicate (may be async).
     * @returns Promise resolving with the chunk or `undefined`.
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * console.log(await Readable.from([1, 2]).find((n) => n === 2));
     * ```
     * @since 0.0.0-alpha.23
     */
    find(predicate: (chunk: any) => boolean | Promise<boolean>): Promise<any>;
    /**
     * Resolve `true` when every chunk satisfies `predicate`.
     *
     * @param predicate Chunk predicate (may be async).
     * @returns Promise resolving with the match result.
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * console.log(await Readable.from([2, 4]).every((n) => n % 2 === 0));
     * ```
     * @since 0.0.0-alpha.23
     */
    every(predicate: (chunk: any) => boolean | Promise<boolean>): Promise<boolean>;
    /**
     * Reduce chunks with `reducer`.
     *
     * @param reducer Accumulator callback (may be async).
     * @param initialValue Initial accumulator value.
     * @returns Promise resolving with the final accumulator.
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const total = await Readable.from([1, 2, 3]).reduce((a, n) => a + n, 0);
     * console.log(total); // 6
     * ```
     * @since 0.0.0-alpha.23
     */
    reduce<R>(reducer: (acc: R, chunk: any) => R | Promise<R>, initialValue?: R): Promise<R>;
    /**
     * Create a `Readable` stream from an iterable or async iterable.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const r = Readable.from(["one", "two"]);
     * for await (const item of r) {
     *   console.log(item);
     * }
     * ```
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * async function* gen() {
     *   yield "async-chunk";
     * }
     * const r = Readable.from(gen(), { objectMode: true });
     * ```
     * @since 0.0.0-alpha.2
     */
    static from(
      iterable: Iterable<any> | AsyncIterable<any>,
      options?: ReadableOptions,
    ): Readable;
    /**
     * Convert a `Readable` into a WHATWG `ReadableStream`.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     *
     * const webStream = Readable.toWeb(Readable.from(["hello"]));
     * console.log(webStream);
     * ```
     * @since 0.0.0-alpha.2
     */
    static toWeb(streamReadable: Readable): unknown;
    /**
     * Convert a WHATWG `ReadableStream` into a Node `Readable`.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     * import { ReadableStream } from "node:stream/web";
     *
     * const webStream = ReadableStream.from(["hello"]);
     * const nodeReadable = Readable.fromWeb(webStream);
     * ```
     * @since 0.0.0-alpha.2
     */
    static fromWeb(readableStream: unknown, options?: ReadableOptions): Readable;
  }

  /**
   * Node-compatible writable stream.
   *
   * @since 0.0.0-alpha.2
   */
  export class Writable extends Stream {
    /** Whether the stream is currently writable. @since 0.0.0-alpha.2 */
    readonly writable: boolean;
    /** Whether `end()` has been called. @since 0.0.0-alpha.2 */
    readonly writableEnded: boolean;
    /** Whether `"finish"` has been emitted. @since 0.0.0-alpha.2 */
    readonly writableFinished: boolean;
    /** Configured buffer high-water mark. @since 0.0.0-alpha.2 */
    readonly writableHighWaterMark: number;
    /** Number of bytes or objects currently queued for writing. @since 0.0.0-alpha.2 */
    readonly writableLength: number;
    /** Whether the stream operates in object mode. @since 0.0.0-alpha.2 */
    readonly writableObjectMode: boolean;
    /** Nesting depth of `cork()` calls. @since 0.0.0-alpha.2 */
    readonly writableCorked: number;
    /** Whether the writable side was destroyed with an error. @since 0.0.0-alpha.23 */
    readonly writableAborted: boolean;
    /** Whether `write()` last returned `false` and `"drain"` has not yet fired. @since 0.0.0-alpha.23 */
    readonly writableNeedDrain: boolean;
    /** Whether `destroy()` has been called. @since 0.0.0-alpha.2 */
    readonly destroyed: boolean;
    /** Error passed to `destroy(err)`, or `null`. @since 0.0.0-alpha.2 */
    readonly errored: Error | null;
    /** Whether `"close"` has been emitted. @since 0.0.0-alpha.2 */
    readonly closed: boolean;
    /**
     * Construct a `Writable` stream.
     *
     * @param options Optional stream configuration.
     * @example
     * ```ts
     * import { Writable } from "node:stream";
     *
     * const chunks: unknown[] = [];
     * const w = new Writable({
     *   write(chunk, _enc, cb) {
     *     chunks.push(chunk);
     *     cb();
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: WritableOptions);
    /**
     * Internal write hook overridden by subclasses.
     *
     * @example
     * ```ts
     * import { Writable } from "node:stream";
     *
     * class LogWritable extends Writable {
     *   override _write(chunk: unknown, _enc: string, cb: (err?: Error | null) => void): void {
     *     console.log(String(chunk));
     *     cb();
     *   }
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    _write(
      chunk: any,
      encoding: string,
      callback: (error?: Error | null) => void,
    ): void;
    /**
     * Write `chunk` to the stream.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const w = new PassThrough();
     * w.write("hello");
     * w.end();
     * ```
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const w = new PassThrough();
     * w.write("hello", "utf8", () => console.log("written"));
     * w.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    write(chunk: any, callback?: (error?: Error | null) => void): boolean;
    /** Write `chunk` with explicit string `encoding` to the stream. @since 0.0.0-alpha.2 */
    write(
      chunk: any,
      encoding: string,
      callback?: (error?: Error | null) => void,
    ): boolean;
    /**
     * Signal that no more data will be written.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const w = new PassThrough();
     * w.end(() => console.log("finished"));
     * ```
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const w = new PassThrough();
     * w.end("final chunk", "utf8", () => console.log("done"));
     * ```
     * @since 0.0.0-alpha.2
     */
    end(callback?: () => void): this;
    /** Write a final `chunk` and close the writable stream. @since 0.0.0-alpha.2 */
    end(chunk: any, callback?: () => void): this;
    /** Write a final `chunk` with `encoding` and close the writable stream. @since 0.0.0-alpha.2 */
    end(chunk: any, encoding: string, callback?: () => void): this;
    /**
     * Buffer subsequent writes in memory until `uncork()` is called.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const w = new PassThrough();
     * w.cork();
     * w.write("a");
     * w.write("b");
     * w.uncork();
     * ```
     * @since 0.0.0-alpha.2
     */
    cork(): void;
    /**
     * Flush all writes buffered since `cork()`.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const w = new PassThrough();
     * w.cork();
     * w.write("buffered");
     * w.uncork();
     * ```
     * @since 0.0.0-alpha.2
     */
    uncork(): void;
    /**
     * Set the default string encoding for `write()`.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const w = new PassThrough();
     * w.setDefaultEncoding("utf8");
     * ```
     * @since 0.0.0-alpha.2
     */
    setDefaultEncoding(encoding: string): this;
    /**
     * Destroy the stream and optionally emit `"error"`.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const w = new PassThrough();
     * w.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(error?: Error): this;
    /**
     * Convert a `Writable` into a WHATWG `WritableStream`.
     *
     * @example
     * ```ts
     * import { PassThrough, Writable } from "node:stream";
     *
     * const webWritable = Writable.toWeb(new PassThrough());
     * console.log(webWritable);
     * ```
     * @since 0.0.0-alpha.2
     */
    static toWeb(streamWritable: Writable): unknown;
    /**
     * Convert a WHATWG `WritableStream` into a Node `Writable`.
     *
     * @example
     * ```ts
     * import { Writable } from "node:stream";
     * import { WritableStream } from "node:stream/web";
     *
     * const webWritable = new WritableStream();
     * const nodeWritable = Writable.fromWeb(webWritable);
     * ```
     * @since 0.0.0-alpha.2
     */
    static fromWeb(writableStream: unknown, options?: WritableOptions): Writable;
  }

  /**
   * Node-compatible bidirectional `Duplex` stream implementing both `Readable` and `Writable`.
   *
   * @since 0.0.0-alpha.2
   */
  export class Duplex extends Readable {
    /** Whether the writable side is currently writable. @since 0.0.0-alpha.2 */
    readonly writable: boolean;
    /** Whether `end()` has been called. @since 0.0.0-alpha.2 */
    readonly writableEnded: boolean;
    /** Whether `"finish"` has been emitted. @since 0.0.0-alpha.2 */
    readonly writableFinished: boolean;
    /** Writable high-water mark. @since 0.0.0-alpha.2 */
    readonly writableHighWaterMark: number;
    /** Queued bytes or objects on the writable side. @since 0.0.0-alpha.2 */
    readonly writableLength: number;
    /** Whether the writable side operates in object mode. @since 0.0.0-alpha.2 */
    readonly writableObjectMode: boolean;
    /** Nesting depth of `cork()` calls. @since 0.0.0-alpha.2 */
    readonly writableCorked: number;
    /** Whether the writable side was destroyed with an error. @since 0.0.0-alpha.23 */
    readonly writableAborted: boolean;
    /** Whether `write()` last returned `false` and `"drain"` has not yet fired. @since 0.0.0-alpha.23 */
    readonly writableNeedDrain: boolean;
    /** Whether half-open mode is enabled. @since 0.0.0-alpha.2 */
    allowHalfOpen: boolean;
    /**
     * Construct a `Duplex` stream.
     *
     * @param options Optional duplex stream configuration.
     * @example
     * ```ts
     * import { Duplex } from "node:stream";
     *
     * const d = new Duplex({
     *   read() {
     *     this.push(null);
     *   },
     *   write(_chunk, _enc, cb) {
     *     cb();
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: DuplexOptions);
    /**
     * Internal write hook overridden by subclasses.
     *
     * @example
     * ```ts
     * import { Duplex } from "node:stream";
     *
     * class EchoDuplex extends Duplex {
     *   override _read(_size: number): void {}
     *   override _write(chunk: unknown, _enc: string, cb: (err?: Error | null) => void): void {
     *     this.push(chunk);
     *     cb();
     *   }
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    _write(
      chunk: any,
      encoding: string,
      callback: (error?: Error | null) => void,
    ): void;
    /**
     * Write `chunk` to the writable side.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const d = new PassThrough();
     * d.write("ping");
     * ```
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const d = new PassThrough();
     * d.write("ping", "utf8", () => console.log("sent"));
     * ```
     * @since 0.0.0-alpha.2
     */
    write(chunk: any, callback?: (error?: Error | null) => void): boolean;
    /** Write `chunk` with explicit `encoding` to the writable side. @since 0.0.0-alpha.2 */
    write(
      chunk: any,
      encoding: string,
      callback?: (error?: Error | null) => void,
    ): boolean;
    /**
     * End the writable side of the duplex stream.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const d = new PassThrough();
     * d.end();
     * ```
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const d = new PassThrough();
     * d.end("last", "utf8", () => console.log("ended"));
     * ```
     * @since 0.0.0-alpha.2
     */
    end(callback?: () => void): this;
    /** Write a final `chunk` and end the writable side. @since 0.0.0-alpha.2 */
    end(chunk: any, callback?: () => void): this;
    /** Write a final `chunk` with `encoding` and end the writable side. @since 0.0.0-alpha.2 */
    end(chunk: any, encoding: string, callback?: () => void): this;
    /**
     * Buffer subsequent writes until `uncork()`.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const d = new PassThrough();
     * d.cork();
     * d.write("a");
     * d.uncork();
     * ```
     * @since 0.0.0-alpha.2
     */
    cork(): void;
    /**
     * Flush buffered writes.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const d = new PassThrough();
     * d.cork();
     * d.write("a");
     * d.uncork();
     * ```
     * @since 0.0.0-alpha.2
     */
    uncork(): void;
    /**
     * Set the default string encoding for `write()`.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const d = new PassThrough();
     * d.setDefaultEncoding("utf8");
     * ```
     * @since 0.0.0-alpha.2
     */
    setDefaultEncoding(encoding: string): this;
    /**
     * Create a `Duplex` stream from a string, buffer, iterable (or async-iterable
     * factory function), `Blob`, web `ReadableStream`, or `{ readable, writable }` pair.
     *
     * @example
     * ```ts
     * import { Duplex } from "node:stream";
     *
     * const d = Duplex.from("hello");
     * for await (const chunk of d) {
     *   console.log(chunk);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    static from(src: unknown): Duplex;
    /**
     * Convert a `Duplex` into a `{ readable, writable }` WHATWG pair.
     *
     * @example
     * ```ts
     * import { Duplex, PassThrough } from "node:stream";
     *
     * const pair = Duplex.toWeb(new PassThrough());
     * console.log(pair.readable, pair.writable);
     * ```
     * @since 0.0.0-alpha.2
     */
    static toWeb(streamDuplex: Duplex): { readable: unknown; writable: unknown };
    /**
     * Convert a `{ readable, writable }` WHATWG pair into a `Duplex`.
     *
     * @example
     * ```ts
     * import { Duplex } from "node:stream";
     * import { TransformStream } from "node:stream/web";
     *
     * const ts = new TransformStream();
     * const d = Duplex.fromWeb({ readable: ts.readable, writable: ts.writable });
     * ```
     * @since 0.0.0-alpha.2
     */
    static fromWeb(
      pair: { readable: unknown; writable: unknown },
      options?: DuplexOptions,
    ): Duplex;
  }

  /**
   * Duplex stream whose output is computed from its input.
   *
   * @since 0.0.0-alpha.2
   */
  export class Transform extends Duplex {
    /**
     * Construct a `Transform` stream.
     *
     * @param options Optional transform hooks and stream configuration.
     * @example
     * ```ts
     * import { Transform } from "node:stream";
     *
     * const upper = new Transform({
     *   transform(chunk, _enc, cb) {
     *     cb(null, String(chunk).toUpperCase());
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: TransformOptions);
    /**
     * Internal transform hook overridden by subclasses.
     *
     * @example
     * ```ts
     * import { Transform } from "node:stream";
     *
     * class UpperTransform extends Transform {
     *   override _transform(chunk: unknown, _enc: string, cb: (err?: Error | null, data?: unknown) => void): void {
     *     cb(null, String(chunk).toUpperCase());
     *   }
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    _transform(
      chunk: any,
      encoding: string,
      callback: (error?: Error | null, data?: any) => void,
    ): void;
    /**
     * Internal flush hook invoked before the readable side ends.
     *
     * @example
     * ```ts
     * import { Transform } from "node:stream";
     *
     * class FooterTransform extends Transform {
     *   override _flush(cb: (err?: Error | null, data?: unknown) => void): void {
     *     cb(null, "\n--end--");
     *   }
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    _flush(callback: (error?: Error | null, data?: any) => void): void;
  }

  /**
   * Trivial `Transform` implementation passing input bytes or objects directly to output.
   *
   * @since 0.0.0-alpha.2
   */
  export class PassThrough extends Transform {
    /**
     * Construct a `PassThrough` stream.
     *
     * @param options Optional transform stream configuration.
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     *
     * const pass = new PassThrough();
     * pass.end("echo");
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(options?: TransformOptions);
  }

  /**
   * Pipe an ordered sequence of streams together, propagating errors and
   * invoking the trailing callback upon completion.
   *
   * @param streams Streams and transforms ending with a completion callback.
   * @returns The final destination stream.
   * @example
   * ```ts
   * import { PassThrough, Readable, pipeline } from "node:stream";
   *
   * pipeline(Readable.from(["hello"]), new PassThrough(), (err) => {
   *   if (err) console.error(err);
   * });
   * ```
   * @example
   * ```ts
   * import { PassThrough, Readable, Transform, pipeline } from "node:stream";
   *
   * const upper = new Transform({
   *   transform(chunk, _enc, cb) { cb(null, String(chunk).toUpperCase()); },
   * });
   * pipeline(Readable.from(["hi"]), upper, new PassThrough(), (err) => {
   *   console.log("done", err ?? "ok");
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function pipeline(...streams: any[]): any;

  /**
   * Register `callback` to be notified when `stream` is no longer readable,
   * writable, or has errored or closed prematurely.
   *
   * @param stream Stream to observe.
   * @param callback Completion callback `(err?: Error | null) => void`.
   * @returns Cleanup function removing the registered listeners.
   * @example
   * ```ts
   * import { PassThrough, finished } from "node:stream";
   *
   * const pass = new PassThrough();
   * const cleanup = finished(pass, (err) => {
   *   console.log("finished", err ?? "ok");
   * });
   * pass.end("data");
   * ```
   * @example
   * ```ts
   * import { PassThrough, finished } from "node:stream";
   *
   * const ac = new AbortController();
   * const pass = new PassThrough();
   * finished(pass, { signal: ac.signal, writable: true }, (err) => {
   *   console.log(err?.message ?? "closed");
   * });
   * ```
   * @since 0.0.0-alpha.2
   */
  export function finished(
    stream: unknown,
    callback: (err?: Error | null) => void,
  ): () => void;
  /**
   * Register `callback` with explicit `options` to be notified when `stream` finishes.
   *
   * @param stream Stream to observe.
   * @param options Completion observation options.
   * @param callback Completion callback `(err?: Error | null) => void`.
   * @returns Cleanup function removing the registered listeners.
   * @since 0.0.0-alpha.2
   */
  export function finished(
    stream: unknown,
    options: FinishedOptions,
    callback: (err?: Error | null) => void,
  ): () => void;

  /**
   * Compose two or more streams or transform functions into a single `Duplex` stream.
   *
   * @param streams Ordered pipeline stages to compose.
   * @returns Composed `Duplex` stream.
   * @example
   * ```ts
   * import { PassThrough, Transform, compose } from "node:stream";
   *
   * const upper = new Transform({
   *   transform(chunk, _enc, cb) { cb(null, String(chunk).toUpperCase()); },
   * });
   * const composed = compose(upper, new PassThrough());
   * composed.end("hello");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function compose(...streams: any[]): Duplex;

  /**
   * Attach an `AbortSignal` to `stream` so aborting destroys `stream` with an `AbortError`.
   *
   * @param signal Abort signal to observe.
   * @param stream Target stream to destroy on abort.
   * @returns The same `stream` instance.
   * @example
   * ```ts
   * import { PassThrough, addAbortSignal } from "node:stream";
   *
   * const ac = new AbortController();
   * const pass = addAbortSignal(ac.signal, new PassThrough());
   * ac.abort();
   * console.log(pass.destroyed);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function addAbortSignal<T extends Stream>(signal: AbortSignalLike, stream: T): T;

  /**
   * Return `true` if `stream` has encountered an error.
   *
   * @param stream Stream instance to inspect.
   * @returns `true` if `stream` is in an errored state.
   * @example
   * ```ts
   * import { PassThrough, isErrored } from "node:stream";
   *
   * const pass = new PassThrough();
   * console.log(isErrored(pass)); // false
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isErrored(stream: unknown): boolean;

  /**
   * Return `true` if `stream` is readable and not yet ended/destroyed.
   *
   * @param stream Stream instance to inspect.
   * @returns `true` if `stream` is readable.
   * @example
   * ```ts
   * import { Readable, isReadable } from "node:stream";
   *
   * const r = Readable.from(["hi"]);
   * console.log(isReadable(r)); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isReadable(stream: unknown): boolean;

  /**
   * Return `true` if `stream` is writable and not yet ended/destroyed.
   *
   * @param stream Stream instance to inspect.
   * @returns `true` if `stream` is writable.
   * @example
   * ```ts
   * import { PassThrough, isWritable } from "node:stream";
   *
   * const pass = new PassThrough();
   * console.log(isWritable(pass)); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isWritable(stream: unknown): boolean;

  /**
   * Return the default high-water mark used for new streams.
   *
   * @param objectMode Select the object-mode default (`16`) instead of the byte default (`16384`).
   * @returns The current default high-water mark.
   * @example
   * ```ts
   * import { getDefaultHighWaterMark } from "node:stream";
   *
   * console.log(getDefaultHighWaterMark()); // 16384
   * console.log(getDefaultHighWaterMark(true)); // 16
   * ```
   * @since 0.0.0-alpha.14
   */
  export function getDefaultHighWaterMark(objectMode?: boolean): number;

  /**
   * Change the default high-water mark used for subsequently constructed streams.
   *
   * @param objectMode Select the object-mode default instead of the byte default.
   * @param value Non-negative integer high-water mark.
   * @throws {TypeError} when `value` is not a number.
   * @throws {RangeError} when `value` is not a non-negative integer.
   * @example
   * ```ts
   * import { getDefaultHighWaterMark, setDefaultHighWaterMark } from "node:stream";
   *
   * setDefaultHighWaterMark(false, 32768);
   * console.log(getDefaultHighWaterMark()); // 32768
   * ```
   * @since 0.0.0-alpha.14
   */
  export function setDefaultHighWaterMark(objectMode: boolean, value: number): void;

  /**
   * Promise-based stream utilities (`node:stream/promises`).
   *
   * @since 0.0.0-alpha.2
   */
  export const promises: StreamPromises;

  /**
   * Stream consumer utilities (`node:stream/consumers`).
   *
   * @since 0.0.0-alpha.2
   */
  export const consumers: StreamConsumers;

  /**
   * Default export: the `Stream` base class with all stream constructors and helpers attached.
   *
   * @since 0.0.0-alpha.2
   */
  export default Stream;
}
