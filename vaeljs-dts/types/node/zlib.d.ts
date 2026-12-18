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
    /**
     * Flush mode constant (`Z_NO_FLUSH`, `Z_PARTIAL_FLUSH`, `Z_SYNC_FLUSH`,
     * `Z_FULL_FLUSH`, `Z_BLOCK`) used as the default for stream `flush()`.
     * `Z_FINISH` is rejected on live streams with `Z_STREAM_ERROR`.
     *
     * @since 0.0.0-alpha.2
     */
    flush?: number;
    /**
     * Flush mode applied when a stream ends (before finalization).
     * `Z_FINISH` (the default behavior) finalizes directly.
     *
     * @since 0.0.0-alpha.2
     */
    finishFlush?: number;
    /**
     * Internal stream chunk size in bytes (must be `>= 64`).
     *
     * @since 0.0.0-alpha.2
     */
    chunkSize?: number;
    /**
     * Base-2 logarithm of the LZ77 history buffer size (`8..=15`). On
     * compression it is written into the zlib CMF header (the deflate coding
     * itself uses the full history buffer with the miniz backend); on
     * decompression any stream history up to 32 KiB is accepted.
     *
     * @since 0.0.0-alpha.2
     */
    windowBits?: number;
    /** Compression level (`-1` or `0..=9`). @since 0.0.0-alpha.2 */
    level?: number;
    /**
     * Memory usage level (`1..=9`). Validated for Node parity; the miniz
     * backend exposes no memLevel knob, so it does not affect output.
     *
     * @since 0.0.0-alpha.2
     */
    memLevel?: number;
    /**
     * Compression strategy constant. Only `Z_DEFAULT_STRATEGY` (`0`) is
     * supported; other values throw `ERR_UNSUPPORTED`.
     *
     * @since 0.0.0-alpha.2
     */
    strategy?: number;
    /**
     * Preset compression dictionary (deflate/inflate family). Streams
     * produced with a dictionary carry the `FDICT` header and need the
     * same dictionary to inflate (`Z_NEED_DICT` otherwise).
     *
     * @since 0.0.0-alpha.2
     */
    dictionary?: ArrayBufferView | ArrayBuffer;
    /**
     * Return `{ buffer, engine }` metadata when `true` on sync calls;
     * `engine.bytesWritten` is the input byte count.
     *
     * @since 0.0.0-alpha.2
     */
    info?: boolean;
    /**
     * Maximum output bytes allowed. Decompression defaults to 1 GiB when
     * absent (with a 1000x expansion-ratio guard above 64 MiB of output);
     * explicit values up to 4 GiB - 1 are accepted and disable the ratio
     * guard. On one-shot compressor calls it caps the compressed output;
     * on compressor streams it is ignored (Node semantics). Excess output
     * fails with `ERR_BUFFER_TOO_LARGE`.
     *
     * @since 0.0.0-alpha.2
     */
    maxOutputLength?: number;
    /** Codec parameter map keyed by `constants.ZSTD_*` or Brotli parameter ids. */
    params?: Record<number, number>;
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
   * Cumulative input is capped at 1 GiB. Decompression output defaults to
   * 1 GiB (explicit `maxOutputLength` up to 4 GiB - 1; ratio guard applies
   * only when none is supplied). At most 4096 streams may be open per
   * isolate and aggregate emitted output across open streams is capped at
   * 1 GiB. Available on `vjs` and native `vjs-lite`. On `wasm32` the
   * fallback buffers input until `end()` before emitting output.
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
     * the first argument is `callback` (or the stream's `flush` option).
     * Deflate-family streams honor `Z_NO_FLUSH`, `Z_PARTIAL_FLUSH`,
     * `Z_SYNC_FLUSH`, `Z_FULL_FLUSH`, and `Z_BLOCK` (mapped to a partial
     * flush) distinctly; Brotli/Zstd streams map flush kinds onto their
     * native flush operation. `Z_FINISH` (and `BROTLI_OPERATION_FINISH` on
     * Brotli streams) is rejected with `Z_STREAM_ERROR` before `end()`.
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
     * Releases the underlying codec handle. Legacy streams release the same
     * handle through `close()` or `_handle.close()`.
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
   * Low-level synchronous handle exposed by legacy zlib streams.
   *
   * This is the `pngjs` `sync-inflate` escape hatch, not part of the
   * `create*` factory surface. Close it with `close()` when finished.
   *
   * @since 0.0.0-alpha.14
   */
  export interface ZlibLegacyHandle {
    /**
     * Write a bounded input slice synchronously, copying decoded output into
     * `out`.
     *
     * Codec failures — including the legacy 16 MiB decoded-output ceiling or a
     * smaller caller `maxOutputLength` — are reported by emitting `"error"` on
     * the owning stream and returning `[0, outLen]`; they are not thrown. An
     * unhandled `"error"` (no listener) surfaces as a throw from `emit`.
     *
     * @returns A `[status, remaining]` pair. `remaining` is unused room in
     * `out`; it is `0` when the internal output buffer filled the slice.
     * @throws {TypeError} when `chunk` is not a supported byte source.
     * @throws {RangeError} when the bytes copied into `out` starting at
     * `outOff` exceed `out.length`.
     * @example
     * ```ts
     * import { Inflate, deflateSync, constants } from "node:zlib";
     *
     * const inflate = new Inflate({ chunkSize: 64 });
     * const compressed = deflateSync("hello");
     * const [, remaining] = inflate._handle.writeSync(
     *   constants.Z_FINISH, compressed, 0, compressed.length,
     *   inflate._buffer, 0, inflate._chunkSize,
     * );
     * console.log(remaining);
     * inflate._handle.close();
     * ```
     * @since 0.0.0-alpha.14
     */
    writeSync(
      flushFlag: number,
      chunk: InputType,
      inOff: number,
      inLen: number,
      out: Uint8Array,
      outOff: number,
      outLen: number,
    ): [number, number];
    /**
     * Release the underlying codec handle. Safe to call more than once.
     *
     * @example
     * ```ts
     * import { Inflate } from "node:zlib";
     *
     * const inflate = new Inflate();
     * inflate._handle.close();
     * ```
     * @since 0.0.0-alpha.14
     */
    close(): void;
  }

  /**
   * Incremental transform returned by the legacy `zlib.Deflate`,
   * `zlib.Inflate`, and sibling constructors.
   *
   * Adds the `_processChunk` and `_handle` escape hatches used by packages
   * such as `pngjs` on top of the normal {@link ZlibStream} write/end/flush/
   * destroy lifecycle. Legacy decompressors bound output to 16 MiB.
   *
   * @since 0.0.0-alpha.14
   */
  export interface ZlibLegacyStream extends ZlibStream {
    /**
     * Internal synchronous one-shot entry point used by legacy callers such as
     * `pngjs`'s sync inflate.
     *
     * With a callback, the result is delivered asynchronously exactly once and
     * the method returns `undefined`. Without one, the compressed or
     * decompressed bytes are returned synchronously.
     *
     * Legacy decompression uses the constructor's `maxOutputLength` when it is
     * smaller than 16 MiB, and otherwise caps decoded output at 16 MiB. A
     * declared limit above 16 MiB is rejected when the stream is constructed.
     * There is no separate legacy input bound on this one-shot path; 16 MiB is
     * the decoded-output ceiling, not an input limit.
     *
     * @param chunk Input bytes.
     * @param flushFlag Optional flush constant; omitted when the second argument is the callback.
     * @param callback Optional asynchronous completion callback.
     * @returns Synchronous result bytes, or `undefined` when `callback` is given.
     * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` in the synchronous
     * form when decoded output exceeds the 16 MiB ceiling or caller limit. The
     * callback form delivers the same error as its first argument.
     * @throws {TypeError} when the input is not a supported byte source.
     * @example
     * ```ts
     * import { Inflate, deflateSync, constants } from "node:zlib";
     *
     * const inflate = new Inflate();
     * const out = inflate._processChunk(deflateSync("hello"), constants.Z_FINISH);
     * console.log(out.length);
     * inflate.destroy();
     * ```
     * @since 0.0.0-alpha.14
     */
    _processChunk(
      chunk: InputType,
      flushFlag?: number | ((error: Error | null, result?: Uint8Array) => void),
      callback?: (error: Error | null, result?: Uint8Array) => void,
    ): Uint8Array | undefined;
    /**
     * Low-level handle used by `pngjs`'s synchronous inflate path.
     *
     * @since 0.0.0-alpha.14
     */
    _handle: ZlibLegacyHandle;
  }

  /**
   * Legacy zlib constructor that is both callable and newable.
   *
   * Supports `new zlib.Inflate(options)`, `zlib.Inflate(options)`, and the
   * `zlib.Inflate.call(this, options)` pattern used by `pngjs`.
   *
   * Every instance owns a codec handle. Destroy it with `destroy()`/`close()`,
   * or with `_handle.close()` when using only the synchronous path, so the
   * 256-handle isolate limit is not exhausted.
   *
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when a decompression
   * `maxOutputLength` exceeds 16 MiB or is invalid.
   * @throws {TypeError} when options have an invalid shape.
   *
   * @since 0.0.0-alpha.14
   */
  export interface ZlibLegacyConstructor {
    /**
     * Construct with `new`.
     *
     * @example
     * ```ts
     * import { Inflate } from "node:zlib";
     *
     * const inflate = new Inflate({ chunkSize: 64 });
     * inflate.end();
     * inflate.destroy();
     * ```
     * @since 0.0.0-alpha.14
     */
    new (options?: ZlibOptions): ZlibLegacyStream;
    /**
     * Construct without `new`.
     *
     * @example
     * ```ts
     * import { Inflate } from "node:zlib";
     *
     * const inflate = Inflate({ chunkSize: 64 });
     * inflate.end();
     * inflate.destroy();
     * ```
     * @since 0.0.0-alpha.14
     */
    (options?: ZlibOptions): ZlibLegacyStream;
    /** Shared prototype. @since 0.0.0-alpha.14 */
    readonly prototype: ZlibLegacyStream;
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
    /** Default Zstd compression level (`3`). */
    readonly ZSTD_CLEVEL_DEFAULT: number;
    /** Zstd compression-level parameter id (`100`). */
    readonly ZSTD_c_compressionLevel: number;
    /** Zstd lgwin-log parameter id (`101`). */
    readonly ZSTD_c_windowLog: number;
    /** Zstd hash-log parameter id (`102`). */
    readonly ZSTD_c_hashLog: number;
    /** Zstd chain-log parameter id (`103`). */
    readonly ZSTD_c_chainLog: number;
    /** Zstd search-log parameter id (`104`). */
    readonly ZSTD_c_searchLog: number;
    /** Zstd minimum-match parameter id (`105`). */
    readonly ZSTD_c_minMatch: number;
    /** Zstd target-length parameter id (`106`). */
    readonly ZSTD_c_targetLength: number;
    /** Zstd strategy parameter id (`107`). */
    readonly ZSTD_c_strategy: number;
    /** Zstd long-distance matching parameter id (`160`). */
    readonly ZSTD_c_enableLongDistanceMatching: number;
    /** Zstd LDM hash-log parameter id (`161`). */
    readonly ZSTD_c_ldmHashLog: number;
    /** Zstd LDM minimum-match parameter id (`162`). */
    readonly ZSTD_c_ldmMinMatch: number;
    /** Zstd LDM bucket-size parameter id (`163`). */
    readonly ZSTD_c_ldmBucketSizeLog: number;
    /** Zstd LDM hash-rate parameter id (`164`). */
    readonly ZSTD_c_ldmHashRateLog: number;
    /** Zstd content-size flag parameter id (`200`). */
    readonly ZSTD_c_contentSizeFlag: number;
    /** Zstd checksum flag parameter id (`201`). */
    readonly ZSTD_c_checksumFlag: number;
    /** Zstd dictionary-id flag parameter id (`202`). */
    readonly ZSTD_c_dictIDFlag: number;
    /** Zstd worker-count parameter id (`400`). */
    readonly ZSTD_c_nbWorkers: number;
    /** Zstd job-size parameter id (`401`). */
    readonly ZSTD_c_jobSize: number;
    /** Zstd overlap-log parameter id (`402`). */
    readonly ZSTD_c_overlapLog: number;
    /** Zstd maximum lgwin-log parameter id (`100`). */
    readonly ZSTD_d_windowLogMax: number;
    /** Zstd fast strategy (`1`). */
    readonly ZSTD_fast: number;
    /** Zstd double-fast strategy (`2`). */
    readonly ZSTD_dfast: number;
    /** Zstd greedy strategy (`3`). */
    readonly ZSTD_greedy: number;
    /** Zstd lazy strategy (`4`). */
    readonly ZSTD_lazy: number;
    /** Zstd lazy2 strategy (`5`). */
    readonly ZSTD_lazy2: number;
    /** Zstd btlazy2 strategy (`6`). */
    readonly ZSTD_btlazy2: number;
    /** Zstd btopt strategy (`7`). */
    readonly ZSTD_btopt: number;
    /** Zstd btultra strategy (`8`). */
    readonly ZSTD_btultra: number;
    /** Zstd btultra2 strategy (`9`). */
    readonly ZSTD_btultra2: number;
    /** Zstd success code (`0`). */
    readonly ZSTD_error_no_error: number;
    /** Zstd generic error (`1`). */
    readonly ZSTD_error_GENERIC: number;
    /** Zstd unknown-prefix error (`10`). */
    readonly ZSTD_error_prefix_unknown: number;
    /** Zstd unsupported-version error (`12`). */
    readonly ZSTD_error_version_unsupported: number;
    /** Zstd unsupported frame parameter (`14`). */
    readonly ZSTD_error_frameParameter_unsupported: number;
    /** Zstd lgwin-too-large error (`16`). */
    readonly ZSTD_error_frameParameter_windowTooLarge: number;
    /** Zstd corruption error (`20`). */
    readonly ZSTD_error_corruption_detected: number;
    /** Zstd checksum error (`22`). */
    readonly ZSTD_error_checksum_wrong: number;
    /** Zstd corrupted dictionary (`30`). */
    readonly ZSTD_error_dictionary_corrupted: number;
    /** Zstd wrong dictionary (`32`). */
    readonly ZSTD_error_dictionary_wrong: number;
    /** Zstd dictionary creation failure (`34`). */
    readonly ZSTD_error_dictionaryCreation_failed: number;
    /** Zstd unsupported parameter (`40`). */
    readonly ZSTD_error_parameter_unsupported: number;
    /** Zstd parameter out of bounds (`42`). */
    readonly ZSTD_error_parameter_outOfBound: number;
    /** Zstd table log too large (`44`). */
    readonly ZSTD_error_tableLog_tooLarge: number;
    /** Zstd max symbol too large (`46`). */
    readonly ZSTD_error_maxSymbolValue_tooLarge: number;
    /** Zstd max symbol too small (`48`). */
    readonly ZSTD_error_maxSymbolValue_tooSmall: number;
    /** Zstd wrong stage (`60`). */
    readonly ZSTD_error_stage_wrong: number;
    /** Zstd missing init (`62`). */
    readonly ZSTD_error_init_missing: number;
    /** Zstd allocation failure (`64`). */
    readonly ZSTD_error_memory_allocation: number;
    /** Zstd workspace too small (`66`). */
    readonly ZSTD_error_workSpace_tooSmall: number;
    /** Zstd destination too small (`70`). */
    readonly ZSTD_error_dstSize_tooSmall: number;
    /** Zstd source size wrong (`72`). */
    readonly ZSTD_error_srcSize_wrong: number;
    /** Zstd destination full (`80`). */
    readonly ZSTD_error_noForwardProgress_destFull: number;
    /** Zstd input empty (`82`). */
    readonly ZSTD_error_noForwardProgress_inputEmpty: number;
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
    readonly BROTLI_DECODE: number;
    readonly BROTLI_DECODER_ERROR_ALLOC_BLOCK_TYPE_TREES: number;
    readonly BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MAP: number;
    readonly BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MODES: number;
    readonly BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_1: number;
    readonly BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_2: number;
    readonly BROTLI_DECODER_ERROR_ALLOC_TREE_GROUPS: number;
    readonly BROTLI_DECODER_ERROR_COMPOUND_DICTIONARY: number;
    readonly BROTLI_DECODER_ERROR_DICTIONARY_NOT_SET: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_1: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_2: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_BLOCK_SWITCH: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_CL_SPACE: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_CONTEXT_MAP_REPEAT: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_DICTIONARY: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_DISTANCE: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_META_NIBBLE: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_NIBBLE: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_HUFFMAN_SPACE: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_PADDING_1: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_PADDING_2: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_RESERVED: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_ALPHABET: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_SAME: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_TRANSFORM: number;
    readonly BROTLI_DECODER_ERROR_FORMAT_WINDOW_BITS: number;
    readonly BROTLI_DECODER_ERROR_INVALID_ARGUMENTS: number;
    readonly BROTLI_DECODER_ERROR_UNREACHABLE: number;
    readonly BROTLI_DECODER_NEEDS_MORE_INPUT: number;
    readonly BROTLI_DECODER_NEEDS_MORE_OUTPUT: number;
    readonly BROTLI_DECODER_NO_ERROR: number;
    readonly BROTLI_DECODER_PARAM_DISABLE_RING_BUFFER_REALLOCATION: number;
    readonly BROTLI_DECODER_PARAM_LARGE_WINDOW: number;
    readonly BROTLI_DECODER_RESULT_ERROR: number;
    readonly BROTLI_DECODER_RESULT_NEEDS_MORE_INPUT: number;
    readonly BROTLI_DECODER_RESULT_NEEDS_MORE_OUTPUT: number;
    readonly BROTLI_DECODER_RESULT_SUCCESS: number;
    readonly BROTLI_DECODER_SUCCESS: number;
    readonly BROTLI_DEFAULT_MODE: number;
    readonly BROTLI_ENCODE: number;
    readonly BROTLI_LARGE_MAX_WINDOW_BITS: number;
    readonly BROTLI_MAX_INPUT_BLOCK_BITS: number;
    readonly BROTLI_MIN_INPUT_BLOCK_BITS: number;
    readonly BROTLI_PARAM_DISABLE_LITERAL_CONTEXT_MODELING: number;
    readonly BROTLI_PARAM_LARGE_WINDOW: number;
    readonly BROTLI_PARAM_LGBLOCK: number;
    readonly BROTLI_PARAM_NDIRECT: number;
    readonly BROTLI_PARAM_NPOSTFIX: number;
    readonly DEFLATE: number;
    readonly DEFLATERAW: number;
    readonly GUNZIP: number;
    readonly GZIP: number;
    readonly INFLATE: number;
    readonly INFLATERAW: number;
    readonly UNZIP: number;
    readonly ZLIB_VERNUM: number;
    readonly ZSTD_COMPRESS: number;
    readonly ZSTD_DECOMPRESS: number;
    readonly ZSTD_e_continue: number;
    readonly ZSTD_e_end: number;
    readonly ZSTD_e_flush: number;
    readonly ZSTD_error_dstBuffer_null: number;
    readonly ZSTD_error_literals_headerWrong: number;
    readonly ZSTD_error_parameter_combination_unsupported: number;
    readonly ZSTD_error_stabilityCondition_notRespected: number;
  }

  /**
   * Options for Brotli compress and decompress helpers.
   *
   * Options (including `params` entries) are read through the prototype
   * chain, as in Node. Only `BROTLI_PARAM_QUALITY` (`0..=11`)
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
    /** Maximum decompressed output bytes (default 1 GiB, hard max 4 GiB - 1). @since 0.0.0-alpha.12 */
    maxOutputLength?: number;
  }

  /**
   * Synchronously compress `buf` with gzip.
   *
   * Compressed bytes are produced by the pure-Rust miniz backend and are
   * not byte-identical to Node's zlib output (the gzip OS header byte is
   * `3` on Unix, matching Node, but deflate block choices differ), so
   * content hashes of compressed output differ between engines.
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
   * Cumulative input is capped at 1 GiB. At most 4096 streams may be open per isolate.
   *
   * @param options Optional compression options (`level`, `maxOutputLength`).
   * @returns Incremental gzip `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `level` is outside `-1` or `0..=9`.
   * @throws {Error} with `code` `"EINVAL"` when 4096 streams are already open.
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
   * Output defaults to 1 GiB and fails closed above a 1000x expansion after 64 MiB of output (only when no `maxOutputLength` is given).
   *
   * @param options Optional decompression options (`maxOutputLength`).
   * @returns Incremental gunzip `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a positive integer.
   * @throws {Error} with `code` `"EINVAL"` for a corrupt gzip stream or when 4096 streams are open.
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
   * Writes emit compressed bytes before `end()`. Cumulative input is capped at 1 GiB.
   * At most 4096 streams may be open per isolate.
   *
   * @param options Optional compression options (`level`, `maxOutputLength`).
   * @returns Incremental deflate `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `level` is outside `-1` or `0..=9`.
   * @throws {Error} with `code` `"EINVAL"` when 4096 streams are already open.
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
   * Compressed chunks emit plaintext before `end()`. Output defaults to 1 GiB and
   * fails closed above a 1000x expansion after 64 MiB of output (only when no `maxOutputLength` is given).
   *
   * @param options Optional decompression options (`maxOutputLength`).
   * @returns Incremental inflate `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a positive integer.
   * @throws {Error} with `code` `"EINVAL"` for a corrupt deflate stream or when 4096 streams are open.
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
   * Writes emit compressed bytes before `end()`. Cumulative input is capped at 1 GiB.
   * At most 4096 streams may be open per isolate.
   *
   * @param options Optional compression options (`level`, `maxOutputLength`).
   * @returns Incremental raw deflate `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `level` is outside `-1` or `0..=9`.
   * @throws {Error} with `code` `"EINVAL"` when 4096 streams are already open.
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
   * Compressed chunks emit plaintext before `end()`. Output defaults to 1 GiB and
   * fails closed above a 1000x expansion after 64 MiB of output (only when no `maxOutputLength` is given).
   *
   * @param options Optional decompression options (`maxOutputLength`).
   * @returns Incremental raw inflate `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a positive integer.
   * @throws {Error} with `code` `"EINVAL"` for a corrupt raw deflate stream or when 4096 streams are open.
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
   * chunk. Output defaults to 1 GiB and fails closed above a 1000x expansion after 64 MiB of output (only when no `maxOutputLength` is given).
   *
   * @param options Optional decompression options (`maxOutputLength`).
   * @returns Incremental unzip `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a positive integer.
   * @throws {Error} with `code` `"EINVAL"` for a corrupt gzip or deflate stream, or when 4096 streams are open.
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
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `buf` exceeds 1 GiB.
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
   * Output defaults to 1 GiB (hard max 4 GiB - 1) and fails closed above a 1000x expansion after 64 MiB of output (only when no `maxOutputLength` is given).
   *
   * @param buf Brotli-compressed input.
   * @param options Optional `maxOutputLength`.
   * @returns Decompressed `Buffer` (`Uint8Array` subclass).
   * @throws {TypeError} with `code` `"ERR_INVALID_ARG_TYPE"` when `options` is not an object.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a positive integer.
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
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a positive integer.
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
   * Large writes emit compressed bytes before `end()`. At most 4096 streams may be open per isolate.
   *
   * @param options Optional Brotli parameters.
   * @returns Incremental Brotli compress `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when quality or lgwin is out of range.
   * @throws {Error} with `code` `"EINVAL"` when 4096 streams are already open.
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
   * Compressed chunks emit plaintext before `end()`. Output defaults to 1 GiB with a 1000x ratio guard above 64 MiB of output (only when no `maxOutputLength` is given).
   *
   * @param options Optional `maxOutputLength`.
   * @returns Incremental Brotli decompress `ZlibStream`.
   * @throws {RangeError} with `code` `"ERR_OUT_OF_RANGE"` when `maxOutputLength` is not a positive integer.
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
   * Synchronously compress `buf` with Zstandard.
   * @param buf Bytes or UTF-8 string to compress.
   * @param options Optional level and `info`.
   * @returns Compressed bytes.
   * @example
   * ```ts
   * import { zstdCompressSync, zstdDecompressSync } from "node:zlib";
   * const packed = zstdCompressSync("vaeljs");
   * console.log(new TextDecoder().decode(zstdDecompressSync(packed)));
   * ```
   */
  export function zstdCompressSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Synchronously decompress Zstandard `buf`.
   *
   * `params[ZSTD_d_windowLogMax]` is rejected with `ERR_OUT_OF_RANGE` when
   * `2^log` exceeds `maxOutputLength` or the log exceeds 27. A frame whose
   * log exceeds that cap fails closed before the decoder allocates it.
   *
   * @param buf Compressed bytes.
   * @param options Optional lgwin log and output cap.
   * @returns Decompressed bytes.
   * @example
   * ```ts
   * import { constants, zstdCompressSync, zstdDecompressSync } from "node:zlib";
   * const plain = zstdDecompressSync(zstdCompressSync("vaeljs"), { params: { [constants.ZSTD_d_windowLogMax]: 23 } });
   * console.log(plain.byteLength);
   * ```
   */
  export function zstdDecompressSync(buf: InputType, options?: ZlibOptions): Uint8Array;
  /**
   * Asynchronously compress `buf` with Zstandard.
   * @param buf Bytes or UTF-8 string to compress.
   * @param callback Completion callback.
   * @example
   * ```ts
   * import { zstdCompress } from "node:zlib";
   * zstdCompress("vaeljs", (err, out) => { if (!err) console.log(out.byteLength); });
   * ```
   */
  export function zstdCompress(buf: InputType, callback: CompressCallback): void;
  /**
   * Asynchronously compress `buf` with Zstandard and options.
   * @param buf Bytes or UTF-8 string to compress.
   * @param options Optional compression level.
   * @param callback Completion callback.
   * @example
   * ```ts
   * import { constants, zstdCompress } from "node:zlib";
   * zstdCompress("vaeljs", { params: { [constants.ZSTD_c_compressionLevel]: 3 } }, (err, out) => { if (!err) console.log(out.byteLength); });
   * ```
   */
  export function zstdCompress(buf: InputType, options: ZlibOptions, callback: CompressCallback): void;
  /**
   * Asynchronously decompress Zstandard `buf`.
   * @param buf Compressed bytes.
   * @param callback Completion callback.
   * @example
   * ```ts
   * import { zstdCompressSync, zstdDecompress } from "node:zlib";
   * zstdDecompress(zstdCompressSync("vaeljs"), (err, out) => { if (!err) console.log(new TextDecoder().decode(out)); });
   * ```
   */
  export function zstdDecompress(buf: InputType, callback: CompressCallback): void;
  /**
   * Asynchronously decompress Zstandard `buf` with options.
   * @param buf Compressed bytes.
   * @param options Optional lgwin log and output cap.
   * @param callback Completion callback.
   * @example
   * ```ts
   * import { constants, zstdCompressSync, zstdDecompress } from "node:zlib";
   * zstdDecompress(zstdCompressSync("vaeljs"), { params: { [constants.ZSTD_d_windowLogMax]: 23 } }, (err, out) => { if (!err) console.log(out.byteLength); });
   * ```
   */
  export function zstdDecompress(buf: InputType, options: ZlibOptions, callback: CompressCallback): void;
  /**
   * Create a Zstandard compress transform.
   * @param options Optional compression level.
   * @returns Incremental Zstd compress stream.
   * @example
   * ```ts
   * import { createZstdCompress } from "node:zlib";
   * const stream = createZstdCompress();
   * stream.end("vaeljs");
   * ```
   */
  export function createZstdCompress(options?: ZlibOptions): ZlibStream;
  /**
   * Create a Zstandard decompress transform.
   *
   * `windowLogMax` is capped by `maxOutputLength` before any compressed byte
   * is written. A payload that expands past that cap errors. An explicit log
   * whose byte size exceeds the cap is rejected with `ERR_OUT_OF_RANGE`.
   *
   * @param options Optional `params[ZSTD_d_windowLogMax]` and `maxOutputLength`.
   * @returns Incremental Zstd decompress stream.
   * @example
   * ```ts
   * import { constants, createZstdDecompress, zstdCompressSync } from "node:zlib";
   * const stream = createZstdDecompress({ params: { [constants.ZSTD_d_windowLogMax]: 23 } });
   * stream.end(zstdCompressSync("vaeljs"));
   * ```
   */
  export function createZstdDecompress(options?: ZlibOptions): ZlibStream;

  /**
   * Legacy deflate constructor (callable and newable).
   *
   * @since 0.0.0-alpha.14
   */
  export const Deflate: ZlibLegacyConstructor;
  /**
   * Legacy inflate constructor (callable and newable).
   *
   * @since 0.0.0-alpha.14
   */
  export const Inflate: ZlibLegacyConstructor;
  /**
   * Legacy gzip constructor (callable and newable).
   *
   * @since 0.0.0-alpha.14
   */
  export const Gzip: ZlibLegacyConstructor;
  /**
   * Legacy gunzip constructor (callable and newable).
   *
   * @since 0.0.0-alpha.14
   */
  export const Gunzip: ZlibLegacyConstructor;
  /**
   * Legacy raw-deflate constructor (callable and newable).
   *
   * @since 0.0.0-alpha.14
   */
  export const DeflateRaw: ZlibLegacyConstructor;
  /**
   * Legacy raw-inflate constructor (callable and newable).
   *
   * @since 0.0.0-alpha.14
   */
  export const InflateRaw: ZlibLegacyConstructor;
  /**
   * Legacy unzip constructor (callable and newable).
   *
   * @since 0.0.0-alpha.14
   */
  export const Unzip: ZlibLegacyConstructor;
  /**
   * Legacy Brotli-compress constructor (callable and newable).
   *
   * @since 0.0.0-alpha.14
   */
  export const BrotliCompress: ZlibLegacyConstructor;
  /**
   * Legacy Brotli-decompress constructor (callable and newable).
   *
   * @since 0.0.0-alpha.14
   */
  export const BrotliDecompress: ZlibLegacyConstructor;
  /**
   * Legacy Zstd-compress constructor (callable and newable).
   *
   * @since 0.0.0-alpha.14
   */
  export const ZstdCompress: ZlibLegacyConstructor;
  /**
   * Legacy Zstd-decompress constructor (callable and newable).
   *
   * @since 0.0.0-alpha.14
   */
  export const ZstdDecompress: ZlibLegacyConstructor;

  /**
   * Minimum chunk size accepted by legacy zlib streams (`64`).
   *
   * @since 0.0.0-alpha.14
   */
  export const Z_MIN_CHUNK: number;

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
    /** Synchronously Zstd-compress data. */
    zstdCompressSync: typeof zstdCompressSync;
    /** Synchronously Zstd-decompress data. */
    zstdDecompressSync: typeof zstdDecompressSync;
    /** Asynchronously Zstd-compress data. */
    zstdCompress: typeof zstdCompress;
    /** Asynchronously Zstd-decompress data. */
    zstdDecompress: typeof zstdDecompress;
    /** Create a Zstd compress transform. */
    createZstdCompress: typeof createZstdCompress;
    /** Create a Zstd decompress transform. */
    createZstdDecompress: typeof createZstdDecompress;
    /** Legacy deflate constructor. @since 0.0.0-alpha.14 */
    Deflate: typeof Deflate;
    /** Legacy inflate constructor. @since 0.0.0-alpha.14 */
    Inflate: typeof Inflate;
    /** Legacy gzip constructor. @since 0.0.0-alpha.14 */
    Gzip: typeof Gzip;
    /** Legacy gunzip constructor. @since 0.0.0-alpha.14 */
    Gunzip: typeof Gunzip;
    /** Legacy raw-deflate constructor. @since 0.0.0-alpha.14 */
    DeflateRaw: typeof DeflateRaw;
    /** Legacy raw-inflate constructor. @since 0.0.0-alpha.14 */
    InflateRaw: typeof InflateRaw;
    /** Legacy unzip constructor. @since 0.0.0-alpha.14 */
    Unzip: typeof Unzip;
    /** Legacy Brotli-compress constructor. @since 0.0.0-alpha.14 */
    BrotliCompress: typeof BrotliCompress;
    /** Legacy Brotli-decompress constructor. @since 0.0.0-alpha.14 */
    BrotliDecompress: typeof BrotliDecompress;
    /** Legacy Zstd-compress constructor. @since 0.0.0-alpha.14 */
    ZstdCompress: typeof ZstdCompress;
    /** Legacy Zstd-decompress constructor. @since 0.0.0-alpha.14 */
    ZstdDecompress: typeof ZstdDecompress;
    /** Minimum legacy zlib chunk size (`64`). @since 0.0.0-alpha.14 */
    readonly Z_MIN_CHUNK: number;
  };
  /**
   * Default export object providing all `node:zlib` functions, stream factories, and constants.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
