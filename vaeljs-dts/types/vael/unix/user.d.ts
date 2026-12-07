/**
 * POSIX / Unix user, group, and file mode creation mask (`umask`) inspection
 * and configuration.
 *
 * Available on native `vjs` (`vaeljs`) and `vjs-lite` (`vaeljs-lite`) runtimes
 * on Unix hosts. On non-Unix platforms (such as Windows), `isAvailable()`
 * returns `false` and OS-bound operations reject or throw with `.code` set to
 * `"VAEL_UNSUPPORTED_PLATFORM"`. Installs no globals.
 *
 * @example
 * ```ts
 * import { euid, getPasswdSync, isAvailable, uid, umask } from "vael:unix/user";
 *
 * if (isAvailable()) {
 *   console.log(uid(), euid(), umask().toString(8));
 *   console.log(getPasswdSync(uid())?.name);
 * }
 * ```
 *
 * @since 0.0.0-alpha.8
 */
declare module "vael:unix/user" {
  /**
   * Stable machine-readable error codes exposed on `Error.code` by
   * `vael:unix/user`.
   *
   * @since 0.0.0-alpha.8
   */
  export type UnixUserErrorCode =
    | "VAEL_UNSUPPORTED_PLATFORM"
    | "VAEL_UNIX_INVALID_INPUT"
    | "VAEL_UNIX_NOT_FOUND"
    | "VAEL_UNIX_PERMISSION_DENIED"
    | "VAEL_UNIX_LIMIT_EXCEEDED"
    | "VAEL_UNIX_SYSTEM";

  /**
   * Decoded POSIX `passwd` database record returned by `getPasswd` /
   * `getPasswdSync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface PasswdEntry {
    /**
     * Account login name.
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Numeric POSIX user ID.
     *
     * @since 0.0.0-alpha.8
     */
    readonly uid: number;

    /**
     * Numeric primary group ID.
     *
     * @since 0.0.0-alpha.8
     */
    readonly gid: number;

    /**
     * GECOS / display info string, or `null` when empty.
     *
     * @since 0.0.0-alpha.8
     */
    readonly gecos: string | null;

    /**
     * User home directory path.
     *
     * @since 0.0.0-alpha.8
     */
    readonly dir: string;

