/**
 * Pure-Rust bounded Apple Property List (`XML` and binary `bplist00`) codec
 * plus bounded filesystem helpers.
 *
 * Safety bounds: at most `16 MiB` input/output, depth `64`, `65_536`
 * objects, and a cumulative `16 MiB` budget across all decoded
 * string/data payloads (shared JS references cannot amplify into
 * unbounded Rust allocations). Serializers cap output at `16 MiB`
 * so encoder output is always re-parseable. `<integer>` values
 * outside `Number.MAX_SAFE_INTEGER` are rejected on conversion to
 * JS instead of being silently rounded. Non-finite reals
 * (`NaN`/`Infinity`) are rejected by both parsers and both
 * serializers. `<date>` validates calendar days (including leap
 * years) and accepts optional fractional seconds.
 *
 * Byte codecs (`parse`, `parseXml`, `parseBinary`, `stringifyXml`,
 * `encodeBinary`) run identically on all operating systems and `wasm32`
 * (`isAvailable()` always returns `true`). File helpers (`readFile`,
 * `writeXmlFile`, `writeBinaryFile`) need native filesystem access and
 * reject/throw `"VAEL_UNSUPPORTED_PLATFORM"` in `wasm32` / virtual-fs
 * sandboxes. Installs no globals.
 *
 * @example
 * ```ts
 * import { encodeBinary, parse, stringifyXml } from "vael:darwin/plist";
 *
 * const xml = stringifyXml({ Label: "com.example.app", RunAtLoad: true });
 * const bin = encodeBinary({ Label: "com.example.app", RunAtLoad: true });
 * console.log(parse(xml), parse(bin));
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:darwin/plist" {
  /**
   * Supported JavaScript representation of an Apple Property List value.
   *
   * `<data>` maps to `Uint8Array`, `<date>` maps to `Date`, `<integer>` /
   * `<real>` map to `number` (integers beyond
   * `Number.MAX_SAFE_INTEGER` are rejected, never rounded),
   * `<true/>` / `<false/>` map to `boolean`,
   * `<string>` maps to `string`, `<array>` maps to `PlistValue[]`, and
   * `<dict>` maps to `{ [key: string]: PlistValue }`.
   *
   * @since 0.0.0-alpha.8
   */
  export type PlistValue =
    | string
    | number
    | boolean
    | Date
    | Uint8Array
    | readonly PlistValue[]
    | { readonly [key: string]: PlistValue };

  /**
   * Return `true` (`vael:darwin/plist` codecs are pure Rust and available on
   * every platform including `wasm32`).
   *
   * @returns `true`.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:darwin/plist";
   *
   * console.log(isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Parse either an XML property list or a binary `bplist00` buffer
   * automatically.
   *
   * @param input UTF-8 XML string or raw `Uint8Array` bytes.
   * @returns Decoded `PlistValue`.
   * @throws {TypeError} when `input` is neither a string nor a `Uint8Array`.
   * @throws {Error} with `.code` `"VAEL_DARWIN_LIMIT_EXCEEDED"` (exceeds `16 MiB`,
   *   depth `64`, or `65_536` objects) or `"VAEL_DARWIN_INVALID_FORMAT"`
   *   (malformed XML/`bplist00` or cyclic binary object reference).
   *
   * @example
   * ```ts
   * import { parse, stringifyXml } from "vael:darwin/plist";
   *
   * const decoded = parse(stringifyXml({ ok: true, count: 3 }));
   * console.log(decoded);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parse(input: string | Uint8Array): PlistValue;

  /**
   * Parse an XML property list string.
   *
   * @param xml XML plist payload string.
   * @returns Decoded `PlistValue`.
   * @throws {TypeError} when `xml` is not a string.
   * @throws {Error} with `.code` `"VAEL_DARWIN_LIMIT_EXCEEDED"` (exceeds `16 MiB`,
   *   depth `64`, or `65_536` objects) or `"VAEL_DARWIN_INVALID_FORMAT"`
   *   (malformed XML plist syntax or invalid tag/date/base64 value).
   *
   * @example
   * ```ts
   * import { parseXml } from "vael:darwin/plist";
   *
   * const val = parseXml(
   *   '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>k</key><string>v</string></dict></plist>',
   * );
   * console.log(val);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseXml(xml: string): PlistValue;

  /**
   * Parse a binary `bplist00` property list buffer.
   *
   * @param bytes Raw `bplist00` bytes.
   * @returns Decoded `PlistValue`.
   * @throws {TypeError} when `bytes` is not a `Uint8Array`.
   * @throws {Error} with `.code` `"VAEL_DARWIN_LIMIT_EXCEEDED"` (exceeds `16 MiB`,
   *   depth `64`, or `65_536` objects) or `"VAEL_DARWIN_INVALID_FORMAT"`
   *   (malformed `bplist00` header/trailer/objects or cyclic object references).
   *
   * @example
   * ```ts
   * import { encodeBinary, parseBinary } from "vael:darwin/plist";
   *
   * const raw = encodeBinary({ port: 8080 });
   * console.log(parseBinary(raw));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseBinary(bytes: Uint8Array): PlistValue;

  /**
   * Serialize a `PlistValue` to an Apple XML property list string.
   *
   * @param value Value to serialize.
   * @returns XML property list string.
   * @throws {TypeError} when `value` contains an unsupported JavaScript value
   *   (such as `null`, `undefined`, symbol, function, or invalid `Date`).
   * @throws {Error} with `.code` `"VAEL_DARWIN_LIMIT_EXCEEDED"` (exceeds depth
   *   `64`, `65_536` objects, or `16 MiB` output) or `"VAEL_DARWIN_INVALID_FORMAT"`
   *   (non-finite `NaN`/`Infinity` number or out-of-range date).
   *
   * @example
   * ```ts
   * import { stringifyXml } from "vael:darwin/plist";
   *
   * console.log(stringifyXml({ Name: "vael", Version: 1 }));
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function stringifyXml(value: PlistValue): string;

  /**
   * Serialize a `PlistValue` to Apple binary `bplist00` bytes.
   *
   * @param value Value to serialize.
   * @returns Binary `bplist00` `Uint8Array`.
   * @throws {TypeError} when `value` contains an unsupported JavaScript value
   *   (such as `null`, `undefined`, symbol, function, or invalid `Date`).
   * @throws {Error} with `.code` `"VAEL_DARWIN_LIMIT_EXCEEDED"` (exceeds depth
   *   `64`, `65_536` objects, or `16 MiB` output) or `"VAEL_DARWIN_INVALID_FORMAT"`
   *   (non-finite `NaN`/`Infinity` number or out-of-range date).
   *
   * @example
   * ```ts
   * import { encodeBinary } from "vael:darwin/plist";
   *
   * const bytes = encodeBinary({ Name: "vael", Enabled: true });
   * console.log(bytes.byteLength);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function encodeBinary(value: PlistValue): Uint8Array;

  /**
   * Asynchronously read and parse an XML or binary plist file (bounded to
   * `16 MiB`).
   *
   * @param path Filesystem path to the `.plist` file.
   * @returns Promise resolving to the decoded `PlistValue`.
   * @throws {TypeError} when `path` is not a string or contains NUL bytes.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (in `wasm32` /
   *   virtual-fs sandboxes), `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_INVALID_FORMAT"`, or `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { readFile } from "vael:darwin/plist";
   *
   * const info = await readFile("/System/Library/CoreServices/SystemVersion.plist");
   * console.log(info);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function readFile(path: string): Promise<PlistValue>;

  /**
   * Synchronously read and parse an XML or binary plist file (bounded to
   * `16 MiB`).
   *
   * @param path Filesystem path to the `.plist` file.
   * @returns Decoded `PlistValue`.
   * @throws {TypeError} when `path` is not a string or contains NUL bytes.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (in `wasm32` /
   *   virtual-fs sandboxes), `"VAEL_DARWIN_NOT_FOUND"`,
   *   `"VAEL_DARWIN_PERMISSION_DENIED"`, `"VAEL_DARWIN_LIMIT_EXCEEDED"`,
   *   `"VAEL_DARWIN_INVALID_FORMAT"`, or `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { readFileSync } from "vael:darwin/plist";
   *
   * const info = readFileSync("/System/Library/CoreServices/SystemVersion.plist");
   * console.log(info);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function readFileSync(path: string): PlistValue;

  /**
   * Asynchronously serialize `value` as XML and write it to `path`.
   *
   * @param path Destination `.plist` path.
   * @param value Property list value to serialize.
   * @throws {TypeError} when `path` is not a string (or contains NUL bytes) or
   *   `value` contains unsupported JavaScript values.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (in `wasm32` /
   *   virtual-fs sandboxes), `"VAEL_DARWIN_INVALID_INPUT"` (invalid/directory
   *   target path), `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_LIMIT_EXCEEDED"`, `"VAEL_DARWIN_INVALID_FORMAT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { writeXmlFile } from "vael:darwin/plist";
   *
   * await writeXmlFile("/tmp/app.plist", { Label: "com.example.app" });
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function writeXmlFile(path: string, value: PlistValue): Promise<void>;

  /**
   * Synchronously serialize `value` as XML and write it to `path`.
   *
   * @param path Destination `.plist` path.
   * @param value Property list value to serialize.
   * @throws {TypeError} when `path` is not a string (or contains NUL bytes) or
   *   `value` contains unsupported JavaScript values.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (in `wasm32` /
   *   virtual-fs sandboxes), `"VAEL_DARWIN_INVALID_INPUT"` (invalid/directory
   *   target path), `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_LIMIT_EXCEEDED"`, `"VAEL_DARWIN_INVALID_FORMAT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { writeXmlFileSync } from "vael:darwin/plist";
   *
   * writeXmlFileSync("/tmp/app.plist", { Label: "com.example.app" });
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function writeXmlFileSync(path: string, value: PlistValue): void;

  /**
   * Asynchronously serialize `value` as binary `bplist00` and write it to `path`.
   *
   * @param path Destination `.plist` path.
   * @param value Property list value to serialize.
   * @throws {TypeError} when `path` is not a string (or contains NUL bytes) or
   *   `value` contains unsupported JavaScript values.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (in `wasm32` /
   *   virtual-fs sandboxes), `"VAEL_DARWIN_INVALID_INPUT"` (invalid/directory
   *   target path), `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_LIMIT_EXCEEDED"`, `"VAEL_DARWIN_INVALID_FORMAT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { writeBinaryFile } from "vael:darwin/plist";
   *
   * await writeBinaryFile("/tmp/app.bplist", { Label: "com.example.app" });
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function writeBinaryFile(path: string, value: PlistValue): Promise<void>;

  /**
   * Synchronously serialize `value` as binary `bplist00` and write it to `path`.
   *
   * @param path Destination `.plist` path.
   * @param value Property list value to serialize.
   * @throws {TypeError} when `path` is not a string (or contains NUL bytes) or
   *   `value` contains unsupported JavaScript values.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (in `wasm32` /
   *   virtual-fs sandboxes), `"VAEL_DARWIN_INVALID_INPUT"` (invalid/directory
   *   target path), `"VAEL_DARWIN_PERMISSION_DENIED"`,
   *   `"VAEL_DARWIN_LIMIT_EXCEEDED"`, `"VAEL_DARWIN_INVALID_FORMAT"`, or
   *   `"VAEL_DARWIN_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { writeBinaryFileSync } from "vael:darwin/plist";
   *
   * writeBinaryFileSync("/tmp/app.bplist", { Label: "com.example.app" });
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function writeBinaryFileSync(path: string, value: PlistValue): void;
}
