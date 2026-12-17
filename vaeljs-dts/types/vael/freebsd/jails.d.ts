/**
 * FreeBSD jail introspection (`sysctlbyname` + `jls --libxo=json`).
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * on FreeBSD hosts. The whole specifier (including the pure
 * `parseJlsJson()` parser) is native-only: it is not registered on
 * `wasm32` or in Lite `--virtual-fs` mode. On non-FreeBSD hosts,
 * `isAvailable()` returns `false` and OS-bound operations
 * reject/throw with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`.
 * Jail identifiers are capped at 256 bytes. `list()` returns raw
 * `jls` names unfiltered; `get()` validates its argument strictly
 * (identifiers validated only on input), so a listed name outside
 * `[A-Za-z0-9_.-]` may be rejected by `get()`. Installs no globals.
 *
 * @example
 * ```ts
 * import { currentJid, isAvailable, isJailed, list } from "vael:freebsd/jails";
 *
 * if (isAvailable()) {
 *   console.log("Jailed:", isJailed(), "JID:", currentJid());
 *   console.log(await list());
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:freebsd/jails" {
  /**
   * FreeBSD jail metadata record parsed from `jls --libxo=json -v`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface JailInfo {
    /**
     * Numeric jail identifier (`jid`).
     *
     * @since 0.0.0-alpha.8
     */
    readonly jid: number;

    /**
     * Jail name.
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Configured jail hostname (`host.hostname`), or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly hostHostname: string | null;

    /**
     * Jail root filesystem path, or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly path: string | null;

    /**
     * Assigned IPv4 addresses.
     *
     * @since 0.0.0-alpha.8
     */
    readonly ipv4: readonly string[];

    /**
     * Assigned IPv6 addresses.
     *
     * @since 0.0.0-alpha.8
     */
    readonly ipv6: readonly string[];

    /**
     * Jail lifecycle state, or `null` when unavailable.
     *
     * @since 0.0.0-alpha.8
     */
    readonly state: string | null;

    /**
     * Flat string map of all parsed `jls` fields. Nested arrays and
     * objects are serialized as compact JSON (never a placeholder).
     *
     * @since 0.0.0-alpha.8
     */
    readonly raw: Readonly<Record<string, string>>;
  }

  /**
   * Return `true` when FreeBSD jail introspection is supported on this host.
   *
   * @returns `true` on FreeBSD hosts, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:freebsd/jails";
   *
   * console.log(isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Return `true` when the caller is running inside a FreeBSD jail
   * (`sysctlbyname("security.jail.jailed") !== 0`).
   *
   * @returns `true` if jailed, `false` on the FreeBSD host.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (non-FreeBSD) or
   *   `"VAEL_FREEBSD_SYSTEM"` (`sysctlbyname` failure).
   *
   * @example
   * ```ts
   * import { isAvailable, isJailed } from "vael:freebsd/jails";
   *
   * if (isAvailable()) {
   *   console.log("Inside jail:", isJailed());
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isJailed(): boolean;

  /**
   * Return the current FreeBSD jail ID (`0` on host, `> 0` inside a jail) via
   * `sysctlbyname("security.jail.jid")`.
   *
   * @returns Numeric jail ID.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` (non-FreeBSD) or
   *   `"VAEL_FREEBSD_SYSTEM"` (`sysctlbyname` failure).
   *
   * @example
   * ```ts
   * import { currentJid, isAvailable } from "vael:freebsd/jails";
   *
   * if (isAvailable()) {
   *   console.log("JID:", currentJid());
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function currentJid(): number;

  /**
   * Asynchronously enumerate active jails via `jls --libxo=json -v`.
   *
   * @returns Promise resolving to an array of `JailInfo` records.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_LIMIT_EXCEEDED"` (`jls` output exceeds `4 MiB`),
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`,
   *   `"VAEL_FREEBSD_INVALID_FORMAT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, list } from "vael:freebsd/jails";
   *
   * if (isAvailable()) {
   *   console.log(await list());
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function list(): Promise<readonly JailInfo[]>;

  /**
   * Synchronously enumerate active jails via `jls --libxo=json -v`.
   *
   * @returns Frozen array of `JailInfo` records.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_LIMIT_EXCEEDED"` (`jls` output exceeds `4 MiB`),
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`,
   *   `"VAEL_FREEBSD_INVALID_FORMAT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { isAvailable, listSync } from "vael:freebsd/jails";
   *
   * if (isAvailable()) {
   *   console.log(listSync().length);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function listSync(): readonly JailInfo[];

  /**
   * Asynchronously inspect a jail by numeric JID or name.
   *
   * @param jidOrName Numeric jail ID or validated jail name.
   * @returns Promise resolving to `JailInfo`, or `null` if not found.
   * @throws {TypeError} when `jidOrName` is neither a number nor a string.
   * @throws {RangeError} when `jidOrName` is negative, non-integer, or
   *   non-finite.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`,
   *   `"VAEL_FREEBSD_INVALID_FORMAT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { get, isAvailable } from "vael:freebsd/jails";
   *
   * if (isAvailable()) {
   *   console.log(await get("web01"));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function get(jidOrName: number | string): Promise<JailInfo | null>;

  /**
   * Synchronously inspect a jail by numeric JID or name.
   *
   * @param jidOrName Numeric jail ID or validated jail name.
   * @returns `JailInfo`, or `null` if not found.
   * @throws {TypeError} when `jidOrName` is neither a number nor a string.
   * @throws {RangeError} when `jidOrName` is negative, non-integer, or
   *   non-finite.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_FREEBSD_INVALID_INPUT"`, `"VAEL_FREEBSD_LIMIT_EXCEEDED"`,
   *   `"VAEL_FREEBSD_COMMAND_FAILED"`, `"VAEL_FREEBSD_TIMEOUT"`,
   *   `"VAEL_FREEBSD_INVALID_FORMAT"`, or `"VAEL_FREEBSD_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getSync, isAvailable } from "vael:freebsd/jails";
   *
   * if (isAvailable()) {
   *   console.log(getSync("web01")?.path ?? null);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getSync(jidOrName: number | string): JailInfo | null;

  /**
   * Pure bounded parser for `jls --libxo=json -v` output (native-only
   * specifier; see module header). Empty input and an empty `{}` root
   * object both parse as an empty jail list. Address fields accept
   * string, string-array, and object (`{"addr": ...}`) forms.
   *
   * @param text Raw JSON string emitted by `jls --libxo=json`.
   * @returns Frozen array of `JailInfo` records.
   * @throws {TypeError} when `text` is not a string.
   * @throws {Error} with `.code` `"VAEL_FREEBSD_INVALID_FORMAT"` (malformed
   *   JSON or missing `jid` field) or `"VAEL_FREEBSD_LIMIT_EXCEEDED"` (input
   *   exceeds `4 MiB` or JSON nesting depth).
   *
   * @example
   * ```ts
   * import { parseJlsJson } from "vael:freebsd/jails";
   *
   * const jails = parseJlsJson('{"jail-information":{"jail":[{"jid":1,"name":"db"}]}}');
   * console.log(jails[0].jid, jails[0].name);
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function parseJlsJson(text: string): readonly JailInfo[];
}
