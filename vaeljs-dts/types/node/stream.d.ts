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
    /** Custom `_construct(callback)` hook invoked before I/O. @since 0.0.0-alpha.2 */
    construct?(this: Duplex, callback: (error?: Error | null) => void): void;
    /** Custom `_destroy(err, callback)` implementation. @since 0.0.0-alpha.2 */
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
    /** Read contents into an `ArrayBuffer`. @since 0.0.0-alpha.2 */
    arrayBuffer(): Promise<ArrayBuffer>;
    /** Read contents into a `Uint8Array`. @since 0.0.0-alpha.2 */
    bytes(): Promise<Uint8Array>;
    /** Decode contents as UTF-8 text. @since 0.0.0-alpha.2 */
    text(): Promise<string>;
    /** Return a sliced `BlobLike`. @since 0.0.0-alpha.2 */
    slice(start?: number, end?: number, contentType?: string): BlobLike;
  }

  /**
   * Promise-based stream helpers exposed as `stream.promises` (`node:stream/promises`).
   *
   * @since 0.0.0-alpha.2
   */
  export interface StreamPromises {
    /** Pipe an array of streams and await completion. @since 0.0.0-alpha.2 */
    pipeline(streams: readonly unknown[], options?: PipelineOptions): Promise<unknown>;
    /** Pipe variadic stream stages and await completion. @since 0.0.0-alpha.2 */
    pipeline(...streams: unknown[]): Promise<unknown>;
    /** Wait for a stream to finish, close, or error. @since 0.0.0-alpha.2 */
    finished(stream: unknown, options?: FinishedOptions): Promise<void>;
  }

  /**
   * Stream consumption helpers exposed as `stream.consumers` (`node:stream/consumers`).
   *
   * @since 0.0.0-alpha.2
   */
  export interface StreamConsumers {
    /** Consume stream into an `ArrayBuffer`. @since 0.0.0-alpha.2 */
    arrayBuffer(stream: AsyncIterable<unknown> | { getReader(): unknown }): Promise<ArrayBuffer>;
    /** Consume stream into a `Blob`. @since 0.0.0-alpha.2 */
    blob(stream: AsyncIterable<unknown> | { getReader(): unknown }): Promise<BlobLike>;
    /** Consume stream into a `Buffer` (`Uint8Array`). @since 0.0.0-alpha.2 */
    buffer(stream: AsyncIterable<unknown> | { getReader(): unknown }): Promise<Uint8Array>;
    /** Consume stream into a `Uint8Array`. @since 0.0.0-alpha.2 */
    bytes(stream: AsyncIterable<unknown> | { getReader(): unknown }): Promise<Uint8Array>;
    /** Consume stream and parse JSON. @since 0.0.0-alpha.2 */
    json(stream: AsyncIterable<unknown> | { getReader(): unknown }): Promise<unknown>;
    /** Consume stream and decode UTF-8 text. @since 0.0.0-alpha.2 */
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
    /** Promise-based stream helpers. @since 0.0.0-alpha.2 */
    static readonly promises: StreamPromises;
    /** Stream consumer helpers. @since 0.0.0-alpha.2 */
    static readonly consumers: StreamConsumers;

    /** Register an event listener. @since 0.0.0-alpha.2 */
    addListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Register an event listener. @since 0.0.0-alpha.2 */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Register a one-time event listener. @since 0.0.0-alpha.2 */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Remove an event listener. @since 0.0.0-alpha.2 */
    removeListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Alias for `removeListener`. @since 0.0.0-alpha.2 */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Remove all listeners or listeners for `eventName`. @since 0.0.0-alpha.2 */
    removeAllListeners(eventName?: string | symbol): this;
    /** Set maximum listener count. @since 0.0.0-alpha.2 */
    setMaxListeners(n: number): this;
    /** Get maximum listener count. @since 0.0.0-alpha.2 */
    getMaxListeners(): number;
    /** Return registered listeners for `eventName`. @since 0.0.0-alpha.2 */
    listeners(eventName: string | symbol): Array<(...args: any[]) => void>;
    /** Return raw listener wrappers for `eventName`. @since 0.0.0-alpha.2 */
    rawListeners(eventName: string | symbol): Array<(...args: any[]) => void>;
    /** Emit an event synchronously. @since 0.0.0-alpha.2 */
    emit(eventName: string | symbol, ...args: any[]): boolean;
    /** Return listener count for `eventName`. @since 0.0.0-alpha.2 */
    listenerCount(eventName: string | symbol, listener?: (...args: any[]) => void): number;
    /** Prepend an event listener. @since 0.0.0-alpha.2 */
    prependListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Prepend a one-time event listener. @since 0.0.0-alpha.2 */
    prependOnceListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Return all registered event names. @since 0.0.0-alpha.2 */
    eventNames(): Array<string | symbol>;
    /**
     * Pipe output from this stream into `destination`.
     *
     * @param destination Target writable stream.
     * @param options Optional `{ end }` piping flag.
     * @returns `destination` for chaining.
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
     * @since 0.0.0-alpha.2
     */
    constructor(options?: ReadableOptions);
    /** Internal read hook overridden by subclasses. @since 0.0.0-alpha.2 */
    _read(size: number): void;
    /** Pull up to `size` bytes/objects from the internal buffer. @since 0.0.0-alpha.2 */
    read(size?: number): any;
    /** Set character encoding used to decode emitted chunks. @since 0.0.0-alpha.2 */
    setEncoding(encoding: string): this;
    /** Switch out of flowing mode and pause `"data"` events. @since 0.0.0-alpha.2 */
    pause(): this;
    /** Switch into flowing mode and resume `"data"` events. @since 0.0.0-alpha.2 */
    resume(): this;
    /** Return `true` if the stream is currently paused. @since 0.0.0-alpha.2 */
    isPaused(): boolean;
    /** Detach one or all piped destinations. @since 0.0.0-alpha.2 */
    unpipe(destination?: Writable): this;
    /** Push `chunk` back to the front of the read queue. @since 0.0.0-alpha.2 */
    unshift(chunk: any, encoding?: string): void;
    /** Push `chunk` into the read queue (`null` signals EOF). @since 0.0.0-alpha.2 */
    push(chunk: any, encoding?: string): boolean;
    /** Destroy the stream and optionally emit `"error"`. @since 0.0.0-alpha.2 */
    destroy(error?: Error): this;
    /** Iterate asynchronously over emitted chunks. @since 0.0.0-alpha.2 */
    [Symbol.asyncIterator](): AsyncIterableIterator<any>;
    /** Create a `Readable` stream from an iterable or async iterable. @since 0.0.0-alpha.2 */
    static from(
      iterable: Iterable<any> | AsyncIterable<any>,
      options?: ReadableOptions,
    ): Readable;
    /** Convert a `Readable` into a WHATWG `ReadableStream`. @since 0.0.0-alpha.2 */
    static toWeb(streamReadable: Readable): unknown;
    /** Convert a WHATWG `ReadableStream` into a Node `Readable`. @since 0.0.0-alpha.2 */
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
     * @since 0.0.0-alpha.2
     */
    constructor(options?: WritableOptions);
    /** Internal write hook overridden by subclasses. @since 0.0.0-alpha.2 */
    _write(
      chunk: any,
      encoding: string,
      callback: (error?: Error | null) => void,
    ): void;
    /** Write `chunk` to the stream. @since 0.0.0-alpha.2 */
    write(chunk: any, callback?: (error?: Error | null) => void): boolean;
    /** Write `chunk` with explicit string `encoding` to the stream. @since 0.0.0-alpha.2 */
    write(
      chunk: any,
      encoding: string,
      callback?: (error?: Error | null) => void,
    ): boolean;
    /** Signal that no more data will be written. @since 0.0.0-alpha.2 */
    end(callback?: () => void): this;
    /** Write a final `chunk` and close the writable stream. @since 0.0.0-alpha.2 */
    end(chunk: any, callback?: () => void): this;
    /** Write a final `chunk` with `encoding` and close the writable stream. @since 0.0.0-alpha.2 */
    end(chunk: any, encoding: string, callback?: () => void): this;
    /** Buffer subsequent writes in memory until `uncork()` is called. @since 0.0.0-alpha.2 */
    cork(): void;
    /** Flush all writes buffered since `cork()`. @since 0.0.0-alpha.2 */
    uncork(): void;
    /** Set the default string encoding for `write()`. @since 0.0.0-alpha.2 */
    setDefaultEncoding(encoding: string): this;
    /** Destroy the stream and optionally emit `"error"`. @since 0.0.0-alpha.2 */
    destroy(error?: Error): this;
    /** Convert a `Writable` into a WHATWG `WritableStream`. @since 0.0.0-alpha.2 */
    static toWeb(streamWritable: Writable): unknown;
    /** Convert a WHATWG `WritableStream` into a Node `Writable`. @since 0.0.0-alpha.2 */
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
    /** Whether half-open mode is enabled. @since 0.0.0-alpha.2 */
    allowHalfOpen: boolean;
    /**
     * Construct a `Duplex` stream.
     *
     * @param options Optional duplex stream configuration.
     * @since 0.0.0-alpha.2
     */
    constructor(options?: DuplexOptions);
    /** Internal write hook overridden by subclasses. @since 0.0.0-alpha.2 */
    _write(
      chunk: any,
      encoding: string,
      callback: (error?: Error | null) => void,
    ): void;
    /** Write `chunk` to the writable side. @since 0.0.0-alpha.2 */
    write(chunk: any, callback?: (error?: Error | null) => void): boolean;
    /** Write `chunk` with explicit `encoding` to the writable side. @since 0.0.0-alpha.2 */
    write(
      chunk: any,
      encoding: string,
      callback?: (error?: Error | null) => void,
    ): boolean;
    /** End the writable side of the duplex stream. @since 0.0.0-alpha.2 */
    end(callback?: () => void): this;
    /** Write a final `chunk` and end the writable side. @since 0.0.0-alpha.2 */
    end(chunk: any, callback?: () => void): this;
    /** Write a final `chunk` with `encoding` and end the writable side. @since 0.0.0-alpha.2 */
    end(chunk: any, encoding: string, callback?: () => void): this;
    /** Buffer subsequent writes until `uncork()`. @since 0.0.0-alpha.2 */
    cork(): void;
    /** Flush buffered writes. @since 0.0.0-alpha.2 */
    uncork(): void;
    /** Set the default string encoding for `write()`. @since 0.0.0-alpha.2 */
    setDefaultEncoding(encoding: string): this;
    /** Create a `Duplex` stream from a string, buffer, iterable, or stream pair. @since 0.0.0-alpha.2 */
    static from(src: unknown): Duplex;
    /** Convert a `Duplex` into a `{ readable, writable }` WHATWG pair. @since 0.0.0-alpha.2 */
    static toWeb(streamDuplex: Duplex): { readable: unknown; writable: unknown };
    /** Convert a `{ readable, writable }` WHATWG pair into a `Duplex`. @since 0.0.0-alpha.2 */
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
     * @since 0.0.0-alpha.2
     */
    constructor(options?: TransformOptions);
    /** Internal transform hook overridden by subclasses. @since 0.0.0-alpha.2 */
    _transform(
      chunk: any,
      encoding: string,
      callback: (error?: Error | null, data?: any) => void,
    ): void;
    /** Internal flush hook invoked before the readable side ends. @since 0.0.0-alpha.2 */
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
   * @since 0.0.0-alpha.2
   */
  export function compose(...streams: any[]): Duplex;

  /**
   * Attach an `AbortSignal` to `stream` so aborting destroys `stream` with an `AbortError`.
   *
   * @param signal Abort signal to observe.
   * @param stream Target stream to destroy on abort.
   * @returns The same `stream` instance.
   * @since 0.0.0-alpha.2
   */
  export function addAbortSignal<T extends Stream>(signal: AbortSignalLike, stream: T): T;

  /**
   * Return `true` if `stream` has encountered an error.
   *
   * @param stream Stream instance to inspect.
   * @returns `true` if `stream` is in an errored state.
   * @since 0.0.0-alpha.2
   */
  export function isErrored(stream: unknown): boolean;

  /**
   * Return `true` if `stream` is readable and not yet ended/destroyed.
   *
   * @param stream Stream instance to inspect.
   * @returns `true` if `stream` is readable.
   * @since 0.0.0-alpha.2
   */
  export function isReadable(stream: unknown): boolean;

  /**
   * Return `true` if `stream` is writable and not yet ended/destroyed.
   *
   * @param stream Stream instance to inspect.
   * @returns `true` if `stream` is writable.
   * @since 0.0.0-alpha.2
   */
  export function isWritable(stream: unknown): boolean;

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
