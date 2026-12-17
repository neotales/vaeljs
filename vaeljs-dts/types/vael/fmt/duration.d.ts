/**
 * Human-readable millisecond duration formatting.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Decomposes a millisecond duration into days, hours, minutes, seconds,
 * milliseconds, microseconds, and nanoseconds using `"narrow"`, `"full"`, or
 * `"digital"` formatting styles.
 *
 * @example
 * ```ts
 * import { format } from "vael:fmt/duration";
 *
 * console.log(format(99_674, { ignoreZero: true })); // "1m 39s 674ms"
 * console.log(format(99_674, { style: "full", ignoreZero: true }));
 * // "1 minute, 39 seconds, 674 milliseconds"
 * console.log(format(99_674, { style: "digital" })); // "00:00:01:39:674:000:000"
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:fmt/duration" {
  /**
   * Formatting options accepted by `format` in `"vael:fmt/duration"`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface FormatOptions {
    /**
     * Output style (`"narrow"`, `"full"`, or `"digital"`). Defaults to `"narrow"`.
     *
     * @since 0.0.0-alpha.2
     */
    style?: "narrow" | "digital" | "full";

    /**
     * Omit zero-value components (`"narrow"` and `"full"`) or trailing zero
     * components (`"digital"`), keeping at least one component. Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    ignoreZero?: boolean;
  }

  /**
   * Format a duration in `milliseconds` into a human-readable string.
   *
   * Negative durations are formatted using their absolute value. Fractional
   * milliseconds are rounded to the nearest nanosecond before decomposition, so
   * carries across unit boundaries are preserved.
   *
   * @param milliseconds Duration in milliseconds (may include fractional sub-millisecond digits).
   * @param options Optional formatting configuration.
   * @returns Formatted duration string.
   * @throws {TypeError} when `options.style` is invalid or `milliseconds` is not a number.
   * @throws {RangeError} when `milliseconds` is not finite (`NaN`, `Infinity`, or `-Infinity`).
   * @example
   * ```ts
   * import { format } from "vael:fmt/duration";
   *
   * console.log(format(90_061_001, { style: "narrow", ignoreZero: true }));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function format(milliseconds: number, options?: FormatOptions): string;

  /**
   * Alias of `format` with an unambiguous name.
   *
   * @param milliseconds Duration in milliseconds.
   * @param options Optional formatting configuration.
   * @returns Formatted duration string.
   * @throws {TypeError} when `milliseconds` is not a number or the style is invalid.
   * @throws {RangeError} when `milliseconds` is not finite.
   * @example
   * ```ts
   * import { formatDuration } from "vael:fmt/duration";
   *
   * console.log(formatDuration(1000, { ignoreZero: true })); // "1s"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function formatDuration(milliseconds: number, options?: FormatOptions): string;
}
