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
   * Encodings accepted by `transcode()` for source and target: only the
   * string-conversion encodings (`"hex"`/`"base64"`/`"base64url"` are
   * rejected at runtime with `U_ILLEGAL_ARGUMENT_ERROR`).
   *
   * @since Unreleased
   */
  export type TranscodeEncoding =
    | "ascii"
    | "utf8"
    | "utf-8"
    | "utf16le"
    | "utf-16le"
    | "ucs2"
    | "ucs-2"
    | "latin1"
    | "binary";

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
  // @ts-expect-error Buffer#slice shares the backing store (Buffer<TArrayBuffer>), unlike Uint8Array#slice which copies to a new ArrayBuffer.
  export interface Buffer<TArrayBuffer extends ArrayBufferLike = ArrayBufferLike>
    extends Uint8Array<TArrayBuffer> {
    /**
     * Underlying `ArrayBuffer` backing this `Buffer` instance.
     *
     * @since 0.0.0-alpha.2
     */
    readonly buffer: TArrayBuffer;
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
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.from([1, 2, 3]);
     * console.log(buf.toJSON()); // { type: "Buffer", data: [1, 2, 3] }
     * ```
     * @since 0.0.0-alpha.0
     */
    toJSON(): { type: "Buffer"; data: number[] };
    /**
     * Return `true` if `this` and `otherBuffer` have identical bytes.
     *
     * @param otherBuffer Other `Buffer` or `Uint8Array` to compare against.
     * @returns `true` if both buffers have the same length and identical byte values.
     * @throws {TypeError} when `otherBuffer` is not a `Uint8Array`.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const a = Buffer.from("abc");
     * const b = Buffer.from([97, 98, 99]);
     * console.log(a.equals(b)); // true
     * ```
     * @since 0.0.0-alpha.0
     */
    equals(otherBuffer: Uint8Array): boolean;
    /**
     * Write `string` to `this` at `offset` using `encoding` (default `"utf8"`).
     *
     * @param string String to encode into `this`.
     * @param encoding Character encoding (default `"utf8"`).
     * @returns Number of bytes written.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(16);
     * const n = buf.write("hello", "utf8");
     * console.log(buf.subarray(0, n).toString("utf8")); // "hello"
     * ```
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(10);
     * buf.write("abc", 2, "utf8");
     * buf.write("xyz", 5, 2, "ascii");
     * console.log(buf.subarray(2, 7).toString("utf8")); // "abcxy"
     * ```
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
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const src = Buffer.from("abcdef");
     * const dst = Buffer.alloc(4);
     * src.copy(dst, 0, 2, 6);
     * console.log(dst.toString("utf8")); // "cdef"
     * ```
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
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const a = Buffer.from("abc");
     * const b = Buffer.from("abd");
     * console.log(a.compare(b)); // -1
     * ```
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
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.from("vaeljs-runtime");
     * console.log(buf.indexOf("runtime")); // 7
     * ```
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
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.from("foo-bar-foo");
     * console.log(buf.lastIndexOf("foo")); // 8
     * ```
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
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.from("hello vaeljs");
     * console.log(buf.includes("vaeljs")); // true
     * ```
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
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.from("abcdef");
     * console.log(buf.subarray(1, 4).toString("utf8")); // "bcd"
     * ```
     * @since 0.0.0-alpha.2
     */
    subarray(begin?: number, end?: number): Buffer<TArrayBuffer>;
    /**
     * Return a new `Buffer` referencing the same memory for `[start, end)`.
     *
     * @param start Start offset (default `0`).
     * @param end End offset, exclusive (default `this.length`).
     * @returns Sliced `Buffer` view sharing memory with `this`.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.from("abcdef");
     * console.log(buf.slice(0, 3).toString("utf8")); // "abc"
     * ```
     * @since 0.0.0-alpha.2
     */
    slice(start?: number, end?: number): Buffer<TArrayBuffer>;
    /**
     * Fill bytes `[offset, end)` of `this` with `value`.
     *
     * @param value Byte value, string pattern, or `Uint8Array` pattern to repeat.
     * @param offset Start offset (default `0`).
     * @param end End offset, exclusive (default `this.length`).
     * @param encoding Encoding used when `value` is a string (default `"utf8"`).
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(6).fill("xy", 0, 6, "utf8");
     * console.log(buf.toString("utf8")); // "xyxyxy"
     * ```
     * @since 0.0.0-alpha.2
     */
    fill(
      value: string | number | Uint8Array,
      offset?: number,
      end?: number,
      encoding?: BufferEncoding,
    ): this;
    /**
     * Read an unsigned 8-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([0xfe]).readUInt8(0)); // 254
     * ```
     * @since 0.0.0-alpha.2
     */
    readUInt8(offset?: number): number;
    /**
     * Read a signed 8-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([0xfe]).readInt8(0)); // -2
     * ```
     * @since 0.0.0-alpha.2
     */
    readInt8(offset?: number): number;
    /**
     * Read an unsigned little-endian integer of `byteLength` bytes (1–6) at `offset`.
     *
     * @param offset Byte offset to read from.
     * @param byteLength Number of bytes to read (1–6).
     * @returns Unsigned integer value.
     * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `byteLength` is not an integer in 1–6 or `offset` is out of bounds.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([1, 2, 3]).readUIntLE(0, 3)); // 197121
     * ```
     * @since Unreleased
     */
    readUIntLE(offset: number, byteLength: number): number;
    /**
     * Alias of {@link Buffer.readUIntLE} with lowercase `Uint` casing.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([1, 2, 3]).readUintLE(0, 3)); // 197121
     * ```
     * @since Unreleased
     */
    readUintLE(offset: number, byteLength: number): number;
    /**
     * Read an unsigned big-endian integer of `byteLength` bytes (1–6) at `offset`.
     *
     * @param offset Byte offset to read from.
     * @param byteLength Number of bytes to read (1–6).
     * @returns Unsigned integer value.
     * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `byteLength` is not an integer in 1–6 or `offset` is out of bounds.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([1, 2, 3]).readUIntBE(0, 3)); // 66051
     * ```
     * @since Unreleased
     */
    readUIntBE(offset: number, byteLength: number): number;
    /**
     * Alias of {@link Buffer.readUIntBE} with lowercase `Uint` casing.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([1, 2, 3]).readUintBE(0, 3)); // 66051
     * ```
     * @since Unreleased
     */
    readUintBE(offset: number, byteLength: number): number;
    /**
     * Read a signed little-endian integer of `byteLength` bytes (1–6) at `offset` (sign-extended).
     *
     * @param offset Byte offset to read from.
     * @param byteLength Number of bytes to read (1–6).
     * @returns Signed integer value.
     * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `byteLength` is not an integer in 1–6 or `offset` is out of bounds.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([0xff, 0xff]).readIntLE(0, 2)); // -1
     * ```
     * @since Unreleased
     */
    readIntLE(offset: number, byteLength: number): number;
    /**
     * Read a signed big-endian integer of `byteLength` bytes (1–6) at `offset` (sign-extended).
     *
     * @param offset Byte offset to read from.
     * @param byteLength Number of bytes to read (1–6).
     * @returns Signed integer value.
     * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `byteLength` is not an integer in 1–6 or `offset` is out of bounds.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([0xff, 0xff]).readIntBE(0, 2)); // -1
     * ```
     * @since Unreleased
     */
    readIntBE(offset: number, byteLength: number): number;
    /**
     * Read an unsigned big-endian 16-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([0x12, 0x34]).readUInt16BE(0)); // 0x1234
     * ```
     * @since 0.0.0-alpha.2
     */
    readUInt16BE(offset?: number): number;
    /**
     * Read an unsigned little-endian 16-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([0x34, 0x12]).readUInt16LE(0)); // 0x1234
     * ```
     * @since 0.0.0-alpha.2
     */
    readUInt16LE(offset?: number): number;
    /**
     * Read a signed big-endian 16-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([0xff, 0xfe]).readInt16BE(0)); // -2
     * ```
     * @since 0.0.0-alpha.2
     */
    readInt16BE(offset?: number): number;
    /**
     * Read a signed little-endian 16-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([0xfe, 0xff]).readInt16LE(0)); // -2
     * ```
     * @since 0.0.0-alpha.2
     */
    readInt16LE(offset?: number): number;
    /**
     * Read an unsigned big-endian 32-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([0x00, 0x01, 0x00, 0x00]).readUInt32BE(0)); // 65536
     * ```
     * @since 0.0.0-alpha.2
     */
    readUInt32BE(offset?: number): number;
    /**
     * Read an unsigned little-endian 32-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([0x00, 0x00, 0x01, 0x00]).readUInt32LE(0)); // 65536
     * ```
     * @since 0.0.0-alpha.2
     */
    readUInt32LE(offset?: number): number;
    /**
     * Read a signed big-endian 32-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([0xff, 0xff, 0xff, 0xff]).readInt32BE(0)); // -1
     * ```
     * @since 0.0.0-alpha.2
     */
    readInt32BE(offset?: number): number;
    /**
     * Read a signed little-endian 32-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.from([0xff, 0xff, 0xff, 0xff]).readInt32LE(0)); // -1
     * ```
     * @since 0.0.0-alpha.2
     */
    readInt32LE(offset?: number): number;
    /**
     * Read an unsigned big-endian 64-bit integer as `bigint` at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.from([0, 0, 0, 0, 0, 0, 0, 42]);
     * console.log(buf.readBigUInt64BE(0)); // 42n
     * ```
     * @since 0.0.0-alpha.2
     */
    readBigUInt64BE(offset?: number): bigint;
    /**
     * Read an unsigned little-endian 64-bit integer as `bigint` at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.from([42, 0, 0, 0, 0, 0, 0, 0]);
     * console.log(buf.readBigUInt64LE(0)); // 42n
     * ```
     * @since 0.0.0-alpha.2
     */
    readBigUInt64LE(offset?: number): bigint;
    /**
     * Read a signed big-endian 64-bit integer as `bigint` at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(8, 0xff);
     * console.log(buf.readBigInt64BE(0)); // -1n
     * ```
     * @since 0.0.0-alpha.2
     */
    readBigInt64BE(offset?: number): bigint;
    /**
     * Read a signed little-endian 64-bit integer as `bigint` at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(8, 0xff);
     * console.log(buf.readBigInt64LE(0)); // -1n
     * ```
     * @since 0.0.0-alpha.2
     */
    readBigInt64LE(offset?: number): bigint;
    /**
     * Read a big-endian 32-bit IEEE 754 float at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(4);
     * buf.writeFloatBE(1.5, 0);
     * console.log(buf.readFloatBE(0)); // 1.5
     * ```
     * @since 0.0.0-alpha.2
     */
    readFloatBE(offset?: number): number;
    /**
     * Read a little-endian 32-bit IEEE 754 float at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(4);
     * buf.writeFloatLE(1.5, 0);
     * console.log(buf.readFloatLE(0)); // 1.5
     * ```
     * @since 0.0.0-alpha.2
     */
    readFloatLE(offset?: number): number;
    /**
     * Read a big-endian 64-bit IEEE 754 double at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(8);
     * buf.writeDoubleBE(3.14, 0);
     * console.log(buf.readDoubleBE(0)); // 3.14
     * ```
     * @since 0.0.0-alpha.2
     */
    readDoubleBE(offset?: number): number;
    /**
     * Read a little-endian 64-bit IEEE 754 double at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(8);
     * buf.writeDoubleLE(3.14, 0);
     * console.log(buf.readDoubleLE(0)); // 3.14
     * ```
     * @since 0.0.0-alpha.2
     */
    readDoubleLE(offset?: number): number;
    /**
     * Write an unsigned 8-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(2);
     * buf.writeUInt8(255, 0);
     * console.log(buf[0]); // 255
     * ```
     * @since 0.0.0-alpha.2
     */
    writeUInt8(value: number, offset?: number): number;
    /**
     * Write a signed 8-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(1);
     * buf.writeInt8(-5, 0);
     * console.log(buf.readInt8(0)); // -5
     * ```
     * @since 0.0.0-alpha.2
     */
    writeInt8(value: number, offset?: number): number;
    /**
     * Write an unsigned big-endian 16-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(2);
     * buf.writeUInt16BE(0x1234, 0);
     * console.log(buf.toString("hex")); // "1234"
     * ```
     * @since 0.0.0-alpha.2
     */
    writeUInt16BE(value: number, offset?: number): number;
    /**
     * Write an unsigned little-endian 16-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(2);
     * buf.writeUInt16LE(0x1234, 0);
     * console.log(buf.toString("hex")); // "3412"
     * ```
     * @since 0.0.0-alpha.2
     */
    writeUInt16LE(value: number, offset?: number): number;
    /**
     * Write a signed big-endian 16-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(2);
     * buf.writeInt16BE(-2, 0);
     * console.log(buf.readInt16BE(0)); // -2
     * ```
     * @since 0.0.0-alpha.2
     */
    writeInt16BE(value: number, offset?: number): number;
    /**
     * Write a signed little-endian 16-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(2);
     * buf.writeInt16LE(-2, 0);
     * console.log(buf.readInt16LE(0)); // -2
     * ```
     * @since 0.0.0-alpha.2
     */
    writeInt16LE(value: number, offset?: number): number;
    /**
     * Write an unsigned big-endian 32-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(4);
     * buf.writeUInt32BE(0x01020304, 0);
     * console.log(buf.toString("hex")); // "01020304"
     * ```
     * @since 0.0.0-alpha.2
     */
    writeUInt32BE(value: number, offset?: number): number;
    /**
     * Write an unsigned little-endian 32-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(4);
     * buf.writeUInt32LE(0x01020304, 0);
     * console.log(buf.toString("hex")); // "04030201"
     * ```
     * @since 0.0.0-alpha.2
     */
    writeUInt32LE(value: number, offset?: number): number;
    /**
     * Write a signed big-endian 32-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(4);
     * buf.writeInt32BE(-100, 0);
     * console.log(buf.readInt32BE(0)); // -100
     * ```
     * @since 0.0.0-alpha.2
     */
    writeInt32BE(value: number, offset?: number): number;
    /**
     * Write a signed little-endian 32-bit integer at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(4);
     * buf.writeInt32LE(-100, 0);
     * console.log(buf.readInt32LE(0)); // -100
     * ```
     * @since 0.0.0-alpha.2
     */
    writeInt32LE(value: number, offset?: number): number;
    /**
     * Write an unsigned big-endian 64-bit `bigint` at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(8);
     * buf.writeBigUInt64BE(42n, 0);
     * console.log(buf.readBigUInt64BE(0)); // 42n
     * ```
     * @since 0.0.0-alpha.2
     */
    writeBigUInt64BE(value: bigint, offset?: number): number;
    /**
     * Write an unsigned little-endian 64-bit `bigint` at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(8);
     * buf.writeBigUInt64LE(42n, 0);
     * console.log(buf.readBigUInt64LE(0)); // 42n
     * ```
     * @since 0.0.0-alpha.2
     */
    writeBigUInt64LE(value: bigint, offset?: number): number;
    /**
     * Write a signed big-endian 64-bit `bigint` at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(8);
     * buf.writeBigInt64BE(-42n, 0);
     * console.log(buf.readBigInt64BE(0)); // -42n
     * ```
     * @since 0.0.0-alpha.2
     */
    writeBigInt64BE(value: bigint, offset?: number): number;
    /**
     * Write a signed little-endian 64-bit `bigint` at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(8);
     * buf.writeBigInt64LE(-42n, 0);
     * console.log(buf.readBigInt64LE(0)); // -42n
     * ```
     * @since 0.0.0-alpha.2
     */
    writeBigInt64LE(value: bigint, offset?: number): number;
    /**
     * Write an unsigned little-endian integer of `byteLength` bytes (1–6) at `offset`.
     *
     * @param value Unsigned integer (range-checked for `byteLength`).
     * @param offset Byte offset to write at.
     * @param byteLength Number of bytes to write (1–6).
     * @returns `offset + byteLength`.
     * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `value` or `byteLength` is out of range.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(3);
     * buf.writeUIntLE(0xffffff, 0, 3);
     * console.log(Array.from(buf)); // [255, 255, 255]
     * ```
     * @since Unreleased
     */
    writeUIntLE(value: number, offset: number, byteLength: number): number;
    /**
     * Alias of {@link Buffer.writeUIntLE} with lowercase `Uint` casing.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(3);
     * buf.writeUintLE(0xffffff, 0, 3);
     * console.log(Array.from(buf)); // [255, 255, 255]
     * ```
     * @since Unreleased
     */
    writeUintLE(value: number, offset: number, byteLength: number): number;
    /**
     * Write an unsigned big-endian integer of `byteLength` bytes (1–6) at `offset`.
     *
     * @param value Unsigned integer (range-checked for `byteLength`).
     * @param offset Byte offset to write at.
     * @param byteLength Number of bytes to write (1–6).
     * @returns `offset + byteLength`.
     * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `value` or `byteLength` is out of range.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(3);
     * buf.writeUIntBE(0xffffff, 0, 3);
     * console.log(Array.from(buf)); // [255, 255, 255]
     * ```
     * @since Unreleased
     */
    writeUIntBE(value: number, offset: number, byteLength: number): number;
    /**
     * Alias of {@link Buffer.writeUIntBE} with lowercase `Uint` casing.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(3);
     * buf.writeUintBE(0xffffff, 0, 3);
     * console.log(Array.from(buf)); // [255, 255, 255]
     * ```
     * @since Unreleased
     */
    writeUintBE(value: number, offset: number, byteLength: number): number;
    /**
     * Write a signed little-endian integer of `byteLength` bytes (1–6) at `offset`.
     *
     * @param value Signed integer (range-checked for `byteLength`).
     * @param offset Byte offset to write at.
     * @param byteLength Number of bytes to write (1–6).
     * @returns `offset + byteLength`.
     * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `value` or `byteLength` is out of range.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(3);
     * buf.writeIntLE(-2, 0, 3);
     * console.log(buf.readIntLE(0, 3)); // -2
     * ```
     * @since Unreleased
     */
    writeIntLE(value: number, offset: number, byteLength: number): number;
    /**
     * Write a signed big-endian integer of `byteLength` bytes (1–6) at `offset`.
     *
     * @param value Signed integer (range-checked for `byteLength`).
     * @param offset Byte offset to write at.
     * @param byteLength Number of bytes to write (1–6).
     * @returns `offset + byteLength`.
     * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `value` or `byteLength` is out of range.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(3);
     * buf.writeIntBE(-2, 0, 3);
     * console.log(buf.readIntBE(0, 3)); // -2
     * ```
     * @since Unreleased
     */
    writeIntBE(value: number, offset: number, byteLength: number): number;
    /**
     * Write a big-endian 32-bit IEEE 754 float at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(4);
     * buf.writeFloatBE(2.5, 0);
     * console.log(buf.readFloatBE(0)); // 2.5
     * ```
     * @since 0.0.0-alpha.2
     */
    writeFloatBE(value: number, offset?: number): number;
    /**
     * Write a little-endian 32-bit IEEE 754 float at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(4);
     * buf.writeFloatLE(2.5, 0);
     * console.log(buf.readFloatLE(0)); // 2.5
     * ```
     * @since 0.0.0-alpha.2
     */
    writeFloatLE(value: number, offset?: number): number;
    /**
     * Write a big-endian 64-bit IEEE 754 double at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(8);
     * buf.writeDoubleBE(6.25, 0);
     * console.log(buf.readDoubleBE(0)); // 6.25
     * ```
     * @since 0.0.0-alpha.2
     */
    writeDoubleBE(value: number, offset?: number): number;
    /**
     * Write a little-endian 64-bit IEEE 754 double at `offset`.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.alloc(8);
     * buf.writeDoubleLE(6.25, 0);
     * console.log(buf.readDoubleLE(0)); // 6.25
     * ```
     * @since 0.0.0-alpha.2
     */
    writeDoubleLE(value: number, offset?: number): number;
    /**
     * Interpret `this` as 16-bit integers and swap byte order in place.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.from([0x01, 0x02, 0x03, 0x04]).swap16();
     * console.log(buf.toString("hex")); // "02010403"
     * ```
     * @since 0.0.0-alpha.2
     */
    swap16(): this;
    /**
     * Interpret `this` as 32-bit integers and swap byte order in place.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.from([0x01, 0x02, 0x03, 0x04]).swap32();
     * console.log(buf.toString("hex")); // "04030201"
     * ```
     * @since 0.0.0-alpha.2
     */
    swap32(): this;
    /**
     * Interpret `this` as 64-bit integers and swap byte order in place.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = Buffer.from([1, 2, 3, 4, 5, 6, 7, 8]).swap64();
     * console.log(buf[0], buf[7]); // 8, 1
     * ```
     * @since 0.0.0-alpha.2
     */
    swap64(): this;
  }

  /**
   * Constructor and static helpers for {@link Buffer}.
   *
   * @since 0.0.0-alpha.0
   */
  export interface BufferConstructor {
    /**
     * Allocate a zero-filled `Buffer` of `length` bytes.
     *
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const buf = new Buffer(8);
     * console.log(buf.length); // 8
     * ```
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const ab = new ArrayBuffer(8);
     * const view = new Buffer(ab, 2, 4);
     * console.log(view.length); // 4
     * ```
     * @since 0.0.0-alpha.0
     */
    new (length: number): Buffer;
    /** Create a `Buffer` copied from an array-like or backed by an `ArrayBuffer`. @since 0.0.0-alpha.0 */
    new (array: ArrayLike<number> | ArrayBuffer | SharedArrayBuffer): Buffer;
    /** Create a `Buffer` view over an `ArrayBuffer` or `SharedArrayBuffer`. @since 0.0.0-alpha.0 */
    new (buffer: ArrayBuffer | SharedArrayBuffer, byteOffset?: number, length?: number): Buffer;
    /**
     * Allocate or decode a `Buffer` without `new`.
     *
     * Available in both `vjs` and `vjs-lite`, including `wasm32`. Legacy
     * `Buffer(string)`, `Buffer(size)`, `Buffer(array)`, and `Buffer(uint8Array)`
     * calls return a real `Buffer` instance.
     *
     * @param value Size, string, array, typed array, or `ArrayBuffer`.
     * @param encodingOrOffset Encoding for strings, or byte offset for array buffers.
     * @param length Byte length when viewing an `ArrayBuffer`.
     * @returns A `Buffer` that is also a `Uint8Array`.
     * @throws {TypeError} when `value` is not a supported Buffer argument.
     * @throws {RangeError} when a numeric size is negative or not an integer.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const text = Buffer("hi");
     * const sized = Buffer(4);
     * console.log(text.toString(), sized.length);
     * ```
     * @since 0.0.0-alpha.12
     */
    (value: string | number | ArrayLike<number> | ArrayBuffer | Uint8Array, encodingOrOffset?: string | number, length?: number): Buffer;
    /** Prototype object shared by all `Buffer` instances. @since 0.0.0-alpha.0 */
    readonly prototype: Buffer;
    /**
     * Size in bytes of the slab used by `Buffer.allocUnsafe` for small
     * allocations (default `65536`, matching Node.js). Assigning a new
     * positive integer up to the 16 MiB ceiling (`16777216`) changes
     * the slab size for subsequent `allocUnsafe` allocations; any
     * other assigned value is ignored by the allocator, which falls
     * back to the default `65536`-byte slab. Only `allocUnsafe` draws
     * from this shared pool. By contrast, `Buffer.from(arrayBuffer, ...)`
     * creates a view aliasing the given `ArrayBuffer` (it shares memory
     * with it and copies nothing), whereas the allocating
     * `Buffer.from(...)` overloads (string, array, TypedArray),
     * `Buffer.concat`, and `Buffer.alloc` always use independent,
     * unpooled backing stores, so their `.buffer` never exposes a
     * shared slab.
     *
     * @since Unreleased
     */
    poolSize: number;
    /**
     * Create a `Buffer` containing the encoded string `value`.
     *
     * Decodes `value` using `encoding` (default `"utf8"`). Base64 decoding
     * is lenient like Node.js (invalid characters ignored, both alphabets
     * accepted); hex decoding remains strict (documented policy divergence).
     *
     * @param value String to encode into bytes.
     * @param encoding Character encoding of `value` (default `"utf8"`).
     * @returns Newly allocated `Buffer` containing the decoded bytes.
     * @throws {TypeError} with `code = "ERR_UNKNOWN_ENCODING"` when `encoding` is unsupported, or on malformed hex input (strict hex policy).
     * @throws {RangeError} with `code = "ERR_OUT_OF_RANGE"` when `value` exceeds the maximum string length.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const bytes = Buffer.from("6869", "hex");
     * console.log(bytes.toString("utf8")); // "hi"
     * ```
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const ab = new Uint8Array([10, 20, 30, 40]).buffer;
     * const view = Buffer.from(ab, 1, 2);
     * console.log(view[0], view[1]); // 20, 30
     * ```
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const copied = Buffer.from([0x76, 0x61, 0x65, 0x6c]);
     * console.log(copied.toString("utf8")); // "vael"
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
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const scratch = Buffer.allocUnsafe(16);
     * console.log(scratch.length); // 16
     * ```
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
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.isBuffer(Buffer.from("hi"))); // true
     * console.log(Buffer.isBuffer(new Uint8Array(2))); // false
     * ```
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
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * console.log(Buffer.compare(Buffer.from("a"), Buffer.from("b"))); // -1
     * ```
     * @since 0.0.0-alpha.2
     */
    compare(buf1: Uint8Array, buf2: Uint8Array): -1 | 0 | 1;
    /**
     * Copy `length` elements from `view` starting at `offset` into a newly allocated `Buffer`.
     *
     * @param view Source `TypedArray` (`DataView` is not accepted, matching the runtime).
     * @param offset Element offset in `view` to start copying from (default `0`).
     * @param length Number of elements to copy (default: remainder of `view`).
     * @returns Newly allocated `Buffer` containing copied bytes.
     * @example
     * ```ts
     * import { Buffer } from "node:buffer";
     *
     * const u16 = new Uint16Array([0x0102, 0x0304, 0x0506]);
     * const buf = Buffer.copyBytesFrom(u16, 1, 2);
     * console.log(buf.byteLength); // 4
     * ```
     * @since 0.0.0-alpha.2
     */
    copyBytesFrom(
      view:
        | Int8Array
        | Uint8Array
        | Uint8ClampedArray
        | Int16Array
        | Uint16Array
        | Int32Array
        | Uint32Array
        | Float32Array
        | Float64Array
        | BigInt64Array
        | BigUint64Array,
      offset?: number,
      length?: number,
    ): Buffer;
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
   * A single part accepted by `Blob`/`File` constructors: binary data
   * (buffer, view, or another `Blob`) or text.
   *
   * @since Unreleased
   */
  export type BlobPart = string | ArrayBufferView | ArrayBuffer | Blob;

  /**
   * Options accepted by `new Blob(sources, options)`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface BlobOptions {
    /**
     * Line-ending handling for string parts: `"native"` converts `\r\n` and
     * `\r` to `\n` (POSIX line endings); `"transparent"` (default) preserves
     * the source bytes. Non-string parts are never converted.
     *
     * @since 0.0.0-alpha.2
     */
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
     * @example
     * ```ts
     * import { Blob } from "node:buffer";
     *
     * const blob = new Blob(["hello ", "vaeljs"], { type: "text/plain" });
     * console.log(blob.size, blob.type); // 12, "text/plain"
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(sources?: Iterable<BlobPart>, options?: BlobOptions);
    /**
     * Read blob contents into a new `ArrayBuffer`.
     *
     * @example
     * ```ts
     * import { Blob } from "node:buffer";
     *
     * const blob = new Blob(["abc"]);
     * const ab = await blob.arrayBuffer();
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
     * import { Blob } from "node:buffer";
     *
     * const blob = new Blob(["abc"]);
     * const bytes = await blob.bytes();
     * console.log(bytes[0]); // 97
     * ```
     * @since 0.0.0-alpha.2
     */
    bytes(): Promise<Uint8Array>;
    /**
     * Decode blob contents as a UTF-8 string.
     *
     * @example
     * ```ts
     * import { Blob } from "node:buffer";
     *
     * const blob = new Blob(["hello"]);
     * console.log(await blob.text()); // "hello"
     * ```
     * @since 0.0.0-alpha.2
     */
    text(): Promise<string>;
    /**
     * Return a new `Blob` containing bytes `[start, end)`.
     *
     * @example
     * ```ts
     * import { Blob } from "node:buffer";
     *
     * const blob = new Blob(["hello world"], { type: "text/plain" });
     * const sub = blob.slice(0, 5, "text/plain");
     * console.log(await sub.text()); // "hello"
     * ```
     * @since 0.0.0-alpha.2
     */
    slice(start?: number, end?: number, contentType?: string): Blob;
    /**
     * Stream the `Blob` contents as a `ReadableStream<Uint8Array>`.
     *
     * @example
     * ```ts
     * import { Blob } from "node:buffer";
     *
     * const blob = new Blob(["hello"]);
     * const reader = blob.stream().getReader();
     * console.log((await reader.read()).done);
     * ```
     * @since 0.0.0-alpha.14
     */
    stream(): import("node:stream/web").ReadableStream<Uint8Array>;
  }

  /**
   * File metadata plus read-only byte content, extending `Blob`.
   *
   * `node:buffer`'s `File` is the same constructor as the global `File`
   * (matching Node.js).
   *
   * @since Unreleased
   */
  export class File extends Blob {
    /** File name. @since Unreleased */
    readonly name: string;
    /** Milliseconds since the Unix epoch of last modification. @since Unreleased */
    readonly lastModified: number;
    /**
     * Create a `File` from `fileBits`.
     *
     * @param fileBits Sequence of strings, `ArrayBufferView`s, `ArrayBuffer`s, or `Blob`s.
     * @param fileName File name.
     * @param options Optional `type` (MIME), `endings`, and `lastModified` (milliseconds since epoch).
     * @example
     * ```ts
     * import { File } from "node:buffer";
     *
     * const file = new File(["hello"], "hello.txt", { type: "text/plain" });
     * console.log(file.name, file.size); // "hello.txt" 5
     * ```
     * @since Unreleased
     */
    constructor(
      fileBits: Iterable<BlobPart>,
      fileName: string,
      options?: BlobOptions & { lastModified?: number },
    );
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
   * Legacy constructor signature for deprecated `SlowBuffer`.
   *
   * @since 0.0.0-alpha.14
   */
  export interface SlowBufferConstructor {
    /**
     * Construct a legacy `SlowBuffer` instance sharing `Buffer.prototype`.
     *
     * @example
     * ```ts
     * import { SlowBuffer } from "node:buffer";
     *
     * const buf = new SlowBuffer(16);
     * console.log(buf.length);
     * ```
     * @since 0.0.0-alpha.14
     */
    new (size: number): Buffer;
    /**
     * Allocate a `Buffer` via `SlowBuffer(size)` without `new`.
     *
     * @example
     * ```ts
     * import { SlowBuffer } from "node:buffer";
     *
     * const buf = SlowBuffer(8);
     * console.log(buf instanceof Buffer);
     * ```
     * @since 0.0.0-alpha.14
     */
    (size: number): Buffer;
    readonly prototype: Buffer;
  }

  /**
   * Deprecated unpooled buffer constructor sharing `Buffer.prototype`.
   *
   * @since 0.0.0-alpha.14
   */
  export const SlowBuffer: SlowBufferConstructor;
  /**
   * Decode a base64-encoded ASCII string into a binary string.
   *
   * @param data Base64-encoded string.
   * @returns Decoded binary string (one character per byte).
   * @example
   * ```ts
   * import { atob } from "node:buffer";
   *
   * console.log(atob("dmFlbGpz")); // "vaeljs"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function atob(data: string): string;
  /**
   * Encode a binary string (bytes `0..=255`) as base64.
   *
   * @param data Binary string to encode.
   * @returns Base64-encoded ASCII string.
   * @example
   * ```ts
   * import { btoa } from "node:buffer";
   *
   * console.log(btoa("vaeljs")); // "dmFlbGpz"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function btoa(data: string): string;
  /**
   * Return `true` if `input` contains only valid UTF-8 byte sequences.
   *
   * @param input Byte buffer or view to validate.
   * @returns `true` if valid UTF-8, otherwise `false`.
   * @example
   * ```ts
   * import { Buffer, isUtf8 } from "node:buffer";
   *
   * console.log(isUtf8(Buffer.from("café", "utf8"))); // true
   * console.log(isUtf8(new Uint8Array([0xff, 0xfe]))); // false
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isUtf8(input: ArrayBufferView | ArrayBuffer): boolean;
  /**
   * Return `true` if `input` contains only 7-bit ASCII bytes (`0x00..=0x7F`).
   *
   * @param input Byte buffer or view to validate.
   * @returns `true` if all bytes are ASCII, otherwise `false`.
   * @example
   * ```ts
   * import { Buffer, isAscii } from "node:buffer";
   *
   * console.log(isAscii(Buffer.from("hello"))); // true
   * console.log(isAscii(Buffer.from("café", "utf8"))); // false
   * ```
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
   * Return `true` if every UTF-16 code unit of `input` is <= `0xFF`
   * (the string can be represented in Latin-1 without loss).
   *
   * @param input String to test.
   * @returns `true` if `input` is Latin-1 representable.
   * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` when `input` is not a string.
   * @example
   * ```ts
   * import { isLatin1 } from "node:buffer";
   *
   * console.log(isLatin1("café")); // true
   * console.log(isLatin1("€")); // false
   * ```
   * @since Unreleased
   */
  export function isLatin1(input: string): boolean;

  /**
   * Convert `source` bytes from `fromEnc` to `toEnc` through a string
   * intermediate. Supported encodings are `"utf8"`/`"utf-8"`,
   * `"utf16le"`/`"utf-16le"`/`"ucs2"`/`"ucs-2"`, `"latin1"`/`"binary"`,
   * and `"ascii"`. Omitted encodings default to `"utf8"`. Identical
   * encodings still reconvert/normalize rather than returning a raw
   * copy. Malformed-source handling is per-encoding, not uniform
   * replacement: invalid UTF-8 sequences and invalid ASCII source
   * bytes above `0x7F` become U+FFFD, while malformed UTF-16LE source
   * preserves lone surrogates as raw code units — transcoding
   * `"utf16le"` to `"utf16le"` reconverts them unchanged (an odd
   * trailing byte is dropped rather than replaced), transcoding to
   * `"utf8"` turns each lone surrogate into U+FFFD, and transcoding
   * to a single-byte target turns each lone surrogate into `?`,
   * counted per code point like an astral pair. Code points above a
   * single-byte target range likewise become `?` (`0x3F`).
   *
   * @param source Buffer or `Uint8Array` to transcode.
   * @param fromEnc Source encoding.
   * @param toEnc Destination encoding.
   * @returns New transcoded `Buffer`.
   * @throws {TypeError} with `code = "ERR_INVALID_ARG_TYPE"` when `source` is not a Buffer/Uint8Array.
   * @throws {Error} with `code = "U_ILLEGAL_ARGUMENT_ERROR"` for unsupported encoding combinations.
   * @example
   * ```ts
   * import { Buffer, transcode } from "node:buffer";
   *
   * console.log(transcode(Buffer.from("hi", "utf16le"), "utf16le", "utf8").toString()); // "hi"
   * ```
   * @since Unreleased
   */
  export function transcode(source: Uint8Array, fromEnc?: TranscodeEncoding, toEnc?: TranscodeEncoding): Buffer;

  /**
   * Resolve a `blob:` object URL to its `Blob`, or `undefined` when the URL
   * is not a registered blob URL (VaelJS installs no `URL.createObjectURL`
   * registry, matching Node.js behavior for unknown URLs).
   *
   * @param url URL to resolve.
   * @returns The registered `Blob`, or `undefined`.
   * @example
   * ```ts
   * import { resolveObjectURL } from "node:buffer";
   *
   * console.log(resolveObjectURL("blob:http://example.com/unknown")); // undefined
   * ```
   * @since Unreleased
   */
  export function resolveObjectURL(url: string): Blob | undefined;

  /** Alias of `constants.MAX_LENGTH` (`9007199254740991`). @since Unreleased */
  export const kMaxLength: number;
  /** Alias of `constants.MAX_STRING_LENGTH` (`536870888`). @since Unreleased */
  export const kStringMaxLength: number;
  /** Maximum number of bytes inspected by `util.inspect` for buffers (`50`). @since Unreleased */
  export const INSPECT_MAX_BYTES: number;

  /**
   * Default export mirroring `node:buffer` named exports.
   *
   * @since 0.0.0-alpha.0
   */
  const _default: {
    /** The `Buffer` class constructor. @since 0.0.0-alpha.0 */
    Buffer: typeof Buffer;
    /** Legacy `SlowBuffer` constructor sharing `Buffer.prototype`. @since 0.0.0-alpha.14 */
    SlowBuffer: typeof SlowBuffer;
    /** Immutable `Blob` class. @since 0.0.0-alpha.2 */
    Blob: typeof Blob;
    /** File class (same constructor as global `File`). @since Unreleased */
    File: typeof File;
    /** Decode a base64-encoded string. @since 0.0.0-alpha.2 */
    atob: typeof atob;
    /** Encode a binary string as base64. @since 0.0.0-alpha.2 */
    btoa: typeof btoa;
    /** Validate UTF-8 byte sequence. @since 0.0.0-alpha.2 */
    isUtf8: typeof isUtf8;
    /** Validate 7-bit ASCII byte sequence. @since 0.0.0-alpha.2 */
    isAscii: typeof isAscii;
    /** Test Latin-1 representability of a string. @since Unreleased */
    isLatin1: typeof isLatin1;
    /** Buffer limit constants. @since 0.0.0-alpha.2 */
    readonly constants: BufferConstants;
    /** Alias of `constants.MAX_LENGTH`. @since Unreleased */
    readonly kMaxLength: number;
    /** Alias of `constants.MAX_STRING_LENGTH`. @since Unreleased */
    readonly kStringMaxLength: number;
    /** `util.inspect` byte limit (`50`). @since Unreleased */
    readonly INSPECT_MAX_BYTES: number;
    /** Transcode a buffer between supported encodings. @since Unreleased */
    transcode: typeof transcode;
    /** Resolve a `blob:` URL to its Blob, or `undefined`. @since Unreleased */
    resolveObjectURL: typeof resolveObjectURL;
  };
  /**
   * Default export object providing `{ Buffer, Blob, atob, btoa, isUtf8, isAscii, constants }`.
   *
   * @since 0.0.0-alpha.0
   */
  export default _default;
}
