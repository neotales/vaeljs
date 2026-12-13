/**
 * RFC 3492 Punycode conversion without WHATWG/IDNA normalization.
 * Input exceeding 4,096 UTF-16 code units (or code points for `ucs2.encode`) throws RangeError.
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
    /** @example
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
