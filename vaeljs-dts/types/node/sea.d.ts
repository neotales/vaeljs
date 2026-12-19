/**
 * Single-executable application asset access (`node:sea`).
 *
 * `node:sea` is prefix-only: import `"node:sea"`, never `"sea"`. In a normal
 * `vjs` / `vjs-lite` process `isSea()` returns `false`; every asset getter then
 * throws an `Error` with code `ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION`.
 *
 * Embedders may inject a bounded, read-only asset bundle with
 * `RuntimeOptions::with_sea_assets` (Rust). Asset bytes are copied into fresh
 * `ArrayBuffer` and `Blob` values on every read, so guest mutation never
 * changes the underlying bundle. Worker threads inherit the injected bundle.
 *
 * VaelJS SEA is embedder-only (NSEA-10): there is no
 * `--experimental-sea-config` flow, blob trailer writer, or injection step,
 * so the shipped `vjs`/`vjs-lite` binaries always report `isSea() === false`.
 *
 * Injected assets are capped at 128 MiB each, but `getAsset(key, encoding)` and
 * `getAssetAsBlob()` decode through the runtime's shared 64 MiB Blob /
 * `TextDecoder` budget: those two accessors throw a `RangeError` with code
 * `ERR_OUT_OF_RANGE` above 64 MiB (checked before any bytes are copied),
 * while `getRawAsset()` still copies the full asset. Node has no such cap;
 * this is a documented VaelJS hardening limit.
 *
 * The module object is a plain extensible object with writable bindings,
 * matching Node's `module.exports`, so tests and instrumentation may stub
 * exports (NSEA-09).
 *
 * Available in `vjs`, `vjs-lite`, and the `wasm32` playground.
 *
 * @example
 * ```ts
 * import { isSea, getAsset, getAssetKeys } from "node:sea";
 *
 * if (isSea()) {
 *   console.log(getAssetKeys());
 *   console.log(getAsset("config.json", "utf-8"));
 * }
 * ```
 *
 * @since 0.0.0-alpha.17
 */
declare module "node:sea" {
  /**
   * Return whether the current process runs inside a single-executable
   * application with an injected asset bundle.
   *
   * @example
   * ```ts
   * import { isSea } from "node:sea";
   * console.log(isSea()); // false in a normal vjs/vjs-lite process
   * ```
   * @since 0.0.0-alpha.17
   */
  export function isSea(): boolean;

  /**
   * Return a fresh copy of an asset as an `ArrayBuffer`, or decode it as a
   * string when `encoding` is supplied.
   *
   * The encoding is interpreted by the WHATWG `TextDecoder`. Accepted labels
   * are exactly the ones the runtime decoder implements (NSEA-05): UTF-8
   * (`"utf-8"`, `"utf8"`, `"unicode-1-1-utf-8"`, `"unicode11utf8"`,
   * `"unicode20utf8"`, `"x-unicode20utf8"`), UTF-16LE (`"utf-16le"`,
   * `"utf-16"`, `"csunicode"`, `"iso-10646-ucs-2"`, `"ucs-2"`, `"unicode"`,
   * `"unicodefeff"`), UTF-16BE (`"utf-16be"`, `"unicodefffe"`), and the
   * WHATWG single-byte encodings windows-1252 (including `"iso-8859-1"`,
   * `"latin1"`, `"ascii"`, `"us-ascii"`), iso-8859-2/-3/-4/-5/-6/-7/-8/-10/
   * -13/-14/-15/-16, windows-874, windows-1250/-1251/-1253/-1254/-1255/
   * -1256/-1257/-1258, koi8-r, koi8-u, macintosh, and x-user-defined (with
   * their WHATWG label aliases). Multi-byte WHATWG encodings (`"shift_jis"`,
   * `"gbk"`, `"big5"`, `"euc-kr"`, `"euc-jp"`, `"iso-2022-jp"`) are not
   * implemented and throw `RangeError` with code
   * `ERR_ENCODING_NOT_SUPPORTED`. `"base64"` and `"hex"` are not
   * `TextDecoder` labels and also throw `RangeError`.
   *
   * Throws `Error` with code `ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION` outside
   * a single-executable application and
   * `ERR_SINGLE_EXECUTABLE_APPLICATION_ASSET_NOT_FOUND` for an unknown key.
   *
   * @example
   * ```ts
   * import { getAsset } from "node:sea";
   *
   * const bytes = getAsset("logo.bin");          // ArrayBuffer copy
   * const text = getAsset("config.json", "utf-8"); // decoded string
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getAsset(key: string): ArrayBuffer;
  /**
   * Decode an asset with the named `TextDecoder` encoding.
   *
   * Decoding is bounded by the runtime's 64 MiB Blob/`TextDecoder` budget; an
   * asset above that limit throws `RangeError` with code `ERR_OUT_OF_RANGE`
   * before any bytes are copied. Use `getRawAsset()` to read larger assets.
   * Labels follow the WHATWG Encoding Standard / Node v26 (`"utf-16le"`, `"ucs-2"`, `"utf-8"`); non-WHATWG Node Buffer shorthands (`"utf16le"`, `"ucs2"`) throw `ERR_ENCODING_NOT_SUPPORTED`.
   *
   * @example
   * ```ts
   * import { getAsset } from "node:sea";
   * const text = getAsset("README.md", "utf-8");
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getAsset(key: string, encoding: string): string;

  /**
   * Return a fresh copy of an asset as an `ArrayBuffer`.
   *
   * Mutating the result never changes the injected bundle or later reads.
   * This accessor has no 64 MiB decode limit and returns assets up to the
   * 128 MiB injection cap.
   *
   * @example
   * ```ts
   * import { getRawAsset } from "node:sea";
   * const raw = getRawAsset("data.bin");
   * new Uint8Array(raw)[0] = 0; // affects only this copy
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getRawAsset(key: string): ArrayBuffer;

  /**
   * Return an asset as a `Blob`. `options.type` sets the Blob MIME type.
   *
   * The asset is resolved before `options` is read, matching Node:
   * `options: null` is a legal empty dictionary, and a missing asset (or a
   * non-SEA process) throws its `ERR_...` error before any option getter
   * runs. One deliberate deviation: `type` is read as an own property only
   * (inherited `type` is ignored), so prototype pollution cannot set the
   * MIME type.
   *
   * Building the Blob is bounded by the runtime's 64 MiB Blob budget; an asset
   * above that limit throws `RangeError` (`ERR_OUT_OF_RANGE`). Use
   * `getRawAsset()` to read larger assets.
   *
   * @example
   * ```ts
   * import { getAssetAsBlob } from "node:sea";
   * const blob = getAssetAsBlob("image.png", { type: "image/png" });
   * console.log(blob.type);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getAssetAsBlob(
    key: string,
    options?: { type?: string; endings?: "transparent" | "native" },
  ): Blob;

  /**
   * Return every asset key in insertion order.
   *
   * The key table is projected once per process (the bundle is immutable)
   * and each call returns a fresh copy. Throws `Error` with code
   * `ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION` outside a
   * single-executable application.
   *
   * @example
   * ```ts
   * import { getAssetKeys } from "node:sea";
   * for (const key of getAssetKeys()) console.log(key);
   * ```
   * @since 0.0.0-alpha.17
   */
  export function getAssetKeys(): string[];

  const sea: {
    isSea: typeof isSea;
    getAsset: typeof getAsset;
    getRawAsset: typeof getRawAsset;
    getAssetAsBlob: typeof getAssetAsBlob;
    getAssetKeys: typeof getAssetKeys;
  };
  export default sea;
}
