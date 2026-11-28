/**
 * Node-compatible `Buffer` implementation backed by `Uint8Array`.
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { Buffer } from "node:buffer";
 *
 * const buf = Buffer.from("hello vaeljs", "utf8");
 * console.log(buf.toString("hex"));
 * console.log(buf.toString("base64url"));
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "node:buffer" {
  /**
   * Supported character encodings for `Buffer` string conversions.
   *
   * Supports `"utf8"` / `"utf-8"`, `"utf16le"` / `"ucs2"`, `"hex"`, `"base64"`,
   * `"base64url"` (unpadded), `"latin1"` / `"binary"`, and `"ascii"`.
   *
   * @since 0.0.0-alpha.0
   */
  export type BufferEncoding =
    | "utf8"
    | "utf-8"
    | "utf16le"
    | "ucs2"
    | "hex"
    | "base64"
    | "base64url"
    | "latin1"
    | "binary"
    | "ascii";

  /**
   * Fixed-length sequence of bytes extending `Uint8Array`.
   *
   * Provides Node-compatible static constructors (`from`, `alloc`,
   * `allocUnsafe`, `concat`, `isBuffer`, `isEncoding`, `byteLength`) and
   * instance helpers (`toString`, `toJSON`, `equals`).
   *
   * @example
   * ```ts
   * import { Buffer } from "node:buffer";
   *
   * const a = Buffer.from("vael", "utf8");
   * const b = Buffer.alloc(4, 0x21);
   * const combined = Buffer.concat([a, b]);
   * console.log(combined.toString("utf8")); // "vael!!!!"
   * ```
   *
   * @since 0.0.0-alpha.0
   */
  export interface Buffer extends Uint8Array {
    /**
     * Underlying `ArrayBuffer` backing this `Buffer` instance.
     *
     * @since 0.0.0-alpha.2
     */
    readonly buffer: ArrayBuffer;
    /**
     * Decode bytes `[start, end)` to a string using `encoding` (default `"utf8"`).
     *
     * Negative `start` or `end` indices are resolved relative to `this.length`.
     * Invalid UTF-8 sequences are replaced with `U+FFFD`.
     *
     * @param encoding Output string encoding (default `"utf8"`).
     * @param start Byte offset to begin decoding (default `0`).
     * @param end Byte offset to stop decoding, exclusive (default `this.length`).
     * @returns Encoded string representation of the slice.
     * @throws {TypeError} with `code = "ERR_UNKNOWN_ENCODING"` when `encoding` is unsupported.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.from("hello", "utf8");
     * console.log(buf.toString("base64")); // "aGVsbG8="
     * ```
     * @since 0.0.0-alpha.0
     */
    toString(encoding?: BufferEncoding, start?: number, end?: number): string;
    /**
     * Return a JSON representation `{ type: "Buffer", data: number[] }`.
     *
     * Invoked automatically by `JSON.stringify()`.
     *
     * @returns Plain object with `type: "Buffer"` and byte values in `data`.
     * @since 0.0.0-alpha.0
     */
    toJSON(): { type: "Buffer"; data: number[] };
    /**
     * Return `true` if `this` and `otherBuffer` have identical bytes.
     *
     * @param otherBuffer Other `Buffer` or `Uint8Array` to compare against.
     * @returns `true` if both buffers have the same length and identical byte values.
     * @throws {TypeError} when `otherBuffer` is not a `Uint8Array`.
     * @since 0.0.0-alpha.0
     */
    equals(otherBuffer: Uint8Array): boolean;
    /**
     * Write `string` to `this` at `offset` using `encoding` (default `"utf8"`).
     *
     * @param string String to encode into `this`.
     * @param encoding Character encoding (default `"utf8"`).
     * @returns Number of bytes written.
     * @since 0.0.0-alpha.2
     */
    write(string: string, encoding?: BufferEncoding): number;
    /**
     * Write `string` to `this` starting at `offset` using `encoding`.
     *
     * @param string String to encode into `this`.
     * @param offset Byte offset to begin writing at.
     * @param encoding Character encoding (default `"utf8"`).
     * @returns Number of bytes written.
     * @since 0.0.0-alpha.2
     */
    write(string: string, offset: number, encoding?: BufferEncoding): number;
    /**
     * Write up to `length` bytes of `string` to `this` starting at `offset`.
     *
     * @param string String to encode into `this`.
     * @param offset Byte offset to begin writing at.
     * @param length Maximum number of bytes to write.
     * @param encoding Character encoding (default `"utf8"`).
     * @returns Number of bytes written.
     * @since 0.0.0-alpha.2
     */
    write(string: string, offset: number, length: number, encoding?: BufferEncoding): number;
    /**
     * Copy bytes from `[sourceStart, sourceEnd)` of `this` into `target` at `targetStart`.
     *
     * @param target Destination `Uint8Array` or `Buffer`.
     * @param targetStart Destination start offset (default `0`).
     * @param sourceStart Source start offset (default `0`).
     * @param sourceEnd Source end offset, exclusive (default `this.length`).
     * @returns Number of bytes copied.
     * @since 0.0.0-alpha.2
     */
    copy(
      target: Uint8Array,
      targetStart?: number,
      sourceStart?: number,
      sourceEnd?: number,
    ): number;
    /**
     * Compare `this` with `target` lexicographically by byte value.
     *
     * @param target Target `Uint8Array` or `Buffer` to compare against.
     * @param targetStart Start offset in `target` (default `0`).
     * @param targetEnd End offset in `target` (default `target.length`).
     * @param sourceStart Start offset in `this` (default `0`).
     * @param sourceEnd End offset in `this` (default `this.length`).
     * @returns `-1`, `0`, or `1` indicating sort order.
     * @since 0.0.0-alpha.2
     */
    compare(
      target: Uint8Array,
      targetStart?: number,
      targetEnd?: number,
      sourceStart?: number,
      sourceEnd?: number,
    ): -1 | 0 | 1;
    /**
     * Return the first byte index at which `value` is found in `this`, or `-1`.
     *
     * @param value String, byte integer, or `Uint8Array` sequence to search for.
     * @param byteOffset Starting byte index (default `0`).
     * @param encoding Encoding used when `value` is a string (default `"utf8"`).
     * @returns First matching byte index, or `-1` if not found.
     * @since 0.0.0-alpha.2
     */
    indexOf(
      value: string | number | Uint8Array,
      byteOffset?: number,
      encoding?: BufferEncoding,
    ): number;
    /**
     * Return the last byte index at which `value` is found in `this`, or `-1`.
     *
     * @param value String, byte integer, or `Uint8Array` sequence to search for.
     * @param byteOffset Starting byte index searching backwards (default `this.length - 1`).
     * @param encoding Encoding used when `value` is a string (default `"utf8"`).
     * @returns Last matching byte index, or `-1` if not found.
     * @since 0.0.0-alpha.2
     */
    lastIndexOf(
      value: string | number | Uint8Array,
      byteOffset?: number,
      encoding?: BufferEncoding,
    ): number;
    /**
     * Return `true` if `value` occurs inside `this`.
     *
     * @param value String, byte integer, or `Uint8Array` sequence to search for.
     * @param byteOffset Starting byte index (default `0`).
     * @param encoding Encoding used when `value` is a string (default `"utf8"`).
     * @returns `true` if found, otherwise `false`.
     * @since 0.0.0-alpha.2
     */
    includes(
      value: string | number | Uint8Array,
      byteOffset?: number,
      encoding?: BufferEncoding,
    ): boolean;
    /**
     * Return a new `Buffer` referencing the same memory for `[begin, end)`.
     *
     * @param begin Start offset (default `0`).
     * @param end End offset, exclusive (default `this.length`).
     * @returns Sliced `Buffer` view sharing memory with `this`.
     * @since 0.0.0-alpha.2
     */
    subarray(begin?: number, end?: number): Buffer;
    /**
     * Return a new `Buffer` referencing the same memory for `[start, end)`.
     *
     * @param start Start offset (default `0`).
     * @param end End offset, exclusive (default `this.length`).
     * @returns Sliced `Buffer` view sharing memory with `this`.
     * @since 0.0.0-alpha.2
     */
    slice(start?: number, end?: number): Buffer;
    /**
     * Fill bytes `[offset, end)` of `this` with `value`.
     *
     * @param value Byte value, string pattern, or `Uint8Array` pattern to repeat.
     * @param offset Start offset (default `0`).
     * @param end End offset, exclusive (default `this.length`).
     * @param encoding Encoding used when `value` is a string (default `"utf8"`).
     * @returns `this` for chaining.
     * @since 0.0.0-alpha.2
     */
    fill(
      value: string | number | Uint8Array,
      offset?: number,
      end?: number,
      encoding?: BufferEncoding,
    ): this;
    /** Read an unsigned 8-bit integer at `offset`. @since 0.0.0-alpha.2 */
    readUInt8(offset?: number): number;
    /** Read a signed 8-bit integer at `offset`. @since 0.0.0-alpha.2 */
    readInt8(offset?: number): number;
    /** Read an unsigned big-endian 16-bit integer at `offset`. @since 0.0.0-alpha.2 */
    readUInt16BE(offset?: number): number;
    /** Read an unsigned little-endian 16-bit integer at `offset`. @since 0.0.0-alpha.2 */
    readUInt16LE(offset?: number): number;
    /** Read a signed big-endian 16-bit integer at `offset`. @since 0.0.0-alpha.2 */
    readInt16BE(offset?: number): number;
    /** Read a signed little-endian 16-bit integer at `offset`. @since 0.0.0-alpha.2 */
    readInt16LE(offset?: number): number;
    /** Read an unsigned big-endian 32-bit integer at `offset`. @since 0.0.0-alpha.2 */
    readUInt32BE(offset?: number): number;
    /** Read an unsigned little-endian 32-bit integer at `offset`. @since 0.0.0-alpha.2 */
    readUInt32LE(offset?: number): number;
    /** Read a signed big-endian 32-bit integer at `offset`. @since 0.0.0-alpha.2 */
    readInt32BE(offset?: number): number;
    /** Read a signed little-endian 32-bit integer at `offset`. @since 0.0.0-alpha.2 */
    readInt32LE(offset?: number): number;
    /** Read an unsigned big-endian 64-bit integer as `bigint` at `offset`. @since 0.0.0-alpha.2 */
    readBigUInt64BE(offset?: number): bigint;
    /** Read an unsigned little-endian 64-bit integer as `bigint` at `offset`. @since 0.0.0-alpha.2 */
    readBigUInt64LE(offset?: number): bigint;
    /** Read a signed big-endian 64-bit integer as `bigint` at `offset`. @since 0.0.0-alpha.2 */
    readBigInt64BE(offset?: number): bigint;
    /** Read a signed little-endian 64-bit integer as `bigint` at `offset`. @since 0.0.0-alpha.2 */
    readBigInt64LE(offset?: number): bigint;
    /** Read a big-endian 32-bit IEEE 754 float at `offset`. @since 0.0.0-alpha.2 */
    readFloatBE(offset?: number): number;
    /** Read a little-endian 32-bit IEEE 754 float at `offset`. @since 0.0.0-alpha.2 */
    readFloatLE(offset?: number): number;
    /** Read a big-endian 64-bit IEEE 754 double at `offset`. @since 0.0.0-alpha.2 */
    readDoubleBE(offset?: number): number;
    /** Read a little-endian 64-bit IEEE 754 double at `offset`. @since 0.0.0-alpha.2 */
    readDoubleLE(offset?: number): number;
    /** Write an unsigned 8-bit integer at `offset`. @since 0.0.0-alpha.2 */
    writeUInt8(value: number, offset?: number): number;
    /** Write a signed 8-bit integer at `offset`. @since 0.0.0-alpha.2 */
    writeInt8(value: number, offset?: number): number;
    /** Write an unsigned big-endian 16-bit integer at `offset`. @since 0.0.0-alpha.2 */
    writeUInt16BE(value: number, offset?: number): number;
    /** Write an unsigned little-endian 16-bit integer at `offset`. @since 0.0.0-alpha.2 */
    writeUInt16LE(value: number, offset?: number): number;
    /** Write a signed big-endian 16-bit integer at `offset`. @since 0.0.0-alpha.2 */
    writeInt16BE(value: number, offset?: number): number;
    /** Write a signed little-endian 16-bit integer at `offset`. @since 0.0.0-alpha.2 */
    writeInt16LE(value: number, offset?: number): number;
    /** Write an unsigned big-endian 32-bit integer at `offset`. @since 0.0.0-alpha.2 */
    writeUInt32BE(value: number, offset?: number): number;
    /** Write an unsigned little-endian 32-bit integer at `offset`. @since 0.0.0-alpha.2 */
    writeUInt32LE(value: number, offset?: number): number;
    /** Write a signed big-endian 32-bit integer at `offset`. @since 0.0.0-alpha.2 */
    writeInt32BE(value: number, offset?: number): number;
    /** Write a signed little-endian 32-bit integer at `offset`. @since 0.0.0-alpha.2 */
    writeInt32LE(value: number, offset?: number): number;
    /** Write an unsigned big-endian 64-bit `bigint` at `offset`. @since 0.0.0-alpha.2 */
    writeBigUInt64BE(value: bigint, offset?: number): number;
    /** Write an unsigned little-endian 64-bit `bigint` at `offset`. @since 0.0.0-alpha.2 */
    writeBigUInt64LE(value: bigint, offset?: number): number;
    /** Write a signed big-endian 64-bit `bigint` at `offset`. @since 0.0.0-alpha.2 */
    writeBigInt64BE(value: bigint, offset?: number): number;
    /** Write a signed little-endian 64-bit `bigint` at `offset`. @since 0.0.0-alpha.2 */
    writeBigInt64LE(value: bigint, offset?: number): number;
    /** Write a big-endian 32-bit IEEE 754 float at `offset`. @since 0.0.0-alpha.2 */
    writeFloatBE(value: number, offset?: number): number;
    /** Write a little-endian 32-bit IEEE 754 float at `offset`. @since 0.0.0-alpha.2 */
    writeFloatLE(value: number, offset?: number): number;
    /** Write a big-endian 64-bit IEEE 754 double at `offset`. @since 0.0.0-alpha.2 */
    writeDoubleBE(value: number, offset?: number): number;
    /** Write a little-endian 64-bit IEEE 754 double at `offset`. @since 0.0.0-alpha.2 */
    writeDoubleLE(value: number, offset?: number): number;
    /** Interpret `this` as 16-bit integers and swap byte order in place. @since 0.0.0-alpha.2 */
    swap16(): this;
    /** Interpret `this` as 32-bit integers and swap byte order in place. @since 0.0.0-alpha.2 */
    swap32(): this;
    /** Interpret `this` as 64-bit integers and swap byte order in place. @since 0.0.0-alpha.2 */
    swap64(): this;
  }

  /**
   * Constructor and static helpers for {@link Buffer}.
   *
   * @since 0.0.0-alpha.0
   */
  export interface BufferConstructor {
    /** Allocate a zero-filled `Buffer` of `length` bytes. @since 0.0.0-alpha.0 */
    new (length: number): Buffer;
    /** Create a `Buffer` copied from an array-like or backed by an `ArrayBuffer`. @since 0.0.0-alpha.0 */
    new (array: ArrayLike<number> | ArrayBuffer | SharedArrayBuffer): Buffer;
    /** Create a `Buffer` view over an `ArrayBuffer` or `SharedArrayBuffer`. @since 0.0.0-alpha.0 */
    new (buffer: ArrayBuffer | SharedArrayBuffer, byteOffset?: number, length?: number): Buffer;
    /** Prototype object shared by all `Buffer` instances. @since 0.0.0-alpha.0 */
    readonly prototype: Buffer;
    /**
     * Create a `Buffer` containing the encoded string `value`.
     *
     * Decodes up to 16 MiB of input using `encoding` (default `"utf8"`).
     *
     * @param value String to encode into bytes.
     * @param encoding Character encoding of `value` (default `"utf8"`).
     * @returns Newly allocated `Buffer` containing the decoded bytes.
     * @throws {TypeError} with `code = "ERR_UNKNOWN_ENCODING"` when `encoding` is unsupported, or on malformed encoded input (`hex`, `base64`, `base64url`, `latin1`, `ascii`).
     * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `value` exceeds 16 MiB.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const bytes = Buffer.from("6869", "hex");
     * console.log(bytes.toString("utf8")); // "hi"
     * ```
     * @since 0.0.0-alpha.0
     */
    from(value: string, encoding?: BufferEncoding): Buffer;
    /**
     * Create a `Buffer` view over an `ArrayBuffer` or `SharedArrayBuffer`.
     *
     * Shares memory with the underlying buffer without copying.
     *
     * @param value Backing `ArrayBuffer` or `SharedArrayBuffer`.
     * @param byteOffset Byte offset to start the view at (default `0`).
     * @param length Number of bytes to include in the view (default: to end of buffer).
     * @returns `Buffer` view sharing memory with `value`.
     * @throws {RangeError} when `byteOffset` or `length` is out of bounds for `value`.
     * @since 0.0.0-alpha.0
     */
    from(value: ArrayBuffer | SharedArrayBuffer, byteOffset?: number, length?: number): Buffer;
    /**
     * Create a `Buffer` copied from an array-like or `ArrayBufferView`.
     *
     * @param value Array of byte values, `TypedArray`, or `DataView` to copy.
     * @returns Newly allocated `Buffer` containing a copy of `value`.
     * @throws {TypeError} when `value` is not an array-like object or `ArrayBufferView`.
     * @since 0.0.0-alpha.0
     */
    from(value: ArrayLike<number> | ArrayBufferView): Buffer;
    /**
     * Allocate a zero-filled (or `fill`-initialized) `Buffer` of `size` bytes.
     *
     * @param size Number of bytes to allocate (non-negative integer).
     * @param fill Optional byte value, string, or `Uint8Array` pattern repeated to fill the buffer.
     * @param encoding Encoding used when `fill` is a string (default `"utf8"`).
     * @returns Newly allocated and initialized `Buffer` of length `size`.
     * @throws {RangeError} when `size` is negative or not an integer.
     * @throws {TypeError} with `code = "ERR_UNKNOWN_ENCODING"` when `encoding` is unsupported.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const padded = Buffer.alloc(6, "ab", "utf8");
     * console.log(padded.toString("utf8")); // "ababab"
     * ```
     * @since 0.0.0-alpha.0
     */
    alloc(size: number, fill?: string | number | Uint8Array, encoding?: BufferEncoding): Buffer;
    /**
     * Allocate a `Buffer` of `size` bytes.
     *
     * In `vaeljs`, newly allocated memory is zero-initialized for safety.
     *
     * @param size Number of bytes to allocate (non-negative integer).
     * @returns Newly allocated `Buffer` of length `size`.
     * @throws {RangeError} when `size` is negative or not an integer.
     * @since 0.0.0-alpha.0
     */
    allocUnsafe(size: number): Buffer;
    /**
     * Concatenate an array of `Uint8Array` instances into a new `Buffer`.
     *
     * @param list Array of `Buffer` or `Uint8Array` instances to concatenate.
     * @param totalLength Optional exact byte length of the resulting `Buffer` (truncated or zero-padded if different from the sum).
     * @returns New `Buffer` containing the concatenated bytes.
     * @throws {TypeError} when `list` is not an array or contains a non-`Uint8Array` element.
     * @throws {RangeError} when `totalLength` is negative or not an integer.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const out = Buffer.concat([Buffer.from("foo"), Buffer.from("bar")]);
     * console.log(out.toString("utf8")); // "foobar"
     * ```
     * @since 0.0.0-alpha.0
     */
    concat(list: readonly Uint8Array[], totalLength?: number): Buffer;
    /**
     * Return `true` if `value` is a `Buffer`.
     *
     * @param value Value to inspect.
     * @returns `true` if `value` is an instance of `Buffer`, otherwise `false`.
     * @since 0.0.0-alpha.0
     */
    isBuffer(value: unknown): value is Buffer;
    /**
     * Return `true` if `encoding` is the name of a supported character encoding.
     *
     * @param encoding Encoding name to test.
     * @returns `true` if `encoding` is supported by `Buffer`, otherwise `false`.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.isEncoding("utf8")); // true
     * console.log(Buffer.isEncoding("unknown-enc")); // false
     * ```
     * @since 0.0.0-alpha.0
     */
    isEncoding(encoding: string): encoding is BufferEncoding;
    /**
     * Compare two `Uint8Array` or `Buffer` instances lexicographically by byte value.
     *
     * @param buf1 First buffer to compare.
     * @param buf2 Second buffer to compare.
     * @returns `-1` if `buf1 < buf2`, `1` if `buf1 > buf2`, or `0` if equal.
     * @since 0.0.0-alpha.2
     */
    compare(buf1: Uint8Array, buf2: Uint8Array): -1 | 0 | 1;
    /**
     * Copy `length` elements from `view` starting at `offset` into a newly allocated `Buffer`.
     *
     * @param view Source `ArrayBufferView` (`TypedArray` or `DataView`).
     * @param offset Element offset in `view` to start copying from (default `0`).
     * @param length Number of elements to copy (default: remainder of `view`).
     * @returns Newly allocated `Buffer` containing copied bytes.
     * @since 0.0.0-alpha.2
     */
    copyBytesFrom(view: ArrayBufferView, offset?: number, length?: number): Buffer;
    /**
     * Return the byte length of `value` when encoded with `encoding`.
     *
     * @param value String, `ArrayBufferView`, `ArrayBuffer`, or `SharedArrayBuffer` to measure.
     * @param encoding Encoding applied when `value` is a string (default `"utf8"`).
     * @returns Byte length of `value`.
     * @throws {TypeError} when `value` has an unsupported type or `encoding` is unknown (`ERR_UNKNOWN_ENCODING`).
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.byteLength("€", "utf8")); // 3
     * ```
     * @since 0.0.0-alpha.0
     */
    byteLength(value: string | ArrayBufferView | ArrayBuffer | SharedArrayBuffer, encoding?: BufferEncoding): number;
  }

  /**
   * Options accepted by `new Blob(sources, options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface BlobOptions {
    /** Line-ending handling (`"transparent"` or `"native"`). @since 0.0.0-alpha.2 */
    endings?: "transparent" | "native";
    /** MIME media type string (default `""`). @since 0.0.0-alpha.2 */
    type?: string;
  }

  /**
   * Immutable, raw-data `Blob` container exported by `node:buffer`.
   *
   * @since 0.0.0-alpha.2
   */
  export class Blob {
    /** Total size of the `Blob` in bytes. @since 0.0.0-alpha.2 */
    readonly size: number;
    /** Normalized MIME media type string. @since 0.0.0-alpha.2 */
    readonly type: string;
    /**
     * Construct a `Blob` from `sources`.
     *
     * @param sources Sequence of strings, `ArrayBufferView`s, `ArrayBuffer`s, or `Blob`s.
     * @param options Optional MIME type and line-ending mode.
     * @since 0.0.0-alpha.2
     */
    constructor(
      sources?: readonly (string | ArrayBufferView | ArrayBuffer | Blob)[],
      options?: BlobOptions,
    );
    /** Read blob contents into a new `ArrayBuffer`. @since 0.0.0-alpha.2 */
    arrayBuffer(): Promise<ArrayBuffer>;
    /** Read blob contents into a `Uint8Array`. @since 0.0.0-alpha.2 */
    bytes(): Promise<Uint8Array>;
    /** Decode blob contents as a UTF-8 string. @since 0.0.0-alpha.2 */
    text(): Promise<string>;
    /** Return a new `Blob` containing bytes `[start, end)`. @since 0.0.0-alpha.2 */
    slice(start?: number, end?: number, contentType?: string): Blob;
  }

  /**
   * Buffer size limits exposed on `buffer.constants`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface BufferConstants {
    /** Maximum allowed `Buffer` byte length. @since 0.0.0-alpha.2 */
    readonly MAX_LENGTH: number;
    /** Maximum allowed string length in characters. @since 0.0.0-alpha.2 */
    readonly MAX_STRING_LENGTH: number;
  }

  /**
   * Fixed-length byte buffer constructor extending `Uint8Array`.
   *
   * @since 0.0.0-alpha.0
   */
  export const Buffer: BufferConstructor;
  /**
   * Decode a base64-encoded ASCII string into a binary string.
   *
   * @param data Base64-encoded string.
   * @returns Decoded binary string (one character per byte).
   * @since 0.0.0-alpha.2
   */
  export function atob(data: string): string;
  /**
   * Encode a binary string (bytes `0..=255`) as base64.
   *
   * @param data Binary string to encode.
   * @returns Base64-encoded ASCII string.
   * @since 0.0.0-alpha.2
   */
  export function btoa(data: string): string;
  /**
   * Return `true` if `input` contains only valid UTF-8 byte sequences.
   *
   * @param input Byte buffer or view to validate.
   * @returns `true` if valid UTF-8, otherwise `false`.
   * @since 0.0.0-alpha.2
   */
  export function isUtf8(input: ArrayBufferView | ArrayBuffer): boolean;
  /**
   * Return `true` if `input` contains only 7-bit ASCII bytes (`0x00..=0x7F`).
   *
   * @param input Byte buffer or view to validate.
   * @returns `true` if all bytes are ASCII, otherwise `false`.
   * @since 0.0.0-alpha.2
   */
  export function isAscii(input: ArrayBufferView | ArrayBuffer): boolean;
  /**
   * Buffer size limit constants.
   *
   * @since 0.0.0-alpha.2
   */
  export const constants: BufferConstants;

  /**
   * Default export mirroring `node:buffer` named exports.
   *
   * @since 0.0.0-alpha.0
   */
  const _default: {
    /** The `Buffer` class constructor. @since 0.0.0-alpha.0 */
    Buffer: typeof Buffer;
    /** Immutable `Blob` class. @since 0.0.0-alpha.2 */
    Blob: typeof Blob;
    /** Decode a base64-encoded string. @since 0.0.0-alpha.2 */
    atob: typeof atob;
    /** Encode a binary string as base64. @since 0.0.0-alpha.2 */
    btoa: typeof btoa;
    /** Validate UTF-8 byte sequence. @since 0.0.0-alpha.2 */
    isUtf8: typeof isUtf8;
    /** Validate 7-bit ASCII byte sequence. @since 0.0.0-alpha.2 */
    isAscii: typeof isAscii;
    /** Buffer limit constants. @since 0.0.0-alpha.2 */
    readonly constants: BufferConstants;
  };
  /**
   * Default export object providing `{ Buffer, Blob, atob, btoa, isUtf8, isAscii, constants }`.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