    /**
     * Login shell path.
     *
     * @since 0.0.0-alpha.8
     */
    readonly shell: string;
  }

  /**
   * Decoded POSIX `group` database record returned by `getGroup` /
   * `getGroupSync`.
   *
   * @since 0.0.0-alpha.8
   */
  export interface GroupEntry {
    /**
     * Group name.
     *
     * @since 0.0.0-alpha.8
     */
    readonly name: string;

    /**
     * Numeric POSIX group ID.
     *
     * @since 0.0.0-alpha.8
     */
    readonly gid: number;

    /**
     * Supplementary member account names listed in `gr_mem`.
     *
     * @since 0.0.0-alpha.8
     */
    readonly members: readonly string[];
  }

  /**
   * Return `true` when POSIX user/group/umask primitives are supported on the
   * host platform (`false` on Windows).
   *
   * @returns `true` on Unix hosts, `false` otherwise.
   *
   * @example
   * ```ts
   * import { isAvailable } from "vael:unix/user";
   *
   * console.log("Unix user API available:", isAvailable());
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function isAvailable(): boolean;

  /**
   * Return the real user ID (`getuid()`) of the caller.
   *
   * @returns Numeric real UID.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` on non-Unix hosts.
   *
   * @example
   * ```ts
   * import { isAvailable, uid } from "vael:unix/user";
   *
   * if (isAvailable()) {
   *   console.log("UID:", uid());
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function uid(): number;

  /**
   * Return the effective user ID (`geteuid()`) of the caller.
   *
   * @returns Numeric effective UID.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` on non-Unix hosts.
   *
   * @example
   * ```ts
   * import { euid, isAvailable } from "vael:unix/user";
   *
   * if (isAvailable()) {
   *   console.log("EUID:", euid());
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function euid(): number;

  /**
   * Return the real group ID (`getgid()`) of the caller.
   *
   * @returns Numeric real GID.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` on non-Unix hosts.
   *
   * @example
   * ```ts
   * import { gid, isAvailable } from "vael:unix/user";
   *
   * if (isAvailable()) {
   *   console.log("GID:", gid());
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function gid(): number;

  /**
   * Return the effective group ID (`getegid()`) of the caller.
   *
   * @returns Numeric effective GID.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` on non-Unix hosts.
   *
   * @example
   * ```ts
   * import { egid, isAvailable } from "vael:unix/user";
   *
   * if (isAvailable()) {
   *   console.log("EGID:", egid());
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function egid(): number;

  /**
   * Asynchronously return the supplementary group IDs (`getgroups()`) of the
   * calling task.
   *
   * @returns Promise resolving to an array of numeric GIDs.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_UNIX_LIMIT_EXCEEDED"` (more than `65_536` supplementary groups),
   *   or `"VAEL_UNIX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { groups, isAvailable } from "vael:unix/user";
   *
   * if (isAvailable()) {
   *   console.log(await groups());
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function groups(): Promise<readonly number[]>;

  /**
   * Synchronously return the supplementary group IDs (`getgroups()`) of the
   * calling task.
   *
   * @returns Frozen array of numeric GIDs.
   * @throws {TypeError} when any argument is supplied.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_UNIX_LIMIT_EXCEEDED"` (more than `65_536` supplementary groups),
   *   or `"VAEL_UNIX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { groupsSync, isAvailable } from "vael:unix/user";
   *
   * if (isAvailable()) {
   *   console.log(groupsSync());
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function groupsSync(): readonly number[];

  /**
   * Asynchronously look up a POSIX `passwd` entry by numeric UID or username
   * using thread-safe `getpwuid_r` / `getpwnam_r`.
   *
   * @param uidOrName Numeric UID or account login name.
   * @returns Promise resolving to a `PasswdEntry`, or `null` if not found.
   * @throws {TypeError} when `uidOrName` is neither a number nor a string.
   * @throws {RangeError} when `uidOrName` is a negative, non-integer, or
   *   out-of-range numeric UID (`0..=4294967295`).
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_UNIX_INVALID_INPUT"` (empty username or NUL byte),
   *   `"VAEL_UNIX_LIMIT_EXCEEDED"` (libc record exceeds `1 MiB`), or
   *   `"VAEL_UNIX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getPasswd, isAvailable, uid } from "vael:unix/user";
   *
   * if (isAvailable()) {
   *   const entry = await getPasswd(uid());
   *   console.log(entry?.shell);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getPasswd(uidOrName: number | string): Promise<PasswdEntry | null>;

  /**
   * Synchronously look up a POSIX `passwd` entry by numeric UID or username
   * using thread-safe `getpwuid_r` / `getpwnam_r`.
   *
   * @param uidOrName Numeric UID or account login name.
   * @returns `PasswdEntry`, or `null` if not found.
   * @throws {TypeError} when `uidOrName` is neither a number nor a string.
   * @throws {RangeError} when `uidOrName` is a negative, non-integer, or
   *   out-of-range numeric UID (`0..=4294967295`).
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_UNIX_INVALID_INPUT"` (empty username or NUL byte),
   *   `"VAEL_UNIX_LIMIT_EXCEEDED"` (libc record exceeds `1 MiB`), or
   *   `"VAEL_UNIX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getPasswdSync, isAvailable, uid } from "vael:unix/user";
   *
   * if (isAvailable()) {
   *   console.log(getPasswdSync(uid())?.dir);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getPasswdSync(uidOrName: number | string): PasswdEntry | null;

  /**
   * Asynchronously look up a POSIX `group` entry by numeric GID or group name
   * using thread-safe `getgrgid_r` / `getgrnam_r`.
   *
   * @param gidOrName Numeric GID or group name.
   * @returns Promise resolving to a `GroupEntry`, or `null` if not found.
   * @throws {TypeError} when `gidOrName` is neither a number nor a string.
   * @throws {RangeError} when `gidOrName` is a negative, non-integer, or
   *   out-of-range numeric GID (`0..=4294967295`).
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_UNIX_INVALID_INPUT"` (empty group name or NUL byte),
   *   `"VAEL_UNIX_LIMIT_EXCEEDED"` (libc buffer exceeds `1 MiB` or `gr_mem`
   *   exceeds `65_536` members), or `"VAEL_UNIX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getGroup, gid, isAvailable } from "vael:unix/user";
   *
   * if (isAvailable()) {
   *   const entry = await getGroup(gid());
   *   console.log(entry?.name);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getGroup(gidOrName: number | string): Promise<GroupEntry | null>;

  /**
   * Synchronously look up a POSIX `group` entry by numeric GID or group name
   * using thread-safe `getgrgid_r` / `getgrnam_r`.
   *
   * @param gidOrName Numeric GID or group name.
   * @returns `GroupEntry`, or `null` if not found.
   * @throws {TypeError} when `gidOrName` is neither a number nor a string.
   * @throws {RangeError} when `gidOrName` is a negative, non-integer, or
   *   out-of-range numeric GID (`0..=4294967295`).
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"`,
   *   `"VAEL_UNIX_INVALID_INPUT"` (empty group name or NUL byte),
   *   `"VAEL_UNIX_LIMIT_EXCEEDED"` (libc buffer exceeds `1 MiB` or `gr_mem`
   *   exceeds `65_536` members), or `"VAEL_UNIX_SYSTEM"`.
   *
   * @example
   * ```ts
   * import { getGroupSync, gid, isAvailable } from "vael:unix/user";
   *
   * if (isAvailable()) {
   *   console.log(getGroupSync(gid())?.members);
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function getGroupSync(gidOrName: number | string): GroupEntry | null;

  /**
   * Read or update the file mode creation mask (`umask`).
   *
   * When `mask` is omitted, reads and restores the current mask under a
   * synchronization lock without widening permissions. When `mask` is provided
   * (`0o000..=0o777`), applies it and returns the previous mask.
   *
   * @param mask Optional octal permission bits (`0o000..=0o777`).
   * @returns Previous (or current, when `mask` is omitted) umask value.
   * @throws {TypeError} when `mask` is provided and is not a number.
   * @throws {RangeError} when `mask` is negative, non-integer, or non-finite.
   * @throws {Error} with `.code` `"VAEL_UNSUPPORTED_PLATFORM"` or
   *   `"VAEL_UNIX_INVALID_INPUT"` (`mask` sets bits outside `0o000..=0o777`).
   *
   * @example
   * ```ts
   * import { isAvailable, umask } from "vael:unix/user";
   *
   * if (isAvailable()) {
   *   const current = umask();
   *   console.log("Current umask:", current.toString(8));
   * }
   * ```
   *
   * @since 0.0.0-alpha.8
   */
  export function umask(mask?: number): number;
}
