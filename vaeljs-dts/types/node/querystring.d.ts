/**
 * Node-compatible URL query string parsing and serialization (`node:querystring`).
 *
 * Available in both `vjs` and `vjs-lite` runtimes. Enabled by default unless
 * `--no-node-compat` is passed.
 *
 * @example
 * ```ts
 * import { parse, stringify } from "node:querystring";
 *
 * console.log(parse("foo=bar&tag=a&tag=b"));
 * console.log(stringify({ foo: "bar", tag: ["a", "b"] }));
 * ```
 *
 * @since 0.0.0-alpha.2
 */
declare module "node:querystring" {
  import type { Buffer } from "node:buffer";
  /**
   * Parsed query object returned by `parse()` and `decode()`.
   *
   * @since 0.0.0-alpha.2
   */
  export type ParsedUrlQuery = Record<string, string | string[]>;

  /**
   * Input object accepted by `stringify()` and `encode()`.
   *
   * @since 0.0.0-alpha.2
   */
  export type ParsedUrlQueryInput = Record<
    string,
    string | number | bigint | boolean | readonly (string | number | bigint | boolean)[] | null | undefined
  >;

  /**
   * Options accepted by `parse()` and `decode()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface ParseOptions {
    /** Maximum number of keys to parse (`0` for unlimited, default `1000`). @since 0.0.0-alpha.2 */
    maxKeys?: number;
    /** Custom percent-decoding function (defaults to `unescape`). @since 0.0.0-alpha.2 */
    decodeURIComponent?: (str: string) => string;
  }

  /**
   * Options accepted by `stringify()` and `encode()`.
   *
   * @since 0.0.0-alpha.2
   */
  export interface StringifyOptions {
    /** Custom percent-encoding function (defaults to `escape`). @since 0.0.0-alpha.2 */
    encodeURIComponent?: (str: string) => string;
  }

  /**
   * Parse a URL query string `str` into a key/value object.
   *
   * @param str Query string to parse.
   * @param sep Pair delimiter substring (default `"&"`).
   * @param eq Key/value assignment delimiter substring (default `"="`).
   * @param options Optional `maxKeys` and custom `decodeURIComponent`.
   * @returns Parsed query object.
   * @example
   * ```ts
   * import { parse } from "node:querystring";
   *
   * console.log(parse("name=vael&tag=a&tag=b"));
   * // { name: "vael", tag: ["a", "b"] }
   * ```
   * @since 0.0.0-alpha.2
   */
  export function parse(
    str: string,
    sep?: string,
    eq?: string,
    options?: ParseOptions,
  ): ParsedUrlQuery;

  /**
   * Serialize `obj` into a URL query string.
   *
   * @param obj Object of query parameters to serialize.
   * @param sep Pair delimiter substring (default `"&"`).
   * @param eq Key/value assignment delimiter substring (default `"="`).
   * @param options Optional custom `encodeURIComponent`.
   * @returns Serialized query string.
   * @example
   * ```ts
   * import { stringify } from "node:querystring";
   *
   * console.log(stringify({ name: "vael", tag: ["a", "b"] }));
   * // "name=vael&tag=a&tag=b"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function stringify(
    obj?: ParsedUrlQueryInput,
    sep?: string,
    eq?: string,
    options?: StringifyOptions,
  ): string;

  /**
   * Percent-encode `str` for use in a URL query string.
   *
   * @param str String to percent-encode.
   * @returns Percent-encoded string.
   * @example
   * ```ts
   * import { escape } from "node:querystring";
   *
   * console.log(escape("hello world&more=1")); // "hello%20world%26more%3D1"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function escape(str: string): string;

  /**
   * Decode percent-encoded sequences in `str`. A literal `"+"` is preserved
   * (unlike `parse`, which decodes `"+"` to a space), and malformed percent
   * sequences are decoded byte-wise with U+FFFD replacement.
   *
   * @param str Percent-encoded string to decode.
   * @returns Decoded string.
   * @example
   * ```ts
   * import { unescape } from "node:querystring";
   *
   * console.log(unescape("hello+world%21")); // "hello+world!"
   * ```
   * @since 0.0.0-alpha.2
   */
  export function unescape(str: string): string;

  /**
   * Byte-oriented percent-decoding of `str` into a `Buffer`: `%XX` sequences
   * become bytes, other characters become their low byte, and `"+"` becomes
   * a space only when `decodeSpaces` is true.
   *
   * @param s String to decode.
   * @param decodeSpaces When true, decode `"+"` to a space.
   * @returns Decoded bytes.
   * @example
   * ```ts
   * import { unescapeBuffer } from "node:querystring";
   *
   * console.log(unescapeBuffer("a+b%20c", true).toString()); // "a b c"
   * ```
   * @since 0.0.0-alpha.19
   */
  export function unescapeBuffer(s: string, decodeSpaces?: boolean): Buffer;

  /**
   * Alias for `parse`.
   *
   * @since 0.0.0-alpha.2
   */
  export const decode: typeof parse;

  /**
   * Alias for `stringify`.
   *
   * @since 0.0.0-alpha.2
   */
  export const encode: typeof stringify;

  /**
   * Default export mirroring `node:querystring` named exports.
   *
   * @since 0.0.0-alpha.2
   */
  const _default: {
    /** Parse a URL query string. @since 0.0.0-alpha.2 */
    parse: typeof parse;
    /** Serialize an object into a URL query string. @since 0.0.0-alpha.2 */
    stringify: typeof stringify;
    /** Percent-encode a query string component. @since 0.0.0-alpha.2 */
    escape: typeof escape;
    /** Decode a percent-encoded query string component. @since 0.0.0-alpha.2 */
    unescape: typeof unescape;
    /** Byte-oriented percent-decoding into a Buffer. @since 0.0.0-alpha.19 */
    unescapeBuffer: typeof unescapeBuffer;
    /** Alias for `parse`. @since 0.0.0-alpha.2 */
    decode: typeof decode;
    /** Alias for `stringify`. @since 0.0.0-alpha.2 */
    encode: typeof encode;
  };
  /**
   * Default export object providing `{ parse, stringify, escape, unescape, unescapeBuffer, decode, encode }`.
   *
   * @since 0.0.0-alpha.2
   */
  export default _default;
}
