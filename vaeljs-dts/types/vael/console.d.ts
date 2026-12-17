/**
 * Standard console output methods mirroring `globalThis.console`.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Exports the same `log`, `debug`, `info`, `warn`, and `error` function objects
 * installed on `globalThis.console` at module evaluation time. Named exports
 * are evaluation-time snapshots (not live bindings): replacing
 * `globalThis.console.log` later is visible through the default export and the
 * registry, not through an already-captured named import.
 *
 * Formatting is deterministic, type-aware, and bounded in depth, item count,
 * string length, inspected keys, and total output. One call shares that work
 * budget across every argument. Accessors and `toJSON` are never invoked.
 * Proxies print as `[Proxy]` without running traps. Format-string substitution
 * (`%s`, `%d`, ...) is not implemented: arguments are separated by spaces.
 *
 * Top-level string arguments keep newline (`\n`) and tab (`\t`) and escape
 * other C0 controls, ESC/CSI/OSC/DCS, DEL, C1 controls, carriage return, and
 * bidi overrides. Nested strings, object keys, error `name`/`message`/`stack`,
 * URL text, symbol descriptions, regexp source, and function names escape
 * those controls and also escape newline, carriage return, and tab.
 * Writes are synchronous and flush before returning; a closed pipe or full
 * descriptor is ignored rather than thrown.
 *
 * @example
 * ```ts
 * import { error, info, log } from "vael:console";
 *
 * log("server starting");
 * info("listening on port", 8080);
 * error("unexpected state");
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:console" {
  /**
   * Runtime console object installed on `globalThis.console` (`vjs` and
   * `vjs-lite`), with exactly the five documented methods.
   *
   * @since 0.0.0-alpha.0
   */
  export interface VaelConsole {
    /**
     * Write formatted arguments separated by spaces to stdout, followed by a newline.
     *
     * @param args Values to format and write to stdout.
     * @example
     * ```ts
     * import console from "vael:console";
     *
     * console.log("worker ready", { pid: 1 });
     * ```
     * @since 0.0.0-alpha.0
     */
    log(...args: unknown[]): void;

    /**
     * Write formatted debug arguments separated by spaces to stdout, followed by a newline.
     *
     * @param args Values to format and write to stdout.
     * @example
     * ```ts
     * import console from "vael:console";
     *
     * console.debug("cache miss for key", "session:42");
     * ```
     * @since 0.0.0-alpha.0
     */
    debug(...args: unknown[]): void;

    /**
     * Write formatted informational arguments separated by spaces to stdout, followed by a newline.
     *
     * @param args Values to format and write to stdout.
     * @example
     * ```ts
     * import console from "vael:console";
     *
     * console.info("listening on", 8080);
     * ```
     * @since 0.0.0-alpha.0
     */
    info(...args: unknown[]): void;

    /**
     * Write formatted warning arguments separated by spaces to stderr, followed by a newline.
     *
     * @param args Values to format and write to stderr.
     * @example
     * ```ts
     * import console from "vael:console";
     *
     * console.warn("retrying request");
     * ```
     * @since 0.0.0-alpha.0
     */
    warn(...args: unknown[]): void;

    /**
     * Write formatted error arguments separated by spaces to stderr, followed by a newline.
     *
     * @param args Values to format and write to stderr.
     * @example
     * ```ts
     * import console from "vael:console";
     *
     * console.error("unexpected failure");
     * ```
     * @since 0.0.0-alpha.0
     */
    error(...args: unknown[]): void;
  }

  /**
   * Write formatted arguments separated by spaces to stdout, followed by a newline.
   *
   * @param args Values to format and write to stdout.
   * @example
   * ```ts
   * import { log } from "vael:console";
   *
   * log("status:", "ready");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function log(...args: unknown[]): void;

  /**
   * Write formatted debug arguments separated by spaces to stdout, followed by a newline.
   *
   * @param args Values to format and write to stdout.
   * @example
   * ```ts
   * import { debug } from "vael:console";
   *
   * debug("parsed config:", { retries: 3 });
   * ```
   * @since 0.0.0-alpha.0
   */
  export function debug(...args: unknown[]): void;

  /**
   * Write formatted informational arguments separated by spaces to stdout, followed by a newline.
   *
   * @param args Values to format and write to stdout.
   * @example
   * ```ts
   * import { info } from "vael:console";
   *
   * info("connected to database");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function info(...args: unknown[]): void;

  /**
   * Write formatted warning arguments separated by spaces to stderr, followed by a newline.
   *
   * @param args Values to format and write to stderr.
   * @example
   * ```ts
   * import { warn } from "vael:console";
   *
   * warn("deprecated option used");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function warn(...args: unknown[]): void;

  /**
   * Write formatted error arguments separated by spaces to stderr, followed by a newline.
   *
   * @param args Values to format and write to stderr.
   * @example
   * ```ts
   * import { error } from "vael:console";
   *
   * error("failed to bind port");
   * ```
   * @since 0.0.0-alpha.0
   */
  export function error(...args: unknown[]): void;

  const consoleObject: VaelConsole;

  /**
   * Default export: the live `console` object installed by the runtime.
   *
   * @since 0.0.0-alpha.0
   */
  export default consoleObject;
}
