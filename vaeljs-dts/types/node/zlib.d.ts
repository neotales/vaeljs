/**
 * Node-compatible synchronous, callback, and streaming zlib compression (`node:zlib`).
 *
 * Synchronous APIs, including `brotliCompressSync` and `brotliDecompressSync`,
 * are available in `vjs` and `vjs-lite`, including `wasm32`. Callback and
 * streaming APIs are native-only (not available on `wasm32`). Enabled by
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
   * Incremental transform returned by `createGzip`, `createGunzip`, `createBrotliCompress`, and siblings.
   *
   * Each `write()` feeds the live Rust codec and may emit `'data'` before `end()`.
   * Cumulative input and output default to 64 MiB (hard output max 128 MiB). Output
   * that expands more than 1000x after 1 MiB fails closed. At most 256 streams may
   * be open per isolate. Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ZlibStream {
    /** Number of bytes written to the underlying zlib engine. @since 0.0.0-alpha.2 */
    readonly bytesWritten: number;
    /**
     * Register a stream event listener.
     *
     * @example
     * ```ts
     * import { createGzip } from "node:zlib";
     *
     * const gzip = createGzip();
     * gzip.on("data", (chunk) => console.log(chunk.length));
     * gzip.end("hello");
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time stream event listener.
     *
     * @example
     * ```ts
     * import { createGzip } from "node:zlib";
     *
     * const gzip = createGzip();
     * gzip.once("end", () => console.log("done"));
     * gzip.end("hello");
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove a stream event listener.
     *
     * @example
     * ```ts
     * import { createGzip } from "node:zlib";
     *
     * const gzip = createGzip();
     * const onData = () => {};
     * gzip.on("data", onData);
     * gzip.off("data", onData);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Pipe compressed/decompressed output into `destination`.
     *
     * @example
     * ```ts
     * import { PassThrough } from "node:stream";
     * import { createGzip } from "node:zlib";
     *
     * const gzip = createGzip();
     * gzip.pipe(new PassThrough());
     * gzip.end("hello");
     * ```
     * @since 0.0.0-alpha.2
     */
    pipe<T extends { write(chunk: any, ...args: any[]): any; end(...args: any[]): any }>(
      destination: T,
      options?: { end?: boolean },
    ): T;
    /**
     * Write input chunk to the compression stream.
     *
     * @example
     * ```ts
     * import { createGzip } from "node:zlib";
     *
     * const gzip = createGzip();
     * gzip.write(new Uint8Array([1, 2, 3]));
     * gzip.end();
     * ```
     * @example
     * ```ts
     * import { createGzip } from "node:zlib";
     *
     * const gzip = createGzip();
     * gzip.write("hello", "utf8", () => console.log("chunk written"));
     * gzip.end();
     * ```
     * @since 0.0.0-alpha.2
     */
    write(chunk: InputType, callback?: (error?: Error | null) => void): boolean;
    /** Write input chunk with encoding to the compression stream. @since 0.0.0-alpha.2 */
    write(chunk: string, encoding: string, callback?: (error?: Error | null) => void): boolean;
    /**
     * Finish writing to the stream.
     *
     * @example
     * ```ts
     * import { createGzip } from "node:zlib";
     *
     * const gzip = createGzip();
     * gzip.end(() => console.log("flushed"));
     * ```
     * @example
     * ```ts
     * import { createGzip } from "node:zlib";
     *
     * const gzip = createGzip();
     * gzip.end("final payload", () => console.log("done"));
     * ```
     * @since 0.0.0-alpha.2
     */
    end(callback?: () => void): this;
    /** Write final chunk and finish the stream. @since 0.0.0-alpha.2 */
    end(chunk: InputType, callback?: () => void): this;
    /**
     * Flush pending codec output.
     *
     * `kind` defaults to `constants.Z_SYNC_FLUSH` for zlib streams and
     * `constants.BROTLI_OPERATION_FLUSH` for Brotli streams when omitted or when
     * the first argument is `callback`. Accepted kinds are `Z_NO_FLUSH`,
     * `Z_PARTIAL_FLUSH`, `Z_SYNC_FLUSH`, `Z_FULL_FLUSH`, `Z_FINISH`, `Z_BLOCK`,
     * and the Brotli operation constants. Every accepted kind performs the same
     * sync flush of bytes already buffered in the codec; distinct zlib flush
     * modes are not implemented.
     *
     * Flushed bytes are pushed as `'data'` before `callback` runs. `callback` is
     * invoked asynchronously with no arguments on success, and is not re-invoked
     * if it throws. A destroyed, ended, or failed stream passes an error to
     * `callback` when one was given, otherwise emits `'error'`.
     *
     * @param kind Flush constant, or the callback when `kind` is omitted.
     * @param callback Invoked asynchronously after the flush. Receives an error when the stream is closed or the flush fails.
     * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `kind` is not a number or `callback` is not a function.
     * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `kind` is not an accepted flush constant.
     * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
     * @example
     * ```ts
     * import { constants, createGzip } from "node:zlib";
     *
     * const gzip = createGzip();
     * gzip.write("chunk");
     * gzip.flush(constants.Z_SYNC_FLUSH, () => console.log("synced"));
     * ```
     * @example
     * ```ts
     * import { createBrotliCompress } from "node:zlib";
     *
     * const brotli = createBrotliCompress();
     * brotli.write("chunk");
     * brotli.flush(() => console.log("flushed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    flush(
      kind?: number | ((error?: Error | null) => void),
      callback?: (error?: Error | null) => void,
    ): void;
    /**
     * Close and release the underlying zlib state.
     *
     * @example
     * ```ts
     * import { createGzip } from "node:zlib";
     *
     * const gzip = createGzip();
     * gzip.close(() => console.log("closed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    close(callback?: () => void): void;
    /**
     * Destroy the stream.
     *
     * @example
     * ```ts
     * import { createGzip } from "node:zlib";
     *
     * const gzip = createGzip();
     * gzip.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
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
    /** Brotli process operation (`0`). @since 0.0.0-alpha.12 */
    readonly BROTLI_OPERATION_PROCESS: number;
    /** Brotli flush operation (`1`). @since 0.0.0-alpha.12 */
    readonly BROTLI_OPERATION_FLUSH: number;
    /** Brotli finish operation (`2`). @since 0.0.0-alpha.12 */
    readonly BROTLI_OPERATION_FINISH: number;
    /** Brotli emit-metadata operation (`3`). @since 0.0.0-alpha.12 */
    readonly BROTLI_OPERATION_EMIT_METADATA: number;
    /** Brotli mode parameter id (`0`). @since 0.0.0-alpha.12 */
    readonly BROTLI_PARAM_MODE: number;
    /** Generic Brotli mode (`0`). @since 0.0.0-alpha.12 */
    readonly BROTLI_MODE_GENERIC: number;
    /** Text Brotli mode (`1`). @since 0.0.0-alpha.12 */
    readonly BROTLI_MODE_TEXT: number;
    /** Font Brotli mode (`2`). @since 0.0.0-alpha.12 */
    readonly BROTLI_MODE_FONT: number;
    /** Brotli quality parameter id (`1`). @since 0.0.0-alpha.12 */
    readonly BROTLI_PARAM_QUALITY: number;
    /** Minimum Brotli quality (`0`). @since 0.0.0-alpha.12 */
    readonly BROTLI_MIN_QUALITY: number;
    /** Maximum Brotli quality (`11`). @since 0.0.0-alpha.12 */
    readonly BROTLI_MAX_QUALITY: number;
    /** Default Brotli quality (`11`). @since 0.0.0-alpha.12 */
    readonly BROTLI_DEFAULT_QUALITY: number;
    /** Brotli lgwin parameter id (`2`). @since 0.0.0-alpha.12 */
    readonly BROTLI_PARAM_LGWIN: number;
    /** Minimum Brotli lgwin (`10`). @since 0.0.0-alpha.12 */
    readonly BROTLI_MIN_WINDOW_BITS: number;
    /** Maximum Brotli lgwin (`24`). @since 0.0.0-alpha.12 */
    readonly BROTLI_MAX_WINDOW_BITS: number;
    /** Default Brotli lgwin (`22`). @since 0.0.0-alpha.12 */
    readonly BROTLI_DEFAULT_WINDOW: number;
    /** Brotli size-hint parameter id (`5`). @since 0.0.0-alpha.12 */
    readonly BROTLI_PARAM_SIZE_HINT: number;
  }

  /**
   * Options for Brotli compress and decompress helpers.
   *
   * `params` is read with own-property checks. Only `BROTLI_PARAM_QUALITY` (`0..=11`)
   * and `BROTLI_PARAM_LGWIN` (`10..=24`) are applied. Other Brotli parameters are ignored.
   *
   * @since 0.0.0-alpha.12
   */
  export interface BrotliOptions {
    /**
     * Brotli parameter map. Use `constants.BROTLI_PARAM_QUALITY` and `constants.BROTLI_PARAM_LGWIN` as keys.
     * @since 0.0.0-alpha.12
     */
    params?: Record<number, number>;
    /** Return `{ buffer, engine }` metadata when `true` on sync calls. @since 0.0.0-alpha.12 */
    info?: boolean;
    /** Maximum decompressed output bytes (default 64 MiB, hard max 128 MiB). @since 0.0.0-alpha.12 */
    maxOutputLength?: number;
  }

  /**
   * Synchronously compress `buf` with gzip.
   *
   * @param buf Input data.
   * @param options Optional compression parameters.
   * @returns Gzip-compressed `Buffer` (`Uint8Array` subclass).
   * @example
   * ```ts
   * import { gzipSync } from "node:zlib";
   *
   * const compressed = gzipSync("hello vaeljs");
   * console.log(compressed.byteLength);
   * ```
   * @example
   * ```ts
   * import { constants, gzipSync } from "node:zlib";
   *
   * const compressed = gzipSync("payload", { level: constants.Z_BEST_COMPRESSION });
   * console.log(compressed.byteLength);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function gzipSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously decompress gzip data in `buf`.
   *
   * @param buf Gzip-compressed input data.
   * @param options Optional decompression parameters.
   * @returns Decompressed `Buffer` (`Uint8Array` subclass).
   * @example
   * ```ts
   * import { gunzipSync, gzipSync } from "node:zlib";
   *
   * const raw = gunzipSync(gzipSync("hello"));
   * console.log(new TextDecoder().decode(raw)); // "hello"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function gunzipSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously compress `buf` with zlib deflate.
   *
   * @param buf Input data.
   * @param options Optional compression parameters.
   * @returns Deflate-compressed `Buffer` (`Uint8Array` subclass).
   * @example
   * ```ts
   * import { deflateSync } from "node:zlib";
   *
   * const deflated = deflateSync("hello vaeljs");
   * console.log(deflated.byteLength);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function deflateSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously decompress zlib deflate data in `buf`.
   *
   * @param buf Deflate-compressed input data.
   * @param options Optional decompression parameters.
   * @returns Decompressed `Buffer` (`Uint8Array` subclass).
   * @example
   * ```ts
   * import { deflateSync, inflateSync } from "node:zlib";
   *
   * const raw = inflateSync(deflateSync("hello"));
   * console.log(new TextDecoder().decode(raw)); // "hello"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function inflateSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously compress `buf` with raw deflate (no zlib/gzip header).
   *
   * @param buf Input data.
   * @param options Optional compression parameters.
   * @returns Raw-deflate compressed `Buffer` (`Uint8Array` subclass).
   * @example
   * ```ts
   * import { deflateRawSync } from "node:zlib";
   *
   * const rawDeflated = deflateRawSync("hello raw");
   * console.log(rawDeflated.byteLength);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function deflateRawSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously decompress raw deflate data in `buf`.
   *
   * @param buf Raw-deflate compressed input data.
   * @param options Optional decompression parameters.
   * @returns Decompressed `Buffer` (`Uint8Array` subclass).
   * @example
   * ```ts
   * import { deflateRawSync, inflateRawSync } from "node:zlib";
   *
   * const raw = inflateRawSync(deflateRawSync("hello raw"));
   * console.log(new TextDecoder().decode(raw)); // "hello raw"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function inflateRawSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously decompress gzip- or deflate-compressed data (auto-detecting header).
   *
   * @param buf Compressed input data.
   * @param options Optional decompression parameters.
   * @returns Decompressed `Buffer` (`Uint8Array` subclass).
   * @example
   * ```ts
   * import { gzipSync, unzipSync } from "node:zlib";
   *
   * const raw = unzipSync(gzipSync("auto-detected"));
   * console.log(new TextDecoder().decode(raw));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function unzipSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Compute an unsigned 32-bit CRC-32 checksum over `data`.
   *
   * @param data Input bytes or UTF-8 string.
   * @param value Optional initial CRC-32 seed (for incremental updates).
   * @returns Unsigned 32-bit CRC-32 integer.
   * @example
   * ```ts
   * import { crc32 } from "node:zlib";
   *
   * const first = crc32("hello ");
   * const full = crc32("world", first);
   * console.log(full === crc32("hello world")); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function crc32(data: InputType, value?: number): number;

  /**
   * Asynchronously compress `buf` with gzip and invoke `callback`.
   *
   * @param buf Input data.
   * @param callback Callback receiving `(err, result)`.
   * @example
   * ```ts
   * import { gzip } from "node:zlib";
   *
   * gzip("hello", (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
   * @example
   * ```ts
   * import { constants, gzip } from "node:zlib";
   *
   * gzip("hello", { level: constants.Z_BEST_SPEED }, (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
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
   * @example
   * ```ts
   * import { gunzip, gzipSync } from "node:zlib";
   *
   * gunzip(gzipSync("hello"), (err, result) => {
   *   if (!err) console.log(new TextDecoder().decode(result));
   * });
   * ```
   * @example
   * ```ts
   * import { gunzip, gzipSync } from "node:zlib";
   *
   * gunzip(gzipSync("hello"), { maxOutputLength: 1024 }, (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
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
   * @example
   * ```ts
   * import { deflate } from "node:zlib";
   *
   * deflate("hello", (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
   * @example
   * ```ts
   * import { constants, deflate } from "node:zlib";
   *
   * deflate("hello", { level: constants.Z_BEST_COMPRESSION }, (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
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
   * @example
   * ```ts
   * import { deflateSync, inflate } from "node:zlib";
   *
   * inflate(deflateSync("hello"), (err, result) => {
   *   if (!err) console.log(new TextDecoder().decode(result));
   * });
   * ```
   * @example
   * ```ts
   * import { deflateSync, inflate } from "node:zlib";
   *
   * inflate(deflateSync("hello"), { maxOutputLength: 1024 }, (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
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
   * @example
   * ```ts
   * import { deflateRaw } from "node:zlib";
   *
   * deflateRaw("hello", (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
   * @example
   * ```ts
   * import { constants, deflateRaw } from "node:zlib";
   *
   * deflateRaw("hello", { level: constants.Z_BEST_SPEED }, (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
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
   * @example
   * ```ts
   * import { deflateRawSync, inflateRaw } from "node:zlib";
   *
   * inflateRaw(deflateRawSync("hello"), (err, result) => {
   *   if (!err) console.log(new TextDecoder().decode(result));
   * });
   * ```
   * @example
   * ```ts
   * import { deflateRawSync, inflateRaw } from "node:zlib";
   *
   * inflateRaw(deflateRawSync("hello"), { maxOutputLength: 1024 }, (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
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
   * @example
   * ```ts
   * import { gzipSync, unzip } from "node:zlib";
   *
   * unzip(gzipSync("hello"), (err, result) => {
   *   if (!err) console.log(new TextDecoder().decode(result));
   * });
   * ```
   * @example
   * ```ts
   * import { deflateSync, unzip } from "node:zlib";
   *
   * unzip(deflateSync("hello"), { maxOutputLength: 1024 }, (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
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
   * Create an incremental gzip compression transform.
   *
   * Writes emit compressed bytes before `end()`, including the gzip header on the first chunk.
   * Cumulative input is capped at 64 MiB. At most 256 streams may be open per isolate.
   *
   * @param options Optional compression options (`level`, `maxOutputLength`).
   * @returns Incremental gzip `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `level` is outside `-1` or `0..=9`.
   * @throws {Error} with `code` `"EINVAL"` when 256 streams are already open.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { createGzip } from "node:zlib";
   *
   * const gzip = createGzip();
   * gzip.on("data", (chunk) => console.log(chunk.byteLength));
   * gzip.end("streaming payload");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createGzip(options?: ZlibOptions): ZlibStream;
  /**
   * Create an incremental gzip decompression transform.
   *
   * Compressed chunks emit plaintext before `end()`. Gzip headers are rejected above 64 KiB.
   * Output defaults to 64 MiB and fails closed above a 1000x expansion after 1 MiB.
   *
   * @param options Optional decompression options (`maxOutputLength`).
   * @returns Incremental gunzip `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a non-negative integer.
   * @throws {Error} with `code` `"EINVAL"` for a corrupt gzip stream or when 256 streams are open.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when output or the compression ratio exceeds the cap.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { createGunzip, gzipSync } from "node:zlib";
   *
   * const gunzip = createGunzip();
   * gunzip.on("data", (chunk) => console.log(new TextDecoder().decode(chunk)));
   * gunzip.end(gzipSync("hello"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createGunzip(options?: ZlibOptions): ZlibStream;
  /**
   * Create a streaming zlib deflate compression transform stream.
   *
   * Writes emit compressed bytes before `end()`. Cumulative input is capped at 64 MiB.
   * At most 256 streams may be open per isolate.
   *
   * @param options Optional compression options (`level`, `maxOutputLength`).
   * @returns Incremental deflate `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `level` is outside `-1` or `0..=9`.
   * @throws {Error} with `code` `"EINVAL"` when 256 streams are already open.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { createDeflate } from "node:zlib";
   *
   * const deflate = createDeflate();
   * deflate.on("data", (chunk) => console.log(chunk.byteLength));
   * deflate.end("streaming payload");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createDeflate(options?: ZlibOptions): ZlibStream;
  /**
   * Create a streaming zlib inflate decompression transform stream.
   *
   * Compressed chunks emit plaintext before `end()`. Output defaults to 64 MiB and
   * fails closed above a 1000x expansion after 1 MiB.
   *
   * @param options Optional decompression options (`maxOutputLength`).
   * @returns Incremental inflate `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a non-negative integer.
   * @throws {Error} with `code` `"EINVAL"` for a corrupt deflate stream or when 256 streams are open.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when output or the compression ratio exceeds the cap.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { createInflate, deflateSync } from "node:zlib";
   *
   * const inflate = createInflate();
   * inflate.on("data", (chunk) => console.log(new TextDecoder().decode(chunk)));
   * inflate.end(deflateSync("hello"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createInflate(options?: ZlibOptions): ZlibStream;
  /**
   * Create a streaming raw deflate compression transform stream.
   *
   * Writes emit compressed bytes before `end()`. Cumulative input is capped at 64 MiB.
   * At most 256 streams may be open per isolate.
   *
   * @param options Optional compression options (`level`, `maxOutputLength`).
   * @returns Incremental raw deflate `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `level` is outside `-1` or `0..=9`.
   * @throws {Error} with `code` `"EINVAL"` when 256 streams are already open.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { createDeflateRaw } from "node:zlib";
   *
   * const deflateRaw = createDeflateRaw();
   * deflateRaw.on("data", (chunk) => console.log(chunk.byteLength));
   * deflateRaw.end("raw stream");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createDeflateRaw(options?: ZlibOptions): ZlibStream;
  /**
   * Create a streaming raw inflate decompression transform stream.
   *
   * Compressed chunks emit plaintext before `end()`. Output defaults to 64 MiB and
   * fails closed above a 1000x expansion after 1 MiB.
   *
   * @param options Optional decompression options (`maxOutputLength`).
   * @returns Incremental raw inflate `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a non-negative integer.
   * @throws {Error} with `code` `"EINVAL"` for a corrupt raw deflate stream or when 256 streams are open.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when output or the compression ratio exceeds the cap.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { createInflateRaw, deflateRawSync } from "node:zlib";
   *
   * const inflateRaw = createInflateRaw();
   * inflateRaw.on("data", (chunk) => console.log(new TextDecoder().decode(chunk)));
   * inflateRaw.end(deflateRawSync("raw stream"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createInflateRaw(options?: ZlibOptions): ZlibStream;
  /**
   * Create a streaming auto-detecting gzip/deflate decompression transform stream.
   *
   * Gzip and zlib headers may arrive split across chunks, including a 1-byte first
   * chunk. Output defaults to 64 MiB and fails closed above a 1000x expansion after 1 MiB.
   *
   * @param options Optional decompression options (`maxOutputLength`).
   * @returns Incremental unzip `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a non-negative integer.
   * @throws {Error} with `code` `"EINVAL"` for a corrupt gzip or deflate stream, or when 256 streams are open.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when output or the compression ratio exceeds the cap.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { createUnzip, gzipSync } from "node:zlib";
   *
   * const unzip = createUnzip();
   * unzip.on("data", (chunk) => console.log(new TextDecoder().decode(chunk)));
   * unzip.end(gzipSync("hello"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function createUnzip(options?: ZlibOptions): ZlibStream;

  /**
   * Synchronously compress `buf` with Brotli.
   *
   * Quality defaults to `11` (default, best ratio) and lgwin to `22`.
   *
   * @param buf Input data.
   * @param options Optional Brotli parameters. `params[BROTLI_PARAM_QUALITY]` is `0..=11`.
   * @returns Brotli-compressed `Buffer` (`Uint8Array` subclass).
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `options` or `params` is not an object.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when quality is outside `0..=11` or lgwin is outside `10..=24`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `buf` exceeds 64 MiB.
   * Available on `vjs` and `vjs-lite`, including `wasm32`. Callback and streaming APIs are native-only (not available on `wasm32`).
   * @example
   * ```ts
   * import { brotliCompressSync, brotliDecompressSync, constants } from "node:zlib";
   *
   * const compressed = brotliCompressSync("hello brotli", {
   *   params: { [constants.BROTLI_PARAM_QUALITY]: 4 },
   * });
   * console.log(new TextDecoder().decode(brotliDecompressSync(compressed)));
   * ```
   * @since 0.0.0-alpha.12
   */
  export function brotliCompressSync(buf: InputType, options?: BrotliOptions): Uint8Array;
  /**
   * Synchronously decompress Brotli data in `buf`.
   *
   * Output defaults to 64 MiB, hard-capped at 128 MiB, and fails closed above a 1000x expansion after 1 MiB.
   *
   * @param buf Brotli-compressed input.
   * @param options Optional `maxOutputLength`.
   * @returns Decompressed `Buffer` (`Uint8Array` subclass).
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `options` is not an object.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a non-negative integer.
   * @throws {Error} with `code` `"EINVAL"` when `buf` is truncated or not Brotli.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when input, output, or the expansion ratio exceeds the cap.
   * Available on `vjs` and `vjs-lite`, including `wasm32`. Callback and streaming APIs are native-only (not available on `wasm32`).
   * @example
   * ```ts
   * import { brotliCompressSync, brotliDecompressSync } from "node:zlib";
   *
   * const raw = brotliDecompressSync(brotliCompressSync("hello"), { maxOutputLength: 1024 });
   * console.log(new TextDecoder().decode(raw));
   * ```
   * @since 0.0.0-alpha.12
   */
  export function brotliDecompressSync(buf: InputType, options?: BrotliOptions): Uint8Array;
  /**
   * Asynchronously compress `buf` with Brotli and invoke `callback`.
   *
   * A throwing callback is invoked once. `util.promisify(brotliCompress)` works.
   *
   * @param buf Input data.
   * @param callback Callback receiving `(err, result)`.
   * @returns Nothing. The result is delivered to `callback`.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"EINVAL"` or `"ERR_OUT_OF_RANGE"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { brotliCompress } from "node:zlib";
   *
   * brotliCompress("hello", (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function brotliCompress(buf: InputType, callback: CompressCallback): void;
  /**
   * Asynchronously compress `buf` with Brotli options and invoke `callback`.
   *
   * @param buf Input data.
   * @param options Brotli parameters.
   * @param callback Callback receiving `(err, result)`.
   * @returns Nothing. The result is delivered to `callback`.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when quality or lgwin is out of range.
   * @throws {Error} asynchronously via `callback` with `code` `"ERR_OUT_OF_RANGE"`.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { brotliCompress, constants } from "node:zlib";
   *
   * brotliCompress("hello", { params: { [constants.BROTLI_PARAM_QUALITY]: 4 } }, (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function brotliCompress(buf: InputType, options: BrotliOptions, callback: CompressCallback): void;
  /**
   * Asynchronously decompress Brotli data and invoke `callback`.
   *
   * @param buf Brotli-compressed input.
   * @param callback Callback receiving `(err, result)`.
   * @returns Nothing. The result is delivered to `callback`.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {Error} asynchronously via `callback` with `code` `"EINVAL"` for malformed Brotli.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { brotliCompressSync, brotliDecompress } from "node:zlib";
   *
   * brotliDecompress(brotliCompressSync("hello"), (err, result) => {
   *   if (!err) console.log(new TextDecoder().decode(result));
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function brotliDecompress(buf: InputType, callback: CompressCallback): void;
  /**
   * Asynchronously decompress Brotli data using `options` and invoke `callback`.
   *
   * @param buf Brotli-compressed input.
   * @param options Decompression options, including `maxOutputLength`.
   * @param callback Callback receiving `(err, result)`.
   * @returns Nothing. The result is delivered to `callback`.
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `callback` is not a function.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a non-negative integer.
   * @throws {Error} asynchronously via `callback` with `code` `"ERR_OUT_OF_RANGE"` when output exceeds the cap.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { brotliCompressSync, brotliDecompress } from "node:zlib";
   *
   * brotliDecompress(brotliCompressSync("hello"), { maxOutputLength: 64 }, (err, result) => {
   *   if (!err) console.log(result.byteLength);
   * });
   * ```
   * @since 0.0.0-alpha.12
   */
  export function brotliDecompress(buf: InputType, options: BrotliOptions, callback: CompressCallback): void;
  /**
   * Create an incremental Brotli compression transform.
   *
   * Large writes emit compressed bytes before `end()`. At most 256 streams may be open per isolate.
   *
   * @param options Optional Brotli parameters.
   * @returns Incremental Brotli compress `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when quality or lgwin is out of range.
   * @throws {Error} with `code` `"EINVAL"` when 256 streams are already open.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { createBrotliCompress } from "node:zlib";
   *
   * const brotli = createBrotliCompress();
   * brotli.on("data", (chunk) => console.log(chunk.byteLength));
   * brotli.end("streaming brotli");
   * ```
   * @since 0.0.0-alpha.12
   */
  export function createBrotliCompress(options?: BrotliOptions): ZlibStream;
  /**
   * Create an incremental Brotli decompression transform.
   *
   * Compressed chunks emit plaintext before `end()`. Output defaults to 64 MiB with a 1000x ratio guard.
   *
   * @param options Optional `maxOutputLength`.
   * @returns Incremental Brotli decompress `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a non-negative integer.
   * @throws {Error} with `code` `"EINVAL"` for a corrupt Brotli stream.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when output or the expansion ratio exceeds the cap.
   * Available on `vjs` and native `vjs-lite`. Not available on `wasm32`.
   * @example
   * ```ts
   * import { brotliCompressSync, createBrotliDecompress } from "node:zlib";
   *
   * const brotli = createBrotliDecompress();
   * brotli.on("data", (chunk) => console.log(new TextDecoder().decode(chunk)));
   * brotli.end(brotliCompressSync("hello"));
   * ```
   * @since 0.0.0-alpha.12
   */
  export function createBrotliDecompress(options?: BrotliOptions): ZlibStream;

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
    /** Synchronously Brotli-compress data. @since 0.0.0-alpha.12 */
    brotliCompressSync: typeof brotliCompressSync;
    /** Synchronously Brotli-decompress data. @since 0.0.0-alpha.12 */
    brotliDecompressSync: typeof brotliDecompressSync;
    /** Asynchronously Brotli-compress data. @since 0.0.0-alpha.12 */
    brotliCompress: typeof brotliCompress;
    /** Asynchronously Brotli-decompress data. @since 0.0.0-alpha.12 */
    brotliDecompress: typeof brotliDecompress;
    /** Create a Brotli compress transform. @since 0.0.0-alpha.12 */
    createBrotliCompress: typeof createBrotliCompress;
    /** Create a Brotli decompress transform. @since 0.0.0-alpha.12 */
    createBrotliDecompress: typeof createBrotliDecompress;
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
