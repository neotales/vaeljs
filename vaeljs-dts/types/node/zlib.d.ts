/**
 * Node-compatible synchronous, callback, and streaming zlib compression (`node:zlib`).
 *
 * Available in `vjs` (`vjs-lite` provides synchronous compression/decompression
 * and `crc32` only; callback and streaming APIs are `vjs`-only). Enabled by
 * default unless `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { gzipSync, gunzipSync } from "node:zlib";
 *
 * const compressed = gzipSync("hello vaeljs");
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
    /** Internal stream chunk size in bytes. @since 0.0.0-alpha.2 */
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
    /** Return `{ buffer, engine }` metadata when `true` on sync calls. @since 0.0.0-alpha.2 */
    info?: boolean;
    /** Maximum decompressed output bytes allowed (protects against zip bombs). @since 0.0.0-alpha.2 */
    maxOutputLength?: number;
  }

  /**
   * Callback signature for asynchronous `node:zlib` functions.
   *
   * @since 0.0.0-alpha.2
   */
  export type CompressCallback = (error: Error | null, result: Uint8Array) => void;

  /**
   * Streaming transform interface returned by `createGzip`, `createGunzip`, and siblings.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ZlibStream {
    /** Number of bytes written to the underlying zlib engine. @since 0.0.0-alpha.2 */
    readonly bytesWritten: number;
    /** Register a stream event listener. @since 0.0.0-alpha.2 */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Register a one-time stream event listener. @since 0.0.0-alpha.2 */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Remove a stream event listener. @since 0.0.0-alpha.2 */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /** Pipe compressed/decompressed output into `destination`. @since 0.0.0-alpha.2 */
    pipe<T extends { write(chunk: any, ...args: any[]): any; end(...args: any[]): any }>(
      destination: T,
      options?: { end?: boolean },
    ): T;
    /** Write input chunk to the compression stream. @since 0.0.0-alpha.2 */
    write(chunk: InputType, callback?: (error?: Error | null) => void): boolean;
    /** Write input chunk with encoding to the compression stream. @since 0.0.0-alpha.2 */
    write(chunk: string, encoding: string, callback?: (error?: Error | null) => void): boolean;
    /** Finish writing to the stream. @since 0.0.0-alpha.2 */
    end(callback?: () => void): this;
    /** Write final chunk and finish the stream. @since 0.0.0-alpha.2 */
    end(chunk: InputType, callback?: () => void): this;
    /** Flush pending output from the zlib stream. @since 0.0.0-alpha.2 */
    flush(kind?: number | (() => void), callback?: () => void): void;
    /** Close and release the underlying zlib state. @since 0.0.0-alpha.2 */
    close(callback?: () => void): void;
    /** Destroy the stream. @since 0.0.0-alpha.2 */
    destroy(error?: Error): this;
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
   * Asynchronously compress `buf` with gzip and invoke `callback`.
   *
   * @param buf Input data.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function gzip(buf: InputType, callback: CompressCallback): void;
  /**
   * Asynchronously compress `buf` with gzip using `options` and invoke `callback`.
   *
   * @param buf Input data.
   * @param options Compression options.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function gzip(buf: InputType, options: ZlibOptions, callback: CompressCallback): void;

  /**
   * Asynchronously decompress gzip data in `buf` and invoke `callback`.
   *
   * @param buf Gzip-compressed input data.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function gunzip(buf: InputType, callback: CompressCallback): void;
  /**
   * Asynchronously decompress gzip data in `buf` using `options` and invoke `callback`.
   *
   * @param buf Gzip-compressed input data.
   * @param options Decompression options.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function gunzip(buf: InputType, options: ZlibOptions, callback: CompressCallback): void;

  /**
   * Asynchronously compress `buf` with zlib deflate and invoke `callback`.
   *
   * @param buf Input data.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function deflate(buf: InputType, callback: CompressCallback): void;
  /**
   * Asynchronously compress `buf` with zlib deflate using `options` and invoke `callback`.
   *
   * @param buf Input data.
   * @param options Compression options.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function deflate(buf: InputType, options: ZlibOptions, callback: CompressCallback): void;

  /**
   * Asynchronously decompress zlib deflate data in `buf` and invoke `callback`.
   *
   * @param buf Deflate-compressed input data.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function inflate(buf: InputType, callback: CompressCallback): void;
  /**
   * Asynchronously decompress zlib deflate data in `buf` using `options` and invoke `callback`.
   *
   * @param buf Deflate-compressed input data.
   * @param options Decompression options.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function inflate(buf: InputType, options: ZlibOptions, callback: CompressCallback): void;

  /**
   * Asynchronously compress `buf` with raw deflate and invoke `callback`.
   *
   * @param buf Input data.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function deflateRaw(buf: InputType, callback: CompressCallback): void;
  /**
   * Asynchronously compress `buf` with raw deflate using `options` and invoke `callback`.
   *
   * @param buf Input data.
   * @param options Compression options.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function deflateRaw(
    buf: InputType,
    options: ZlibOptions,
    callback: CompressCallback,
  ): void;

  /**
   * Asynchronously decompress raw deflate data in `buf` and invoke `callback`.
   *
   * @param buf Raw-deflate compressed input data.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function inflateRaw(buf: InputType, callback: CompressCallback): void;
  /**
   * Asynchronously decompress raw deflate data in `buf` using `options` and invoke `callback`.
   *
   * @param buf Raw-deflate compressed input data.
   * @param options Decompression options.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function inflateRaw(
    buf: InputType,
    options: ZlibOptions,
    callback: CompressCallback,
  ): void;

  /**
   * Asynchronously decompress gzip- or deflate-compressed data and invoke `callback`.
   *
   * @param buf Compressed input data.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function unzip(buf: InputType, callback: CompressCallback): void;
  /**
   * Asynchronously decompress gzip- or deflate-compressed data using `options` and invoke `callback`.
   *
   * @param buf Compressed input data.
   * @param options Decompression options.
   * @param callback Callback receiving `(err, result)`.
   * @since 0.0.0-alpha.2
   */
  export function unzip(buf: InputType, options: ZlibOptions, callback: CompressCallback): void;

  /**
   * Create a streaming gzip compression transform stream.
   *
   * @param options Optional compression options.
   * @returns Gzip `ZlibStream` transform.
   * @since 0.0.0-alpha.2
   */
  export function createGzip(options?: ZlibOptions): ZlibStream;
  /**
   * Create a streaming gzip decompression transform stream.
   *
   * @param options Optional decompression options.
   * @returns Gunzip `ZlibStream` transform.
   * @since 0.0.0-alpha.2
   */
  export function createGunzip(options?: ZlibOptions): ZlibStream;
  /**
   * Create a streaming zlib deflate compression transform stream.
   *
   * @param options Optional compression options.
   * @returns Deflate `ZlibStream` transform.
   * @since 0.0.0-alpha.2
   */
  export function createDeflate(options?: ZlibOptions): ZlibStream;
  /**
   * Create a streaming zlib inflate decompression transform stream.
   *
   * @param options Optional decompression options.
   * @returns Inflate `ZlibStream` transform.
   * @since 0.0.0-alpha.2
   */
  export function createInflate(options?: ZlibOptions): ZlibStream;
  /**
   * Create a streaming raw deflate compression transform stream.
   *
   * @param options Optional compression options.
   * @returns Raw deflate `ZlibStream` transform.
   * @since 0.0.0-alpha.2
   */
  export function createDeflateRaw(options?: ZlibOptions): ZlibStream;
  /**
   * Create a streaming raw inflate decompression transform stream.
   *
   * @param options Optional decompression options.
   * @returns Raw inflate `ZlibStream` transform.
   * @since 0.0.0-alpha.2
   */
  export function createInflateRaw(options?: ZlibOptions): ZlibStream;
  /**
   * Create a streaming auto-detecting gzip/deflate decompression transform stream.
   *
   * @param options Optional decompression options.
   * @returns Unzip `ZlibStream` transform.
   * @since 0.0.0-alpha.2
   */
  export function createUnzip(options?: ZlibOptions): ZlibStream;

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
   * Default export mirroring `node:zlib` named exports.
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
    /** Asynchronously gzip-compress data. @since 0.0.0-alpha.2 */
    gzip: typeof gzip;
    /** Asynchronously gzip-decompress data. @since 0.0.0-alpha.2 */
    gunzip: typeof gunzip;
    /** Asynchronously deflate-compress data. @since 0.0.0-alpha.2 */
    deflate: typeof deflate;
    /** Asynchronously deflate-decompress data. @since 0.0.0-alpha.2 */
    inflate: typeof inflate;
    /** Asynchronously raw-deflate-compress data. @since 0.0.0-alpha.2 */
    deflateRaw: typeof deflateRaw;
    /** Asynchronously raw-deflate-decompress data. @since 0.0.0-alpha.2 */
    inflateRaw: typeof inflateRaw;
    /** Asynchronously auto-decompress gzip or deflate data. @since 0.0.0-alpha.2 */
    unzip: typeof unzip;
    /** Create a gzip transform stream. @since 0.0.0-alpha.2 */
    createGzip: typeof createGzip;
    /** Create a gunzip transform stream. @since 0.0.0-alpha.2 */
    createGunzip: typeof createGunzip;
    /** Create a deflate transform stream. @since 0.0.0-alpha.2 */
    createDeflate: typeof createDeflate;
    /** Create an inflate transform stream. @since 0.0.0-alpha.2 */
    createInflate: typeof createInflate;
    /** Create a raw deflate transform stream. @since 0.0.0-alpha.2 */
    createDeflateRaw: typeof createDeflateRaw;
    /** Create a raw inflate transform stream. @since 0.0.0-alpha.2 */
    createInflateRaw: typeof createInflateRaw;
    /** Create an unzip transform stream. @since 0.0.0-alpha.2 */
    createUnzip: typeof createUnzip;
    /** Zlib numeric constants. @since 0.0.0-alpha.2 */
    readonly constants: ZlibConstants;
    /** Bidirectional zlib status code map. @since 0.0.0-alpha.2 */
    readonly codes: Readonly<Record<string, number | string>>;
  };
  /**
   * Default export object providing all `node:zlib` functions, stream factories, and constants.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
