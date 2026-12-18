/**
 * Node-compatible stream consumption utilities (`node:stream/consumers`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * Policy divergence from Node: consumption is bounded to guard memory. Each
 * helper rejects with `ERR_OUT_OF_RANGE` when the collected output exceeds
 * 64 MiB or the stream yields more than 65,536 chunks. `blob()` applies the
 * same 64 MiB byte budget.
 *
 * @example
 * ```ts
 * import { Readable } from "node:stream";
 * import { text, json } from "node:stream/consumers";
 *
 * const out = await text(Readable.from(["hello ", "world"]));
 * console.log(out); // "hello world"
 * const parsed = await json(Readable.from(['{"ok":true}']));
 * console.log(parsed);
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:stream/consumers" {
  /**
   * Stream-like input accepted by `node:stream/consumers` helpers (Node `Readable`,
   * Web `ReadableStream`, or any `AsyncIterable`).
   *
   * @since 0.0.0-alpha.2
   */
  export type StreamConsumerInput = AsyncIterable<unknown> | { getReader(): unknown };

  /**
   * Minimal `Blob` structural interface returned by `blob()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface BlobLike {
    /** Total size of the blob in bytes. @since 0.0.0-alpha.2 */
    readonly size: number;
    /** MIME media type string (empty string if unspecified). @since 0.0.0-alpha.2 */
    readonly type: string;
    /**
     * Read blob contents into a new `ArrayBuffer`.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     * import { blob } from "node:stream/consumers";
     *
     * const b = await blob(Readable.from(["abc"]));
     * const ab = await b.arrayBuffer();
     * console.log(ab.byteLength); // 3
     * ```
     * @since 0.0.0-alpha.2
     */
    arrayBuffer(): Promise<ArrayBuffer>;
    /**
     * Read blob contents into a `Uint8Array`.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     * import { blob } from "node:stream/consumers";
     *
     * const b = await blob(Readable.from(["abc"]));
     * console.log(await b.bytes());
     * ```
     * @since 0.0.0-alpha.2
     */
    bytes(): Promise<Uint8Array>;
    /**
     * Decode blob contents as UTF-8 text.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     * import { blob } from "node:stream/consumers";
     *
     * const b = await blob(Readable.from(["hello"]));
     * console.log(await b.text()); // "hello"
     * ```
     * @since 0.0.0-alpha.2
     */
    text(): Promise<string>;
    /**
     * Create a sliced `Blob` sharing the underlying data range.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     * import { blob } from "node:stream/consumers";
     *
     * const b = await blob(Readable.from(["abcdef"]));
     * console.log(await b.slice(0, 3).text()); // "abc"
     * ```
     * @since 0.0.0-alpha.2
     */
    slice(start?: number, end?: number, contentType?: string): BlobLike;
    /**
     * Stream blob contents as byte chunks.
     *
     * @example
     * ```ts
     * import { Readable } from "node:stream";
     * import { blob } from "node:stream/consumers";
     *
     * const b = await blob(Readable.from(["hello"]));
     * console.log(typeof b.stream().getReader);
     * ```
     * @since 0.0.0-alpha.23
     */
    stream(): unknown;
    /** Brand string for `Object.prototype.toString.call(blob)`. @since 0.0.0-alpha.23 */
    readonly [Symbol.toStringTag]: string;
  }

  /**
   * Consume `stream` completely and resolve with an `ArrayBuffer` of its bytes.
   *
   * @param stream Readable Node stream, Web stream, or async iterable.
   * @returns Promise resolving to the collected `ArrayBuffer`.
   * @example
   * ```ts
   * import { Readable } from "node:stream";
   * import { arrayBuffer } from "node:stream/consumers";
   *
   * const ab = await arrayBuffer(Readable.from(["hello"]));
   * console.log(ab.byteLength); // 5
   * ```
   * @since 0.0.0-alpha.2
   */
  export function arrayBuffer(stream: StreamConsumerInput): Promise<ArrayBuffer>;

  /**
   * Consume `stream` completely and resolve with a `Blob` of its bytes.
   *
   * @param stream Readable Node stream, Web stream, or async iterable.
   * @returns Promise resolving to a `Blob`.
   * @example
   * ```ts
   * import { Readable } from "node:stream";
   * import { blob } from "node:stream/consumers";
   *
   * const b = await blob(Readable.from(["payload"]));
   * console.log(b.size, await b.text());
   * ```
   * @since 0.0.0-alpha.2
   */
  export function blob(stream: StreamConsumerInput): Promise<BlobLike>;

  /**
   * Consume `stream` completely and resolve with a `Buffer` (`Uint8Array` subclass).
   *
   * @param stream Readable Node stream, Web stream, or async iterable.
   * @returns Promise resolving to the collected `Buffer` bytes.
   * @example
   * ```ts
   * import { Readable } from "node:stream";
   * import { buffer } from "node:stream/consumers";
   *
   * const buf = await buffer(Readable.from(["hello"]));
   * console.log(buf.byteLength); // 5
   * ```
   * @since 0.0.0-alpha.2
   */
  export function buffer(stream: StreamConsumerInput): Promise<Uint8Array>;

  /**
   * Consume `stream` completely and resolve with a `Uint8Array` of its bytes.
   *
   * @param stream Readable Node stream, Web stream, or async iterable.
   * @returns Promise resolving to the collected `Uint8Array`.
   * @example
   * ```ts
   * import { Readable } from "node:stream";
   * import { bytes } from "node:stream/consumers";
   *
   * const raw = await bytes(Readable.from(["hello"]));
   * console.log(raw.byteLength); // 5
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bytes(stream: StreamConsumerInput): Promise<Uint8Array>;

  /**
   * Consume `stream` completely, decode as UTF-8, and parse with `JSON.parse`.
   *
   * @param stream Readable Node stream, Web stream, or async iterable.
   * @returns Promise resolving to the parsed JSON value.
   * @example
   * ```ts
   * import { Readable } from "node:stream";
   * import { json } from "node:stream/consumers";
   *
   * const data = await json(Readable.from(['{"ok":true}']));
   * console.log(data); // { ok: true }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function json(stream: StreamConsumerInput): Promise<unknown>;

  /**
   * Consume `stream` completely and decode as a UTF-8 string.
   *
   * @param stream Readable Node stream, Web stream, or async iterable.
   * @returns Promise resolving to the decoded UTF-8 string.
   * @example
   * ```ts
   * import { Readable } from "node:stream";
   * import { text } from "node:stream/consumers";
   *
   * const out = await text(Readable.from(["hello ", "world"]));
   * console.log(out); // "hello world"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function text(stream: StreamConsumerInput): Promise<string>;

  /**
   * Default export mirroring `node:stream/consumers` named helpers.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Consume stream into an ArrayBuffer. @since 0.0.0-alpha.2 */
    arrayBuffer: typeof arrayBuffer;
    /** Consume stream into a Blob. @since 0.0.0-alpha.2 */
    blob: typeof blob;
    /** Consume stream into a Buffer. @since 0.0.0-alpha.2 */
    buffer: typeof buffer;
    /** Consume stream into a Uint8Array. @since 0.0.0-alpha.2 */
    bytes: typeof bytes;
    /** Consume stream and parse JSON. @since 0.0.0-alpha.2 */
    json: typeof json;
    /** Consume stream and decode UTF-8 text. @since 0.0.0-alpha.2 */
    text: typeof text;
  };
  /**
   * Default export object providing `{ arrayBuffer, blob, buffer, bytes, json, text }`.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
