/**
 * Node-compatible WHATWG Streams API (`node:stream/web`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { ReadableStream, TransformStream } from "node:stream/web";
 *
 * const stream = new ReadableStream<string>({
 *   start(controller) {
 *     controller.enqueue("hello");
 *     controller.close();
 *   },
 * });
 * for await (const chunk of stream) {
 *   console.log(chunk);
 * }
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:stream/web" {
  /**
   * Minimal abort-signal contract exposed on stream controllers.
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
     * import type { AbortSignalLike } from "node:stream/web";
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
     * import type { AbortSignalLike } from "node:stream/web";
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
   * Queuing strategy contract measuring chunk size and high-water mark.
   *
   * @since 0.0.0-alpha.2
   */
  export interface QueuingStrategy<T = any> {
    /** Desired buffer size before applying backpressure. @since 0.0.0-alpha.2 */
    highWaterMark?: number;
    /** Compute the byte or unit size of a single chunk. @since 0.0.0-alpha.2 */
    size?: (chunk: T) => number;
  }

  /**
   * Underlying source callbacks for constructing a `ReadableStream`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface UnderlyingSource<R = any> {
    /** Invoked immediately upon stream construction. @since 0.0.0-alpha.2 */
    start?: (controller: ReadableStreamDefaultController<R>) => void | PromiseLike<void>;
    /** Invoked when the internal queue drops below `highWaterMark`. @since 0.0.0-alpha.2 */
    pull?: (controller: ReadableStreamDefaultController<R>) => void | PromiseLike<void>;
    /** Invoked when the stream is canceled. @since 0.0.0-alpha.2 */
    cancel?: (reason?: any) => void | PromiseLike<void>;
    /** Stream source type (`undefined` for default). @since 0.0.0-alpha.2 */
    type?: "bytes" | undefined;
  }

  /**
   * Underlying sink callbacks for constructing a `WritableStream`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface UnderlyingSink<W = any> {
    /** Invoked immediately upon stream construction. @since 0.0.0-alpha.2 */
    start?: (controller: WritableStreamDefaultController) => void | PromiseLike<void>;
    /** Invoked for each chunk written to the stream. @since 0.0.0-alpha.2 */
    write?: (chunk: W, controller: WritableStreamDefaultController) => void | PromiseLike<void>;
    /** Invoked when the writer closes the stream. @since 0.0.0-alpha.2 */
    close?: () => void | PromiseLike<void>;
    /** Invoked when the stream aborts. @since 0.0.0-alpha.2 */
    abort?: (reason?: any) => void | PromiseLike<void>;
  }

  /**
   * Transformer callbacks for constructing a `TransformStream`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface Transformer<I = any, O = any> {
    /** Invoked immediately upon stream construction. @since 0.0.0-alpha.2 */
    start?: (controller: TransformStreamDefaultController<O>) => void | PromiseLike<void>;
    /** Transform one incoming chunk `chunk`. @since 0.0.0-alpha.2 */
    transform?: (chunk: I, controller: TransformStreamDefaultController<O>) => void | PromiseLike<void>;
    /** Flush any buffered output before closing the readable side. @since 0.0.0-alpha.2 */
    flush?: (controller: TransformStreamDefaultController<O>) => void | PromiseLike<void>;
  }

  /**
   * Options accepted by `ReadableStream.pipeTo()` and `ReadableStream.pipeThrough()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface StreamPipeOptions {
    /** Keep the destination open when the source closes. @since 0.0.0-alpha.2 */
    preventClose?: boolean;
    /** Do not abort the destination when the source errors. @since 0.0.0-alpha.2 */
    preventAbort?: boolean;
    /** Do not cancel the source when the destination errors. @since 0.0.0-alpha.2 */
    preventCancel?: boolean;
    /** Optional abort signal cancelling the pipe operation. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
  }

  /**
   * Result yielded by `ReadableStreamDefaultReader.read()`.
   *
   * @since 0.0.0-alpha.2
   */
  export type ReadableStreamReadResult<T> =
    | { value: T; done: false }
    | { value: undefined; done: true };

  /**
   * Controller passed to `UnderlyingSource` methods on a `ReadableStream`.
   *
   * @since 0.0.0-alpha.2
   */
  export class ReadableStreamDefaultController<R = any> {
    /** Desired queue size to fill up to the high-water mark (`null` if closed/errored). @since 0.0.0-alpha.2 */
    readonly desiredSize: number | null;
    /**
     * Close the controlled `ReadableStream`.
     *
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const stream = new ReadableStream<string>({
     *   start(controller) {
     *     controller.close();
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): void;
    /**
     * Enqueue `chunk` into the stream's internal queue.
     *
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const stream = new ReadableStream<number>({
     *   start(controller) {
     *     controller.enqueue(1);
     *     controller.close();
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    enqueue(chunk?: R): void;
    /**
     * Transition the controlled `ReadableStream` into an errored state.
     *
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const stream = new ReadableStream({
     *   start(controller) {
     *     controller.error(new Error("source failure"));
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    error(e?: any): void;
  }

  /**
   * Default reader returned by `ReadableStream.getReader()`.
   *
   * @since 0.0.0-alpha.2
   */
  export class ReadableStreamDefaultReader<R = any> {
    /** Promise resolving when the stream closes or rejecting if it errors. @since 0.0.0-alpha.2 */
    readonly closed: Promise<void>;
    /**
     * Construct a reader locked to `stream`.
     *
     * @example
     * ```ts
     * import { ReadableStream, ReadableStreamDefaultReader } from "node:stream/web";
     *
     * const stream = ReadableStream.from(["a", "b"]);
     * const reader = new ReadableStreamDefaultReader(stream);
     * console.log(await reader.read());
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(stream: ReadableStream<R>);
    /**
     * Cancel the underlying stream with `reason`.
     *
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const reader = ReadableStream.from([1, 2, 3]).getReader();
     * await reader.cancel("stop");
     * ```
     * @since 0.0.0-alpha.2
     */
    cancel(reason?: any): Promise<void>;
    /**
     * Read the next chunk from the stream.
     *
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const reader = ReadableStream.from(["hello"]).getReader();
     * const { value, done } = await reader.read();
     * console.log(value, done);
     * ```
     * @since 0.0.0-alpha.2
     */
    read(): Promise<ReadableStreamReadResult<R>>;
    /**
     * Release the reader's lock on the stream.
     *
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const stream = ReadableStream.from(["hello"]);
     * const reader = stream.getReader();
     * reader.releaseLock();
     * console.log(stream.locked); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    releaseLock(): void;
  }

  /**
   * BYOB reader returned by `ReadableStream.getReader({ mode: "byob" })` on byte streams.
   *
   * @example
   * ```ts
   * import { ReadableStream } from "node:stream/web";
   *
   * const stream = new ReadableStream({ type: "bytes" });
   * const reader = stream.getReader({ mode: "byob" });
   * console.log(typeof reader.read);
   * ```
   * @since 0.0.0-alpha.23
   */
  export class ReadableStreamBYOBReader extends ReadableStreamDefaultReader<Uint8Array> {
    /**
     * Read bytes directly into `view`.
     *
     * @param view Destination view to fill.
     * @returns Promise resolving with `{ value: view, done }`.
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const stream = new ReadableStream<Uint8Array>({
     *   type: "bytes",
     *   start(controller) {
     *     controller.enqueue(new Uint8Array([104, 105]));
     *     controller.close();
     *   },
     * });
     * const reader = stream.getReader({ mode: "byob" });
     * const view = new Uint8Array(8);
     * const { done } = await reader.read(view);
     * console.log(done, view[0]); // false 104
     * ```
     * @since 0.0.0-alpha.23
     */
    read(view: ArrayBufferView): Promise<{ value: ArrayBufferView; done: boolean }>;
  }

  /**
   * Pending BYOB read request exposed as `ReadableByteStreamController.byobRequest`.
   *
   * Instances are minted by the stream implementation while a BYOB read is
   * outstanding; direct construction throws. The same instance is returned
   * by repeated `byobRequest` reads until it is responded to.
   *
   * @example
   * ```ts
   * import { ReadableStream } from "node:stream/web";
   *
   * const stream = new ReadableStream<Uint8Array>({
   *   type: "bytes",
   *   pull(controller) {
   *     const request = (controller as unknown as { byobRequest?: { view: Uint8Array | null; respond(n: number): void } | null }).byobRequest;
   *     if (request?.view) {
   *       request.view.set([65]);
   *       request.respond(1);
   *     }
   *   },
   * });
   * console.log(stream.locked); // false
   * ```
   * @since 0.0.0-alpha.24
   */
  export class ReadableStreamBYOBRequest {
    /** Instances are minted only by the stream implementation. @since 0.0.0-alpha.24 */
    private constructor();
    /**
     * Destination view of the pending request, or `null` once the request
     * has been responded to or invalidated.
     *
     * @since 0.0.0-alpha.24
     */
    readonly view: ArrayBufferView | null;
    /**
     * Report that `bytesWritten` bytes were fulfilled into {@link view}.
     *
     * @example
     * ```ts
     * request.respond(4);
     * ```
     * @param bytesWritten Number of bytes written into the view.
     * @throws {TypeError} when the request was already responded to or invalidated.
     * @since 0.0.0-alpha.24
     */
    respond(bytesWritten: number): void;
    /**
     * Respond to the request with a new view over the filled bytes.
     *
     * @example
     * ```ts
     * request.respondWithNewView(new Uint8Array([65]));
     * ```
     * @param view View holding the fulfilled bytes.
     * @throws {TypeError} when the request was already responded to or invalidated.
     * @since 0.0.0-alpha.24
     */
    respondWithNewView(view: ArrayBufferView): void;
  }

  /**
   * Controller for byte streams (`new ReadableStream({ type: "bytes" })`).
   *
   * @example
   * ```ts
   * import { ReadableStream } from "node:stream/web";
   *
   * const stream = new ReadableStream({
   *   type: "bytes",
   *   start(controller) {
   *     console.log(controller.byobRequest);
   *   },
   * });
   * ```
   * @since 0.0.0-alpha.23
   */
  export class ReadableByteStreamController extends ReadableStreamDefaultController<Uint8Array> {
    /** Pending BYOB read request, or `null` when none is active. @since 0.0.0-alpha.24 */
    readonly byobRequest: ReadableStreamBYOBRequest | null;
    /**
     * Report that `bytesWritten` bytes were fulfilled from a BYOB request.
     *
     * @param bytesWritten Number of bytes written into the BYOB view.
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const stream = new ReadableStream({
     *   type: "bytes",
     *   pull(controller) {
     *     controller.respond(0);
     *   },
     * });
     * console.log(typeof stream.getReader);
     * ```
     * @since 0.0.0-alpha.23
     */
    respond(bytesWritten: number): void;
    /**
     * Respond to a BYOB request with a new view over the filled bytes.
     *
     * @param view View holding the fulfilled bytes.
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const stream = new ReadableStream<Uint8Array>({
     *   type: "bytes",
     *   pull(controller) {
     *     controller.respondWithNewView(new Uint8Array([65]));
     *   },
     * });
     * console.log(stream.locked); // false
     * ```
     * @since 0.0.0-alpha.23
     */
    respondWithNewView(view: ArrayBufferView): void;
  }

  /**
   * WHATWG `ReadableStream` implementation.
   *
   * @since 0.0.0-alpha.2
   */
  export class ReadableStream<R = any> {
    /** Whether the stream is currently locked to a reader. @since 0.0.0-alpha.2 */
    readonly locked: boolean;
    /**
     * Construct a `ReadableStream`.
     *
     * @param underlyingSource Optional source callbacks.
     * @param strategy Optional queuing strategy.
     * @example
     * ```ts
     * import { CountQueuingStrategy, ReadableStream } from "node:stream/web";
     *
     * const stream = new ReadableStream<string>(
     *   { start(c) { c.enqueue("item"); c.close(); } },
     *   new CountQueuingStrategy({ highWaterMark: 4 }),
     * );
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(
      underlyingSource?: UnderlyingSource<R>,
      strategy?: QueuingStrategy<R>,
    );
    /**
     * Cancel the stream with optional `reason`.
     *
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const stream = ReadableStream.from([1, 2, 3]);
     * await stream.cancel("no longer needed");
     * ```
     * @since 0.0.0-alpha.2
     */
    cancel(reason?: any): Promise<void>;
    /**
     * Acquire a reader and lock the stream.
     *
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const stream = ReadableStream.from(["x"]);
     * const reader = stream.getReader();
     * console.log(stream.locked); // true
     * reader.releaseLock();
     * ```
     * @since 0.0.0-alpha.2
     */
    getReader(): ReadableStreamDefaultReader<R>;
    getReader(options: { mode: "byob" }): ReadableStreamBYOBReader;
    getReader(options?: { mode?: "byob" | "default" }): ReadableStreamDefaultReader<R> | ReadableStreamBYOBReader;
    /**
     * Pipe chunks through a readable/writable transform pair.
     *
     * @example
     * ```ts
     * import { ReadableStream, TransformStream } from "node:stream/web";
     *
     * const upper = new TransformStream<string, string>({
     *   transform(chunk, controller) { controller.enqueue(chunk.toUpperCase()); },
     * });
     * const out = ReadableStream.from(["hi"]).pipeThrough(upper);
     * ```
     * @since 0.0.0-alpha.2
     */
    pipeThrough<T>(
      transform: { readable: ReadableStream<T>; writable: WritableStream<R> },
      options?: StreamPipeOptions,
    ): ReadableStream<T>;
    /**
     * Pipe all chunks to `destination`.
     *
     * @example
     * ```ts
     * import { ReadableStream, WritableStream } from "node:stream/web";
     *
     * const items: string[] = [];
     * const sink = new WritableStream<string>({ write(chunk) { items.push(chunk); } });
     * await ReadableStream.from(["a", "b"]).pipeTo(sink);
     * ```
     * @since 0.0.0-alpha.2
     */
    pipeTo(destination: WritableStream<R>, options?: StreamPipeOptions): Promise<void>;
    /**
     * Split the stream into two independent readable branches.
     *
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const [branchA, branchB] = ReadableStream.from(["hello"]).tee();
     * console.log(branchA.locked, branchB.locked);
     * ```
     * @since 0.0.0-alpha.2
     */
    tee(): [ReadableStream<R>, ReadableStream<R>];
    /**
     * Return an async iterator over chunks in the stream.
     *
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const stream = ReadableStream.from([1, 2]);
     * for await (const n of stream.values({ preventCancel: true })) {
     *   console.log(n);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    values(options?: { preventCancel?: boolean }): AsyncIterableIterator<R>;
    /**
     * Default async iterator yielding chunks from the stream.
     *
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * for await (const chunk of ReadableStream.from(["a", "b"])) {
     *   console.log(chunk);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncIterator](): AsyncIterableIterator<R>;
    /**
     * Create a `ReadableStream` from an iterable or async iterable.
     *
     * @example
     * ```ts
     * import { ReadableStream } from "node:stream/web";
     *
     * const stream = ReadableStream.from(["one", "two"]);
     * for await (const v of stream) {
     *   console.log(v);
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    static from<T>(iterable: Iterable<T> | AsyncIterable<T>): ReadableStream<T>;
  }

  /**
   * Controller passed to `UnderlyingSink` methods on a `WritableStream`.
   *
   * @since 0.0.0-alpha.2
   */
  export class WritableStreamDefaultController {
    /** Abort signal aborted when the stream is aborted. @since 0.0.0-alpha.2 */
    readonly signal: AbortSignalLike;
    /**
     * Error the controlled `WritableStream`.
     *
     * @example
     * ```ts
     * import { WritableStream } from "node:stream/web";
     *
     * const sink = new WritableStream({
     *   write(_chunk, controller) {
     *     controller.error(new Error("sink failure"));
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    error(e?: any): void;
  }

  /**
   * Writer returned by `WritableStream.getWriter()`.
   *
   * @since 0.0.0-alpha.2
   */
  export class WritableStreamDefaultWriter<W = any> {
    /** Promise resolving when the stream finishes closing. @since 0.0.0-alpha.2 */
    readonly closed: Promise<void>;
    /** Desired queue size before backpressure applies (`null` if closed/errored). @since 0.0.0-alpha.2 */
    readonly desiredSize: number | null;
    /** Promise resolving when backpressure clears. @since 0.0.0-alpha.2 */
    readonly ready: Promise<void>;
    /**
     * Construct a writer locked to `stream`.
     *
     * @example
     * ```ts
     * import { WritableStream, WritableStreamDefaultWriter } from "node:stream/web";
     *
     * const stream = new WritableStream<string>();
     * const writer = new WritableStreamDefaultWriter(stream);
     * await writer.write("hello");
     * await writer.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(stream: WritableStream<W>);
    /**
     * Abort the stream with `reason`.
     *
     * @example
     * ```ts
     * import { WritableStream } from "node:stream/web";
     *
     * const writer = new WritableStream().getWriter();
     * await writer.abort("cancelled");
     * ```
     * @since 0.0.0-alpha.2
     */
    abort(reason?: any): Promise<void>;
    /**
     * Close the writable stream after pending writes complete.
     *
     * @example
     * ```ts
     * import { WritableStream } from "node:stream/web";
     *
     * const writer = new WritableStream<string>().getWriter();
     * await writer.write("done");
     * await writer.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): Promise<void>;
    /**
     * Release the writer's lock on the stream.
     *
     * @example
     * ```ts
     * import { WritableStream } from "node:stream/web";
     *
     * const stream = new WritableStream();
     * const writer = stream.getWriter();
     * writer.releaseLock();
     * console.log(stream.locked); // false
     * ```
     * @since 0.0.0-alpha.2
     */
    releaseLock(): void;
    /**
     * Write `chunk` to the stream.
     *
     * @example
     * ```ts
     * import { WritableStream } from "node:stream/web";
     *
     * const writer = new WritableStream<string>().getWriter();
     * await writer.ready;
     * await writer.write("payload");
     * await writer.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    write(chunk?: W): Promise<void>;
  }

  /**
   * WHATWG `WritableStream` implementation.
   *
   * @since 0.0.0-alpha.2
   */
  export class WritableStream<W = any> {
    /** Whether the stream is currently locked to a writer. @since 0.0.0-alpha.2 */
    readonly locked: boolean;
    /**
     * Construct a `WritableStream`.
     *
     * @param underlyingSink Optional sink callbacks.
     * @param strategy Optional queuing strategy.
     * @example
     * ```ts
     * import { WritableStream } from "node:stream/web";
     *
     * const sink = new WritableStream<string>({
     *   write(chunk) { console.log(chunk); },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(
      underlyingSink?: UnderlyingSink<W>,
      strategy?: QueuingStrategy<W>,
    );
    /**
     * Abort the stream with optional `reason`.
     *
     * @example
     * ```ts
     * import { WritableStream } from "node:stream/web";
     *
     * const sink = new WritableStream();
     * await sink.abort("timeout");
     * ```
     * @since 0.0.0-alpha.2
     */
    abort(reason?: any): Promise<void>;
    /**
     * Close the stream.
     *
     * @example
     * ```ts
     * import { WritableStream } from "node:stream/web";
     *
     * const sink = new WritableStream();
     * await sink.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    close(): Promise<void>;
    /**
     * Acquire a writer and lock the stream.
     *
     * @example
     * ```ts
     * import { WritableStream } from "node:stream/web";
     *
     * const sink = new WritableStream<string>();
     * const writer = sink.getWriter();
     * await writer.write("line");
     * await writer.close();
     * ```
     * @since 0.0.0-alpha.2
     */
    getWriter(): WritableStreamDefaultWriter<W>;
  }

  /**
   * Controller passed to `Transformer` methods on a `TransformStream`.
   *
   * @since 0.0.0-alpha.2
   */
  export class TransformStreamDefaultController<O = any> {
    /** Desired queue size on the readable side (`null` if closed/errored). @since 0.0.0-alpha.2 */
    readonly desiredSize: number | null;
    /**
     * Enqueue `chunk` to the readable side.
     *
     * @example
     * ```ts
     * import { TransformStream } from "node:stream/web";
     *
     * const ts = new TransformStream<string, string>({
     *   transform(chunk, controller) {
     *     controller.enqueue(chunk.trim());
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    enqueue(chunk?: O): void;
    /**
     * Error both sides of the `TransformStream`.
     *
     * @example
     * ```ts
     * import { TransformStream } from "node:stream/web";
     *
     * const ts = new TransformStream({
     *   transform(_chunk, controller) {
     *     controller.error(new Error("invalid chunk"));
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    error(reason?: any): void;
    /**
     * Close the readable side and error the writable side.
     *
     * @example
     * ```ts
     * import { TransformStream } from "node:stream/web";
     *
     * const ts = new TransformStream({
     *   transform(_chunk, controller) {
     *     controller.terminate();
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    terminate(): void;
  }

  /**
   * WHATWG `TransformStream` pairing a `WritableStream` and `ReadableStream`.
   *
   * @since 0.0.0-alpha.2
   */
  export class TransformStream<I = any, O = any> {
    /** Readable output side of the transform stream. @since 0.0.0-alpha.2 */
    readonly readable: ReadableStream<O>;
    /** Writable input side of the transform stream. @since 0.0.0-alpha.2 */
    readonly writable: WritableStream<I>;
    /**
     * Construct a `TransformStream`.
     *
     * @param transformer Optional transform callbacks.
     * @param writableStrategy Optional writable-side queuing strategy.
     * @param readableStrategy Optional readable-side queuing strategy.
     * @example
     * ```ts
     * import { TransformStream } from "node:stream/web";
     *
     * const ts = new TransformStream<string, number>({
     *   transform(chunk, controller) {
     *     controller.enqueue(chunk.length);
     *   },
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(
      transformer?: Transformer<I, O>,
      writableStrategy?: QueuingStrategy<I>,
      readableStrategy?: QueuingStrategy<O>,
    );
  }

  /**
   * Transform stream encoding strings into UTF-8 bytes.
   *
   * @example
   * ```ts
   * import { TextDecoderStream, TextEncoderStream } from "node:stream/web";
   *
   * const stream = new ReadableStream<string>({
   *   start(controller) {
   *     controller.enqueue("hello");
   *     controller.close();
   *   },
   * });
   * const bytes = await new Response(
   *   stream.pipeThrough(new TextEncoderStream()),
   * ).arrayBuffer();
   * console.log(bytes.byteLength);
   * ```
   * @since 0.0.0-alpha.23
   */
  export class TextEncoderStream extends TransformStream<string, Uint8Array> {
    /** Fixed encoding label (`"utf-8"`). @since 0.0.0-alpha.23 */
    readonly encoding: string;
    /**
     * Create a UTF-8 encoding transform stream.
     *
     * @example
     * ```ts
     * import { TextEncoderStream } from "node:stream/web";
     *
     * const stream = new TextEncoderStream();
     * console.log(stream.encoding); // "utf-8"
     * ```
     * @since 0.0.0-alpha.23
     */
    constructor();
  }

  /**
   * Transform stream decoding bytes into strings.
   *
   * @example
   * ```ts
   * import { ReadableStream, TextDecoderStream } from "node:stream/web";
   *
   * const stream = new ReadableStream<Uint8Array>({
   *   start(controller) {
   *     controller.enqueue(new TextEncoder().encode("hello"));
   *     controller.close();
   *   },
   * });
   * const text = await new Response(stream.pipeThrough(new TextDecoderStream())).text();
   * console.log(text);
   * ```
   * @since 0.0.0-alpha.23
   */
  export class TextDecoderStream extends TransformStream<Uint8Array, string> {
    /** Encoding label used by the decoder. @since 0.0.0-alpha.23 */
    readonly encoding: string;
    /**
     * Create a decoding transform stream.
     *
     * @param options Decoder options (`encoding`, `fatal`, `ignoreBOM`).
     * @example
     * ```ts
     * import { TextDecoderStream } from "node:stream/web";
     *
     * const stream = new TextDecoderStream();
     * console.log(stream.encoding);
     * ```
     * @since 0.0.0-alpha.23
     */
    constructor(label?: string, options?: { fatal?: boolean; ignoreBOM?: boolean });
    constructor(options?: { encoding?: string; fatal?: boolean; ignoreBOM?: boolean });
  }

  /**
   * Compression format accepted by `CompressionStream` and `DecompressionStream`.
   *
   * @since 0.0.0-alpha.23
   */
  export type CompressionFormat = "gzip" | "deflate" | "deflate-raw";

  /**
   * WHATWG compression transform pair: write uncompressed bytes, read compressed bytes.
   *
   * @example
   * ```ts
   * import { CompressionStream } from "node:stream/web";
   *
   * const stream = new CompressionStream("gzip");
   * console.log(stream instanceof CompressionStream);
   * ```
   * @since 0.0.0-alpha.23
   */
  export class CompressionStream {
    /** Compressed byte output stream. @since 0.0.0-alpha.23 */
    readonly readable: ReadableStream<Uint8Array>;
    /** Uncompressed `BufferSource` input stream. @since 0.0.0-alpha.23 */
    readonly writable: WritableStream<ArrayBufferView | ArrayBuffer>;
    /**
     * Create a compression transform pair for `format`.
     *
     * @param format Compression format (`"gzip"`, `"deflate"`, or `"deflate-raw"`).
     * @example
     * ```ts
     * import { CompressionStream } from "node:stream/web";
     *
     * const stream = new CompressionStream("deflate");
     * console.log(typeof stream.writable.getWriter);
     * ```
     * @since 0.0.0-alpha.23
     */
    constructor(format: CompressionFormat);
  }

  /**
   * WHATWG decompression transform pair: write compressed bytes, read uncompressed bytes.
   *
   * @example
   * ```ts
   * import { DecompressionStream } from "node:stream/web";
   *
   * const stream = new DecompressionStream("gzip");
   * console.log(stream instanceof DecompressionStream);
   * ```
   * @since 0.0.0-alpha.23
   */
  export class DecompressionStream {
    /** Decompressed byte output stream. @since 0.0.0-alpha.23 */
    readonly readable: ReadableStream<Uint8Array>;
    /** Compressed `BufferSource` input stream. @since 0.0.0-alpha.23 */
    readonly writable: WritableStream<ArrayBufferView | ArrayBuffer>;
    /**
     * Create a decompression transform pair for `format`.
     *
     * @param format Compression format (`"gzip"`, `"deflate"`, or `"deflate-raw"`).
     * @example
     * ```ts
     * import { DecompressionStream } from "node:stream/web";
     *
     * const stream = new DecompressionStream("deflate-raw");
     * console.log(typeof stream.readable.getReader);
     * ```
     * @since 0.0.0-alpha.23
     */
    constructor(format: CompressionFormat);
  }

  /**
   * Queuing strategy measuring chunk size via `chunk.byteLength`.
   *
   * @since 0.0.0-alpha.2
   */
  export class ByteLengthQueuingStrategy {
    /** Desired byte high-water mark. @since 0.0.0-alpha.2 */
    readonly highWaterMark: number;
    /**
     * Construct a `ByteLengthQueuingStrategy`.
     *
     * @param init Configuration containing `highWaterMark`.
     * @example
     * ```ts
     * import { ByteLengthQueuingStrategy, WritableStream } from "node:stream/web";
     *
     * const strategy = new ByteLengthQueuingStrategy({ highWaterMark: 1024 });
     * const stream = new WritableStream<Uint8Array>({}, strategy);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(init: { highWaterMark: number });
    /**
     * Return `chunk.byteLength`.
     *
     * @example
     * ```ts
     * import { ByteLengthQueuingStrategy } from "node:stream/web";
     *
     * const strategy = new ByteLengthQueuingStrategy({ highWaterMark: 64 });
     * console.log(strategy.size(new Uint8Array(16))); // 16
     * ```
     * @since 0.0.0-alpha.2
     */
    size(chunk: ArrayBufferView): number;
  }

  /**
   * Queuing strategy counting each chunk as size `1`.
   *
   * @since 0.0.0-alpha.2
   */
  export class CountQueuingStrategy {
    /** Desired chunk count high-water mark. @since 0.0.0-alpha.2 */
    readonly highWaterMark: number;
    /**
     * Construct a `CountQueuingStrategy`.
     *
     * @param init Configuration containing `highWaterMark`.
     * @example
     * ```ts
     * import { CountQueuingStrategy, ReadableStream } from "node:stream/web";
     *
     * const strategy = new CountQueuingStrategy({ highWaterMark: 8 });
     * const stream = new ReadableStream({}, strategy);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(init: { highWaterMark: number });
    /**
     * Return `1` for every chunk.
     *
     * @example
     * ```ts
     * import { CountQueuingStrategy } from "node:stream/web";
     *
     * const strategy = new CountQueuingStrategy({ highWaterMark: 4 });
     * console.log(strategy.size()); // 1
     * ```
     * @since 0.0.0-alpha.2
     */
    size(): 1;
  }

  /**
   * Default export mirroring `node:stream/web` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** WHATWG `ReadableStream` class. @since 0.0.0-alpha.2 */
    ReadableStream: typeof ReadableStream;
    /** WHATWG `ReadableStreamDefaultReader` class. @since 0.0.0-alpha.2 */
    ReadableStreamDefaultReader: typeof ReadableStreamDefaultReader;
    /** WHATWG `ReadableStreamDefaultController` class. @since 0.0.0-alpha.2 */
    ReadableStreamDefaultController: typeof ReadableStreamDefaultController;
    /** WHATWG `WritableStream` class. @since 0.0.0-alpha.2 */
    WritableStream: typeof WritableStream;
    /** WHATWG `WritableStreamDefaultWriter` class. @since 0.0.0-alpha.2 */
    WritableStreamDefaultWriter: typeof WritableStreamDefaultWriter;
    /** WHATWG `WritableStreamDefaultController` class. @since 0.0.0-alpha.2 */
    WritableStreamDefaultController: typeof WritableStreamDefaultController;
    /** WHATWG `TransformStream` class. @since 0.0.0-alpha.2 */
    TransformStream: typeof TransformStream;
    /** WHATWG `TransformStreamDefaultController` class. @since 0.0.0-alpha.2 */
    TransformStreamDefaultController: typeof TransformStreamDefaultController;
    /** Byte-length queuing strategy class. @since 0.0.0-alpha.2 */
    ByteLengthQueuingStrategy: typeof ByteLengthQueuingStrategy;
    /** Chunk-count queuing strategy class. @since 0.0.0-alpha.2 */
    CountQueuingStrategy: typeof CountQueuingStrategy;
    /** BYOB reader class for byte streams. @since 0.0.0-alpha.23 */
    ReadableStreamBYOBReader: typeof ReadableStreamBYOBReader;
    /** Pending BYOB read request class. @since 0.0.0-alpha.24 */
    ReadableStreamBYOBRequest: typeof ReadableStreamBYOBRequest;
    /** Byte-stream controller class. @since 0.0.0-alpha.23 */
    ReadableByteStreamController: typeof ReadableByteStreamController;
    /** UTF-8 encoding transform stream. @since 0.0.0-alpha.23 */
    TextEncoderStream: typeof TextEncoderStream;
    /** Decoding transform stream. @since 0.0.0-alpha.23 */
    TextDecoderStream: typeof TextDecoderStream;
    /** Compression transform pair. @since 0.0.0-alpha.23 */
    CompressionStream: typeof CompressionStream;
    /** Decompression transform pair. @since 0.0.0-alpha.23 */
    DecompressionStream: typeof DecompressionStream;
  };
  /**
   * Default export object providing all `node:stream/web` classes.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
