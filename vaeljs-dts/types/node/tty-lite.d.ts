/**
 * Node-compatible TTY detection (`node:tty`) for `vjs-lite`.
 *
 * Available in `vjs-lite` (`vaeljs-lite`). Provides `isatty` and `WriteStream`;
 * `ReadStream` is V8-only. Enabled by default unless `--no-node-compat` is passed.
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
  import { Writable } from "node:stream";

  /**
   * Return `true` if `fd` refers to a TTY terminal device, otherwise `false`.
   *
   * @param fd Numeric file descriptor (for example `0`, `1`, or `2`).
   * @returns `true` if `fd` is associated with a TTY, otherwise `false`.
   * @example
   * ```ts
   * import { isatty } from "node:tty";
   *
   * console.log(isatty(1));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isatty(fd: number): boolean;

  /**
   * Writable terminal stream for standard output (`fd = 1`) or standard
   * error (`fd = 2`). Color queries work even when the descriptor is not a TTY.
   *
   * @example
   * ```ts
   * import { WriteStream } from "node:tty";
   * const out = new WriteStream(1);
   * console.log(out.hasColors(256), out.getColorDepth());
   * ```
   */
  export class WriteStream extends Writable {
    readonly fd: number;
    readonly isTTY: boolean;
    readonly columns: number;
    readonly rows: number;
    /**
     * @example
     * ```ts
     * import { WriteStream } from "node:tty";
     * const stderr = new WriteStream(2);
     * ```
     */
    constructor(fd: number);
    /**
     * @example
     * ```ts
     * out.clearLine(0);
     * ```
     */
    clearLine(dir: -1 | 0 | 1, callback?: () => void): boolean;
    /**
     * @example
     * ```ts
     * out.clearScreenDown();
     * ```
     */
    clearScreenDown(callback?: () => void): boolean;
    /**
     * @example
     * ```ts
     * out.cursorTo(0, 0);
     * ```
     */
    cursorTo(x: number, y?: number | (() => void), callback?: () => void): boolean;
    /**
     * @example
     * ```ts
     * out.moveCursor(0, -1);
     * ```
     */
    moveCursor(dx: number, dy: number, callback?: () => void): boolean;
    /**
     * @example
     * ```ts
     * const [columns, rows] = out.getWindowSize();
     * ```
     */
    getWindowSize(): [number, number];
    /**
     * Return the color depth in bits, using `process.env` if omitted.
     * @example
     * ```ts
     * const bits = out.getColorDepth();
     * ```
     */
    getColorDepth(env?: Record<string, string | undefined>): number;
    /**
     * Test whether at least `count` colors (default: 16) are supported.
     * @example
     * ```ts
     * const supports256 = out.hasColors(256);
     * ```
     */
    hasColors(count?: number, env?: Record<string, string | undefined>): boolean;
    /**
     * Test whether 16 colors are supported with the supplied environment.
     * @example
     * ```ts
     * const supportsColor = out.hasColors({ FORCE_COLOR: "1" });
     * ```
     */
    hasColors(env?: Record<string, string | undefined>): boolean;
  }

  /**
   * Default export mirroring `node:tty` named exports (`vjs-lite`).
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    WriteStream: typeof WriteStream;
    /** Return `true` if `fd` is a TTY. @since 0.0.0-alpha.2 */
    isatty: typeof isatty;
  };
  /**
   * Default export object providing `{ WriteStream, isatty }` in `vjs-lite`.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
