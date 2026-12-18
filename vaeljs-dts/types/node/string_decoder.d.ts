/**
 * Node-compatible incremental multi-byte character decoder (`node:string_decoder`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { Buffer } from "node:buffer";
 * import { StringDecoder } from "node:string_decoder";
 *
 * const decoder = new StringDecoder("utf8");
 * console.log(decoder.write(Buffer.from([0xe2, 0x82]))); // ""
 * console.log(decoder.write(Buffer.from([0xac]))); // "€"
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:string_decoder" {
  /**
   * Supported character encodings for `StringDecoder`.
   *
   * @since 0.0.0-alpha.2
   */
  export type StringDecoderEncoding =
    | "utf8"
    | "utf-8"
    | "utf16le"
    | "utf-16le"
    | "ucs2"
    | "ucs-2"
    | "base64"
    | "base64url"
    | "latin1"
    | "binary"
    | "hex"
    | "ascii";

  /**
   * Stateful byte-to-string decoder preserving incomplete multi-byte sequences
   * across `write()` calls.
   *
   * @since 0.0.0-alpha.2
   */
  export class StringDecoder {
    /**
     * Normalized encoding name used by this decoder. Writable, but
     * assigning to it is only a mirror: it does not change the encoding
     * used for decoding (matching the runtime).
     *
     * @since 0.0.0-alpha.2
     */
    encoding: StringDecoderEncoding;

    /**
     * Pending incomplete-sequence scratch buffer (legacy Node.js surface).
     * A fresh view is returned on each access; the view exposes the full
     * 4-byte pending buffer, so bytes beyond `lastTotal - lastNeed` may be
     * stale leftovers from earlier input. Prefer `write()`/`end()` results.
     *
     * @since Unreleased
     */
    readonly lastChar: Uint8Array;

    /**
     * Bytes still needed to complete the pending multi-byte sequence
     * (legacy Node.js surface).
     *
     * @since Unreleased
     */
    readonly lastNeed: number;

    /**
     * Total expected length of the pending multi-byte sequence
     * (legacy Node.js surface).
     *
     * @since Unreleased
     */
    readonly lastTotal: number;

    /**
     * Construct a `StringDecoder` for `encoding` (default `"utf8"`).
     * `null`, `undefined`, and `""` all select `"utf8"`, matching Node.js.
     * Calling without `new` throws a `TypeError`.
     *
     * @param encoding Character encoding name.
     * @throws {TypeError} with `code = "ERR_UNKNOWN_ENCODING"` when `encoding` is unsupported.
     * @example
     * ```ts
     * import { StringDecoder } from "node:string_decoder";
     *
     * const decoder = new StringDecoder("utf8");
     * console.log(decoder.encoding); // "utf8"
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(encoding?: StringDecoderEncoding | string | null);

    /**
     * Decode `buffer` to a string, retaining any incomplete trailing sequence
     * until the next `write()` or `end()` call.
     *
     * @param buffer Byte buffer or view to decode.
     * @returns Decoded string for all complete characters so far.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     * import { StringDecoder } from "node:string_decoder";
     *
     * const decoder = new StringDecoder("utf8");
     * console.log(decoder.write(Buffer.from([0xe2, 0x82]))); // ""
     * console.log(decoder.write(Buffer.from([0xac]))); // "€"
     * ```
     * @since 0.0.0-alpha.2
     */
    write(buffer: Uint8Array | ArrayBufferView | string): string;

    /**
     * Flush any remaining buffered bytes (and optionally decode a final `buffer`),
     * returning replacement characters for incomplete trailing sequences.
     *
     * @param buffer Optional final byte buffer or view.
     * @returns Remaining decoded string.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     * import { StringDecoder } from "node:string_decoder";
     *
     * const decoder = new StringDecoder("utf8");
     * decoder.write(Buffer.from([0xe2, 0x82]));
     * console.log(decoder.end(Buffer.from([0xac]))); // "€"
     * ```
     * @since 0.0.0-alpha.2
     */
    end(buffer?: Uint8Array | ArrayBufferView | string): string;

    /**
     * Decode `buffer` starting at `offset`, discarding any pending bytes
     * from earlier `write()` calls first (matching Node.js).
     *
     * @param buffer Byte buffer or view (or string) to decode.
     * @param offset Optional start offset (default `0`).
     * @returns Decoded string.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     * import { StringDecoder } from "node:string_decoder";
     *
     * const decoder = new StringDecoder("utf8");
     * console.log(decoder.text(Buffer.from("hello"), 2)); // "llo"
     * ```
     * @since Unreleased
     */
    text(buffer: Uint8Array | ArrayBufferView | string, offset?: number): string;
  }

  /**
   * Default export mirroring `node:string_decoder` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Stateful multi-byte `StringDecoder` class. @since 0.0.0-alpha.2 */
    StringDecoder: typeof StringDecoder;
  };
  /**
   * Default export object providing `{ StringDecoder }`.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
