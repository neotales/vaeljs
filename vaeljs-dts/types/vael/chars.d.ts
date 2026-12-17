/**
 * Unicode scalar character classification and single-code-point case conversion predicates.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * All classification predicates are total and never throw.
 *
 * Predicates take a numeric Unicode scalar value, not a string: string input
 * always returns `false`. Iterate strings with `for...of` / spread or
 * `codePointAt(i)` and pass the number; `charCodeAt(i)` gives a UTF-16 code
 * unit and misclassifies astral code points. For scanning or transforming text,
 * use `vael:slices` `CharSlice`; `vael:chars` is per-code-point and pays one
 * native call per character.
 *
 * @example
 * ```ts
 * import { isDigit, isLetter, isSpace, toLower, toUpper } from "vael:chars";
 *
 * console.log(isLetter("A".codePointAt(0))); // true
 * console.log(isDigit("7".codePointAt(0)));  // true
 * console.log(isSpace(" ".codePointAt(0)));  // true
 * console.log(String.fromCodePoint(toUpper(0x61), toLower(0x5a))); // "Az"
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:chars" {
  /**
   * Return `true` if `value` is a Unicode scalar value (integer in `0..=0x10FFFF`
   * excluding UTF-16 surrogates `0xD800..=0xDFFF`).
   *
   * Total predicate: non-numbers, `NaN`, infinities, fractions, and out-of-range
   * values return `false`.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is a valid Unicode scalar code point.
   * @example
   * ```ts
   * import { isChar } from "vael:chars";
   *
   * console.log(isChar(0x1f680)); // true
   * console.log(isChar(0xd800));  // false (surrogate)
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isChar(value: number): boolean;

  /**
   * Return `true` if `value` is an ASCII scalar value (`0..=0x7F`). Total predicate.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is an integer in `0..=0x7F`.
   * @example
   * ```ts
   * import { isAscii } from "vael:chars";
   *
   * console.log(isAscii(0x41)); // true
   * console.log(isAscii(0xe9)); // false
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isAscii(value: number): boolean;

  /**
   * Return `true` if `value` is a Latin-1 scalar value (`0..=0xFF`). Total predicate.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is an integer in `0..=0xFF`.
   * @example
   * ```ts
   * import { isLatin1 } from "vael:chars";
   *
   * console.log(isLatin1(0xe9)); // true ("é")
   * console.log(isLatin1(0x100)); // false
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isLatin1(value: number): boolean;

  /**
   * Return `true` if `value` is a Unicode control character (category `Cc`). Total predicate.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is a Unicode control scalar.
   * @example
   * ```ts
   * import { isControl } from "vael:chars";
   *
   * console.log(isControl(0x0a)); // true ("\n")
   * console.log(isControl(0x20)); // false (" ")
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isControl(value: number): boolean;

  /**
   * Return `true` if `value` is a decimal digit (Unicode category `Nd`). Total predicate.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is a Unicode decimal digit scalar.
   * @example
   * ```ts
   * import { isDigit } from "vael:chars";
   *
   * console.log(isDigit("9".codePointAt(0))); // true
   * console.log(isDigit("a".codePointAt(0))); // false
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isDigit(value: number): boolean;

  /**
   * Return `true` if `value` is a Unicode letter (category `L`: `Lu | Ll | Lt | Lm | Lo`). Total predicate.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is a Unicode letter scalar.
   * @example
   * ```ts
   * import { isLetter } from "vael:chars";
   *
   * console.log(isLetter("λ".codePointAt(0))); // true
   * console.log(isLetter("5".codePointAt(0))); // false
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isLetter(value: number): boolean;

  /**
   * Return `true` if `value` is a Unicode letter (`L`) or decimal digit (`Nd`). Total predicate.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is a Unicode letter or decimal digit scalar.
   * @example
   * ```ts
   * import { isLetterOrDigit } from "vael:chars";
   *
   * console.log(isLetterOrDigit("7".codePointAt(0))); // true
   * console.log(isLetterOrDigit("-".codePointAt(0))); // false
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isLetterOrDigit(value: number): boolean;

  /**
   * Return `true` if `value` is a lowercase letter (Unicode category `Ll`). Total predicate.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is a Unicode lowercase letter scalar.
   * @example
   * ```ts
   * import { isLower } from "vael:chars";
   *
   * console.log(isLower("a".codePointAt(0))); // true
   * console.log(isLower("A".codePointAt(0))); // false
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isLower(value: number): boolean;

  /**
   * Return `true` if `value` is an uppercase letter (Unicode category `Lu`). Total predicate.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is a Unicode uppercase letter scalar.
   * @example
   * ```ts
   * import { isUpper } from "vael:chars";
   *
   * console.log(isUpper("A".codePointAt(0))); // true
   * console.log(isUpper("a".codePointAt(0))); // false
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isUpper(value: number): boolean;

  /**
   * Return `true` if `value` is Unicode punctuation (category `P`). Total predicate.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is a Unicode punctuation scalar.
   * @example
   * ```ts
   * import { isPunc } from "vael:chars";
   *
   * console.log(isPunc("!".codePointAt(0))); // true
   * console.log(isPunc("a".codePointAt(0))); // false
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isPunc(value: number): boolean;

  /**
   * Alias of `isPunc` with the Go/Rust `IsPunct` spelling.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is a Unicode punctuation scalar.
   * @example
   * ```ts
   * import { isPunct } from "vael:chars";
   *
   * console.log(isPunct("!".codePointAt(0))); // true
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isPunct(value: number): boolean;

  /**
   * Return `true` if `value` is whitespace (`\t`, `\n`, `\v`, `\f`, `\r`, space,
   * `U+0085`, or Unicode categories `Zs`, `Zl`, `Zp`).
   *
   * Follows Go `unicode.IsSpace` semantics: `U+FEFF` and `U+200B` return `false`.
   * This is not ECMAScript `\s` or `String.prototype.trim`: it disagrees with
   * `String.prototype.trim` and `vael:strings.trim` on U+0085 (whitespace here,
   * not in `trim`) and U+FEFF (whitespace in `trim`, not here). See
   * `vael:strings`.
   * Total predicate.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is a Unicode whitespace scalar.
   * @example
   * ```ts
   * import { isSpace } from "vael:chars";
   *
   * console.log(isSpace("\t".codePointAt(0))); // true
   * console.log(isSpace(0x200b)); // false
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isSpace(value: number): boolean;

  /**
   * Return `true` if `value` is a Unicode symbol (category `S`, including emoji). Total predicate.
   *
   * @param value Candidate value to test.
   * @returns `true` when `value` is a Unicode symbol scalar.
   * @example
   * ```ts
   * import { isSymbol } from "vael:chars";
   *
   * console.log(isSymbol("+".codePointAt(0))); // true
   * console.log(isSymbol("a".codePointAt(0))); // false
   * ```
   * @since 0.0.0-alpha.0
   */
  export function isSymbol(value: number): boolean;

  /**
   * Map a Unicode scalar value to its Unicode 16.0 simple lowercase equivalent.
   *
   * A code point whose unconditional `SpecialCasing.txt` mapping expands to
   * more than one code point is returned unchanged. Because of that rule 28
   * code points with a one-code-point simple mapping are also returned unchanged,
   * including `U+0130` and the Greek polytonic letters `U+1F80..=U+1F87`,
   * `U+1F90..=U+1F97`, `U+1FA0..=U+1FA7`, `U+1FB3`, `U+1FC3`, and `U+1FF3`.
   *
   * @param value Unicode scalar value (`0..=0x10FFFF`, excluding surrogates).
   * @returns Lowercase Unicode scalar code point.
   * @throws {TypeError} when `value` is not a number.
   * @throws {RangeError} when `value` is not a Unicode scalar value.
   * @example
   * ```ts
   * import { toLower } from "vael:chars";
   *
   * console.log(String.fromCodePoint(toLower(0x41))); // "a"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function toLower(value: number): number;

  /**
   * Map a Unicode scalar value to its Unicode 16.0 simple uppercase equivalent.
   *
   * A code point whose unconditional `SpecialCasing.txt` mapping expands to
   * more than one code point, such as `U+00DF` (`ß`), is returned unchanged;
   * the same rule applies to 27 polytonic Greek code points with simple
   * uppercase mappings (see `toLower`).
   *
   * @param value Unicode scalar value (`0..=0x10FFFF`, excluding surrogates).
   * @returns Uppercase Unicode scalar code point.
   * @throws {TypeError} when `value` is not a number.
   * @throws {RangeError} when `value` is not a Unicode scalar value.
   * @example
   * ```ts
   * import { toUpper } from "vael:chars";
   *
   * console.log(String.fromCodePoint(toUpper(0x61))); // "A"
   * ```
   * @since 0.0.0-alpha.0
   */
  export function toUpper(value: number): number;
}
