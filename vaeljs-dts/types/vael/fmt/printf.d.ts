/**
 * POSIX and Go-inspired `sprintf`/`printf` formatting and stdout helpers.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Supports `%s`, `%d`, `%b`, `%o`, `%x`, `%X`, `%e`, `%E`, `%f`, `%F`, `%g`,
 * `%G`, `%c`, `%t`, `%v`, `%T`, `%j`, `%i`, `%I`, `%%`, width/precision (`*`),
 * flags (`+`, `-`, `#`, `0`, `' '`, `<`), and Go positional indices (`%[n]`).
 *
 * @example
 * ```ts
 * import { echo, echof, errorf, sprintf } from "vael:fmt/printf";
 *
 * console.log(sprintf("Hello %s! Count: %04d", "Vael", 7));
 * echof("Progress: %.1f%%", 99.5);
 * echo("Done.");
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:fmt/printf" {
  /**
   * Format `args` according to `format` and return the resulting string.
   *
   * Supports POSIX/Go verbs (`%s`, `%d`, `%b`, `%o`, `%x`, `%X`, `%e`, `%E`,
   * `%f`, `%F`, `%g`, `%G`, `%c`, `%t`, `%v`, `%#v`, `%T`, `%j`, `%i`, `%I`,
   * `%%`), flags (`+`, `-`, `#`, `0`, space, `<`), width/precision (including
   * `*`), and Go 1-based positional indices (`%[2]s`). Unmatched verbs,
   * missing arguments, and unused extra arguments produce inline `%!(...)`
   * diagnostic markers.
   *
   * @param format Format template string containing literal text and `%` directives.
   * @param args Values interpolated by directives in `format`.
   * @returns Formatted string.
   * @throws {TypeError} when `format` is not a string.
   * @example
   * ```ts
   * import { sprintf } from "vael:fmt/printf";
   *
   * console.log(sprintf("%[2]s %[1]s", "World", "Hello")); // "Hello World"
   * console.log(sprintf("%#x %.2f", 255, 3.14159));        // "0xff 3.14"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function sprintf(format: string, ...args: unknown[]): string;

  /**
   * Format `args` according to `format` and write the result to stdout
   * without appending a trailing newline.
   *
   * @param format Format template string.
   * @param args Values interpolated by directives in `format`.
   * @throws {TypeError} when `format` is not a string.
   * @example
   * ```ts
   * import { printf } from "vael:fmt/printf";
   *
   * printf("Processing: %d%%\n", 75);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function printf(format: string, ...args: unknown[]): void;

  /**
   * Concatenate `args` with no separator and write them directly to stdout
   * without a trailing newline.
   *
   * @param args Strings to concatenate and write to stdout.
   * @example
   * ```ts
   * import { print } from "vael:fmt/printf";
   *
   * print("Hello", "World"); // writes "HelloWorld"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function print(...args: string[]): void;

  /**
   * Write `args` separated by single spaces to stdout, followed by a platform
   * newline (`\n` on POSIX, `\r\n` on Windows).
   *
   * @param args Strings to join with spaces and write to stdout.
   * @example
   * ```ts
   * import { echo } from "vael:fmt/printf";
   *
   * echo("Hello", "World"); // writes "Hello World\n"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function echo(...args: string[]): void;

  /**
   * Format `args` according to `format` and write the result to stdout
   * followed by a platform newline (`\n` on POSIX, `\r\n` on Windows).
   *
   * @param format Format template string.
   * @param args Values interpolated by directives in `format`.
   * @throws {TypeError} when `format` is not a string.
   * @example
   * ```ts
   * import { echof } from "vael:fmt/printf";
   *
   * echof("Server listening on port %d", 8080);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function echof(format: string, ...args: unknown[]): void;

  /**
   * Format `args` according to `format` and return a new `Error` instance whose
   * `.message` is the formatted string.
   *
   * @param format Format template string.
   * @param args Values interpolated by directives in `format`.
   * @returns New `Error` with formatted message.
   * @throws {TypeError} when `format` is not a string.
   * @example
   * ```ts
   * import { errorf } from "vael:fmt/printf";
   *
   * throw errorf("Config %s not found at line %d", "vael.jsonc", 12);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function errorf(format: string, ...args: unknown[]): Error;

  /**
   * Enable or disable ANSI color output in `%i` and `%I` inspect formatting.
   *
   * @param noColor Pass `true` to disable colors or `false` to allow colors.
   * @throws {TypeError} when `noColor` is not a boolean.
   * @example
   * ```ts
   * import { setNoColor, sprintf } from "vael:fmt/printf";
   *
   * setNoColor(true);
   * console.log(sprintf("%I", { ok: true }));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setNoColor(noColor: boolean): void;
}
