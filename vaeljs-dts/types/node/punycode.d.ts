/**
 * RFC 3492 Punycode conversion without WHATWG/IDNA normalization.
 * Per-operation input limits (exceeding any of them throws RangeError):
 * `encode` accepts at most 4,096 UTF-16 units; `decode` accepts at
 * most 32,768 input units and produces at most 4,096 decoded code
 * points; `ucs2.decode`, `toASCII`, and `toUnicode` accept at most
 * 8,192 UTF-16 units.
 * String inputs must be primitive strings (non-strings throw TypeError);
 * this strictness is a documented deviation from Node.js coercion.
 *
 * The bare `punycode` specifier resolves to this same module object at
 * runtime in both engines, but following the repository-wide convention
 * for `node:*` aliases (see `node:sys`), only `node:punycode` is declared
 * for TypeScript; use the `node:` spelling in typed code.
 * @since Unreleased
 */
declare module "node:punycode" {
  export const version: string;
  export const ucs2: {
    /** @example
     * ```ts
     * import { ucs2 } from "node:punycode";
     * console.log(ucs2.decode("💩"));
     * ```
     */
    decode(input: string): number[];
    /**
     * Encode code points from an iterable of numbers (array, TypedArray,
     * generator). Non-iterable array-likes throw TypeError, matching Node.js.
     * Invalid code points throw `RangeError: Invalid code point N` on both
     * engines.
     *
     * @example
     * ```ts
     * import { ucs2 } from "node:punycode";
     * console.log(ucs2.encode([0x1f4a9]));
     * ```
     */
    encode(points: Iterable<number>): string;
  };
  /** Encode one label, without adding an `xn--` prefix.
   * @example
   * ```ts
   * import { encode } from "node:punycode";
   * console.log(encode("mañana"));
   * ```
   */
  export function encode(input: string): string;
  /** Decode one label, without an `xn--` prefix. Invalid input throws RangeError.
   * @example
   * ```ts
   * import { decode } from "node:punycode";
   * console.log(decode("maana-pta"));
   * ```
   */
  export function decode(input: string): string;
  /** @example
   * ```ts
   * import { toASCII } from "node:punycode";
   * console.log(toASCII("bücher.example"));
   * ```
   */
  export function toASCII(domain: string): string;
  /** @example
   * ```ts
   * import { toUnicode } from "node:punycode";
   * console.log(toUnicode("xn--bcher-kva.example"));
   * ```
   */
  export function toUnicode(domain: string): string;
  const punycode: {
    version: typeof version;
    ucs2: typeof ucs2;
    encode: typeof encode;
    decode: typeof decode;
    toASCII: typeof toASCII;
    toUnicode: typeof toUnicode;
  };
  export default punycode;
}
