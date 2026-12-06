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
     * Normalized encoding name used by this decoder.
     *
     * @since 0.0.0-alpha.2
     */
    readonly encoding: string;

    /**
     * Construct a `StringDecoder` for `encoding` (default `"utf8"`).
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
    constructor(encoding?: StringDecoderEncoding | string);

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
    write(buffer: Uint8Array | ArrayBufferView): string;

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
    end(buffer?: Uint8Array | ArrayBufferView): string;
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
