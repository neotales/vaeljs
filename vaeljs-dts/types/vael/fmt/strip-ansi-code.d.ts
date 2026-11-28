/**
 * Strip ANSI escape sequences from strings.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Removes CSI, OSC, and SGR escape sequences while preserving visible text
 * and whitespace.
 *
 * @example
 * ```ts
 * import { stripAnsiCode } from "vael:fmt/strip-ansi-code";
 *
 * const colored = "\x1b[31mError\x1b[0m: Something failed";
 * console.log(stripAnsiCode(colored)); // "Error: Something failed"
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:fmt/strip-ansi-code" {
  /**
   * Remove all ANSI escape sequences from `text`.
   *
   * @param text Input string potentially containing ANSI escape sequences.
   * @returns Plain string with ANSI escape sequences removed.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { stripAnsiCode } from "vael:fmt/strip-ansi-code";
   *
   * console.log(stripAnsiCode("\x1b[1m\x1b[32mOK\x1b[0m")); // "OK"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function stripAnsiCode(text: string): string;
}
