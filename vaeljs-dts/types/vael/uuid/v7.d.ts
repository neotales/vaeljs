/**
 * RFC 9562 version 7 (Unix-time-ordered + random) UUID generator.
 *
 * Available in both `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes.
 * Exports the same synchronous CSPRNG-backed `v7` function as `"vael:uuid"`.
 *
 * @example
 * ```ts
 * import v7 from "vael:uuid/v7";
 *
 * console.log(v7());
 * ```
 *
 * @since 0.0.0-alpha.0
 */
declare module "vael:uuid/v7" {
  /**
   * Generate a canonical lowercase RFC 9562 version 7 (Unix-time-ordered +
   * random) UUID string (36 characters) using the OS CSPRNG.
   *
   * Identical function object to `v7` from `"vael:uuid"`.
   *
   * @returns Canonical 36-character lowercase RFC 9562 UUIDv7 string.
   * @throws {TypeError} when any argument is supplied.
   * @throws {import("vael:uuid").UuidError} with `code` `"VAEL_UUID_CLOCK"` or `"VAEL_UUID_RANDOM"`.
   *
   * The creation time is readable by anyone holding the ID; use `v4` for
   * identifiers exposed to untrusted parties. Within one millisecond, a
   * monotonic 12-bit counter keeps generation order (RFC 9562 §6.2 Method 1).
   * @example
   * ```ts
   * import { v7 } from "vael:uuid/v7";
   *
   * console.log(v7().length); // 36
   * ```
   * @since 0.0.0-alpha.0
   */
  export function v7(): string;

  /** Re-export of `UuidErrorCode` from `"vael:uuid"`. @since 0.0.0-alpha.0 */
  export type { UuidErrorCode } from "vael:uuid";
  /** Re-export of `UuidError` from `"vael:uuid"`. @since 0.0.0-alpha.0 */
  export type { UuidError } from "vael:uuid";

  /**
   * Default export: identical to `v7`.
   *
   * @since 0.0.0-alpha.0
   */
  export default v7;
}
