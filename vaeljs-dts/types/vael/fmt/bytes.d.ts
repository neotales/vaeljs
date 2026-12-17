/**
 * Human-readable byte and bit size formatting.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Formats numeric byte counts into decimal (`kB`, `MB`, ...) or binary IEC
 * (`kiB`, `MiB`, ...) and bit-rate strings.
 *
 * @example
 * ```ts
 * import { format } from "vael:fmt/bytes";
 *
 * console.log(format(1337)); // "1.34 kB"
 * console.log(format(1024, { binary: true })); // "1 kiB"
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:fmt/bytes" {
  /**
   * Formatting options accepted by `format` in `"vael:fmt/bytes"`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface FormatOptions {
    /**
     * Format using bit units (`b`, `kbit`, `Mbit`, ...) instead of byte units.
     * Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    bits?: boolean;

    /**
     * Use binary IEC base-1024 prefixes (`kiB`, `MiB`, ...) instead of SI
     * base-1000 prefixes (`kB`, `MB`, ...). Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    binary?: boolean;

    /**
     * Include an explicit `+` sign for positive numbers and leading space for
     * `0`. Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    signed?: boolean;

    /**
     * Use localized number formatting (`true` for default locale, or a BCP 47
     * locale tag / tag list). Defaults to `false`. Malformed tags throw
     * `RangeError` on both runtimes. On runtimes without locale separators (for
     * example Lite), common languages use a deterministic decimal separator.
     *
     * @since 0.0.0-alpha.2
     */
    locale?: boolean | string | string[];

    /**
     * Minimum number of fraction digits to display.
     *
     * @since 0.0.0-alpha.2
     */
    minimumFractionDigits?: number;

    /**
     * Maximum number of fraction digits to display.
     *
     * @since 0.0.0-alpha.2
     */
    maximumFractionDigits?: number;
  }

  /**
   * Format a finite byte count `num` into a human-readable string.
   *
   * @param num Finite number of bytes (may be negative or fractional).
   * @param options Optional formatting configuration.
   * @returns Human-readable size string (for example `"1.34 kB"` or `"1 kiB"`).
   * @throws {TypeError} when `num` is not a finite number or `options` is invalid.
   * @example
   * ```ts
   * import { format } from "vael:fmt/bytes";
   *
   * console.log(format(42, { signed: true })); // "+42 B"
   * console.log(format(1001, { bits: true })); // "1 kbit"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function format(num: number, options?: FormatOptions): string;

  /**
   * Alias of `format` with an unambiguous name.
   *
   * @param num Finite number of bytes (may be negative or fractional).
   * @param options Optional formatting configuration.
   * @returns Human-readable size string.
   * @throws {TypeError} when `num` is not a finite number or options are invalid.
   * @throws {RangeError} when a locale tag or fraction-digit option is invalid.
   * @example
   * ```ts
   * import { formatBytes } from "vael:fmt/bytes";
   *
   * console.log(formatBytes(1337)); // "1.34 kB"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function formatBytes(num: number, options?: FormatOptions): string;
}
