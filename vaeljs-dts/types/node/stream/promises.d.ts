/**
 * Node-compatible promise-based stream helpers (`node:stream/promises`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { PassThrough } from "node:stream";
 * import { pipeline } from "node:stream/promises";
 *
 * const src = new PassThrough();
 * const dst = new PassThrough();
 * src.end("hello");
 * await pipeline(src, dst);
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:stream/promises" {
  /**
   * Minimal abort-signal contract accepted by `pipeline` and `finished`.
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
     * import type { AbortSignalLike } from "node:stream/promises";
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
     * import type { AbortSignalLike } from "node:stream/promises";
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
   * Options accepted by `pipeline()`.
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
   * Options accepted by `finished()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface FinishedOptions {
    /** Reject if the stream emits an error before finishing (default `true`). @since 0.0.0-alpha.2 */
    error?: boolean;
    /** Wait for readable side completion on duplex streams. @since 0.0.0-alpha.2 */
    readable?: boolean;
    /** Wait for writable side completion on duplex streams. @since 0.0.0-alpha.2 */
    writable?: boolean;
    /** Optional abort signal cancelling the wait. @since 0.0.0-alpha.2 */
    signal?: AbortSignalLike;
    /** Clean up stream listeners on completion. @since 0.0.0-alpha.2 */
    cleanup?: boolean;
  }

  /**
   * Pipe an array of streams and iterables together, forwarding errors and
   * resolving when the destination stream completes.
   *
   * @param streams Ordered sequence of source, transform, and destination stages.
   * @param options Optional pipeline configuration.
   * @returns Promise resolving with the final stage result or `undefined`.
   * @example
   * ```ts
   * import { PassThrough, Readable } from "node:stream";
   * import { pipeline } from "node:stream/promises";
   *
   * const ac = new AbortController();
   * await pipeline([Readable.from(["hello"]), new PassThrough()], { signal: ac.signal });
   * ```
   * @example
   * ```ts
   * import { PassThrough, Readable, Transform } from "node:stream";
   * import { pipeline } from "node:stream/promises";
   *
   * const upper = new Transform({
   *   transform(chunk, _enc, cb) { cb(null, String(chunk).toUpperCase()); },
   * });
   * await pipeline(Readable.from(["hello"]), upper, new PassThrough());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function pipeline(
    streams: readonly unknown[],
    options?: PipelineOptions,
  ): Promise<unknown>;
  /**
   * Pipe variadic stream/transform/iterable stages together, optionally ending
   * with a `PipelineOptions` object.
   *
   * @param streams Source, transforms, destination, and optional trailing `PipelineOptions`.
   * @returns Promise resolving when the pipeline completes.
   * @since 0.0.0-alpha.2
   */
  export function pipeline(...streams: unknown[]): Promise<unknown>;

  /**
   * Return a `Promise` that settles when `stream` is no longer readable, writable,
   * or has experienced an error or premature close.
   *
   * @param stream Node or Web stream to observe.
   * @param options Optional completion flags and abort signal.
   * @returns Promise resolving when `stream` finishes, or rejecting on error/abort.
   * @example
   * ```ts
   * import { PassThrough } from "node:stream";
   * import { finished } from "node:stream/promises";
   *
   * const pass = new PassThrough();
   * pass.end("done");
   * await finished(pass);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function finished(stream: unknown, options?: FinishedOptions): Promise<void>;

  /**
   * Default export mirroring `node:stream/promises` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Pipe streams together and await completion. @since 0.0.0-alpha.2 */
    pipeline: typeof pipeline;
    /** Await stream completion or failure. @since 0.0.0-alpha.2 */
    finished: typeof finished;
  };
  /**
   * Default export object providing `{ pipeline, finished }`.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
