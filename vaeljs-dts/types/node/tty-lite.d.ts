/**
 * Node-compatible TTY detection (`node:tty`) for `vjs-lite`.
 *
 * Available in `vjs-lite` (`vaeljs-lite`). Provides `isatty` and `default`
 * exports only. Enabled by default unless `--no-node-compat` is passed.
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
   * Default export mirroring `node:tty` named exports (`vjs-lite`).
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Return `true` if `fd` is a TTY. @since 0.0.0-alpha.2 */
    isatty: typeof isatty;
  };
  /**
   * Default export object providing `{ isatty }` in `vjs-lite`.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
