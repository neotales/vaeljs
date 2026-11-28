/**
 * Node-compatible synchronous zlib compression and CRC-32 (`vaeljs-lite` profile).
 *
 * Available in `vjs-lite` (synchronous operations and `crc32` only; callback
 * and streaming APIs are available in `vjs` only). Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { gzipSync, gunzipSync } from "node:zlib";
 *
 * const compressed = gzipSync("hello vaeljs-lite");
 * console.log(gunzipSync(compressed).toString());
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:zlib" {
  /**
   * Binary or UTF-8 string input accepted by `node:zlib` functions.
   *
   * @since 0.0.0-alpha.2
   */
  export type InputType = string | ArrayBufferView | ArrayBuffer;

  /**
   * Compression and decompression options accepted by `node:zlib` functions.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ZlibOptions {
    /** Flush mode constant (`Z_NO_FLUSH`, `Z_SYNC_FLUSH`, etc.). @since 0.0.0-alpha.2 */
    flush?: number;
    /** Final flush mode constant (`Z_FINISH`). @since 0.0.0-alpha.2 */
    finishFlush?: number;
    /** Internal buffer chunk size in bytes. @since 0.0.0-alpha.2 */
    chunkSize?: number;
    /** Base-2 logarithm of the LZ77 history buffer size (`8..=15` or negative for raw). @since 0.0.0-alpha.2 */
    windowBits?: number;
    /** Compression level (`-1` or `0..=9`). @since 0.0.0-alpha.2 */
    level?: number;
    /** Memory usage level (`1..=9`). @since 0.0.0-alpha.2 */
    memLevel?: number;
    /** Compression strategy constant. @since 0.0.0-alpha.2 */
    strategy?: number;
    /** Preset compression dictionary bytes. @since 0.0.0-alpha.2 */
    dictionary?: ArrayBufferView | ArrayBuffer;
    /** Return `{ buffer, engine }` metadata when `true`. @since 0.0.0-alpha.2 */
    info?: boolean;
    /** Maximum decompressed output bytes allowed (protects against zip bombs). @since 0.0.0-alpha.2 */
    maxOutputLength?: number;
  }

  /**
   * Numeric constants exposed on `zlib.constants`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ZlibConstants {
    /** No flush (`0`). @since 0.0.0-alpha.2 */
    readonly Z_NO_FLUSH: number;
    /** Partial flush (`1`). @since 0.0.0-alpha.2 */
    readonly Z_PARTIAL_FLUSH: number;
    /** Sync flush (`2`). @since 0.0.0-alpha.2 */
    readonly Z_SYNC_FLUSH: number;
    /** Full flush (`3`). @since 0.0.0-alpha.2 */
    readonly Z_FULL_FLUSH: number;
    /** Finish flush (`4`). @since 0.0.0-alpha.2 */
    readonly Z_FINISH: number;
    /** Block flush (`5`). @since 0.0.0-alpha.2 */
    readonly Z_BLOCK: number;
    /** Success status (`0`). @since 0.0.0-alpha.2 */
    readonly Z_OK: number;
    /** Stream end status (`1`). @since 0.0.0-alpha.2 */
    readonly Z_STREAM_END: number;
    /** Preset dictionary needed (`2`). @since 0.0.0-alpha.2 */
    readonly Z_NEED_DICT: number;
    /** System error status (`-1`). @since 0.0.0-alpha.2 */
    readonly Z_ERRNO: number;
    /** Stream error status (`-2`). @since 0.0.0-alpha.2 */
    readonly Z_STREAM_ERROR: number;
    /** Data error status (`-3`). @since 0.0.0-alpha.2 */
    readonly Z_DATA_ERROR: number;
    /** Memory error status (`-4`). @since 0.0.0-alpha.2 */
    readonly Z_MEM_ERROR: number;
    /** Buffer error status (`-5`). @since 0.0.0-alpha.2 */
    readonly Z_BUF_ERROR: number;
    /** Version mismatch status (`-6`). @since 0.0.0-alpha.2 */
    readonly Z_VERSION_ERROR: number;
    /** Compression level `0` (no compression). @since 0.0.0-alpha.2 */
    readonly Z_NO_COMPRESSION: number;
    /** Compression level `1` (fastest). @since 0.0.0-alpha.2 */
    readonly Z_BEST_SPEED: number;
    /** Compression level `9` (best ratio). @since 0.0.0-alpha.2 */
    readonly Z_BEST_COMPRESSION: number;
    /** Default compression level (`-1`). @since 0.0.0-alpha.2 */
    readonly Z_DEFAULT_COMPRESSION: number;
    /** Filtered strategy (`1`). @since 0.0.0-alpha.2 */
    readonly Z_FILTERED: number;
    /** Huffman-only strategy (`2`). @since 0.0.0-alpha.2 */
    readonly Z_HUFFMAN_ONLY: number;
    /** Run-length encoding strategy (`3`). @since 0.0.0-alpha.2 */
    readonly Z_RLE: number;
    /** Fixed Huffman strategy (`4`). @since 0.0.0-alpha.2 */
    readonly Z_FIXED: number;
    /** Default compression strategy (`0`). @since 0.0.0-alpha.2 */
    readonly Z_DEFAULT_STRATEGY: number;
    /** Default `windowBits` (`15`). @since 0.0.0-alpha.2 */
    readonly Z_DEFAULT_WINDOWBITS: number;
    /** Minimum `windowBits` (`8`). @since 0.0.0-alpha.2 */
    readonly Z_MIN_WINDOWBITS: number;
    /** Maximum `windowBits` (`15`). @since 0.0.0-alpha.2 */
    readonly Z_MAX_WINDOWBITS: number;
    /** Default chunk size (`16384`). @since 0.0.0-alpha.2 */
    readonly Z_DEFAULT_CHUNK: number;
    /** Minimum chunk size (`64`). @since 0.0.0-alpha.2 */
    readonly Z_MIN_CHUNK: number;
    /** Maximum chunk size (`Infinity`). @since 0.0.0-alpha.2 */
    readonly Z_MAX_CHUNK: number;
    /** Default memory level (`8`). @since 0.0.0-alpha.2 */
    readonly Z_DEFAULT_MEMLEVEL: number;
    /** Minimum memory level (`1`). @since 0.0.0-alpha.2 */
    readonly Z_MIN_MEMLEVEL: number;
    /** Maximum memory level (`9`). @since 0.0.0-alpha.2 */
    readonly Z_MAX_MEMLEVEL: number;
    /** Default compression level (`-1`). @since 0.0.0-alpha.2 */
    readonly Z_DEFAULT_LEVEL: number;
    /** Minimum compression level (`-1`). @since 0.0.0-alpha.2 */
    readonly Z_MIN_LEVEL: number;
    /** Maximum compression level (`9`). @since 0.0.0-alpha.2 */
    readonly Z_MAX_LEVEL: number;
  }

  /**
   * Synchronously compress `buf` with gzip.
   *
   * @param buf Input data.
   * @param options Optional compression parameters.
   * @returns Gzip-compressed `Buffer` (`Uint8Array` subclass).
   * @since 0.0.0-alpha.2
   */
  export function gzipSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously decompress gzip data in `buf`.
   *
   * @param buf Gzip-compressed input data.
   * @param options Optional decompression parameters.
   * @returns Decompressed `Buffer` (`Uint8Array` subclass).
   * @since 0.0.0-alpha.2
   */
  export function gunzipSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously compress `buf` with zlib deflate.
   *
   * @param buf Input data.
   * @param options Optional compression parameters.
   * @returns Deflate-compressed `Buffer` (`Uint8Array` subclass).
   * @since 0.0.0-alpha.2
   */
  export function deflateSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously decompress zlib deflate data in `buf`.
   *
   * @param buf Deflate-compressed input data.
   * @param options Optional decompression parameters.
   * @returns Decompressed `Buffer` (`Uint8Array` subclass).
   * @since 0.0.0-alpha.2
   */
  export function inflateSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously compress `buf` with raw deflate (no zlib/gzip header).
   *
   * @param buf Input data.
   * @param options Optional compression parameters.
   * @returns Raw-deflate compressed `Buffer` (`Uint8Array` subclass).
   * @since 0.0.0-alpha.2
   */
  export function deflateRawSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously decompress raw deflate data in `buf`.
   *
   * @param buf Raw-deflate compressed input data.
   * @param options Optional decompression parameters.
   * @returns Decompressed `Buffer` (`Uint8Array` subclass).
   * @since 0.0.0-alpha.2
   */
  export function inflateRawSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously decompress gzip- or deflate-compressed data (auto-detecting header).
   *
   * @param buf Compressed input data.
   * @param options Optional decompression parameters.
   * @returns Decompressed `Buffer` (`Uint8Array` subclass).
   * @since 0.0.0-alpha.2
   */
  export function unzipSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Compute an unsigned 32-bit CRC-32 checksum over `data`.
   *
   * @param data Input bytes or UTF-8 string.
   * @param value Optional initial CRC-32 seed (for incremental updates).
   * @returns Unsigned 32-bit CRC-32 integer.
   * @since 0.0.0-alpha.2
   */
  export function crc32(data: InputType, value?: number): number;

  /**
   * Zlib numeric constants.
   *
   * @since 0.0.0-alpha.2
   */
  export const constants: ZlibConstants;

  /**
   * Bidirectional zlib status code map (`Z_OK` -> `0`, `"0"` -> `"Z_OK"`, etc.).
   *
   * @since 0.0.0-alpha.2
   */
  export const codes: Readonly<Record<string, number | string>>;

  /**
   * Default export mirroring synchronous `node:zlib` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Synchronously gzip-compress data. @since 0.0.0-alpha.2 */
    gzipSync: typeof gzipSync;
    /** Synchronously gzip-decompress data. @since 0.0.0-alpha.2 */
    gunzipSync: typeof gunzipSync;
    /** Synchronously deflate-compress data. @since 0.0.0-alpha.2 */
    deflateSync: typeof deflateSync;
    /** Synchronously deflate-decompress data. @since 0.0.0-alpha.2 */
    inflateSync: typeof inflateSync;
    /** Synchronously raw-deflate-compress data. @since 0.0.0-alpha.2 */
    deflateRawSync: typeof deflateRawSync;
    /** Synchronously raw-deflate-decompress data. @since 0.0.0-alpha.2 */
    inflateRawSync: typeof inflateRawSync;
    /** Synchronously auto-decompress gzip or deflate data. @since 0.0.0-alpha.2 */
    unzipSync: typeof unzipSync;
    /** Compute CRC-32 checksum. @since 0.0.0-alpha.2 */
    crc32: typeof crc32;
    /** Zlib numeric constants. @since 0.0.0-alpha.2 */
    readonly constants: ZlibConstants;
    /** Bidirectional zlib status code map. @since 0.0.0-alpha.2 */
    readonly codes: Readonly<Record<string, number | string>>;
  };
  /**
   * Default export object providing all synchronous `node:zlib` functions and `constants`.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
