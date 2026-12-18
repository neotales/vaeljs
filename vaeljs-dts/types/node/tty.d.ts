/**
 * Node-compatible TTY detection and terminal stream classes (`node:tty`).
 *
 * Available in `vjs` and `vjs-lite`. Enabled by default unless `--no-node-compat`
 * is passed.
 *
 * @example
 * ```ts
 * import { isatty } from "node:tty";
 *
 * console.log("stdout is TTY:", isatty(1));
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:tty" {
  /**
   * Line-clearing direction argument for `WriteStream.clearLine()`:
   * `-1` (left of cursor), `0` (entire line), or `1` (right of cursor).
   *
   * @since 0.0.0-alpha.2
   */
  export type Direction = -1 | 0 | 1;

  /**
   * Readable stream wrapping a TTY file descriptor (`vjs` only).
   *
   * @since 0.0.0-alpha.2
   */
  export class ReadStream {
    /** Numeric file descriptor backing this stream. @since 0.0.0-alpha.24 */
    fd: number;
    /** Always `true` for a constructed `ReadStream` (non-terminal descriptors throw). @since 0.0.0-alpha.2 */
    readonly isTTY: boolean;
    /** Whether the TTY is currently configured in raw mode. @since 0.0.0-alpha.2 */
    isRaw: boolean;
    /**
     * Current raw mode: `false`, `true` (`"raw"` semantics), `"raw"`, or
     * `"io"` (raw input), mirroring Node.js.
     * @since 0.0.0-alpha.24
     */
    rawMode: boolean | "raw" | "io";
    /** Whether the stream is currently readable. @since 0.0.0-alpha.2 */
    readonly readable: boolean;
    /** Whether `"end"` has been emitted. @since 0.0.0-alpha.2 */
    readonly readableEnded: boolean;
    /** Whether `destroy()` has been called. @since 0.0.0-alpha.2 */
    readonly destroyed: boolean;

    /**
     * Construct a TTY `ReadStream` for file descriptor `fd`. May also be
     * called without `new`.
     *
     * @param fd Numeric file descriptor (for example `0`).
     * @param options Optional stream configuration.
     * @throws {TypeError} with `code = "ERR_INVALID_FD"` for invalid `fd` values.
     * @throws {Error} with `code = "ERR_TTY_INIT_FAILED"` when `fd` is not a terminal.
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const stdin = new ReadStream(0);
     * console.log(stdin.isTTY); // true
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(fd: number, options?: Record<string, unknown>);

    /**
     * Enable or disable raw mode on the underlying terminal device. The
     * original terminal settings are restored when raw mode is disabled,
     * the stream is destroyed, or the process exits.
     *
     * @param mode `true`/`"raw"` for raw mode, `"io"` for raw input only,
     *   `false` to restore cooked mode.
     * @returns `this` for chaining.
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * input.setRawMode(true);
     * input.setRawMode(false);
     * ```
     * @since 0.0.0-alpha.2
     */
    setRawMode(mode: boolean | "raw" | "io"): this;

    /**
     * Set character encoding for emitted data chunks.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * input.setEncoding("utf8");
     * ```
     * @since 0.0.0-alpha.2
     */
    setEncoding(encoding: string): this;
    /**
     * Pull buffered data from the stream.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * const chunk = input.read(16);
     * console.log(chunk);
     * ```
     * @since 0.0.0-alpha.2
     */
    read(size?: number): any;
    /**
     * Pause `"data"` event emission.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * input.pause();
     * ```
     * @since 0.0.0-alpha.2
     */
    pause(): this;
    /**
     * Resume `"data"` event emission.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * input.resume();
     * ```
     * @since 0.0.0-alpha.2
     */
    resume(): this;
    /**
     * Destroy the stream.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * input.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(error?: Error): this;
    /**
     * Keep the event loop active while this stream is open.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * input.ref();
     * ```
     * @since 0.0.0-alpha.2
     */
    ref(): this;
    /**
     * Allow the event loop to exit if this stream is the only active handle.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * input.unref();
     * ```
     * @since 0.0.0-alpha.2
     */
    unref(): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * input.on("data", (chunk) => console.log(chunk));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * input.once("end", () => console.log("EOF"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * const onData = (chunk: unknown) => console.log(chunk);
     * input.on("data", onData).off("data", onData);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * input.addListener("data", (chunk) => console.log(chunk));
     * ```
     * @since 0.0.0-alpha.2
     */
    addListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * const onData = (chunk: unknown) => console.log(chunk);
     * input.addListener("data", onData).removeListener("data", onData);
     * ```
     * @since 0.0.0-alpha.2
     */
    removeListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove all listeners for `eventName` or all events.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * input.removeAllListeners("data");
     * ```
     * @since 0.0.0-alpha.2
     */
    removeAllListeners(eventName?: string | symbol): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * input.on("pause", () => console.log("paused"));
     * input.emit("pause");
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
    /**
     * Iterate asynchronously over input chunks.
     *
     * @example
     * ```ts
     * import { ReadStream } from "node:tty";
     *
     * const input = new ReadStream(0);
     * for await (const chunk of input) {
     *   console.log(chunk);
     *   break;
     * }
     * ```
     * @since 0.0.0-alpha.2
     */
    [Symbol.asyncIterator](): AsyncIterableIterator<any>;
  }

  /**
   * Writable stream wrapping a TTY file descriptor.
   *
   * @since 0.0.0-alpha.2
   */
  export class WriteStream {
    /** Numeric file descriptor backing this stream. @since 0.0.0-alpha.15 */
    fd: number;
    /** Always `true` for a constructed `WriteStream` (non-terminal descriptors throw). @since 0.0.0-alpha.2 */
    readonly isTTY: boolean;
    /** Current terminal column count (`undefined` when the size is unknown); refreshed by `getWindowSize()` and, for `process.stdout`/`stderr`, on resize. @since 0.0.0-alpha.2 */
    columns: number | undefined;
    /** Current terminal row count (`undefined` when the size is unknown). @since 0.0.0-alpha.2 */
    rows: number | undefined;
    /** Whether the stream is currently writable. @since 0.0.0-alpha.2 */
    readonly writable: boolean;
    /** Whether `destroy()` has been called. @since 0.0.0-alpha.2 */
    readonly destroyed: boolean;

    /**
     * Construct a TTY `WriteStream` for file descriptor `fd`. May also be
     * called without `new`.
     *
     * @param fd Numeric file descriptor (for example `1` or `2`).
     * @throws {TypeError} with `code = "ERR_INVALID_FD"` for invalid `fd` values.
     * @throws {Error} with `code = "ERR_TTY_INIT_FAILED"` when `fd` is not a terminal.
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const stdout = new WriteStream(1);
     * console.log(stdout.columns, stdout.rows);
     * ```
     * @since 0.0.0-alpha.2
     */
    constructor(fd: number);

    /**
     * Clear the current line in the specified direction.
     *
     * @param dir `-1` (left), `0` (entire line), or `1` (right).
     * @param callback Optional completion callback.
     * @returns `false` if the stream asks the caller to wait for `"drain"`, otherwise `true`.
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.clearLine(0, () => {
     *   out.cursorTo(0);
     * });
     * ```
     * @since 0.0.0-alpha.2
     */
    clearLine(dir: Direction, callback?: () => void): boolean;

    /**
     * Clear the screen from the current cursor position downward.
     *
     * @param callback Optional completion callback.
     * @returns `false` if backpressure is active, otherwise `true`.
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.clearScreenDown();
     * ```
     * @since 0.0.0-alpha.2
     */
    clearScreenDown(callback?: () => void): boolean;

    /**
     * Move the cursor to absolute coordinates `(x, y)`.
     *
     * @param x Zero-based column index.
     * @param y Optional zero-based row index, or completion callback.
     * @param callback Optional completion callback.
     * @returns `false` if backpressure is active, otherwise `true`.
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.cursorTo(0, 0);
     * ```
     * @since 0.0.0-alpha.2
     */
    cursorTo(x: number, y?: number | (() => void), callback?: () => void): boolean;

    /**
     * Move the cursor relative to its current position by `(dx, dy)`.
     *
     * @param dx Horizontal cell delta.
     * @param dy Vertical row delta.
     * @param callback Optional completion callback.
     * @returns `false` if backpressure is active, otherwise `true`.
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.moveCursor(4, -1);
     * ```
     * @since 0.0.0-alpha.2
     */
    moveCursor(dx: number, dy: number, callback?: () => void): boolean;

    /**
     * Determine the bit depth of colors supported by this terminal (`1`, `4`, `8`, or `24`).
     *
     * @param env Optional environment variable override map.
     * @returns Color bit depth.
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * console.log(out.getColorDepth({ COLORTERM: "truecolor" }));
     * ```
     * @since 0.0.0-alpha.2
     */
    getColorDepth(env?: Record<string, string | undefined>): number;

    /**
     * Check whether the terminal supports at least `count` colors (default `16`).
     *
     * @param count Minimum color count or environment map.
     * @param env Optional environment variable override map.
     * @returns `true` if supported, otherwise `false`.
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * console.log(out.hasColors(256));
     * ```
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * console.log(out.hasColors({ TERM: "xterm-256color" }));
     * ```
     * @since 0.0.0-alpha.2
     */
    hasColors(count?: number, env?: Record<string, string | undefined>): boolean;
    /**
     * Check whether the terminal supports colors using `env`.
     *
     * @param env Environment variable override map.
     * @returns `true` if color output is supported, otherwise `false`.
     * @since 0.0.0-alpha.2
     */
    hasColors(env?: Record<string, string | undefined>): boolean;

    /**
     * Return `[columns, rows]` representing the current terminal dimensions.
     *
     * @returns Two-element `[columns, rows]` tuple.
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * const [cols, rows] = out.getWindowSize();
     * console.log(`${cols}x${rows}`);
     * ```
     * @since 0.0.0-alpha.2
     */
    getWindowSize(): [number | undefined, number | undefined];

    /**
     * Write data to the TTY stream.
     *
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.write("hello\n");
     * ```
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.write("status: ok\n", "utf8", () => console.log("flushed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    write(chunk: string | Uint8Array, callback?: (error?: Error | null) => void): boolean;
    /** Write string data with explicit encoding to the TTY stream. @since 0.0.0-alpha.2 */
    write(
      chunk: string,
      encoding: string,
      callback?: (error?: Error | null) => void,
    ): boolean;
    /**
     * Finish writing to the stream.
     *
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.end();
     * ```
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.end("done\n", () => console.log("closed"));
     * ```
     * @since 0.0.0-alpha.2
     */
    end(callback?: () => void): this;
    /** Write a final chunk and finish the stream. @since 0.0.0-alpha.2 */
    end(chunk: string | Uint8Array, callback?: () => void): this;
    /**
     * Destroy the stream.
     *
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.destroy();
     * ```
     * @since 0.0.0-alpha.2
     */
    destroy(error?: Error): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.on("resize", () => console.log(out.columns, out.rows));
     * ```
     * @since 0.0.0-alpha.2
     */
    on(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register a one-time event listener.
     *
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.once("drain", () => console.log("drained"));
     * ```
     * @since 0.0.0-alpha.2
     */
    once(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * const onResize = () => console.log("resized");
     * out.on("resize", onResize).off("resize", onResize);
     * ```
     * @since 0.0.0-alpha.2
     */
    off(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Register an event listener.
     *
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.addListener("resize", () => console.log(out.getWindowSize()));
     * ```
     * @since 0.0.0-alpha.2
     */
    addListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove an event listener.
     *
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * const onResize = () => {};
     * out.addListener("resize", onResize).removeListener("resize", onResize);
     * ```
     * @since 0.0.0-alpha.2
     */
    removeListener(eventName: string | symbol, listener: (...args: any[]) => void): this;
    /**
     * Remove all listeners for `eventName` or all events.
     *
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.removeAllListeners("resize");
     * ```
     * @since 0.0.0-alpha.2
     */
    removeAllListeners(eventName?: string | symbol): this;
    /**
     * Synchronously emit an event.
     *
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     *
     * const out = new WriteStream(1);
     * out.on("resize", () => console.log("resized"));
     * out.emit("resize");
     * ```
     * @since 0.0.0-alpha.2
     */
    emit(eventName: string | symbol, ...args: any[]): boolean;
  }

  /**
   * Return `true` if `fd` refers to a TTY terminal device, otherwise `false`.
   *
   * @param fd Numeric file descriptor (for example `0`, `1`, or `2`).
   * @returns `true` if `fd` is associated with a TTY, otherwise `false`.
   * @example
   * ```ts
   * import { isatty } from "node:tty";
   *
   * if (isatty(1)) {
   *   console.log("Interactive terminal attached to stdout");
   * }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isatty(fd: number): boolean;

  /**
   * Default export mirroring `node:tty` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Return `true` if `fd` is a TTY. @since 0.0.0-alpha.2 */
    isatty: typeof isatty;
    /** TTY `ReadStream` constructor. @since 0.0.0-alpha.2 */
    ReadStream: typeof ReadStream;
    /** TTY `WriteStream` constructor. @since 0.0.0-alpha.2 */
    WriteStream: typeof WriteStream;
  };
  /**
   * Default export object providing the `node:tty` API.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
