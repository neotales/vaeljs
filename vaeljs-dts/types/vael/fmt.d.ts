/**
 * Cross-runtime string formatting (`sprintf`, `printf`), value inspection
 * (`inspect`), and ANSI escape code stripping (`stripAnsiCode`).
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Byte and duration formatters are exposed from `"vael:fmt/bytes"` and
 * `"vael:fmt/duration"`; subpath modules `"vael:fmt/printf"`,
 * `"vael:fmt/inspect"`, and `"vael:fmt/strip-ansi-code"` provide focused
 * entry points for the symbols exported here.
 *
 * @example
 * ```ts
 * import { echof, errorf, inspect, sprintf, stripAnsiCode } from "vael:fmt";
 *
 * const msg = sprintf("Hello %s! You have %d messages.", "Alice", 5);
 * echof("%s", msg);
 * console.log(inspect({ user: "bob", scores: [95, 87, 92] }));
 * console.log(stripAnsiCode("\x1b[31mError\x1b[0m: Failed"));
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:fmt" {
  /**
   * Formatting options accepted by `inspect`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface InspectOptions {
    /**
     * Include ANSI color sequences in formatted output. Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    colors?: boolean;

    /**
     * Collapse nested objects onto fewer lines when `true`, or force multi-line
     * expansion when `false`.
     *
     * @since 0.0.0-alpha.2
     */
    compact?: boolean;

    /**
     * Maximum recursion depth when formatting nested objects and collections.
     * Defaults to `4`.
     *
     * @since 0.0.0-alpha.2
     */
    depth?: number;

    /**
     * Maximum line length before breaking collections across multiple lines.
     * Defaults to `80`.
     *
     * @since 0.0.0-alpha.2
     */
    breakLength?: number;

    /**
     * Escape control characters in string values. Defaults to `true`.
     *
     * @since 0.0.0-alpha.2
     */
    escapeSequences?: boolean;

    /**
     * Maximum number of array, `Map`, `Set`, or object entries to display
     * before truncating. Defaults to `100`.
     *
     * @since 0.0.0-alpha.2
     */
    iterableLimit?: number;

    /**
     * Sort object property keys by UTF-16 code unit (locale-independent), with
     * symbol keys after string keys in deterministic description order.
     * Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    sorted?: boolean;

    /**
     * Append a trailing comma on multi-line objects and arrays. Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    trailingComma?: boolean;

    /**
     * Invoke getter properties when inspecting objects instead of printing
     * `[Getter]`. Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    getters?: boolean;

    /**
     * Include non-enumerable and symbol-keyed properties. Defaults to `false`.
     *
     * @since 0.0.0-alpha.2
     */
    showHidden?: boolean;

    /**
     * Truncate string values longer than this character count with `"..."`.
     *
     * @since 0.0.0-alpha.2
     */
    strAbbreviateSize?: number;
  }

  /**
   * Format `args` according to `format` and return the resulting string.
   *
   * Supports POSIX/Go verbs (`%s`, `%d`, `%b`, `%o`, `%x`, `%X`, `%e`, `%E`,
   * `%f`, `%F`, `%g`, `%G`, `%c`, `%t`, `%v`, `%#v`, `%T`, `%j`, `%i`, `%I`,
   * `%%`), flags (`+`, `-`, `#`, `0`, space, `<`), width/precision (including
   * `*`), and Go 1-based positional indices (`%[2]s`). Unmatched verbs,
   * missing arguments, and unused extra arguments produce inline `%!(...)`
   * diagnostic markers. `%v` uses JavaScript `String(value)` (with optional
   * precision/width), `%T` uses `typeof`, `%#v` uses `inspect`, and `%j`
   * serializes JSON and reports circular/BigInt failures as `%!j(...)` markers.
   *
   * @param format Format template string containing literal text and `%` directives.
   * @param args Values interpolated by directives in `format`.
   * @returns Formatted string.
   * @throws {TypeError} when `format` is not a string.
   * @example
   * ```ts
   * import { sprintf } from "vael:fmt";
   *
   * console.log(sprintf("Value: %d, Hex: %#x, Float: %.2f", 255, 255, 3.14159));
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
   * @throws {Error} with `code` when writing fails.
   * @example
   * ```ts
   * import { printf } from "vael:fmt";
   *
   * printf("Processing: %d%%\n", 75);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function printf(format: string, ...args: unknown[]): void;

  /**
   * Concatenate `args` with no separator and write them directly to stdout
   * without a trailing newline. Despite the name, `print` never appends a
   * newline; use `write`/`writeLine` for clarity or `echo` for a line.
   *
   * @param args Values converted via `String(...)`, concatenated, and written to stdout.
   * @example
   * ```ts
   * import { print } from "vael:fmt";
   *
   * print("Hello", "World");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function print(...args: unknown[]): void;

  /**
   * Write `args` separated by single spaces to stdout, followed by a newline
   * (`\n`).
   *
   * @param args Values converted via `String(...)`, joined with spaces, and written to stdout.
   * @example
   * ```ts
   * import { echo } from "vael:fmt";
   *
   * echo("Hello", "World");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function echo(...args: unknown[]): void;

  /**
   * Format `args` according to `format` and write the result to stdout
   * followed by a newline (`\n`).
   *
   * @param format Format template string.
   * @param args Values interpolated by directives in `format`.
   * @throws {TypeError} when `format` is not a string.
   * @example
   * ```ts
   * import { echof } from "vael:fmt";
   *
   * echof("Name: %-10s Age: %d", "Alice", 30);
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
   * import { errorf } from "vael:fmt";
   *
   * throw errorf("File %s not found at line %d", "config.json", 42);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function errorf(format: string, ...args: unknown[]): Error;

  /**
   * Enable or disable ANSI color output in `%i` and `%I` inspect formatting.
   *
   * This override is realm-global. When never called, `%i`/`%I` follow the
   * `vael:ansi` policy: `FORCE_COLOR`, `CLICOLOR_FORCE`, `NO_COLOR`,
   * `CLICOLOR`, `TERM=dumb`, stdout TTY detection, `COLORTERM`, `WT_SESSION`,
   * and the legacy `COLOR=0`/`COLOR=false` spelling. Calling
   * `setNoColor(false)` forces colors on for the realm.
   *
   * @param noColor Pass `true` to disable colors or `false` to enable colors.
   * @throws {TypeError} when `noColor` is not a boolean.
   * @example
   * ```ts
   * import { setNoColor, sprintf } from "vael:fmt";
   *
   * setNoColor(true);
   * console.log(sprintf("%i", { ok: true }));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setNoColor(noColor: boolean): void;

  /**
   * Format any JavaScript value into a human-readable diagnostic string.
   *
   * @param value Any value to inspect.
   * @param options Optional formatting configuration.
   * @returns Formatted string representation of `value`.
   * @throws {TypeError} when `options` is not a plain object or an option has
   * the wrong type.
   * @throws {RangeError} when a numeric option is negative, non-integer, or
   * `NaN`.
   * @example
   * ```ts
   * import { inspect } from "vael:fmt";
   *
   * console.log(inspect({ a: 1, b: [2, 3] }, { compact: false }));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function inspect(value: unknown, options?: InspectOptions): string;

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
   * import { stripAnsiCode } from "vael:fmt";
   *
   * console.log(stripAnsiCode("\x1b[31mError\x1b[0m: Something failed"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function stripAnsiCode(text: string): string;
  /**
   * Format a finite byte count into a human-readable size string. Alias of
   * `format` from `"vael:fmt/bytes"`.
   *
   * @param num Finite number of bytes (may be negative or fractional).
   * @param options Optional formatting configuration (`bits`, `binary`,
   * `signed`, `locale`, fraction digits).
   * @returns Human-readable size string.
   * @throws {TypeError} when `num` is not a finite number or options are invalid.
   * @throws {RangeError} when a locale tag or fraction-digit option is invalid.
   * @example
   * ```ts
   * import { formatBytes } from "vael:fmt";
   *
   * console.log(formatBytes(1024, { binary: true })); // "1 kiB"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function formatBytes(
    num: number,
    options?: {
      bits?: boolean;
      binary?: boolean;
      signed?: boolean;
      locale?: boolean | string | string[];
      minimumFractionDigits?: number;
      maximumFractionDigits?: number;
    },
  ): string;

  /**
   * Format a duration in milliseconds into a human-readable string. Alias of
   * `format` from `"vael:fmt/duration"`.
   *
   * @param milliseconds Duration in milliseconds (may be fractional).
   * @param options Optional style (`"narrow"`, `"full"`, `"digital"`) and
   * `ignoreZero` settings.
   * @returns Formatted duration string.
   * @throws {TypeError} when `milliseconds` is not a number or the style is invalid.
   * @throws {RangeError} when `milliseconds` is not finite.
   * @example
   * ```ts
   * import { formatDuration } from "vael:fmt";
   *
   * console.log(formatDuration(1000, { ignoreZero: true })); // "1s"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function formatDuration(
    milliseconds: number,
    options?: { style?: "narrow" | "digital" | "full"; ignoreZero?: boolean },
  ): string;

  /**
   * Format `args` and write the result to stderr without appending a newline.
   *
   * @param format Format template string.
   * @param args Values interpolated by directives in `format`.
   * @throws {TypeError} when `format` is not a string.
   * @throws {Error} with `code` `EPIPE`, `ENOSPC`, `EWOULDBLOCK`, or `EIO` when writing fails.
   * @example
   * ```ts
   * import { eprintf } from "vael:fmt";
   *
   * eprintf("warning: %d items skipped\n", 2);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function eprintf(format: string, ...args: unknown[]): void;

  /**
   * Concatenate `args` with no separator and write them to stderr.
   *
   * @param args Values converted via `String(...)` and written to stderr.
   * @throws {Error} with `code` when writing fails.
   * @example
   * ```ts
   * import { eprint } from "vael:fmt";
   *
   * eprint("diagnostic\n");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function eprint(...args: unknown[]): void;

  /**
   * Format `args` and return a new `Error` instance with the formatted
   * message and a stack starting at the caller.
   *
   * @param format Format template string.
   * @param args Values interpolated by directives in `format`.
   * @returns New `Error` with formatted message.
   * @throws {TypeError} when `format` is not a string.
   * @example
   * ```ts
   * import { eerrorf } from "vael:fmt";
   *
   * const error = eerrorf("bad input: %s", "x");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function eerrorf(format: string, ...args: unknown[]): Error;

  /**
   * Concatenate `args` with no separator and write them to stdout (clearer
   * spelling of the raw `print` helper; appends no newline).
   *
   * @param args Values converted via `String(...)` and written to stdout.
   * @throws {Error} with `code` when writing fails.
   * @example
   * ```ts
   * import { write } from "vael:fmt";
   *
   * write("chunk");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function write(...args: unknown[]): void;

  /**
   * Write `args` separated by single spaces to stdout, followed by a newline.
   * Clearer spelling of `echo`.
   *
   * @param args Values converted via `String(...)` and written to stdout.
   * @throws {Error} with `code` when writing fails.
   * @example
   * ```ts
   * import { writeLine } from "vael:fmt";
   *
   * writeLine("done");
   * ```
   * @since 0.0.0-alpha.2
   */
  export function writeLine(...args: unknown[]): void;

}
