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
 * changes the underlying bundle.
 *
 * Injected assets are capped at 128 MiB each, but `getAsset(key, encoding)` and
 * `getAssetAsBlob()` decode through the runtime's shared 64 MiB Blob /
 * `TextDecoder` budget: those two accessors throw a `RangeError` above 64 MiB,
 * while `getRawAsset()` still copies the full asset.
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
   * The encoding is interpreted by the WHATWG `TextDecoder`, so labels such as
   * `"utf-8"`, `"utf-16le"`, and `"latin1"` are accepted. `"base64"` and
   * `"hex"` are not `TextDecoder` labels and throw `RangeError`.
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
   * asset above that limit throws `RangeError`. Use `getRawAsset()` to read
   * larger assets.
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
   * Throws `Error` with code `ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION` outside
   * a single-executable application.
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
