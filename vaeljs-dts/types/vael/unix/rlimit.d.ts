/**
 * POSIX resource limit (`getrlimit` / `setrlimit`) inspection and updates.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * on Unix hosts. On non-Unix platforms, `isAvailable()` returns `false` and
 * `get` / `set` throw with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`. Installs no
 * globals.
 *
 * @example
 * ```ts
 * import { get, isAvailable, set } from "vael:unix/rlimit";
 *
 * if (isAvailable()) {
 *   const nofile = get("nofile");
 *   console.log("NOFILE soft/hard:", nofile.soft, nofile.hard);
 *   set("nofile", nofile.soft, nofile.hard);
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:unix/rlimit" {
  /**
   * Supported POSIX `rlimit` resource identifiers.
   *
   * @since 0.0.0-alpha.8
   */
  export type RLimitResource =
    | "nofile"
    | "nproc"
    | "as"
    | "core"
    | "cpu"
    | "fsize"
    | "memlock"
    | "stack";

  /**
   * Soft and hard limit pair (`null` represents `RLIM_INFINITY` / unlimited).
   *
   * @since 0.0.0-alpha.8
   */
  export interface RLimit {
    /**
     * Current soft limit, or `null` when unlimited (`RLIM_INFINITY`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly soft: number | null;

    /**
     * Maximum hard limit, or `null` when unlimited (`RLIM_INFINITY`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly hard: number | null;
  }

  /**
   * Return `true` when POSIX `rlimit` primitives are supported on the host.
   *
   * @returns `true` on Unix hosts, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:unix/rlimit";
   *
   * console.log(isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Query the soft and hard limits for `resource` via `getrlimit(2)`.
   *
   * @param resource Target resource identifier (for example `"nofile"`).
   * @returns Frozen `RLimit` object (`null` represents `RLIM_INFINITY`).
   * @throws {TypeError} when `resource` is not a valid `RLimitResource` string.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_UNIX_INVALID_INPUT"` (unrecognized resource or negative kernel
   *   value), `"VAEL_UNIX_PERMISSION_DENIED"`, or `"VAEL_UNIX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { get, isAvailable } from "vael:unix/rlimit";
   *
   * if (isAvailable()) {
   *   console.log(get("stack"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function get(resource: RLimitResource): RLimit;

  /**
   * Update the soft and hard limits for `resource` via `setrlimit(2)`.
   *
   * Pass `null` for `RLIM_INFINITY`. Rejects `soft > hard` before calling the
   * kernel.
   *
   * @param resource Target resource identifier.
   * @param soft New soft limit, or `null` for unlimited.
   * @param hard New hard limit, or `null` for unlimited.
   * @throws {TypeError} when `resource` is not a valid `RLimitResource` string
   *   or `soft`/`hard` is neither a number nor `null`.
   * @throws {RangeError} when `soft` or `hard` is negative, non-integer, or
   *   non-finite.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_UNIX_INVALID_INPUT"` (`soft > hard`, finite value
   *   `>= RLIM_INFINITY`, or out of platform `rlim_t` bounds),
   *   `"VAEL_UNIX_PERMISSION_DENIED"` (`EPERM` raising hard limit), or
   *   `"VAEL_UNIX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { get, isAvailable, set } from "vael:unix/rlimit";
   *
   * if (isAvailable()) {
   *   const cur = get("core");
   *   set("core", 0, cur.hard);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function set(
    resource: RLimitResource,
    soft: number | null,
    hard: number | null,
  ): void;
}
