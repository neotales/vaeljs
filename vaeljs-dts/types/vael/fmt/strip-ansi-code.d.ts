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
   * Remove ANSI escape/control sequences and terminal control characters from
   * `text`. Complete escape/control sequences, unterminated introducers, bare
   * ESC, and bare C1 controls (`0x80..0x9F`) are removed. The text controls
   * TAB (`\x09`), LF (`\x0A`), CR (`\x0D`), BS (`\x08`), and DEL (`\x7F`) are
   * preserved; other C0 controls are removed.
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
