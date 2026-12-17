/**
 * Terminal ANSI escape sequences, SGR text styling, cursor and screen control,
 * OSC 8 hyperlinks, synchronized output, and ANSI-aware text layout utilities.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Style wrappers properly restore outer SGR attributes across nested calls,
 * control-sequence sanitizers strip embedded control characters from titles
 * and hyperlink URLs, and width/truncation/wrapping helpers measure Unicode
 * display columns accurately without counting ANSI escape sequences.
 *
 * @example
 * ```ts
 * import { bold, green, hex, style, visibleWidth, wrap } from "vael:ansi";
 *
 * console.log(bold(green("OK")) + " deployment complete");
 * console.log(hex("#ff8800", "Warning"));
 * console.log(style("Banner", { bold: true, fg: "brightWhite", bg: "blue" }));
 * console.log(visibleWidth(green("hello"))); // 5
 * console.log(wrap(green("hello world"), 6));
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "vael:ansi" {
  /**
   * Supported terminal color capability levels returned by `detectColorLevel`
   * and exposed on `ColorLevel`.
   *
   * - `0` (`NONE`): no color support
   * - `1` (`BASIC`): 16-color ANSI SGR
   * - `2` (`ANSI256`): 256-color palette
   * - `3` (`TRUECOLOR`): 24-bit RGB truecolor
   *
   * @since 0.0.0-alpha.2
   */
  export type ColorLevelValue = 0 | 1 | 2 | 3;

  /**
   * DECSCUSR cursor shape values accepted by `cursorShape` and exposed on
   * `CursorShape`.
   *
   * @since 0.0.0-alpha.2
   */
  export type CursorShapeValue = 0 | 1 | 2 | 3 | 4 | 5 | 6;

  /**
   * Named 16-color ANSI palette identifiers accepted by `StyleOptions.fg` and
   * `StyleOptions.bg`.
   *
   * @since 0.0.0-alpha.2
   */
  export type AnsiColorName =
    | "black"
    | "red"
    | "green"
    | "yellow"
    | "blue"
    | "magenta"
    | "cyan"
    | "white"
    | "gray"
    | "brightBlack"
    | "brightRed"
    | "brightGreen"
    | "brightYellow"
    | "brightBlue"
    | "brightMagenta"
    | "brightCyan"
    | "brightWhite";

  /**
   * Color specification accepted by `StyleOptions.fg` and `StyleOptions.bg`:
   * a named 16-color identifier, an ANSI 256-color index (`0..=255`), an RGB
   * triple `[r, g, b]` (`0..=255`), or a `#rgb` / `#rrggbb` hex string.
   *
   * @since 0.0.0-alpha.2
   */
  export type AnsiColorValue = AnsiColorName | number | readonly [number, number, number] | `#${string}`;

  /**
   * Combined SGR styling options accepted by `style`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface StyleOptions {
    /** Apply bold / increased intensity (SGR 1). @since 0.0.0-alpha.2 */
    bold?: boolean;
    /** Apply dim / faint intensity (SGR 2). @since 0.0.0-alpha.2 */
    dim?: boolean;
    /** Apply italic emphasis (SGR 3). @since 0.0.0-alpha.2 */
    italic?: boolean;
    /** Apply underline (SGR 4). @since 0.0.0-alpha.2 */
    underline?: boolean;
    /** Apply slow blink (SGR 5). @since 0.0.0-alpha.2 */
    blink?: boolean;
    /** Swap foreground and background colors (SGR 7). @since 0.0.0-alpha.2 */
    inverse?: boolean;
    /** Conceal text (SGR 8). @since 0.0.0-alpha.2 */
    hidden?: boolean;
    /** Apply strikethrough (SGR 9). @since 0.0.0-alpha.2 */
    strikethrough?: boolean;
    /** Apply overline (SGR 53). @since 0.0.0-alpha.2 */
    overline?: boolean;
    /** Foreground color specification. @since 0.0.0-alpha.2 */
    fg?: AnsiColorValue;
    /** Background color specification. @since 0.0.0-alpha.2 */
    bg?: AnsiColorValue;
  }

  /**
   * Options accepted by `truncate`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface TruncateOptions {
    /**
     * Trailing indicator appended when text exceeds `maxWidth`.
     * Defaults to `"…"`.
     *
     * @since 0.0.0-alpha.2
     */
    ellipsis?: string;
  }

  /**
   * Options accepted by `hyperlink`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface HyperlinkOptions {
    /**
     * Emit the label verbatim instead of stripping ANSI/control/format
     * characters from it. Defaults to `false` (label sanitized).
     *
     * @since 0.0.0-alpha.2
     */
    rawLabel?: boolean;
  }

  /**
   * Options accepted by `wrap`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface WrapOptions {
    /**
     * Break words longer than `maxWidth` mid-word instead of overflowing.
     * Defaults to `true`; pass `false` to allow long words to exceed `maxWidth`.
     *
     * @since 0.0.0-alpha.2
     */
    hard?: boolean;
  }

  /**
   * ASCII Escape character (`"\x1b"`).
   *
   * @since 0.0.0-alpha.2
   */
  export const ESC: "\x1b";

  /**
   * Control Sequence Introducer (`"\x1b["`).
   *
   * @since 0.0.0-alpha.2
   */
  export const CSI: "\x1b[";

  /**
   * Operating System Command introducer (`"\x1b]"`).
   *
   * @since 0.0.0-alpha.2
   */
  export const OSC: "\x1b]";

  /**
   * String Terminator (`"\x1b\\"`).
   *
   * @since 0.0.0-alpha.2
   */
  export const ST: "\x1b\\";

  /**
   * ASCII Bell character (`"\x07"`).
   *
   * @since 0.0.0-alpha.2
   */
  export const BEL: "\x07";

  /**
   * SGR full attribute reset sequence (`"\x1b[0m"`).
   *
   * @since 0.0.0-alpha.2
   */
  export const RESET: "\x1b[0m";

  /**
   * Terminal color support levels returned by `detectColorLevel`.
   *
   * @since 0.0.0-alpha.2
   */
  export const ColorLevel: {
    /** No color support (`0`). @since 0.0.0-alpha.2 */
    readonly NONE: 0;
    /** Basic 16-color ANSI support (`1`). @since 0.0.0-alpha.2 */
    readonly BASIC: 1;
    /** 256-color palette support (`2`). @since 0.0.0-alpha.2 */
    readonly ANSI256: 2;
    /** 24-bit RGB truecolor support (`3`). @since 0.0.0-alpha.2 */
    readonly TRUECOLOR: 3;
  };

  /**
   * DECSCUSR terminal cursor shape constants accepted by `cursorShape`.
   *
   * @since 0.0.0-alpha.2
   */
  export const CursorShape: {
    /** Terminal default cursor (`0`). @since 0.0.0-alpha.2 */
    readonly DEFAULT: 0;
    /** Blinking block cursor (`1`). @since 0.0.0-alpha.2 */
    readonly BLOCK_BLINK: 1;
    /** Steady block cursor (`2`). @since 0.0.0-alpha.2 */
    readonly BLOCK: 2;
    /** Blinking underline cursor (`3`). @since 0.0.0-alpha.2 */
    readonly UNDERLINE_BLINK: 3;
    /** Steady underline cursor (`4`). @since 0.0.0-alpha.2 */
    readonly UNDERLINE: 4;
    /** Blinking bar / I-beam cursor (`5`). @since 0.0.0-alpha.2 */
    readonly BAR_BLINK: 5;
    /** Steady bar / I-beam cursor (`6`). @since 0.0.0-alpha.2 */
    readonly BAR: 6;
  };

  /**
   * Wrap `text` in bold SGR codes (`\x1b[1m...\x1b[22m`), restoring outer
   * bold/dim state if nested.
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bold } from "vael:ansi";
   *
   * console.log(bold("Important"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bold(text: string): string;

  /**
   * Wrap `text` in dim/faint SGR codes (`\x1b[2m...\x1b[22m`).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { dim } from "vael:ansi";
   *
   * console.log(dim("secondary note"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function dim(text: string): string;

  /**
   * Wrap `text` in italic SGR codes (`\x1b[3m...\x1b[23m`).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { italic } from "vael:ansi";
   *
   * console.log(italic("emphasis"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function italic(text: string): string;

  /**
   * Wrap `text` in underline SGR codes (`\x1b[4m...\x1b[24m`).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { underline } from "vael:ansi";
   *
   * console.log(underline("Section Title"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function underline(text: string): string;

  /**
   * Wrap `text` in blink SGR codes (`\x1b[5m...\x1b[25m`).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { blink } from "vael:ansi";
   *
   * console.log(blink("ATTENTION"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function blink(text: string): string;

  /**
   * Wrap `text` in inverse/reverse-video SGR codes (`\x1b[7m...\x1b[27m`).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { inverse } from "vael:ansi";
   *
   * console.log(inverse(" SELECTED "));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function inverse(text: string): string;

  /**
   * Wrap `text` in hidden/conceal SGR codes (`\x1b[8m...\x1b[28m`).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { hidden } from "vael:ansi";
   *
   * console.log(hidden("secret"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function hidden(text: string): string;

  /**
   * Wrap `text` in strikethrough SGR codes (`\x1b[9m...\x1b[29m`).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { strikethrough } from "vael:ansi";
   *
   * console.log(strikethrough("deprecated"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function strikethrough(text: string): string;

  /**
   * Wrap `text` in overline SGR codes (`\x1b[53m...\x1b[55m`).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { overline } from "vael:ansi";
   *
   * console.log(overline("header"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function overline(text: string): string;

  /**
   * Wrap `text` with full SGR reset (`\x1b[0m...\x1b[0m`).
   *
   * @param text Input string to wrap with reset sequences.
   * @returns Reset-wrapped string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { reset } from "vael:ansi";
   *
   * console.log(reset("plain text"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function reset(text: string): string;

  /**
   * Style `text` with black foreground color (SGR 30).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { black } from "vael:ansi";
   *
   * console.log(black("ink"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function black(text: string): string;

  /**
   * Style `text` with red foreground color (SGR 31).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { red } from "vael:ansi";
   *
   * console.log(red("ERROR"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function red(text: string): string;

  /**
   * Style `text` with green foreground color (SGR 32).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { green } from "vael:ansi";
   *
   * console.log(green("PASS"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function green(text: string): string;

  /**
   * Style `text` with yellow foreground color (SGR 33).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { yellow } from "vael:ansi";
   *
   * console.log(yellow("WARN"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function yellow(text: string): string;

  /**
   * Style `text` with blue foreground color (SGR 34).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { blue } from "vael:ansi";
   *
   * console.log(blue("INFO"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function blue(text: string): string;

  /**
   * Style `text` with magenta foreground color (SGR 35).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { magenta } from "vael:ansi";
   *
   * console.log(magenta("DEBUG"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function magenta(text: string): string;

  /**
   * Style `text` with cyan foreground color (SGR 36).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { cyan } from "vael:ansi";
   *
   * console.log(cyan("https://vaeljs.com"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cyan(text: string): string;

  /**
   * Style `text` with white foreground color (SGR 37).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { white } from "vael:ansi";
   *
   * console.log(white("foreground"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function white(text: string): string;

  /**
   * Style `text` with gray (bright black) foreground color (SGR 90).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { gray } from "vael:ansi";
   *
   * console.log(gray("muted"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function gray(text: string): string;

  /**
   * Style `text` with bright black foreground color (SGR 90).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { brightBlack } from "vael:ansi";
   *
   * console.log(brightBlack("comment"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function brightBlack(text: string): string;

  /**
   * Style `text` with bright red foreground color (SGR 91).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { brightRed } from "vael:ansi";
   *
   * console.log(brightRed("FAIL"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function brightRed(text: string): string;

  /**
   * Style `text` with bright green foreground color (SGR 92).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { brightGreen } from "vael:ansi";
   *
   * console.log(brightGreen("OK"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function brightGreen(text: string): string;

  /**
   * Style `text` with bright yellow foreground color (SGR 93).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { brightYellow } from "vael:ansi";
   *
   * console.log(brightYellow("NOTICE"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function brightYellow(text: string): string;

  /**
   * Style `text` with bright blue foreground color (SGR 94).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { brightBlue } from "vael:ansi";
   *
   * console.log(brightBlue("link"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function brightBlue(text: string): string;

  /**
   * Style `text` with bright magenta foreground color (SGR 95).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { brightMagenta } from "vael:ansi";
   *
   * console.log(brightMagenta("tag"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function brightMagenta(text: string): string;

  /**
   * Style `text` with bright cyan foreground color (SGR 96).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { brightCyan } from "vael:ansi";
   *
   * console.log(brightCyan("hint"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function brightCyan(text: string): string;

  /**
   * Style `text` with bright white foreground color (SGR 97).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { brightWhite } from "vael:ansi";
   *
   * console.log(brightWhite("heading"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function brightWhite(text: string): string;

  /**
   * Style `text` with black background color (SGR 40).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgBlack, white } from "vael:ansi";
   *
   * console.log(bgBlack(white("badge")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgBlack(text: string): string;

  /**
   * Style `text` with red background color (SGR 41).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgRed, white } from "vael:ansi";
   *
   * console.log(bgRed(white(" ERR ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgRed(text: string): string;

  /**
   * Style `text` with green background color (SGR 42).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgGreen, black } from "vael:ansi";
   *
   * console.log(bgGreen(black(" PASS ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgGreen(text: string): string;

  /**
   * Style `text` with yellow background color (SGR 43).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgYellow, black } from "vael:ansi";
   *
   * console.log(bgYellow(black(" WARN ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgYellow(text: string): string;

  /**
   * Style `text` with blue background color (SGR 44).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgBlue, white } from "vael:ansi";
   *
   * console.log(bgBlue(white(" INFO ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgBlue(text: string): string;

  /**
   * Style `text` with magenta background color (SGR 45).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgMagenta, white } from "vael:ansi";
   *
   * console.log(bgMagenta(white(" TAG ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgMagenta(text: string): string;

  /**
   * Style `text` with cyan background color (SGR 46).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgCyan, black } from "vael:ansi";
   *
   * console.log(bgCyan(black(" NOTE ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgCyan(text: string): string;

  /**
   * Style `text` with white background color (SGR 47).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgWhite, black } from "vael:ansi";
   *
   * console.log(bgWhite(black(" LABEL ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgWhite(text: string): string;

  /**
   * Style `text` with bright black background color (SGR 100).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgBrightBlack } from "vael:ansi";
   *
   * console.log(bgBrightBlack(" chip "));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgBrightBlack(text: string): string;

  /**
   * Style `text` with bright red background color (SGR 101).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgBrightRed, black } from "vael:ansi";
   *
   * console.log(bgBrightRed(black(" ALERT ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgBrightRed(text: string): string;

  /**
   * Style `text` with bright green background color (SGR 102).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgBrightGreen, black } from "vael:ansi";
   *
   * console.log(bgBrightGreen(black(" DONE ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgBrightGreen(text: string): string;

  /**
   * Style `text` with bright yellow background color (SGR 103).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgBrightYellow, black } from "vael:ansi";
   *
   * console.log(bgBrightYellow(black(" HIGHLIGHT ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgBrightYellow(text: string): string;

  /**
   * Style `text` with bright blue background color (SGR 104).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgBrightBlue, black } from "vael:ansi";
   *
   * console.log(bgBrightBlue(black(" STEP ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgBrightBlue(text: string): string;

  /**
   * Style `text` with bright magenta background color (SGR 105).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgBrightMagenta, black } from "vael:ansi";
   *
   * console.log(bgBrightMagenta(black(" META ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgBrightMagenta(text: string): string;

  /**
   * Style `text` with bright cyan background color (SGR 106).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgBrightCyan, black } from "vael:ansi";
   *
   * console.log(bgBrightCyan(black(" TIP ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgBrightCyan(text: string): string;

  /**
   * Style `text` with bright white background color (SGR 107).
   *
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bgBrightWhite, black } from "vael:ansi";
   *
   * console.log(bgBrightWhite(black(" INVERTED ")));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgBrightWhite(text: string): string;

  /**
   * Style `text` with an ANSI 256-color palette foreground index (`0..=255`).
   *
   * @param code Palette index integer in `0..=255`.
   * @param text Input string to style.
   * @returns Styled string (`\x1b[38;5;<code>m...\x1b[39m`).
   * @throws {TypeError} when `code` is not a number or `text` is not a string.
   * @throws {RangeError} when `code` is not an integer in `0..=255`.
   * @example
   * ```ts
   * import { rgb256 } from "vael:ansi";
   *
   * console.log(rgb256(208, "Orange"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function rgb256(code: number, text: string): string;

  /**
   * Style `text` with an ANSI 256-color palette background index (`0..=255`).
   *
   * @param code Palette index integer in `0..=255`.
   * @param text Input string to style.
   * @returns Styled string (`\x1b[48;5;<code>m...\x1b[49m`).
   * @throws {TypeError} when `code` is not a number or `text` is not a string.
   * @throws {RangeError} when `code` is not an integer in `0..=255`.
   * @example
   * ```ts
   * import { bgRgb256 } from "vael:ansi";
   *
   * console.log(bgRgb256(24, "Status"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgRgb256(code: number, text: string): string;

  /**
   * Style `text` with a 24-bit RGB truecolor foreground (`\x1b[38;2;r;g;bm`).
   *
   * @param r Red channel integer in `0..=255`.
   * @param g Green channel integer in `0..=255`.
   * @param b Blue channel integer in `0..=255`.
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when any channel is not a number or `text` is not a string.
   * @throws {RangeError} when any channel is not an integer in `0..=255`.
   * @example
   * ```ts
   * import { rgb24 } from "vael:ansi";
   *
   * console.log(rgb24(255, 136, 0, "Truecolor"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function rgb24(r: number, g: number, b: number, text: string): string;

  /**
   * Style `text` with a 24-bit RGB truecolor background (`\x1b[48;2;r;g;bm`).
   *
   * @param r Red channel integer in `0..=255`.
   * @param g Green channel integer in `0..=255`.
   * @param b Blue channel integer in `0..=255`.
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when any channel is not a number or `text` is not a string.
   * @throws {RangeError} when any channel is not an integer in `0..=255`.
   * @example
   * ```ts
   * import { bgRgb24 } from "vael:ansi";
   *
   * console.log(bgRgb24(30, 60, 90, "Header"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgRgb24(r: number, g: number, b: number, text: string): string;

  /**
   * Style `text` with a 24-bit foreground color parsed from `#rgb` or `#rrggbb`.
   *
   * @param color Hex color string (`"#f0a"` or `"#112233"`, leading `#` optional if supported or required `#rgb`/`#rrggbb`).
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `color` or `text` is not a string.
   * @throws {RangeError} when `color` is not a valid hex color.
   * @example
   * ```ts
   * import { hex } from "vael:ansi";
   *
   * console.log(hex("#ff8800", "Warm"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function hex(color: string, text: string): string;

  /**
   * Style `text` with a 24-bit background color parsed from `#rgb` or `#rrggbb`.
   *
   * @param color Hex color string (`"#f0a"` or `"#112233"`).
   * @param text Input string to style.
   * @returns Styled string.
   * @throws {TypeError} when `color` or `text` is not a string.
   * @throws {RangeError} when `color` is not a valid hex color.
   * @example
   * ```ts
   * import { bgHex } from "vael:ansi";
   *
   * console.log(bgHex("#113355", "Panel"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bgHex(color: string, text: string): string;

  /**
   * Apply a foreground color specification to `text`. The color may be a named
   * 16-color identifier, an ANSI 256-color index, an RGB triple, or a
   * `#rgb`/`#rrggbb` hex string.
   *
   * @param color Foreground color specification.
   * @param text Text to style.
   * @returns Styled text, restoring the outer foreground afterwards.
   * @throws {TypeError} when the color or text has the wrong type.
   * @throws {RangeError} when the color is invalid.
   * @example
   * ```ts
   * import { fg } from "vael:ansi";
   *
   * console.log(fg("red", "error"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function fg(color: AnsiColorValue, text: string): string;

  /**
   * Apply a background color specification to `text`.
   *
   * @param color Background color specification.
   * @param text Text to style.
   * @returns Styled text, restoring the outer background afterwards.
   * @throws {TypeError} when the color or text has the wrong type.
   * @throws {RangeError} when the color is invalid.
   * @example
   * ```ts
   * import { bg } from "vael:ansi";
   *
   * console.log(bg("blue", "notice"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function bg(color: AnsiColorValue, text: string): string;

  /**
   * Apply a 24-bit RGB foreground color from an options object to `text`.
   *
   * @param spec RGB object with `r`, `g`, and `b` bytes (`0..=255`).
   * @param text Text to style.
   * @returns Styled text, restoring the outer foreground afterwards.
   * @throws {TypeError} when `spec` is not an object or `text` is not a string.
   * @throws {RangeError} when a channel is not a byte.
   * @example
   * ```ts
   * import { rgb } from "vael:ansi";
   *
   * console.log(rgb({ r: 255, g: 136, b: 0 }, "warn"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function rgb(spec: { r: number; g: number; b: number }, text: string): string;

  /**
   * Apply multiple SGR attributes and foreground/background colors to `text`
   * in a single builder call.
   *
   * @param text Input string to style.
   * @param options Optional SGR attribute flags and `fg`/`bg` colors.
   * @returns Styled string (or `text` unchanged when `options` is `undefined`).
   * @throws {TypeError} when `text` is not a string or `options` is provided and not an object.
   * @throws {RangeError} when a color specification in `options` is invalid.
   * @example
   * ```ts
   * import { style } from "vael:ansi";
   *
   * console.log(style("Alert", { bold: true, underline: true, fg: "brightWhite", bg: "#aa0000" }));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function style(text: string, options?: StyleOptions): string;

  /**
   * Move the cursor up by `n` rows (`\x1b[<n>A`).
   *
   * @param n Number of rows to move (defaults to `1`).
   * @returns CSI cursor-up escape sequence.
   * @throws {TypeError} when `n` is defined and not a number.
   * @throws {RangeError} when `n` is negative, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { cursorUp } from "vael:ansi";
   *
   * console.log(cursorUp(2).length > 0);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorUp(n?: number): string;

  /**
   * Move the cursor down by `n` rows (`\x1b[<n>B`).
   *
   * @param n Number of rows to move (defaults to `1`).
   * @returns CSI cursor-down escape sequence.
   * @throws {TypeError} when `n` is defined and not a number.
   * @throws {RangeError} when `n` is negative, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { cursorDown } from "vael:ansi";
   *
   * console.log(JSON.stringify(cursorDown(3))); // "\\u001b[3B"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorDown(n?: number): string;

  /**
   * Move the cursor forward (right) by `n` columns (`\x1b[<n>C`).
   *
   * @param n Number of columns to move (defaults to `1`).
   * @returns CSI cursor-forward escape sequence.
   * @throws {TypeError} when `n` is defined and not a number.
   * @throws {RangeError} when `n` is negative, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { cursorForward } from "vael:ansi";
   *
   * console.log(JSON.stringify(cursorForward(4))); // "\\u001b[4C"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorForward(n?: number): string;

  /**
   * Move the cursor back (left) by `n` columns (`\x1b[<n>D`).
   *
   * @param n Number of columns to move (defaults to `1`).
   * @returns CSI cursor-back escape sequence.
   * @throws {TypeError} when `n` is defined and not a number.
   * @throws {RangeError} when `n` is negative, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { cursorBack } from "vael:ansi";
   *
   * console.log(JSON.stringify(cursorBack(2))); // "\\u001b[2D"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorBack(n?: number): string;

  /**
   * Move the cursor down `n` lines to column 1 (`\x1b[<n>E`).
   *
   * @param n Number of lines to move (defaults to `1`).
   * @returns CSI cursor-next-line escape sequence.
   * @throws {TypeError} when `n` is defined and not a number.
   * @throws {RangeError} when `n` is negative, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { cursorNextLine } from "vael:ansi";
   *
   * console.log(JSON.stringify(cursorNextLine(2))); // "\\u001b[2E"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorNextLine(n?: number): string;

  /**
   * Move the cursor up `n` lines to column 1 (`\x1b[<n>F`).
   *
   * @param n Number of lines to move (defaults to `1`).
   * @returns CSI cursor-previous-line escape sequence.
   * @throws {TypeError} when `n` is defined and not a number.
   * @throws {RangeError} when `n` is negative, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { cursorPrevLine } from "vael:ansi";
   *
   * console.log(JSON.stringify(cursorPrevLine(1))); // "\\u001b[1F"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorPrevLine(n?: number): string;

  /**
   * Move the cursor to 1-based column `col` on the current line (`\x1b[<col>G`).
   *
   * @param col 1-based column index (defaults to `1`).
   * @returns CSI cursor-horizontal-absolute escape sequence.
   * @throws {TypeError} when `col` is defined and not a number.
   * @throws {RangeError} when `col` is `< 1`, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { cursorHorizontalAbsolute } from "vael:ansi";
   *
   * console.log(JSON.stringify(cursorHorizontalAbsolute(10))); // "\\u001b[10G"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorHorizontalAbsolute(col?: number): string;

  /**
   * Position the cursor at 1-based column `col` and optional 1-based `row`
   * (`\x1b[<col>G` or `\x1b[<row>;<col>H`).
   *
   * @param col 1-based column index.
   * @param row Optional 1-based row index.
   * @returns CSI cursor positioning escape sequence.
   * @throws {TypeError} when `col` or defined `row` is not a number.
   * @throws {RangeError} when coordinates are `< 1`, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { cursorTo } from "vael:ansi";
   *
   * console.log(JSON.stringify(cursorTo(5, 2))); // "\\u001b[2;5H"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorTo(col: number, row?: number): string;

  /**
   * Move the cursor relative to its current position by `dx` columns and `dy`
   * rows (`dy` defaults to `0`).
   *
   * @param dx Relative horizontal offset (positive right, negative left).
   * @param dy Optional relative vertical offset (positive down, negative up; defaults to `0`).
   * @returns Concatenated CSI cursor movement sequences (empty string if both are `0`).
   * @throws {TypeError} when `dx` or defined `dy` is not a number.
   * @throws {RangeError} when `dx` or `dy` is `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { cursorMove } from "vael:ansi";
   *
   * console.log(JSON.stringify(cursorMove(3, -1))); // "\\u001b[3C\\u001b[1A"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorMove(dx: number, dy?: number): string;

  /**
   * Move the cursor to the top-left home position (`\x1b[H`).
   *
   * @returns CSI cursor-home escape sequence.
   * @example
   * ```ts
   * import { cursorHome } from "vael:ansi";
   *
   * console.log(JSON.stringify(cursorHome())); // "\\u001b[H"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorHome(): string;

  /**
   * Save the current cursor position (`\x1b7` / DECSC or `\x1b[s`).
   *
   * @returns Cursor-save escape sequence.
   * @example
   * ```ts
   * import { cursorRestore, cursorSave, cursorTo } from "vael:ansi";
   *
   * const seq = cursorSave() + cursorTo(1, 1) + "Header" + cursorRestore();
   * console.log(seq.length > 0);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorSave(): string;

  /**
   * Restore the previously saved cursor position (`\x1b8` / DECRC or `\x1b[u`).
   *
   * @returns Cursor-restore escape sequence.
   * @example
   * ```ts
   * import { cursorRestore, cursorSave } from "vael:ansi";
   *
   * const frame = cursorSave() + "status" + cursorRestore();
   * console.log(frame.includes("status"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorRestore(): string;

  /**
   * Hide the terminal cursor (`\x1b[?25l`).
   *
   * @returns DEC private mode hide-cursor escape sequence.
   * @example
   * ```ts
   * import { cursorHide, cursorShow } from "vael:ansi";
   *
   * const spinnerFrame = cursorHide() + "Loading..." + cursorShow();
   * console.log(spinnerFrame.includes("Loading..."));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorHide(): string;

  /**
   * Show the terminal cursor (`\x1b[?25h`).
   *
   * @returns DEC private mode show-cursor escape sequence.
   * @example
   * ```ts
   * import { cursorShow } from "vael:ansi";
   *
   * console.log(JSON.stringify(cursorShow())); // "\\u001b[?25h"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorShow(): string;

  /**
   * Set the terminal cursor shape via DECSCUSR (`\x1b[<shape> q`).
   *
   * @param shape Cursor shape value (`0..=6`, defaults to `0` / `CursorShape.DEFAULT`).
   * @returns DECSCUSR escape sequence.
   * @throws {TypeError} when `shape` is defined and not a number.
   * @throws {RangeError} when `shape` is not an integer in `0..=6`.
   * @example
   * ```ts
   * import { CursorShape, cursorShape } from "vael:ansi";
   *
   * console.log(JSON.stringify(cursorShape(CursorShape.BAR))); // "\\u001b[6 q"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function cursorShape(shape?: CursorShapeValue): string;

  /**
   * Erase the entire screen (`\x1b[2J`).
   *
   * @returns CSI erase-screen escape sequence.
   * @example
   * ```ts
   * import { eraseScreen } from "vael:ansi";
   *
   * console.log(JSON.stringify(eraseScreen())); // "\\u001b[2J"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function eraseScreen(): string;

  /**
   * Erase from the cursor to the end of the screen (`\x1b[0J` or `\x1b[J`).
   *
   * @returns CSI erase-to-end-of-screen escape sequence.
   * @example
   * ```ts
   * import { eraseScreenToEnd } from "vael:ansi";
   *
   * console.log(eraseScreenToEnd().startsWith("\x1b["));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function eraseScreenToEnd(): string;

  /**
   * Erase from the start of the screen to the cursor (`\x1b[1J`).
   *
   * @returns CSI erase-to-start-of-screen escape sequence.
   * @example
   * ```ts
   * import { eraseScreenToStart } from "vael:ansi";
   *
   * console.log(JSON.stringify(eraseScreenToStart())); // "\\u001b[1J"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function eraseScreenToStart(): string;

  /**
   * Erase the terminal scrollback buffer (`\x1b[3J`).
   *
   * @returns CSI erase-scrollback escape sequence.
   * @example
   * ```ts
   * import { eraseScrollback } from "vael:ansi";
   *
   * console.log(JSON.stringify(eraseScrollback())); // "\\u001b[3J"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function eraseScrollback(): string;

  /**
   * Clear the screen and move the cursor home (`\x1b[2J\x1b[3J\x1b[H` or `\x1b[2J\x1b[H`).
   *
   * @returns Screen-clear escape sequence.
   * @example
   * ```ts
   * import { clearScreen } from "vael:ansi";
   *
   * console.log(clearScreen().endsWith("\x1b[H")); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function clearScreen(): string;

  /**
   * Erase the entire current line (`\x1b[2K`).
   *
   * @returns CSI erase-line escape sequence.
   * @example
   * ```ts
   * import { eraseLine } from "vael:ansi";
   *
   * console.log(JSON.stringify(eraseLine())); // "\\u001b[2K"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function eraseLine(): string;

  /**
   * Erase from the cursor to the end of the current line (`\x1b[0K` or `\x1b[K`).
   *
   * @returns CSI erase-to-end-of-line escape sequence.
   * @example
   * ```ts
   * import { eraseLineToEnd } from "vael:ansi";
   *
   * console.log(eraseLineToEnd().startsWith("\x1b["));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function eraseLineToEnd(): string;

  /**
   * Erase from the start of the current line to the cursor (`\x1b[1K`).
   *
   * @returns CSI erase-to-start-of-line escape sequence.
   * @example
   * ```ts
   * import { eraseLineToStart } from "vael:ansi";
   *
   * console.log(JSON.stringify(eraseLineToStart())); // "\\u001b[1K"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function eraseLineToStart(): string;

  /**
   * Erase `n` lines starting from the current line upward and return the cursor
   * to column 1.
   *
   * @param n Number of lines to erase (non-negative integer).
   * @returns Escape sequence erasing `n` lines.
   * @throws {TypeError} when `n` is not a number.
   * @throws {RangeError} when `n` is negative, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { eraseLines } from "vael:ansi";
   *
   * console.log(eraseLines(3).length > 0); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function eraseLines(n: number): string;

  /**
   * Scroll the viewport up by `n` lines (`\x1b[<n>S`).
   *
   * @param n Number of lines to scroll (defaults to `1`).
   * @returns CSI scroll-up escape sequence.
   * @throws {TypeError} when `n` is defined and not a number.
   * @throws {RangeError} when `n` is negative, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { scrollUp } from "vael:ansi";
   *
   * console.log(JSON.stringify(scrollUp(2))); // "\\u001b[2S"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function scrollUp(n?: number): string;

  /**
   * Scroll the viewport down by `n` lines (`\x1b[<n>T`).
   *
   * @param n Number of lines to scroll (defaults to `1`).
   * @returns CSI scroll-down escape sequence.
   * @throws {TypeError} when `n` is defined and not a number.
   * @throws {RangeError} when `n` is negative, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { scrollDown } from "vael:ansi";
   *
   * console.log(JSON.stringify(scrollDown(2))); // "\\u001b[2T"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function scrollDown(n?: number): string;

  /**
   * Switch to the terminal alternate screen buffer (`\x1b[?1049h`).
   *
   * @returns Alternate screen enter escape sequence.
   * @example
   * ```ts
   * import { enterAltScreen, exitAltScreen } from "vael:ansi";
   *
   * const session = enterAltScreen() + "TUI View" + exitAltScreen();
   * console.log(session.includes("TUI View"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function enterAltScreen(): string;

  /**
   * Return from the terminal alternate screen buffer (`\x1b[?1049l`).
   *
   * @returns Alternate screen exit escape sequence.
   * @example
   * ```ts
   * import { exitAltScreen } from "vael:ansi";
   *
   * console.log(JSON.stringify(exitAltScreen())); // "\\u001b[?1049l"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function exitAltScreen(): string;

  /**
   * Enable automatic terminal line wrapping (`\x1b[?7h`).
   *
   * @returns DEC private mode enable-line-wrap escape sequence.
   * @example
   * ```ts
   * import { enableLineWrap } from "vael:ansi";
   *
   * console.log(JSON.stringify(enableLineWrap())); // "\\u001b[?7h"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function enableLineWrap(): string;

  /**
   * Disable automatic terminal line wrapping (`\x1b[?7l`).
   *
   * @returns DEC private mode disable-line-wrap escape sequence.
   * @example
   * ```ts
   * import { disableLineWrap } from "vael:ansi";
   *
   * console.log(JSON.stringify(disableLineWrap())); // "\\u001b[?7l"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function disableLineWrap(): string;

  /**
   * Build an OSC 0/2 terminal title sequence (`\x1b]0;<title>\x07` or ST),
   * stripping control characters from `title` to prevent terminal injection.
   *
   * @param title Desired terminal title string.
   * @returns Sanitized OSC title escape sequence.
   * @throws {TypeError} when `title` is not a string.
   * @example
   * ```ts
   * import { setTitle } from "vael:ansi";
   *
   * console.log(setTitle("VaelJS Build").includes("VaelJS Build")); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setTitle(title: string): string;

  /**
   * Build an OSC 8 clickable terminal hyperlink sequence, stripping control,
   * C1, bidi, and ANSI escape characters from `url`, optional `id`, and the
   * label `text` by default to prevent terminal injection. Pass
   * `{ rawLabel: true }` to emit a pre-sanitized/styled label verbatim.
   *
   * @param text Visible link label text (sanitized unless `rawLabel` is set).
   * @param url Target hyperlink URL.
   * @param id Optional OSC 8 `id` parameter grouping multi-span links.
   * @param options Optional label handling settings.
   * @returns Sanitized OSC 8 hyperlink sequence wrapping the label.
   * @throws {TypeError} when `text`, `url`, defined `id`, or `options` is invalid.
   * @example
   * ```ts
   * import { hyperlink } from "vael:ansi";
   *
   * console.log(hyperlink("VaelJS", "https://vaeljs.com"));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function hyperlink(text: string, url: string, id?: string, options?: HyperlinkOptions): string;

  /**
   * Wrap `content` in DEC 2026 synchronized output markers
   * (`\x1b[?2026h<content>\x1b[?2026l`).
   *
   * @param content Frame payload to bracket in synchronized output markers.
   * @returns Bracketed output string.
   * @throws {TypeError} when `content` is not a string.
   * @example
   * ```ts
   * import { syncOutput } from "vael:ansi";
   *
   * console.log(syncOutput("Frame 1").includes("Frame 1")); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function syncOutput(content: string): string;

  /**
   * Begin a DEC 2026 synchronized output frame (`\x1b[?2026h`).
   *
   * @returns Synchronized output start escape sequence.
   * @example
   * ```ts
   * import { syncOutputEnd, syncOutputStart } from "vael:ansi";
   *
   * const frame = syncOutputStart() + "tick" + syncOutputEnd();
   * console.log(frame.includes("tick")); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function syncOutputStart(): string;

  /**
   * End a DEC 2026 synchronized output frame (`\x1b[?2026l`).
   *
   * @returns Synchronized output end escape sequence.
   * @example
   * ```ts
   * import { syncOutputEnd } from "vael:ansi";
   *
   * console.log(JSON.stringify(syncOutputEnd())); // "\\u001b[?2026l"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function syncOutputEnd(): string;

  /**
   * Return the terminal audible/visual bell character (`"\x07"`).
   *
   * @returns ASCII BEL sequence.
   * @example
   * ```ts
   * import { beep } from "vael:ansi";
   *
   * console.log(beep() === "\x07"); // true
   * ```
   * @since 0.0.0-alpha.2
   */
  export function beep(): string;

  /**
   * Remove all ANSI CSI, OSC, DCS/SOS/PM/APC, SGR, and 8-bit C1 escape and
   * control sequences from `text`. Unlike byte-preserving strippers, an
   * unterminated escape introducer is dropped (its payload remains as literal
   * text). Complete escape/control sequences and bare ESC/C1 controls
   * (`0x80..0x9F`) are removed. The text controls TAB (`\x09`), LF (`\x0A`),
   * CR (`\x0D`), BS (`\x08`), and DEL (`\x7F`) are preserved; other C0
   * controls are removed so output is terminal-safe. `hyperlink` and
   * `setTitle` additionally sanitize every C0/DEL/C1 and bidi control from
   * their dynamic fields.
   *
   * @param text Input string potentially containing ANSI escape sequences.
   * @returns Plain string without ANSI escape sequences.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { red, stripAnsi } from "vael:ansi";
   *
   * console.log(stripAnsi(red("Hello"))); // "Hello"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function stripAnsi(text: string): string;

  /**
   * Compute the visible terminal column width of `text`, ignoring ANSI escape
   * sequences and measuring grapheme clusters: combining marks and ZWJ/skin
   * tone/keycap/flag sequences count as one cluster, wide CJK/emoji count as
   * width `2`, and TAB counts as width `0` (pre-expand tabs if you need tab
   * stops).
   *
   * @param text Input string (may contain ANSI escape sequences).
   * @returns Non-negative display column width.
   * @throws {TypeError} when `text` is not a string.
   * @example
   * ```ts
   * import { bold, visibleWidth } from "vael:ansi";
   *
   * console.log(visibleWidth(bold("hi"))); // 2
   * ```
   * @since 0.0.0-alpha.2
   */
  export function visibleWidth(text: string): number;

  /**
   * Truncate `input` to fit within `maxWidth` visible columns while preserving
   * ANSI escape sequences. `ellipsis` is appended inside any active SGR style
   * and active SGR/OSC 8 state is closed afterwards; if `maxWidth` is no wider
   * than `ellipsis`, the input is clipped to `maxWidth` columns without an
   * ellipsis instead of returning an empty string. TAB counts as width `0`.
   *
   * @param input Input string (may contain ANSI escape sequences).
   * @param maxWidth Maximum visible column width (`>= 0`).
   * @param options Optional truncation settings (`ellipsis`).
   * @returns Truncated string whose visible width is `<= maxWidth`.
   * @throws {TypeError} when `input` is not a string, `maxWidth` is not a number, or `options` is invalid.
   * @throws {RangeError} when `maxWidth` is negative, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { green, truncate } from "vael:ansi";
   *
   * console.log(truncate(green("hello world"), 8));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function truncate(input: string, maxWidth: number, options?: TruncateOptions): string;

  /**
   * Word-wrap `input` to `maxWidth` visible columns while preserving active
   * ANSI SGR styles and OSC 8 hyperlinks across line breaks (closing before and
   * re-opening after each break). Words longer than `maxWidth` are split by
   * default (`hard: true`) on grapheme-cluster boundaries. TAB counts as width
   * `0`.
   *
   * @param input Input string (may contain ANSI escape sequences).
   * @param maxWidth Maximum visible column width per line (`>= 1`).
   * @param options Optional wrapping settings (`hard`).
   * @returns Wrapped multi-line string.
   * @throws {TypeError} when `input` is not a string, `maxWidth` is not a number, or `options` is invalid.
   * @throws {RangeError} when `maxWidth` is `< 1`, `NaN`, infinite, or non-integer.
   * @example
   * ```ts
   * import { cyan, wrap } from "vael:ansi";
   *
   * console.log(wrap(cyan("alpha beta gamma"), 10));
   * ```
   * @since 0.0.0-alpha.2
   */
  export function wrap(input: string, maxWidth: number, options?: WrapOptions): string;

  /**
   * Detect the terminal's supported ANSI color level (`0`..`3`) from runtime
   * environment and TTY capabilities. The result is cached per realm until
   * `setColorLevel` is called. `TERM=dumb` is case-insensitive; `CLICOLOR`,
   * `CLICOLOR_FORCE`, `ANSICON`, and `ConEmuANSI` are also honored.
   *
   * @returns Detected `ColorLevelValue` (`0`, `1`, `2`, or `3`).
   * @example
   * ```ts
   * import { ColorLevel, detectColorLevel } from "vael:ansi";
   *
   * if (detectColorLevel() >= ColorLevel.TRUECOLOR) {
   *   console.log("24-bit RGB supported");
   * }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function detectColorLevel(): ColorLevelValue;

  /**
   * Return `true` when ANSI color output is enabled in the current environment
   * (`detectColorLevel() > 0`).
   *
   * @returns Whether ANSI color output is enabled.
   * @example
   * ```ts
   * import { green, isColorEnabled } from "vael:ansi";
   *
   * const label = isColorEnabled() ? green("OK") : "OK";
   * console.log(label);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function isColorEnabled(): boolean;
  /**
   * Override the detected color level for this realm, or pass `undefined` to
   * clear the override and recompute from the environment on the next call.
   *
   * @param level Color level (`0`..`3`), or `undefined` to reset.
   * @throws {TypeError} when `level` is defined and not a number.
   * @throws {RangeError} when `level` is not an integer between `0` and `3`.
   * @example
   * ```ts
   * import { ColorLevel, detectColorLevel, setColorLevel } from "vael:ansi";
   *
   * setColorLevel(ColorLevel.BASIC);
   * console.log(detectColorLevel()); // 1
   * setColorLevel(undefined);
   * ```
   * @since 0.0.0-alpha.2
   */
  export function setColorLevel(level: ColorLevelValue | undefined): void;

}
