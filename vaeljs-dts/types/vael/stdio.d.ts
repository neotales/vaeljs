/**
 * Bounded synchronous byte readers, writers, and standard streams.
 *
 * Available in native `vjs` and native `vjs-lite` (default `vael-stdio` feature;
 * absent on `wasm32`). Host stream calls can block indefinitely and synchronous
 * writes run on the JS thread; a blocked pipe or terminal read is not
 * cancellable from JavaScript. Embedders must supply a finite or EOF-producing
 * reader with `RuntimeOptions::with_stdin`; worker termination does not cancel
 * a blocked host read.
 *
 * These classes are byte-orientation helpers, not Node or WHATWG streams. On a
 * Windows interactive console, stdin delivers raw code-page bytes rather than
 * UTF-8 text; decode with `TextDecoder` and normalize `\r\n` yourself. The
 * module exposes no TTY detection, terminal size, or raw-mode API, and
 * `node:tty` `setRawMode` has no native implementation in this runtime.
 *
 * @example
 * ```ts
 * import { Readable, Writable, stdout } from "vael:stdio";
 *
 * const reader = new Readable(new Uint8Array([104, 105]));
 * const out = new Uint8Array(2);
 * reader.readSync(out);
 * reader.close();
 *
 * const writer = new Writable();
 * writer.writeSync("hello\n");
 * writer.end();
 * stdout.writeSync(writer.toUint8Array());
 * writer.close();
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:stdio" {
  /**
   * Maximum byte capacity of one memory-backed stream or single `writeSync`
   * chunk (`8 MiB` / `8_388_608` bytes).
   *
   * @since 0.0.0-alpha.0
   */
  export const MAX_BYTES: 8388608;

  /**
   * Error codes reported on `StdioError.code`.
   *
   * @since 0.0.0-alpha.0
   */
  export type StdioErrorCode =
    | "VAEL_STDIO_DETACHED"
    | "VAEL_STDIO_LIMIT"
    | "VAEL_STDIO_ARGUMENT"
    | "VAEL_STDIO_UNAVAILABLE"
    | "VAEL_STDIO_READ"
    | "VAEL_STDIO_WRITE"
    | "VAEL_STDIO_CLOSED"
    | "VAEL_STDIO_ENDED"
    | "VAEL_STDIO_NOT_MEMORY";

  /**
   * Error thrown by `vael:stdio` operations, with an own stable `code`.
   *
   * @since 0.0.0-alpha.0
   */
  export class StdioError extends Error {
    /**
     * Create a `StdioError`.
     *
     * @param code Machine-readable `StdioErrorCode`.
     * @param message Human-readable error message.
     * @example
     * ```ts
     * import { StdioError } from "vael:stdio";
     *
     * const err = new StdioError("VAEL_STDIO_LIMIT", "too large");
     * console.log(err.code); // "VAEL_STDIO_LIMIT"
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor(code: StdioErrorCode, message: string);

    /** Error name (`"StdioError"`). @since 0.0.0-alpha.0 */
    override name: "StdioError";

    /** Stable machine-readable error code. @since 0.0.0-alpha.0 */
    code: StdioErrorCode;
  }

  /**
   * Synchronous byte reader over either an owned snapshot copy of a
   * `Uint8Array` or, with `Readable.from`, a caller-owned live view.
   *
   * @since 0.0.0-alpha.0
   */
  export class Readable {
    /**
     * Copy `bytes` (attached view, at most `MAX_BYTES`) into reader-owned storage.
     *
     * @param bytes Attached source byte view (at most `MAX_BYTES`).
     * @throws {TypeError} when `bytes` is not a `Uint8Array` or arity is wrong.
     * @throws {StdioError} with `code` `"VAEL_STDIO_DETACHED"` or `"VAEL_STDIO_LIMIT"`.
     * @example
     * ```ts
     * import { Readable } from "vael:stdio";
     *
     * const reader = new Readable(new Uint8Array([65, 66, 67]));
     * console.log(reader.remaining); // 3
     * reader.close();
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor(bytes: Uint8Array);

    /**
     * Create a zero-copy reader over an attached view without the snapshot copy
     * or `MAX_BYTES` constructor limit. Later caller mutation or detachment is
     * visible to the reader.
     *
     * @param bytes Attached source byte view.
     * @returns Reader over `bytes` without copying.
     * @throws {TypeError} when `bytes` is not a `Uint8Array` or arity is wrong.
     * @throws {StdioError} with `code` `"VAEL_STDIO_DETACHED"`.
     * @example
     * ```ts
     * import { Readable } from "vael:stdio";
     *
     * const reader = Readable.from(new Uint8Array([1, 2, 3]));
     * console.log(reader.remaining); // 3
     * reader.close();
     * ```
     * @since 0.0.0-alpha.0
     */
    static from(bytes: Uint8Array): Readable;

    /** Remaining unread bytes (`0` at EOF and after `close()`). @since 0.0.0-alpha.0 */
    readonly remaining: number;

    /** Whether `close()` has been called. @since 0.0.0-alpha.0 */
    readonly closed: boolean;

    /**
     * Copy up to `target.byteLength` remaining bytes into `target`, returning
     * the number of bytes copied (`0` at EOF). `target` must be at most
     * `MAX_BYTES`.
     *
     * @param target Attached, non-empty `Uint8Array` of at most `MAX_BYTES`.
     * @returns Number of bytes copied into `target` (`0` at EOF).
     * @throws {TypeError} when `target` is not a `Uint8Array` or arity is wrong.
     * @throws {StdioError} with `code` `"VAEL_STDIO_CLOSED"`, `"VAEL_STDIO_DETACHED"`,
     * `"VAEL_STDIO_ARGUMENT"` (empty `target`), or `"VAEL_STDIO_LIMIT"`.
     * @example
     * ```ts
     * import { Readable } from "vael:stdio";
     *
     * const r = new Readable(new Uint8Array([1, 2, 3]));
     * const buf = new Uint8Array(2);
     * console.log(r.readSync(buf), r.remaining); // 2 1
     * r.close();
     * ```
     * @since 0.0.0-alpha.0
     */
    readSync(target: Uint8Array): number;

    /**
     * Copy all remaining bytes into a fresh `Uint8Array` and advance to EOF.
     *
     * @returns Fresh copy of the remaining bytes (at most `MAX_BYTES`).
     * @throws {StdioError} with `code` `"VAEL_STDIO_CLOSED"`,
     * `"VAEL_STDIO_DETACHED"`, or `"VAEL_STDIO_LIMIT"`.
     * @example
     * ```ts
     * import { Readable } from "vael:stdio";
     *
     * const all = new Readable(new Uint8Array([1, 2])).readAll();
     * console.log(all.length); // 2
     * ```
     * @since 0.0.0-alpha.0
     */
    readAll(): Uint8Array;

    /**
     * Read one UTF-8 line ending at `\n` (or EOF), advancing past the line
     * terminator.
     *
     * @returns Decoded line without the terminator, or `null` at EOF.
     * @throws {StdioError} with `code` `"VAEL_STDIO_CLOSED"`,
     * `"VAEL_STDIO_DETACHED"`, `"VAEL_STDIO_LIMIT"`, or `"VAEL_STDIO_UNAVAILABLE"`.
     * @example
     * ```ts
     * import { Readable } from "vael:stdio";
     *
     * const line = new Readable(new TextEncoder().encode("hi\n")).readLine();
     * console.log(line); // "hi"
     * ```
     * @since 0.0.0-alpha.0
     */
    readLine(): string | null;

    /**
     * Release the snapshot or live view reference. Idempotent.
     *
     * @example
     * ```ts
     * import { Readable } from "vael:stdio";
     *
     * const reader = new Readable(new Uint8Array([1, 2]));
     * reader.close();
     * console.log(reader.closed, reader.remaining); // true 0
     * ```
     * @since 0.0.0-alpha.0
     */
    close(): void;
  }

  /**
   * Synchronous byte writer (a bounded in-memory buffer or a shared host stream
   * `stdout`/`stderr`). Writes to host streams are synchronous and flush before
   * returning.
   *
   * @since 0.0.0-alpha.0
   */
  export class Writable {
    /**
     * Create an empty memory-backed writer (capacity bounded by `MAX_BYTES`).
     *
     * @throws {TypeError} when any argument is supplied.
     * @example
     * ```ts
     * import { Writable } from "vael:stdio";
     *
     * const writer = new Writable();
     * console.log(writer.kind, writer.length); // "memory" 0
     * writer.close();
     * ```
     * @since 0.0.0-alpha.0
     */
    constructor();

    /** Stream backing kind. @since 0.0.0-alpha.0 */
    readonly kind: "memory" | "stdout" | "stderr";

    /**
     * Bytes retained by a memory writer (`0` for host streams or after `close()`).
     *
     * @since 0.0.0-alpha.0
     */
    readonly length: number;

    /** Whether `close()` has been called. @since 0.0.0-alpha.0 */
    readonly closed: boolean;

    /** Whether `end()` or `close()` has been called. @since 0.0.0-alpha.0 */
    readonly ended: boolean;

    /**
     * Synchronously append `chunk` (or write it to the host stream), returning
     * the number of bytes accepted. Host writes flush before returning and may
     * have written part or all of the chunk before reporting an I/O error. A
     * closed pipe (`EPIPE`) is treated as benign and returns the chunk length.
     *
     * @param chunk `Uint8Array` or UTF-8 string (total memory capacity max `MAX_BYTES`).
     * @returns Number of bytes written.
     * @throws {TypeError} on invalid argument type or arity.
     * @throws {StdioError} with `code` `"VAEL_STDIO_CLOSED"`,
     * `"VAEL_STDIO_ENDED"`, `"VAEL_STDIO_DETACHED"`, `"VAEL_STDIO_LIMIT"`, or `"VAEL_STDIO_WRITE"`.
     * @example
     * ```ts
     * import { Writable } from "vael:stdio";
     *
     * const w = new Writable();
     * console.log(w.writeSync("hello")); // 5
     * w.close();
     * ```
     * @since 0.0.0-alpha.0
     */
    writeSync(chunk: Uint8Array | string): number;

    /**
     * Stop accepting writes while keeping memory-backed content readable. Idempotent.
     *
     * @example
     * ```ts
     * import { Writable } from "vael:stdio";
     *
     * const writer = new Writable();
     * writer.writeSync("done");
     * writer.end();
     * console.log(writer.ended, writer.toUint8Array().byteLength); // true 4
     * writer.close();
     * ```
     * @since 0.0.0-alpha.0
     */
    end(): void;

    /**
     * Return a fresh `Uint8Array` copy of a memory-backed writer's contents.
     *
     * @returns Fresh `Uint8Array` copy of accumulated bytes.
     * @throws {StdioError} with `code` `"VAEL_STDIO_CLOSED"`
     * or `"VAEL_STDIO_NOT_MEMORY"` (when called on `stdout` or `stderr`).
     * @example
     * ```ts
     * import { Writable } from "vael:stdio";
     *
     * const writer = new Writable();
     * writer.writeSync(new Uint8Array([10, 20]));
     * const copy = writer.toUint8Array();
     * console.log(copy.byteLength); // 2
     * writer.close();
     * ```
     * @since 0.0.0-alpha.0
     */
    toUint8Array(): Uint8Array;

    /**
     * Release memory-backed content and retire the writer. Idempotent. Does not
     * close the underlying OS file descriptor for `stdout`/`stderr`.
     *
     * @example
     * ```ts
     * import { Writable } from "vael:stdio";
     *
     * const writer = new Writable();
     * writer.writeSync("temp");
     * writer.close();
     * console.log(writer.closed, writer.length); // true 0
     * ```
     * @since 0.0.0-alpha.0
     */
    close(): void;
  }

  /**
   * Shared host input. Native file runs grant standard input to the whole realm;
   * embeds and workers have no reader by default. Reads block synchronously and
   * cannot be cancelled or timed out from JavaScript; supply a finite or
   * EOF-producing reader.
   */
  export const stdin: {
    /** Whether the shared wrapper has been closed, regardless of EOF. */
    readonly closed: boolean;

    /**
     * Read into an attached, nonempty view of at most `MAX_BYTES`. Returns the
     * number of bytes read (possibly short), or `0` only at EOF. Leaves the
     * unfilled tail untouched. Can block indefinitely.
     *
     * @param target Attached, non-empty `Uint8Array` of at most `MAX_BYTES`.
     * @returns Number of bytes read, or `0` at EOF.
     * @throws {TypeError} for bad arity or a non-`Uint8Array` target.
     * @throws {StdioError} with `code` `"VAEL_STDIO_CLOSED"`, `"VAEL_STDIO_DETACHED"`,
     * `"VAEL_STDIO_ARGUMENT"` (empty target), `"VAEL_STDIO_LIMIT"`,
     * `"VAEL_STDIO_UNAVAILABLE"` (no reader supplied), or `"VAEL_STDIO_READ"`.
     * @example
     * ```ts
     * import { stdin, stdout } from "vael:stdio";
     * const target = new Uint8Array(4096);
     * for (let count; (count = stdin.readSync(target)) !== 0;) {
     *   stdout.writeSync(target.subarray(0, count));
     * }
     * ```
     */
    readSync(target: Uint8Array): number;

    /**
     * Read standard input until EOF into one fresh `Uint8Array`, bounded by
     * `MAX_BYTES`. Blocks until EOF or the bound is exceeded.
     *
     * @returns Fresh copy of all bytes read until EOF.
     * @throws {StdioError} with `code` `"VAEL_STDIO_CLOSED"`, `"VAEL_STDIO_LIMIT"`,
     * `"VAEL_STDIO_UNAVAILABLE"`, or `"VAEL_STDIO_READ"`.
     * @example
     * ```ts
     * import { stdin } from "vael:stdio";
     *
     * const bytes = stdin.readAll();
     * console.log(bytes.length);
     * ```
     */
    readAll(): Uint8Array;

    /**
     * Read one UTF-8 line from standard input ending at `\n` (or EOF).
     *
     * @returns Decoded line without the terminator, or `null` at EOF.
     * @throws {StdioError} with `code` `"VAEL_STDIO_CLOSED"`, `"VAEL_STDIO_LIMIT"`,
     * `"VAEL_STDIO_UNAVAILABLE"`, or `"VAEL_STDIO_READ"`.
     * @example
     * ```ts
     * import { stdin } from "vael:stdio";
     *
     * const line = stdin.readLine();
     * console.log(line);
     * ```
     */
    readLine(): string | null;

    /**
     * Retire this wrapper for all importers without closing the host reader.
     * Idempotent.
     *
     * @example
     * ```ts
     * import { stdin } from "vael:stdio";
     * stdin.close();
     * console.log(stdin.closed); // true
     * ```
     */
    close(): void;
  };

  /**
   * Shared host writer targeting the current runtime's standard output. The
   * instance is shared realm-wide: `end()` or `close()` through any import
   * retires it for every importer until the runtime ends. It does not close the
   * OS descriptor.
   *
   * @since 0.0.0-alpha.0
   */
  export const stdout: Writable;

  /**
   * Shared host writer targeting the current runtime's standard error. The
   * instance is shared realm-wide: `end()` or `close()` through any import
   * retires it for every importer until the runtime ends. It does not close the
   * OS descriptor.
   *
   * @since 0.0.0-alpha.0
   */
  export const stderr: Writable;
}
